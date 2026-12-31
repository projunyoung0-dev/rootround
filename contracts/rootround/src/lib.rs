#![no_std]
//! RootRound — quadratic funding rounds for Stellar communities, matched on-chain.
//!
//! One deployed contract runs one funding round:
//!
//! * the organizer (admin) funds the **matching pool** with any SEP-41 token
//!   and registers projects;
//! * anyone can **donate** to a project during the round window;
//! * after the window closes, **anyone** can call `finalize()` — the contract
//!   computes the quadratic matching for every project with integer math (see
//!   `qf.rs`) and stores the result;
//! * **anyone** can call `payout(project_id)` to send a project its donations +
//!   matching to the address registered by the organizer.
//!
//! The admin can never withdraw the pool or donations: funds only leave through
//! `payout` to a registered project owner.
//!
//! Read-only helpers `preview_matching()` and `simulate_donation(...)` run the
//! exact same allocation code on current (or hypothetical) state, so a
//! dashboard can show live, on-chain-computed results without a wallet.

extern crate alloc;

use alloc::vec::Vec as AVec;
use soroban_sdk::{
    contract, contracterror, contractevent, contractimpl, contracttype, panic_with_error,
    token::TokenClient, Address, Env, MuxedAddress, String, Vec,
};

pub mod qf;

#[cfg(test)]
mod test;

/// Instance / persistent storage TTL settings (in ledgers, ~5 s each).
const TTL_THRESHOLD: u32 = 100_000;
const TTL_EXTEND_TO: u32 = 1_000_000;

/// Maximum number of projects in one round (bounds `finalize` cost).
pub const MAX_PROJECTS: u32 = 32;
/// Maximum token amount for a single donation or a donor's cumulative total
/// (1e15 base units = 100,000,000 tokens at 7 decimals). Keeps
/// `amount * 1e18` safely inside `u128` for the square root.
pub const MAX_DONATION: i128 = 1_000_000_000_000_000;

#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq, PartialOrd, Ord)]
#[repr(u32)]
pub enum Error {
    InvalidParams = 1,
    RoundNotStarted = 2,
    RoundEnded = 3,
    RoundNotEnded = 4,
    AlreadyFinalized = 5,
    NotFinalized = 6,
    ProjectNotFound = 7,
    InvalidAmount = 8,
    AmountTooLarge = 9,
    MaxProjectsReached = 10,
    AlreadyPaid = 11,
    NothingToPay = 12,
    NoProjects = 13,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DataKey {
    Round,
    Info(u32),
    Totals(u32),
    Donation(u32, Address),
}

/// Round configuration and running totals.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Round {
    pub admin: Address,
    pub token: Address,
    pub token_symbol: String,
    pub token_decimals: u32,
    /// Matching pool locked in the contract (base units of `token`).
    pub matching_pool: i128,
    /// Unix seconds: donations open at `start` (inclusive).
    pub start: u64,
    /// Unix seconds: donations close at `end` (exclusive).
    pub end: u64,
    /// Maximum share of the pool one project can receive, in basis points
    /// (10_000 = 100%).
    pub cap_bps: u32,
    /// Donations below this amount do not count toward matching (they still
    /// go to the project).
    pub min_donation: i128,
    /// A project whose counted donations + matching would be below this gets
    /// no matching.
    pub min_total: i128,
    pub project_count: u32,
    pub total_donated: i128,
    pub finalized: bool,
    pub total_matched: i128,
    /// Pool minus allocated matching, left in the contract after finalize
    /// (floor-rounding dust).
    pub leftover: i128,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectInfo {
    pub id: u32,
    pub owner: Address,
    pub name: String,
    pub paid_out: bool,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectTotals {
    /// All donations received (base units).
    pub donated: i128,
    /// Donations that count toward matching (donors whose cumulative total is
    /// at least `min_donation`).
    pub counted: i128,
    pub donor_count: u32,
    /// Σ_donor floor(sqrt(donor_total * 1e18)).
    pub root_sum: u128,
    /// Final matching once the round is finalized (0 before).
    pub matching: i128,
}

/// Public view of a project.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectView {
    pub id: u32,
    pub owner: Address,
    pub name: String,
    pub donated: i128,
    pub counted: i128,
    pub donor_count: u32,
    pub root_sum: u128,
    pub matching: i128,
    pub paid_out: bool,
}

/// One row of the matching preview: what a project has and what it would get.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Allocation {
    pub project_id: u32,
    pub donated: i128,
    pub counted: i128,
    pub matching: i128,
}

