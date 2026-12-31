# RootRound

**Quadratic funding rounds for Stellar communities — the matching math runs on-chain, not in a spreadsheet.**

Built for **Stellar Hacks: Full Orbit** (Stellar Soroban · Protocol 30 · testnet only · MIT License).

- **Live dashboard (GitHub Pages):** https://projunyoung0-dev.github.io/rootround/
- **Source:** https://github.com/projunyoung0-dev/rootround
- **Network:** Stellar Testnet (`Test SDF Network ; September 2015`), free testnet XLM only — no mainnet, no payments.
- **Demo video:** not included (optional under the hackathon rules).

![RootRound dashboard — sandbox round, live on Stellar testnet](screenshots/dashboard-sandbox.png)

*Live dashboard (`docs/`): the sandbox round's state and matching are read from the deployed contract on Stellar testnet. More screenshots: [`screenshots/simulator.png`](screenshots/simulator.png) (on-chain "what if" simulation) and [`screenshots/demo-finalized.png`](screenshots/demo-finalized.png) (finalized demo round).*

---

## The problem

In September–October 2026 the Stellar Development Foundation ran a **$50,000 XLM Quadratic Funding round** for the Stellar community on Giveth (69 projects, 959 donors, 1,726 donations). Matching was calculated off-chain and published afterwards as a spreadsheet and a forum post — donors and project owners had to take the allocation on trust.

Quadratic Funding is a simple, public formula. A community round — a hackathon side pool, a local Stellar meetup fund, a DAO grant round — should not need custom off-chain accounting to split a matching pool, and nobody should have to trust the organiser's spreadsheet for it.

## What RootRound does

**One Soroban contract runs one funding round, end to end, in integer math:**

1. The organiser funds the **matching pool** with any SEP-41 token (native XLM SAC in the testnet demo) and registers projects (up to 32 per round).
2. Anyone **donates** to a project during the round window. Tokens go straight into the contract.
3. After the window ends, **anyone** calls `finalize()`. The contract computes the quadratic matching for every project and stores it.
4. **Anyone** calls `payout(project_id)` and the contract sends donations + matching to the project's registered owner.

The organiser cannot withdraw the pool or donations, cannot change the result after `finalize`, and is not needed for payouts.

### The matching rules (same shape as SDF's real Stellar round)

For each donor, only their **cumulative** total per project is rooted:

```
root_sum(project) = Σ_donor ⌊√(donor_total × 10¹⁸)⌋        (integer sqrt, ×1e9 fixed point)
score(project)    = root_sum²
match_i           = pool × score_i / Σ score_j
```

- **Per-donor cumulative rooting** — splitting one gift into 10 transfers leaves `root_sum` unchanged (rooting each transaction would let one donor multiply their weight by √N).
- **Cap (`cap_bps`)** — no project receives more than `cap_bps / 10 000` of the pool; excess is redistributed proportionally among the uncapped projects.
- **Minimum donation (`min_donation`)** — a donor's cumulative total counts toward matching only once it reaches this amount. Smaller gifts still belong to the project, they just add no score.
- **Minimum total (`min_total`)** — a project whose counted donations + matching would stay below this threshold gets no matching; its share is redistributed among the rest.

All of it runs in checked integer arithmetic (`u128` + Soroban `U256` for the score products), so the result is deterministic and identical on every machine. Floor rounding leaves at most a few stroops in the contract (`leftover`, reported by `finalize`).

### Contract interface (`contracts/rootround/src/lib.rs`)

| Function | Auth | What it does |
| --- | --- | --- |
| `__constructor(admin, token, matching_pool, start, end, cap_bps, min_donation, min_total)` | admin | Locks the matching pool in the contract. |
| `add_project(owner, name) -> u32` | admin (before end) | Registers a project and its payout address. |
| `donate(donor, project_id, amount) -> i128` | donor | Transfers the token in, updates donor total, counted amount and `root_sum`. Returns the donor's new cumulative total. |
| `finalize() -> Round` | none (after end) | Computes and stores matching for all projects. |
| `payout(project_id) -> i128` | none (after finalize) | Sends `donated + matching` to the registered owner. |
| `get_round()`, `get_project(id)`, `get_projects()`, `get_donation(id, donor)` | view | Read state. |
| `preview_matching() -> Vec<Allocation>` | view | Runs the exact `finalize` math on current state (stored result after finalize). |
| `simulate_donation(project_id, donor, amount) -> Vec<Allocation>` | view | "What would the matching be if this donation were made before the round closed?" — pure, no state change. |

