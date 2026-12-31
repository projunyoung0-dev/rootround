#![cfg(test)]
extern crate std;

use super::*;
use soroban_sdk::{
    testutils::{Address as _, Ledger as _},
    token::{StellarAssetClient, TokenClient},
    Env, String,
};

/// 1 token at 7 decimals.
const ONE: i128 = 10_000_000;

fn s(env: &Env, text: &str) -> String {
    String::from_str(env, text)
}

struct Ctx<'a> {
    env: &'a Env,
    client: RootRoundContractClient<'a>,
    token: Address,
    admin: Address,
    sac_admin: StellarAssetClient<'a>,
}

#[allow(clippy::too_many_arguments)]
fn setup<'a>(
    env: &'a Env,
    pool: i128,
    start: u64,
    end: u64,
    cap_bps: u32,
    min_donation: i128,
    min_total: i128,
) -> Ctx<'a> {
    env.mock_all_auths();
    env.ledger().with_mut(|li| li.timestamp = start);
    let admin = Address::generate(env);
    let issuer = Address::generate(env);
    let sac = env.register_stellar_asset_contract_v2(issuer);
    let token = sac.address();
    let sac_admin = StellarAssetClient::new(env, &token);
    sac_admin.mint(&admin, &pool);
    let id = env.register(
        RootRoundContract,
        (
            admin.clone(),
            token.clone(),
            pool,
            start,
            end,
            cap_bps,
            min_donation,
            min_total,
        ),
    );
    let client = RootRoundContractClient::new(env, &id);
    Ctx {
        env,
        client,
        token,
        admin,
        sac_admin,
    }
}

fn donor(ctx: &Ctx, balance: i128) -> Address {
    let a = Address::generate(ctx.env);
    ctx.sac_admin.mint(&a, &balance);
    a
}

fn at(ctx: &Ctx, t: u64) {
    ctx.env.ledger().with_mut(|li| li.timestamp = t);
}

fn matching_vec(ctx: &Ctx) -> std::vec::Vec<i128> {
    ctx.client
        .preview_matching()
        .iter()
        .map(|a| a.matching)
        .collect()
}

// ------------------------------------------------------------------ math

#[test]
fn isqrt_exact_values() {
    assert_eq!(qf::isqrt(0), 0);
    assert_eq!(qf::isqrt(1), 1);
    assert_eq!(qf::isqrt(2), 1);
    assert_eq!(qf::isqrt(3), 1);
    assert_eq!(qf::isqrt(4), 2);
    assert_eq!(qf::isqrt(15), 3);
    assert_eq!(qf::isqrt(16), 4);
    assert_eq!(qf::isqrt(17), 4);
    assert_eq!(qf::isqrt(u128::MAX), 340282366920938463463374607431768211455 >> 64);
    // Newton's method must return floor(sqrt(n)) for perfect and near squares.
    for k in [1u128, 2, 3, 1_000_000, 1_000_000_001] {
        let r = qf::isqrt(k * k);
        assert_eq!(r, k);
        assert_eq!(qf::isqrt(k * k - 1), k - 1);
        assert_eq!(qf::isqrt(k * k + 1), k);
    }
}

#[test]
fn sqrt_weight_exact_values() {
    assert_eq!(qf::sqrt_weight(0), 0);
    assert_eq!(qf::sqrt_weight(-5), 0);
    assert_eq!(qf::sqrt_weight(1), 1_000_000_000);
    assert_eq!(qf::sqrt_weight(ONE), 3_162_277_660_168); // sqrt(1e7)*1e9
    assert_eq!(qf::sqrt_weight(1_000_000_000), 31_622_776_601_683); // 100 XLM
    assert_eq!(qf::sqrt_weight(MAX_DONATION), 31_622_776_601_683_793);
    // Monotonic and non-decreasing.
    let mut prev = 0u128;
    for amt in [1i128, 10, 100, 1_000, 10_000, 1_000_000, 10_000_000, 100_000_000] {
        let w = qf::sqrt_weight(amt);
        assert!(w >= prev);
        prev = w;
    }
}

// ------------------------------------------------------- matching rules