#[contractevent(topics = ["rootround", "created"])]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RoundCreated {
    #[topic]
    pub admin: Address,
    #[topic]
    pub token: Address,
    pub matching_pool: i128,
    pub start: u64,
    pub end: u64,
    pub cap_bps: u32,
    pub min_donation: i128,
    pub min_total: i128,
}

#[contractevent(topics = ["rootround", "project"])]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectAdded {
    #[topic]
    pub project_id: u32,
    pub owner: Address,
    pub name: String,
}

#[contractevent(topics = ["rootround", "donated"])]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Donated {
    #[topic]
    pub project_id: u32,
    #[topic]
    pub donor: Address,
    pub amount: i128,
    pub donor_total: i128,
    pub project_total: i128,
    pub counted: i128,
}

#[contractevent(topics = ["rootround", "finalized"])]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Finalized {
    pub total_matched: i128,
    pub leftover: i128,
    pub matching: Vec<i128>,
}

#[contractevent(topics = ["rootround", "payout"])]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PaidOut {
    #[topic]
    pub project_id: u32,
    #[topic]
    pub owner: Address,
    pub donated: i128,
    pub matching: i128,
    pub amount: i128,
}

#[contract]
pub struct RootRoundContract;

#[contractimpl]
impl RootRoundContract {
    /// Create a round. `admin` authorises the call and transfers
    /// `matching_pool` tokens into the contract.
    #[allow(clippy::too_many_arguments)]
    pub fn __constructor(
        env: Env,
        admin: Address,
        token: Address,
        matching_pool: i128,
        start: u64,
        end: u64,
        cap_bps: u32,
        min_donation: i128,
        min_total: i128,
    ) {
        admin.require_auth();
        if matching_pool <= 0
            || matching_pool > MAX_DONATION
            || start >= end
            || cap_bps == 0
            || cap_bps > 10_000
            || min_donation < 0
            || min_total < 0
        {
            panic_with_error!(&env, Error::InvalidParams);
        }

        let client = TokenClient::new(&env, &token);
        let this: MuxedAddress = env.current_contract_address().into();
        client.transfer(&admin, &this, &matching_pool);

        let round = Round {
            admin: admin.clone(),
            token: token.clone(),
            token_symbol: client.symbol(),
            token_decimals: client.decimals(),
            matching_pool,
            start,
            end,
            cap_bps,
            min_donation,
            min_total,
            project_count: 0,
            total_donated: 0,
            finalized: false,
            total_matched: 0,
            leftover: 0,
        };
        env.storage().instance().set(&DataKey::Round, &round);
        extend_instance(&env);

        RoundCreated {
            admin,
            token,
            matching_pool,
            start,
            end,
            cap_bps,
            min_donation,
            min_total,
        }
        .publish(&env);
    }

    /// Register a project (admin only). Allowed until the round ends.
    pub fn add_project(env: Env, owner: Address, name: String) -> u32 {
        let mut round = load_round(&env);
        round.admin.require_auth();
        if round.finalized || now(&env) >= round.end {
            panic_with_error!(&env, Error::RoundEnded);
        }
        if round.project_count >= MAX_PROJECTS {
            panic_with_error!(&env, Error::MaxProjectsReached);
        }
        let id = round.project_count;
        let info = ProjectInfo {
            id,
            owner: owner.clone(),
            name: name.clone(),
            paid_out: false,
        };
        let totals = ProjectTotals {
            donated: 0,
            counted: 0,
            donor_count: 0,
            root_sum: 0,
            matching: 0,
        };
        set_info(&env, &info);
        set_totals(&env, id, &totals);
        round.project_count += 1;
        env.storage().instance().set(&DataKey::Round, &round);
        extend_instance(&env);

        ProjectAdded {
            project_id: id,
            owner,
            name,
        }
        .publish(&env);
        id
    }

