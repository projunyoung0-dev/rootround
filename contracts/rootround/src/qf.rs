//! Pure quadratic-funding math used by the RootRound contract.
//!
//! Everything here is deterministic integer arithmetic: no floats, no off-chain
//! input. The contract stores, per project:
//!
//!   root_sum = Σ_donor floor(sqrt(donor_total * 1e18))
//!
//! i.e. each donor's *cumulative* contribution to the project is rooted once, so
//! splitting one gift into many transactions does not change the score (a
//! per-transaction root would let a single donor multiply their weight by
//! splitting). The quadratic score of a project is `root_sum^2`.
//!
//! Matching allocation for a pool `P`:
//!
//!   match_i = P * score_i / Σ score_j
//!
//! with two rules taken from the real Stellar community QF round (Giveth /
//! SDF, Sept–Oct 2026):
//!
//! 1. `cap_bps`: no project receives more than `cap_bps / 10_000` of the pool.
//!    Any excess is redistributed proportionally among the uncapped projects.
//! 2. `min_total`: a project whose `counted donations + matching` would be
//!    below `min_total` receives no matching; its share is redistributed among
//!    the remaining projects.
//!
//! Floor rounding leaves at most a few stroops per project unallocated in the
//! contract; `leftover = pool - Σ match_i` is reported when the round is
//! finalized.

use alloc::vec;
use alloc::vec::Vec as AVec;
use soroban_sdk::{Env, U256};

/// Fixed-point scale for square roots: `sqrt_weight(x) ≈ sqrt(x) * 1e9`.
pub const SCALE: u128 = 1_000_000_000_000_000_000;

/// Integer square root (floor) of a `u128`, Newton's method.
pub fn isqrt(n: u128) -> u128 {
    if n < 2 {
        return n;
    }
    let bits = 128 - n.leading_zeros();
    // 2^ceil(bits/2) is >= sqrt(n), so Newton's method descends monotonically.
    let mut x: u128 = 1u128 << ((bits + 1) / 2);
    loop {
        let y = (x + n / x) >> 1;
        if y >= x {
            return x;
        }
        x = y;
    }
}

/// `floor(sqrt(amount * 1e18))` for a non-negative token amount.
///
/// The contract limits a donor's cumulative total to 1e15 base units, so
/// `amount * 1e18 <= 1e33`, far below `u128::MAX`.
pub fn sqrt_weight(amount: i128) -> u128 {
    if amount <= 0 {
        return 0;
    }
    isqrt((amount as u128).saturating_mul(SCALE))
}

/// Compute the matching allocation (in token base units) for every project.
///
/// * `counted`  — per project: donations that count toward matching
///                (donations >= `min_donation`, summed per donor).
/// * `root_sum` — per project: Σ sqrt_weight(donor total).
///
/// Returned vector has one entry per project, in project-id order, and always
/// satisfies `0 <= alloc[i] <= pool * cap_bps / 10_000` and `Σ alloc <= pool`.
pub fn compute_matching(
    env: &Env,
    pool: i128,
    cap_bps: u32,
    min_total: i128,
    counted: &[i128],
    root_sum: &[u128],
) -> AVec<i128> {
    let n = counted.len();
    let mut alloc = vec![0i128; n];
    if pool <= 0 || n == 0 {
        return alloc;
    }

    // score_i = root_sum_i^2, kept in 256-bit integers so squaring a large
    // root sum can never overflow.
    let zero = U256::from_u32(env, 0);
    let mut score: AVec<U256> = AVec::with_capacity(n);
    let mut total_score = zero.clone();
    for i in 0..n {
        let s = U256::from_u128(env, root_sum[i]);
        let sq = s.mul(&s);
        total_score = total_score.add(&sq);
        score.push(sq);
    }
    if total_score == zero {
        return alloc;
    }

    let cap_limit: i128 = (pool as i128) * (cap_bps as i128) / 10_000;
    let cap_limit = if cap_limit > pool { pool } else { cap_limit };

    // A project is eligible for matching only if it has counted donations and
    // a non-zero root sum (root_sum is zero when no donor reached min_donation).
    let mut eligible: AVec<bool> = (0..n).map(|i| counted[i] > 0 && root_sum[i] > 0).collect();
    let has_eligible = eligible.iter().any(|e| *e);
    if !has_eligible {
        return alloc;
    }

    // Outer loop: drop projects that fail the min_total rule and recompute.
    // Each pass removes at least one project, so the loop is bounded by n.
    loop {
        let mut a = vec![0i128; n];
        let mut active = eligible.clone();
        let mut remaining: i128 = pool;

        // Inner loop: proportional allocation of `remaining` among `active`,
        // capping any project that would exceed its cap and re-running on the
        // leftover pool for the rest.
        loop {
            let mut tscore = zero.clone();
            for i in 0..n {
                if active[i] {
                    tscore = tscore.add(&score[i]);
                }
            }
            if tscore == zero || remaining <= 0 {
                break;
            }

            let remaining_u = U256::from_u128(env, remaining as u128);
            let mut raw = vec![0i128; n];
            let mut capped_any = false;
            for i in 0..n {
                if !active[i] {
                    continue;
                }
                let num = remaining_u.mul(&score[i]);
                let q = num.div(&tscore);
                // q <= remaining <= pool <= i128::MAX by construction.
                let mut v = q.to_u128().unwrap_or(u128::MAX) as i128;
                let room = cap_limit - a[i];
                if v >= room {
                    v = room;
                }
                raw[i] = v;
            }
            for i in 0..n {
                if active[i] && raw[i] >= cap_limit - a[i] {
                    let room = cap_limit - a[i];
                    a[i] = cap_limit;
                    active[i] = false;
                    remaining -= room;
                    capped_any = true;
                }
            }
            if capped_any {
                continue;
            }
            for i in 0..n {
                if active[i] {
                    a[i] += raw[i];
                    active[i] = false;
                }
            }
            break;
        }

        // min_total rule: a project whose counted donations + matching stay
        // below min_total gets no matching at all; redo without it.
        let mut excluded_any = false;
        if min_total > 0 {
            for i in 0..n {
                if eligible[i] && a[i] > 0 {
                    let total = counted[i].saturating_add(a[i]);
                    if total < min_total {
                        eligible[i] = false;
                        excluded_any = true;
                    }
                }
            }
        }
        if !excluded_any {
            alloc = a;
            break;
        }
    }

    alloc
}