/// Whale 100 XLM (1 donor) vs crowd 4 x 25 XLM vs small 10 XLM, 100 XLM pool,
/// no cap, no thresholds. Expected values from scripts/qf_reference.py.
#[test]
fn matching_quadratic_amplifies_crowd() {
    let env = Env::default();
    let ctx = setup(&env, 1_000_000_000, 100, 200, 10_000, 0, 0);
    at(&ctx, 100);
    let whale = donor(&ctx, 100 * ONE);
    ctx.client.add_project(&whale, &s(&env, "Whale-backed"));
    ctx.client.donate(&whale, &0, &(100 * ONE));

    for i in 0..4u32 {
        let fan = donor(&ctx, 25 * ONE);
        if i == 0 {
            ctx.client.add_project(&fan, &s(&env, "Crowd-backed"));
        }
        ctx.client.donate(&fan, &1, &(25 * ONE));
    }
    let small = donor(&ctx, 10 * ONE);
    ctx.client.add_project(&small, &s(&env, "Small"));
    ctx.client.donate(&small, &2, &(10 * ONE));

    assert_eq!(
        matching_vec(&ctx),
        std::vec![196_078_431, 784_313_725, 19_607_843]
    );
    // Quadratic funding: the crowd project (same total raised as the whale
    // project) earns 4x the matching.
    assert_eq!(matching_vec(&ctx)[1] / matching_vec(&ctx)[0], 4);
}

#[test]
fn matching_cap_redistributes_excess() {
    let env = Env::default();
    let ctx = setup(&env, 1_000_000_000, 100, 200, 8_000, 0, 0);
    at(&ctx, 100);
    let big_donors: std::vec::Vec<Address> = (0..10).map(|_| donor(&ctx, 25 * ONE)).collect();
    ctx.client.add_project(&big_donors[0], &s(&env, "Big"));
    for d in &big_donors {
        ctx.client.donate(d, &0, &(25 * ONE));
    }
    let mid = donor(&ctx, 10 * ONE);
    ctx.client.add_project(&mid, &s(&env, "Mid"));
    ctx.client.donate(&mid, &1, &(10 * ONE));
    let low = donor(&ctx, 5 * ONE);
    ctx.client.add_project(&low, &s(&env, "Low"));
    ctx.client.donate(&low, &2, &(5 * ONE));

    // Without a cap Big would take 99.4% of the pool. Cap = 80% of 100 XLM.
    let m = matching_vec(&ctx);
    assert_eq!(m, std::vec![800_000_000, 133_333_333, 66_666_666]);
    assert!(m[0] <= 800_000_000, "cap respected");
    assert!(m.iter().sum::<i128>() <= 1_000_000_000, "pool never exceeded");
}

#[test]
fn matching_min_donation_threshold() {
    let env = Env::default();
    // min_donation = 5 XLM: smaller cumulative totals are donated but not counted.
    let ctx = setup(&env, 1_000_000_000, 100, 200, 10_000, 5 * ONE, 0);
    at(&ctx, 100);

    let a1 = donor(&ctx, 100 * ONE);
    let a2 = donor(&ctx, 40 * ONE);
    ctx.client.add_project(&a1, &s(&env, "A"));
    ctx.client.donate(&a1, &0, &(100 * ONE)); // counted 100
    ctx.client.donate(&a2, &0, &(40 * ONE)); // counted 40

    let b = donor(&ctx, 200 * ONE);
    ctx.client.add_project(&b, &s(&env, "B"));
    ctx.client.donate(&b, &1, &(200 * ONE));

    let c = donor(&ctx, 49_999_999);
    ctx.client.add_project(&c, &s(&env, "C"));
    ctx.client.donate(&c, &2, &49_999_999); // below 5 XLM: not counted

    let projects = ctx.client.get_projects();
    assert_eq!(projects.get(0).unwrap().counted, 1400_000_000);
    assert_eq!(projects.get(0).unwrap().donated, 1400_000_000);
    assert_eq!(projects.get(2).unwrap().donated, 49_999_999);
    assert_eq!(projects.get(2).unwrap().counted, 0);

    // C's 4.9999999 XLM gift stays with C but adds no score; A (two donors)
    // out-scores B (one donor, larger total).
    assert_eq!(
        matching_vec(&ctx),
        std::vec![571_267_281, 428_732_718, 0]
    );
}