    /// Donate `amount` of the round token to a project. Returns the donor's new
    /// cumulative total for that project.
    pub fn donate(env: Env, donor: Address, project_id: u32, amount: i128) -> i128 {
        let mut round = load_round(&env);
        donor.require_auth();
        let t = now(&env);
        if t < round.start {
            panic_with_error!(&env, Error::RoundNotStarted);
        }
        if round.finalized || t >= round.end {
            panic_with_error!(&env, Error::RoundEnded);
        }
        let mut totals = get_totals(&env, &round, project_id);
        if amount <= 0 {
            panic_with_error!(&env, Error::InvalidAmount);
        }
        let key = DataKey::Donation(project_id, donor.clone());
        let old_total: i128 = env.storage().persistent().get(&key).unwrap_or(0);
        let new_total = old_total.saturating_add(amount);
        if amount > MAX_DONATION || new_total > MAX_DONATION {
            panic_with_error!(&env, Error::AmountTooLarge);
        }

        // Move the tokens, then update accounting.
        let client = TokenClient::new(&env, &round.token);
        let this: MuxedAddress = env.current_contract_address().into();
        client.transfer(&donor, &this, &amount);

        if old_total == 0 {
            totals.donor_count += 1;
        }
        // Root each donor's cumulative total once: splitting a gift across
        // transactions leaves root_sum unchanged.
        let old_root = qf::sqrt_weight(old_total);
        let new_root = qf::sqrt_weight(new_total);
        totals.root_sum = totals.root_sum - old_root + new_root;

        // Counted donations: a donor's whole cumulative total counts once it
        // reaches `min_donation`; later top-ups add the increment.
        if old_total >= round.min_donation {
            totals.counted += amount;
        } else if new_total >= round.min_donation {
            totals.counted += new_total;
        }
        totals.donated += amount;
        round.total_donated += amount;

        env.storage().persistent().set(&key, &new_total);
        extend_persistent(&env, &key);
        set_totals(&env, project_id, &totals);
        env.storage().instance().set(&DataKey::Round, &round);
        extend_instance(&env);

        Donated {
            project_id,
            donor,
            amount,
            donor_total: new_total,
            project_total: totals.donated,
            counted: totals.counted,
        }
        .publish(&env);

        new_total
    }

    /// Close the round and compute matching for every project. Permissionless;
    /// callable once the round window has ended.
    pub fn finalize(env: Env) -> Round {
        let mut round = load_round(&env);
        if round.finalized {
            panic_with_error!(&env, Error::AlreadyFinalized);
        }
        if now(&env) < round.end {
            panic_with_error!(&env, Error::RoundNotEnded);
        }
        if round.project_count == 0 {
            panic_with_error!(&env, Error::NoProjects);
        }

        let (counted, roots) = load_scores(&env, &round);
        let matching = qf::compute_matching(
            &env,
            round.matching_pool,
            round.cap_bps,
            round.min_total,
            &counted,
            &roots,
        );

        let mut total_matched: i128 = 0;
        let mut matching_vec: Vec<i128> = Vec::new(&env);
        for id in 0..round.project_count {
            let m = matching[id as usize];
            total_matched += m;
            matching_vec.push_back(m);
            let mut totals = get_totals(&env, &round, id);
            totals.matching = m;
            set_totals(&env, id, &totals);
        }
        round.finalized = true;
        round.total_matched = total_matched;
        round.leftover = round.matching_pool - total_matched;
        env.storage().instance().set(&DataKey::Round, &round);
        extend_instance(&env);

        Finalized {
            total_matched,
            leftover: round.leftover,
            matching: matching_vec,
        }
        .publish(&env);

        round
    }

