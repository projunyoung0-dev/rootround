# AGENTS.md — how to build, test and run RootRound

Short version for judges and their agents. Full detail is in [README.md](README.md).

## Layout

- `contracts/rootround` — Soroban contract (Rust, `soroban-sdk 30.1.0`).
  - `src/qf.rs` — pure matching math (integer sqrt, capped/thresholded QF allocation).
  - `src/lib.rs` — storage, entrypoints, events, errors, read-only views.
  - `src/test.rs` — 20 unit tests.
- `docs/` — static dashboard (GitHub Pages). No build step.
- `scripts/` — Node 22+ scripts (`demo.mjs`, `verify.mjs`) and the Python reference
  (`qf_reference.py`).
- `deployments/testnet.json` — live testnet contract IDs, owners, tx hashes, saved snapshot.

## Commands

```bash
# 1. Build the contract wasm  (needs: Rust >= 1.91 with wasm32v1-none, Stellar CLI >= 30.0.1)
stellar contract build
# → target/wasm32v1-none/release/rootround.wasm
# expected sha256: f23d516fd10e0217d7ebf5c50ede28838611a22d4a87e6abe28d090783ec96e6

# 2. Unit tests (no network, ~1 s once compiled)
cargo test                       # 20 passed

# 3. Independent Python reference of the matching math
python3 scripts/qf_reference.py

# 4. Verify the live testnet deployment (read-only, no keys, needs Node 22.12+)
cd scripts && npm ci && cd ..
node scripts/verify.mjs          # 66 passed, 0 failed

# 5. Dashboard locally
python3 -m http.server 8080 --directory docs   # http://localhost:8080/

# 6. Deploy + demo your own rounds on Stellar testnet (Friendbot-funded, free)
node scripts/demo.mjs setup
node scripts/demo.mjs sandbox
node scripts/demo.mjs demo-open
node scripts/demo.mjs demo-close
node scripts/demo.mjs status
cp deployments/testnet.json docs/data/testnet.json
```

## Live on Stellar testnet

- Sandbox round (open, interactive): `CCAQ4MNQP6UZOCDQJKHHS3RR2QXZ66XQRXHORDCIKVJURZJMVSUDSGGI`
- Completed demo round (finalized, paid out): `CDCWINR3HHLOEPRAOO6VML73ND4KAETSJZSTPXPZ4MD7YZTU2PLRRL52`
- Wasm upload tx: `1c0308ae917c0a377d17c29539885f93835afc30214712c1f3d32dc4f49ef1c6`
- Dashboard: https://projunyoung0-dev.github.io/rootround/

## Rules for contributors / agents

- Testnet only. Never add mainnet RPCs, real funds, or commit secret keys
  (`deployments/.state.json` is git-ignored; keys there are ephemeral testnet keys).
- Any change to the matching math in `src/qf.rs` must be mirrored in `scripts/qf_reference.py`
  and covered by a test expecting the same integer values.
- Keep the "Honest limits" section of the README accurate when features change.