#[test]
fn matching_min_total_threshold_excludes_and_redistributes() {
    let env = Env::default();
    // min_total = 15 XLM.
    let ctx = setup(&env, 1_000_000_000, 100, 200, 10_000, 0, 15 * ONE);
    at(&ctx, 100);

    let a = donor(&ctx, 100 * ONE);
    let b = donor(&ctx, 10 * ONE);
    let c = donor(&ctx, 2 * ONE);
    ctx.client.add_project(&a, &s(&env, "A"));
    ctx.client.add_project(&b, &s(&env, "B"));
    ctx.client.add_project(&c, &s(&env, "C"));
    ctx.client.donate(&a, &0, &(100 * ONE));
    ctx.client.donate(&b, &1, &(10 * ONE));
    ctx.client.donate(&c, &2, &(2 * ONE));

    // C would get ~1.79 XLM matching (2 + 1.79 < 15), so it is excluded and its
    // share is redistributed between A and B (B: 10 + 9.09 >= 15 keeps its match).
    let m = matching_vec(&ctx);
    assert_eq!(m, std::vec![909_090_909, 90_909_090, 0]);
    assert!(m.iter().sum::<i128>() <= 1_000_000_000);
}

#[test]
fn matching_zero_when_no_counted_donations() {
    let env = Env::default();
    let ctx = setup(&env, 1_000_000_000, 100, 200, 10_000, 5 * ONE, 0);
    at(&ctx, 100);
    let a = donor(&ctx, ONE);
    ctx.client.add_project(&a, &s(&env, "Tiny"));
    ctx.client.donate(&a, &0, &ONE);
    assert_eq!(matching_vec(&ctx), std::vec![0]);
}

// --------------------------------------------------- donate accounting

#[test]
fn split_donations_are_rooted_per_donor_not_per_transaction() {
    let env = Env::default();
    let ctx = setup(&env, 1_000_000_000, 100, 200, 10_000, 0, 0);
    at(&ctx, 100);

    // Donor S gives 100 XLM to project 0 in four transactions of 25 XLM.
    let split = donor(&ctx, 100 * ONE);
    let owner0 = Address::generate(&env);
    ctx.client.add_project(&owner0, &s(&env, "Split"));
    for _ in 0..4 {
        ctx.client.donate(&split, &0, &(25 * ONE));
    }
    // Donor W gives 100 XLM to project 1 in one transaction.
    let single = donor(&ctx, 100 * ONE);
    let owner1 = Address::generate(&env);
    ctx.client.add_project(&owner1, &s(&env, "Single"));
    ctx.client.donate(&single, &1, &(100 * ONE));

    let p0 = ctx.client.get_project(&0);
    let p1 = ctx.client.get_project(&1);
    assert_eq!(p0.donated, 100 * ONE);
    assert_eq!(p0.donor_count, 1);
    assert_eq!(p0.root_sum, p1.root_sum, "split == single: no split-sybil gain");
    let m = matching_vec(&ctx);
    assert_eq!(m[0], m[1]);
    assert_eq!(m[0] + m[1], 1_000_000_000);
}

#[test]
fn top_up_crossing_min_donation_counts_the_whole_total() {
    let env = Env::default();
    let ctx = setup(&env, 1_000_000_000, 100, 200, 10_000, 5 * ONE, 0);
    at(&ctx, 100);
    let a = donor(&ctx, 10 * ONE);
    let owner = Address::generate(&env);
    ctx.client.add_project(&owner, &s(&env, "A"));

    let total = ctx.client.donate(&a, &0, &(3 * ONE));
    assert_eq!(total, 3 * ONE);
    let p = ctx.client.get_project(&0);
    assert_eq!(p.counted, 0, "3 XLM < 5 XLM threshold: not counted yet");
    assert_eq!(p.donated, 3 * ONE);

    // Second gift: cumulative 6 XLM >= 5 XLM -> the whole 6 XLM counts.
    let total = ctx.client.donate(&a, &0, &(3 * ONE));
    assert_eq!(total, 6 * ONE);
    let p = ctx.client.get_project(&0);
    assert_eq!(p.counted, 6 * ONE);
    assert_eq!(p.donor_count, 1);
    assert_eq!(p.root_sum, qf::sqrt_weight(6 * ONE));

    // Third gift adds only the increment.
    ctx.client.donate(&a, &0, &(4 * ONE));
    let p = ctx.client.get_project(&0);
    assert_eq!(p.counted, 10 * ONE);
    assert_eq!(p.donated, 10 * ONE);
    assert_eq!(p.root_sum, qf::sqrt_weight(10 * ONE));
    assert_eq!(ctx.client.get_donation(&0, &a), 10 * ONE);
}