    /// Send a project's donations + matching to its registered owner.
    /// Permissionless: the destination is fixed by the round admin when the
    /// project is registered. Returns the amount paid.
    pub fn payout(env: Env, project_id: u32) -> i128 {
        let round = load_round(&env);
        if !round.finalized {
            panic_with_error!(&env, Error::NotFinalized);
        }
        let mut info = get_info(&env, &round, project_id);
        if info.paid_out {
            panic_with_error!(&env, Error::AlreadyPaid);
        }
        let totals = get_totals(&env, &round, project_id);
        let amount = totals.donated + totals.matching;
        if amount <= 0 {
            panic_with_error!(&env, Error::NothingToPay);
        }

        info.paid_out = true;
        set_info(&env, &info);
        set_totals(&env, project_id, &totals);

        let client = TokenClient::new(&env, &round.token);
        let to: MuxedAddress = info.owner.clone().into();
        client.transfer(&env.current_contract_address(), &to, &amount);

        PaidOut {
            project_id,
            owner: info.owner,
            donated: totals.donated,
            matching: totals.matching,
            amount,
        }
        .publish(&env);

        amount
    }

    // ---------------------------------------------------------------- views

    pub fn get_round(env: Env) -> Round {
        load_round(&env)
    }

    pub fn get_project(env: Env, project_id: u32) -> ProjectView {
        let round = load_round(&env);
        project_view(&env, &round, project_id)
    }

    pub fn get_projects(env: Env) -> Vec<ProjectView> {
        let round = load_round(&env);
        let mut out: Vec<ProjectView> = Vec::new(&env);
        for id in 0..round.project_count {
            out.push_back(project_view(&env, &round, id));
        }
        out
    }

    pub fn get_donation(env: Env, project_id: u32, donor: Address) -> i128 {
        let round = load_round(&env);
        if project_id >= round.project_count {
            panic_with_error!(&env, Error::ProjectNotFound);
        }
        env.storage()
            .persistent()
            .get(&DataKey::Donation(project_id, donor))
            .unwrap_or(0)
    }

    /// Matching preview against current state. After `finalize` this returns
    /// the stored result; before it, the same math `finalize` will run.
    pub fn preview_matching(env: Env) -> Vec<Allocation> {
        let round = load_round(&env);
        compute_allocations(&env, &round, None)
    }

    /// What the matching would be if `donor` additionally gave `amount` to
    /// `project_id` before the round closed. Pure view: no tokens move, no
    /// state changes. Uses the exact allocation code of `finalize`.
    pub fn simulate_donation(
        env: Env,
        project_id: u32,
        donor: Address,
        amount: i128,
    ) -> Vec<Allocation> {
        let round = load_round(&env);
        if round.finalized {
            panic_with_error!(&env, Error::AlreadyFinalized);
        }
        if project_id >= round.project_count {
            panic_with_error!(&env, Error::ProjectNotFound);
        }
        if amount <= 0 {
            panic_with_error!(&env, Error::InvalidAmount);
        }
        let key = DataKey::Donation(project_id, donor);
        let old_total: i128 = env.storage().persistent().get(&key).unwrap_or(0);
        let new_total = old_total.saturating_add(amount);
        if amount > MAX_DONATION || new_total > MAX_DONATION {
            panic_with_error!(&env, Error::AmountTooLarge);
        }
        compute_allocations(&env, &round, Some((project_id, old_total, new_total, amount)))
    }
}

// ------------------------------------------------------------- internals

fn now(env: &Env) -> u64 {
    env.ledger().timestamp()
}

fn extend_instance(env: &Env) {
    env.storage()
        .instance()
        .extend_ttl(TTL_THRESHOLD, TTL_EXTEND_TO);
}

fn extend_persistent(env: &Env, key: &DataKey) {
    env.storage()
        .persistent()
        .extend_ttl(key, TTL_THRESHOLD, TTL_EXTEND_TO);
}