Events: `RoundCreated`, `ProjectAdded`, `Donated`, `Finalized`, `PaidOut`.

## Verified on Stellar Testnet (all real transactions)

Compiled wasm: **22,652 bytes**, sha256 `f23d516fd10e0217d7ebf5c50ede28838611a22d4a87e6abe28d090783ec96e6` (upload tx [`1c0308ae…f1c6`](https://stellar.expert/explorer/testnet/tx/1c0308ae917c0a377d17c29539885f93835afc30214712c1f3d32dc4f49ef1c6), ledger 6542393). Deployer: `GCTIIOAABBCWF7EXHVTVU26B6SII4SMAM7V3CIR2CAM4NW7DMEA7YA3A`.

### 1 · Sandbox round — open, interactive

| | |
| --- | --- |
| Contract | [`CCAQ4MNQP6UZOCDQJKHHS3RR2QXZ66XQRXHORDCIKVJURZJMVSUDSGGI`](https://stellar.expert/explorer/testnet/contract/CCAQ4MNQP6UZOCDQJKHHS3RR2QXZ66XQRXHORDCIKVJURZJMVSUDSGGI) |
| Deploy tx | [`38dbb89c…0f13`](https://stellar.expert/explorer/testnet/tx/38dbb89c81ad175044cf397d8e8dab03fd8b7a83fe0c64924f7920ae0f2a0f13) (ledger 6542394) |
| Token | native XLM SAC `CDLZFC3SYJYDZT7K67VZ75HPJVIEUVNIXF47ZG2FB2RMQQVU2HHGCYSC` |
| Matching pool | 250 XLM (locked in the contract) |
| Rules | cap 45% (112.5 XLM), min donation 2 XLM, min total 30 XLM, open for 30 days |
| Donations | 13 transactions, 295 XLM total, 8 donor addresses |

Live `preview_matching()` output (read from the contract, matches `scripts/qf_reference.py` exactly):

| # | Project | Donated | Counts for matching | Donors | Matching (XLM) | Why |
| --- | --- | ---: | ---: | ---: | ---: | --- |
| 0 | Soroban Study Circle — Seoul | 130 | 130 | 5 | **112.5** | raw share 63% → cap at 45% |
| 1 | Builder Bootcamp — Lagos | 120 | 120 | 3 | **112.5** | cap after redistribution |
| 2 | Anchor Workshop — Nairobi | 31 | 30 | 3 | **25.0** | 1 XLM gift is below min donation (not counted) |
| 3 | Campus Meetup — Manila | 14 | 14 | 2 | **0** | 14 + 8.25 < min total 30 → excluded, share redistributed |

The contract holds 545 XLM = 250 pool + 295 donations. Example donation tx: [`86ed440c…0ab1`](https://stellar.expert/explorer/testnet/tx/86ed440c7a853c4c80ef21fc913be31d435ccace37c9b6b71c9bce291bdf0ab1). All 18 sandbox transactions are listed in [`deployments/testnet.json`](deployments/testnet.json) and on the dashboard.

The dashboard's **"What if?" simulator** calls the contract's `simulate_donation` view through RPC simulation — e.g. asking what happens if donor `d8` adds 100 XLM to project #3 returns, computed by the contract: `[112.5, 81.3164642, 17.2779265, 38.9056091]` XLM (project #3 crosses the min-total threshold and projects #1/#2 give up matching).

### 2 · Completed demo round — whale vs crowd (finalized, paid out)

| | |
| --- | --- |
| Contract | [`CDCWINR3HHLOEPRAOO6VML73ND4KAETSJZSTPXPZ4MD7YZTU2PLRRL52`](https://stellar.expert/explorer/testnet/contract/CDCWINR3HHLOEPRAOO6VML73ND4KAETSJZSTPXPZ4MD7YZTU2PLRRL52) |
| Deploy tx | [`630283fa…8037`](https://stellar.expert/explorer/testnet/tx/630283fa8928331ce4432f3b55e63ee0b2bd472f32f2c19f1dea5946e6a58037) (ledger 6542426) |
| Matching pool | 100 XLM, cap 100%, no thresholds |
| Finalize tx | [`96362b0e…2ef5`](https://stellar.expert/explorer/testnet/tx/96362b0e8a668f25acb3a84441a381c9a08c4801aab9e3b9f47acadfa12b2ef5) (ledger 6542456) |

| # | Project | Donated | Donors | Matching | Paid out (tx) |
| --- | --- | ---: | ---: | ---: | --- |
| 0 | Whale-backed project | 100 XLM (1 donor) | 1 | 19.6078431 XLM | 119.6078431 XLM · [`b69d83aa…14f6`](https://stellar.expert/explorer/testnet/tx/b69d83aa99e4266b5ffc021bc763e724d187a6a1959e85fc722257e66f7414f6) |
| 1 | Crowd-backed project | 100 XLM (4 × 25) | 4 | 78.4313725 XLM | 178.4313725 XLM · [`dec6a057…1491`](https://stellar.expert/explorer/testnet/tx/dec6a0576a73e6a4847f5d4b87c86c60e2758e12925e57348bd3310363cb1491) |
| 2 | Small project | 10 XLM | 1 | 1.9607843 XLM | 11.9607843 XLM · [`f0c07475…4695`](https://stellar.expert/explorer/testnet/tx/f0c07475c8f093cad3e084be79c71efb65766f8518bdc046a5a6078bb9c64695) |

Same total raised by the whale and the crowd, but the crowd's project earns **4× the matching**. Rounding dust of 1 stroop stays in the contract (0.0000001 XLM), exactly as `leftover` reports.

### One-command verification (read-only, no keys)

```bash
cd scripts && npm ci && cd .. && node scripts/verify.mjs
```

Expected output on 2027-01-01: **66 passed, 0 failed**. The script re-reads every recorded transaction from Soroban RPC and Horizon and asserts the live contract state (`get_round`, `get_projects`, `preview_matching`, token balance) against the numbers above.

## Repository layout

```
contracts/rootround/          Soroban contract (Rust, soroban-sdk 30.1.0)
  src/lib.rs                  storage, entrypoints, events, errors, views
  src/qf.rs                   integer sqrt + capped/thresholded QF allocation
  src/test.rs                 20 unit tests (soroban-sdk testutils, real SAC token)
docs/                         static dashboard published on GitHub Pages
  index.html, style.css, app.js, vendor/stellar-sdk.min.js, data/testnet.json
scripts/
  demo.mjs                    deploy + testnet demo (phases: setup/sandbox/demo-open/demo-close/status)
  verify.mjs                  independent testnet verification (66 checks)
  qf_reference.py             independent Python reference of the matching math
  package.json                @stellar/stellar-sdk 17.4.0 (Node 22.12+)
artifacts/rootround.wasm      built wasm (sha256 above)
deployments/testnet.json      contract IDs, project owners, tx hashes, live snapshot (no secrets)
```

## How to run

### Prerequisites

- Rust stable (≥ 1.91) with the `wasm32v1-none` target
- [Stellar CLI](https://developers.stellar.org/docs/tools/cli) 30.0.1+ (`cargo install stellar-cli`
  or a release binary from `stellar/stellar-cli`)
- Node.js 22.12+ for the scripts and dashboard tooling

### 1 · Build the contract

```bash
stellar contract build            # or: cargo build --target wasm32v1-none --release
# → target/wasm32v1-none/release/rootround.wasm  (sha256 f23d516f…96e6)
```

### 2 · Run the tests

```bash
cargo test                        # 20 tests, no network needed
python3 scripts/qf_reference.py   # prints the worked "whale vs crowd" example used in tests
```

The unit tests cover: integer sqrt edge cases, the worked example above, cap + redistribution,
min-donation and min-total thresholds, split-donation neutrality (per-donor rooting), top-up
crossing the min donation, simulation == real donation, the full deposit→finalize→payout
lifecycle with real SAC token balances, conservation (paid + leftover == pool + donations),
and every error path (window, amount, project, double finalize/payout, auth required, bad
constructor parameters, 32-project cap).

### 3 · Deploy your own round on testnet (free, ~5 minutes)

```bash
cd scripts && npm ci && cd ..
node scripts/demo.mjs setup        # ephemeral keys + Friendbot + wasm upload + sandbox round + 4 projects
node scripts/demo.mjs sandbox      # 13 donations
node scripts/demo.mjs demo-open    # deploy the 150-second demo round + 3 projects + 6 donations
node scripts/demo.mjs demo-close   # wait for the window to close, finalize, 3 payouts
node scripts/demo.mjs status       # read live state, rewrite deployments/testnet.json
cp deployments/testnet.json docs/data/testnet.json
```

`deployments/.state.json` (ephemeral testnet secret keys) is git-ignored and never committed.
No mainnet, no payments, no configuration secrets — everything is funded by the public
Stellar Friendbot.

### 4 · Run the dashboard locally

```bash
python3 -m http.server 8080 --directory docs
# open http://localhost:8080/  (reads docs/data/testnet.json and Stellar testnet RPC)
```

### 5 · Verify the live deployment

```bash
node scripts/verify.mjs
```

## Who it is for

- **Stellar community organisers** running matching rounds (hackathon side pools, regional
  meetup funds, student clubs, DAOs) who want the allocation to be reproducible by anyone.
- **Donors and project owners** who want to check, before and after the round, how their gift
  moved the matching — the dashboard's `simulate_donation` answers that from the contract itself.
- **Other Soroban developers**: `qf.rs` and the contract are a small, dependency-free reference
  for capped, thresholded quadratic funding with per-donor cumulative rooting.

## Honest limits (what is finished vs not)

**Finished and verified on testnet:** the contract and math, 20 unit tests, the full
deposit → finalize → payout lifecycle on two live rounds (66 independent checks), the
read-only dashboard with live contract view calls and the on-chain donation simulator, the
Python reference, and the reproducible deploy/demo script.

**Not done / out of scope:**

- **Testnet only, unaudited.** Not for real funds. No security audit or fuzzing beyond the
  unit tests (a stress/fuzz campaign is the first next step before any mainnet use).
- **Sybil resistance is off-chain.** The contract cannot tell that ten addresses belong to one
  person; a round organiser must do that review (SDF/Giveth did this off-chain after their
  round). RootRound removes the matching spreadsheet, not sybil review.
- **Plain QF, not COCM.** SDF's round used Giveth's Connection-Oriented Cluster Matching; this
  contract implements classic quadratic matching with the cap/minimum rules. COCM is not built.
- **One token, one round per contract instance**; the admin registers the project list (≤ 32
  projects, which bounds `finalize` cost — the worst case is O(P²) U256 operations).
- **No refund / cancel path.** Funds only leave through `payout` after a permissionless
  `finalize`, and `finalize` always succeeds once the window has closed, so funds cannot get
  stuck — but there is no way to cancel a round early.
- **Amount cap** of 100,000,000 tokens per donor (cumulative) so `amount × 1e18` stays inside
  `u128` for the integer square root.
- **Rounding dust:** floor division leaves a few stroops (at most the number of projects) in the
  contract; it is reported as `leftover`.
- **No wallet connection on the dashboard.** Reads and simulations need no wallet; writes
  (creating a round, donating, finalizing) are done with the Node script. A Freighter/Varial
  front-end for donating is the obvious next step, not built.
- **`docs/data/testnet.json` carries a snapshot** used only when RPC is unreachable; the page
  labels the snapshot clearly.

## AI assistance

This project was built during the hackathon submission window (2026-12-31 – 2027-01-01 UTC) by
the author with an AI coding assistant (code, tests, dashboard and documentation were drafted
together, then built, deployed and verified on Stellar testnet). No existing project's code was
copied; the contract and dashboard are original work. Dependencies: `soroban-sdk 30.1.0`
(Apache-2.0), `@stellar/stellar-sdk 17.4.0` (Apache-2.0, bundled in `docs/vendor`).

## License

MIT — see [LICENSE](LICENSE).