#[test]
fn simulate_donation_matches_the_real_thing() {
    let env = Env::default();
    let ctx = setup(&env, 1_000_000_000, 100, 200, 10_000, 0, 0);
    at(&ctx, 100);
    let a = donor(&ctx, 100 * ONE);
    let b = donor(&ctx, 100 * ONE);
    ctx.client.add_project(&a, &s(&env, "A"));
    ctx.client.add_project(&b, &s(&env, "B"));
    ctx.client.donate(&a, &0, &(100 * ONE));
    ctx.client.donate(&b, &1, &(25 * ONE));

    let newcomer = Address::generate(&env);
    let simulated = ctx.client.simulate_donation(&1, &newcomer, &(50 * ONE));
    let sim_matching: std::vec::Vec<i128> =
        simulated.iter().map(|r| r.matching).collect();
    assert_eq!(simulated.get(1).unwrap().donated, 75 * ONE);

    // Now really donate 50 XLM to project 1 from `newcomer`.
    ctx.sac_admin.mint(&newcomer, &(50 * ONE));
    ctx.client.donate(&newcomer, &1, &(50 * ONE));
    assert_eq!(matching_vec(&ctx), sim_matching);
    // Simulation did not change state.
    assert_eq!(ctx.client.get_donation(&1, &newcomer), 50 * ONE);
}

// -------------------------------------------------------- full lifecycle

#[test]
fn full_lifecycle_payouts_conserve_funds() {
    let env = Env::default();
    let pool = 100 * ONE;
    let ctx = setup(&env, pool, 100, 200, 10_000, 0, 0);
    at(&ctx, 100);

    let p0_owner = Address::generate(&env);
    let p1_owner = Address::generate(&env);
    let p2_owner = Address::generate(&env);
    ctx.client.add_project(&p0_owner, &s(&env, "Whale-backed"));
    ctx.client.add_project(&p1_owner, &s(&env, "Crowd-backed"));
    ctx.client.add_project(&p2_owner, &s(&env, "Small"));

    let whale = donor(&ctx, 100 * ONE);
    ctx.client.donate(&whale, &0, &(100 * ONE));
    for _ in 0..4 {
        let fan = donor(&ctx, 25 * ONE);
        ctx.client.donate(&fan, &1, &(25 * ONE));
    }
    let small = donor(&ctx, 10 * ONE);
    ctx.client.donate(&small, &2, &(10 * ONE));

    let token = TokenClient::new(&env, &ctx.token);
    let contract_addr = ctx.client.address.clone();
    assert_eq!(token.balance(&contract_addr), pool + 210 * ONE);

    // Round still active: finalize and payout must fail.
    at(&ctx, 199);
    assert!(ctx.client.try_finalize().is_err());
    assert!(ctx.client.try_payout(&0).is_err());

    // End the round and finalize.
    at(&ctx, 200);
    let round = ctx.client.finalize();
    assert!(round.finalized);
    assert_eq!(round.total_matched, 999_999_999);
    assert_eq!(round.leftover, 1);
    assert_eq!(round.total_donated, 210 * ONE);
    assert_eq!(matching_vec(&ctx), std::vec![196_078_431, 784_313_725, 19_607_843]);

    // Payouts: permissionless, to the registered owner only.
    let paid0 = ctx.client.payout(&0);
    assert_eq!(paid0, 100 * ONE + 196_078_431);
    let paid1 = ctx.client.payout(&1);
    assert_eq!(paid1, 100 * ONE + 784_313_725);
    let paid2 = ctx.client.payout(&2);
    assert_eq!(paid2, 10 * ONE + 19_607_843);

    assert_eq!(token.balance(&p0_owner), paid0);
    assert_eq!(token.balance(&p1_owner), paid1);
    assert_eq!(token.balance(&p2_owner), paid2);
    assert_eq!(paid0 + paid1 + paid2, 210 * ONE + 999_999_999);
    // Only the 1 stroop rounding dust stays in the contract.
    assert_eq!(token.balance(&contract_addr), 1);

    let projects = ctx.client.get_projects();
    assert!(projects.get(0).unwrap().paid_out);
    assert!(projects.get(1).unwrap().paid_out);
    assert!(projects.get(2).unwrap().paid_out);
}