fn load_round(env: &Env) -> Round {
    env.storage().instance().get(&DataKey::Round).unwrap()
}

fn get_info(env: &Env, round: &Round, project_id: u32) -> ProjectInfo {
    if project_id >= round.project_count {
        panic_with_error!(env, Error::ProjectNotFound);
    }
    env.storage()
        .persistent()
        .get(&DataKey::Info(project_id))
        .unwrap()
}

fn set_info(env: &Env, info: &ProjectInfo) {
    let key = DataKey::Info(info.id);
    env.storage().persistent().set(&key, info);
    extend_persistent(env, &key);
}

fn get_totals(env: &Env, round: &Round, project_id: u32) -> ProjectTotals {
    if project_id >= round.project_count {
        panic_with_error!(env, Error::ProjectNotFound);
    }
    env.storage()
        .persistent()
        .get(&DataKey::Totals(project_id))
        .unwrap()
}

fn set_totals(env: &Env, project_id: u32, totals: &ProjectTotals) {
    let key = DataKey::Totals(project_id);
    env.storage().persistent().set(&key, totals);
    extend_persistent(env, &key);
}

fn project_view(env: &Env, round: &Round, project_id: u32) -> ProjectView {
    let info = get_info(env, round, project_id);
    let totals = get_totals(env, round, project_id);
    ProjectView {
        id: info.id,
        owner: info.owner,
        name: info.name,
        donated: totals.donated,
        counted: totals.counted,
        donor_count: totals.donor_count,
        root_sum: totals.root_sum,
        matching: totals.matching,
        paid_out: info.paid_out,
    }
}

fn load_scores(env: &Env, round: &Round) -> (AVec<i128>, AVec<u128>) {
    let n = round.project_count as usize;
    let mut counted: AVec<i128> = AVec::with_capacity(n);
    let mut roots: AVec<u128> = AVec::with_capacity(n);
    for id in 0..round.project_count {
        let t = get_totals(env, round, id);
        counted.push(t.counted);
        roots.push(t.root_sum);
    }
    (counted, roots)
}

fn compute_allocations(
    env: &Env,
    round: &Round,
    extra: Option<(u32, i128, i128, i128)>,
) -> Vec<Allocation> {
    let n = round.project_count;
    let mut counted: AVec<i128> = AVec::with_capacity(n as usize);
    let mut roots: AVec<u128> = AVec::with_capacity(n as usize);
    let mut donated: AVec<i128> = AVec::with_capacity(n as usize);
    for id in 0..n {
        let t = get_totals(env, round, id);
        counted.push(t.counted);
        roots.push(t.root_sum);
        donated.push(t.donated);
    }

    if let Some((pid, old_total, new_total, amount)) = extra {
        let idx = pid as usize;
        // Same incremental rules as `donate`.
        let old_root = qf::sqrt_weight(old_total);
        let new_root = qf::sqrt_weight(new_total);
        roots[idx] = roots[idx] - old_root + new_root;
        if old_total >= round.min_donation {
            counted[idx] += amount;
        } else if new_total >= round.min_donation {
            counted[idx] += new_total;
        }
        donated[idx] += amount;
    }

    let mut out: Vec<Allocation> = Vec::new(env);
    if round.finalized {
        // Matching is frozen: return the stored numbers.
        for id in 0..n {
            let t = get_totals(env, round, id);
            out.push_back(Allocation {
                project_id: id,
                donated: t.donated,
                counted: t.counted,
                matching: t.matching,
            });
        }
        return out;
    }

    let matching = qf::compute_matching(
        env,
        round.matching_pool,
        round.cap_bps,
        round.min_total,
        &counted,
        &roots,
    );
    for id in 0..n {
        let i = id as usize;
        out.push_back(Allocation {
            project_id: id,
            donated: donated[i],
            counted: counted[i],
            matching: matching[i],
        });
    }
    out
}