#[test]
fn project_with_zero_donations_cannot_be_paid_out() {
    let env = Env::default();
    let ctx = setup(&env, 100 * ONE, 100, 200, 10_000, 0, 0);
    at(&ctx, 100);
    let owner = Address::generate(&env);
    ctx.client.add_project(&owner, &s(&env, "Empty"));
    at(&ctx, 200);
    let round = ctx.client.finalize();
    assert_eq!(round.total_matched, 0);
    assert_eq!(round.leftover, 100 * ONE);
    assert!(ctx.client.try_payout(&0).is_err());
    let token = TokenClient::new(&env, &ctx.token);
    assert_eq!(token.balance(&ctx.client.address), 100 * ONE);
}

#[test]
fn finalized_preview_is_frozen() {
    let env = Env::default();
    let ctx = setup(&env, 100 * ONE, 100, 200, 10_000, 0, 0);
    at(&ctx, 100);
    let a = donor(&ctx, 40 * ONE);
    ctx.client.add_project(&a, &s(&env, "A"));
    ctx.client.donate(&a, &0, &(40 * ONE));
    at(&ctx, 200);
    let before = matching_vec(&ctx);
    let round = ctx.client.finalize();
    assert_eq!(matching_vec(&ctx), before);
    assert_eq!(round.total_matched, before.iter().sum::<i128>());
    // Simulating after finalize is rejected: the result is fixed.
    assert!(ctx.client.try_simulate_donation(&0, &a, &ONE).is_err());
}

// ------------------------------------------------------------- errors

#[test]
fn donate_window_and_validation_errors() {
    let env = Env::default();
    let ctx = setup(&env, 100 * ONE, 100, 200, 10_000, 0, 0);
    let a = donor(&ctx, 10 * ONE);
    ctx.client.add_project(&a, &s(&env, "A"));

    at(&ctx, 99); // before start
    assert!(ctx.client.try_donate(&a, &0, &ONE).is_err());
    at(&ctx, 100);
    assert!(ctx.client.try_donate(&a, &0, &0).is_err());
    assert!(ctx.client.try_donate(&a, &0, &(-1)).is_err());
    assert!(ctx.client.try_donate(&a, &0, &(MAX_DONATION + 1)).is_err());
    assert!(ctx.client.try_donate(&a, &7, &ONE).is_err()); // unknown project
    at(&ctx, 200); // at/after end
    assert!(ctx.client.try_donate(&a, &0, &ONE).is_err());
}

#[test]
fn cumulative_donation_cap_is_enforced() {
    let env = Env::default();
    let ctx = setup(&env, 100 * ONE, 100, 200, 10_000, 0, 0);
    at(&ctx, 100);
    let a = donor(&ctx, MAX_DONATION);
    ctx.client.add_project(&a, &s(&env, "A"));
    // Just over the cumulative limit must fail, even if split.
    ctx.client.donate(&a, &0, &(MAX_DONATION - 1));
    ctx.sac_admin.mint(&a, &10);
    assert!(ctx.client.try_donate(&a, &0, &2).is_err());
    // The remaining 1 base unit still fits.
    ctx.client.donate(&a, &0, &1);
    assert_eq!(ctx.client.get_donation(&0, &a), MAX_DONATION);
}

#[test]
fn finalize_and_payout_state_errors() {
    let env = Env::default();
    let ctx = setup(&env, 100 * ONE, 100, 200, 10_000, 0, 0);
    at(&ctx, 100);
    let a = donor(&ctx, 10 * ONE);
    ctx.client.add_project(&a, &s(&env, "A"));
    ctx.client.donate(&a, &0, &(10 * ONE));

    // Not ended yet.
    assert!(ctx.client.try_finalize().is_err());
    // Not finalized yet.
    assert!(ctx.client.try_payout(&0).is_err());

    at(&ctx, 200);
    ctx.client.finalize();
    // Double finalize.
    assert!(ctx.client.try_finalize().is_err());
    // Unknown project.
    assert!(ctx.client.try_payout(&9).is_err());
    // Valid payout then replay.
    let paid = ctx.client.payout(&0);
    assert!(paid > 0);
    assert!(ctx.client.try_payout(&0).is_err());
}

#[test]
fn add_project_rules() {
    let env = Env::default();
    let ctx = setup(&env, 100 * ONE, 100, 200, 10_000, 0, 0);
    let owner = Address::generate(&env);
    at(&ctx, 100);
    // 32 projects can be added.
    for i in 0..MAX_PROJECTS {
        let id = ctx.client.add_project(&owner, &s(&env, "P"));
        assert_eq!(id, i);
    }
    // The 33rd is rejected.
    assert!(ctx.client.try_add_project(&owner, &s(&env, "P")).is_err());
    // Adding after the round ended is rejected.
    let env2 = Env::default();
    let ctx2 = setup(&env2, 100 * ONE, 100, 200, 10_000, 0, 0);
    let owner2 = Address::generate(&env2);
    at(&ctx2, 200);
    assert!(ctx2.client.try_add_project(&owner2, &s(&env2, "Late")).is_err());
}

#[test]
fn constructor_rejects_bad_parameters() {
    let env = Env::default();
    env.mock_all_auths();
    let admin = Address::generate(&env);
    let issuer = Address::generate(&env);
    let sac = env.register_stellar_asset_contract_v2(issuer);
    let token = sac.address();
    StellarAssetClient::new(&env, &token).mint(&admin, &(1000 * ONE));

    // start >= end
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        env.register(
            RootRoundContract,
            (admin.clone(), token.clone(), 100 * ONE, 200u64, 200u64, 10_000u32, 0i128, 0i128),
        );
    }));
    assert!(r.is_err());
    // cap_bps out of range
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        env.register(
            RootRoundContract,
            (admin.clone(), token.clone(), 100 * ONE, 100u64, 200u64, 10_001u32, 0i128, 0i128),
        );
    }));
    assert!(r.is_err());
    // zero pool
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        env.register(
            RootRoundContract,
            (admin.clone(), token.clone(), 0i128, 100u64, 200u64, 10_000u32, 0i128, 0i128),
        );
    }));
    assert!(r.is_err());
}

#[test]
fn auth_is_required_for_admin_and_donor_actions() {
    let env = Env::default();
    let ctx = setup(&env, 100 * ONE, 100, 200, 10_000, 0, 0);
    let owner = Address::generate(&env);
    let a = donor(&ctx, 10 * ONE);
    at(&ctx, 100);
    ctx.client.add_project(&a, &s(&env, "A"));

    // Drop mocked auths: calls that need authorisation must now fail.
    env.mock_auths(&[]);
    assert!(ctx.client.try_add_project(&owner, &s(&env, "B")).is_err());
    assert!(ctx.client.try_donate(&a, &0, &ONE).is_err());
    // View calls need no auth.
    assert_eq!(ctx.client.get_round().project_count, 1);

    // With auth back, the same calls succeed.
    env.mock_all_auths();
    ctx.client.add_project(&owner, &s(&env, "B"));
    ctx.client.donate(&a, &0, &ONE);
    assert_eq!(ctx.client.get_donation(&0, &a), ONE);
}

#[test]
fn round_metadata_is_stored() {
    let env = Env::default();
    let ctx = setup(&env, 50 * ONE, 1000, 2000, 8000, 2 * ONE, 5 * ONE);
    let r = ctx.client.get_round();
    assert_eq!(r.admin, ctx.admin);
    assert_eq!(r.token, ctx.token);
    assert_eq!(r.token_decimals, 7);
    assert_eq!(r.matching_pool, 50 * ONE);
    assert_eq!(r.start, 1000);
    assert_eq!(r.end, 2000);
    assert_eq!(r.cap_bps, 8000);
    assert_eq!(r.min_donation, 2 * ONE);
    assert_eq!(r.min_total, 5 * ONE);
    assert!(!r.finalized);
    assert_eq!(r.project_count, 0);
    assert_eq!(r.total_donated, 0);
    let token = TokenClient::new(&env, &ctx.token);
    assert_eq!(token.balance(&ctx.client.address), 50 * ONE);
}
