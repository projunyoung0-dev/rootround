#!/usr/bin/env node
/**
 * RootRound — Stellar Testnet deploy + demo script.
 *
 * Everything here is free testnet activity: accounts are funded by the Stellar
 * Friendbot, tokens are the native XLM Stellar Asset Contract, no secret is
 * committed to the repository (ephemeral keys live in deployments/.state.json,
 * which is git-ignored).
 *
 * Phases (run in order; each phase is resumable and takes under a few minutes):
 *
 *   node scripts/demo.mjs setup          keys + friendbot + wasm upload + sandbox round + projects
 *   node scripts/demo.mjs sandbox        donations to the open sandbox round
 *   node scripts/demo.mjs demo-open      deploy the short demo round + projects + donations
 *   node scripts/demo.mjs demo-close     wait for the demo round to end, finalize, pay out
 *   node scripts/demo.mjs status         read-only: print live state and write deployments/testnet.json
 *
 * Environment: RPC_URL, FRIENDBOT_URL, HORIZON_URL (optional overrides).
 */
import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  Address,
  BASE_FEE,
  Contract,
  Keypair,
  Networks,
  Operation,
  TransactionBuilder,
  nativeToScVal,
  rpc,
  scValToNative,
} from '@stellar/stellar-sdk';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.resolve(__dirname, '..');
const RPC_URL = process.env.RPC_URL || 'https://soroban-testnet.stellar.org';
const FRIENDBOT_URL = process.env.FRIENDBOT_URL || 'https://friendbot.stellar.org';
const HORIZON_URL = process.env.HORIZON_URL || 'https://horizon-testnet.stellar.org';
const NETWORK = Networks.TESTNET;
const PASSPHRASE = Networks.TESTNET;
const EXPLORER = 'https://stellar.expert/explorer/testnet';

/** Native XLM Stellar Asset Contract on Stellar Testnet. */
const XLM_SAC = 'CDLZFC3SYJYDZT7K67VZ75HPJVIEUVNIXF47ZG2FB2RMQQVU2HHGCYSC';
/** 1 XLM = 10,000,000 stroops (7 decimals). */
const ONE = 10_000_000n;

const STATE_FILE = path.join(ROOT, 'deployments', '.state.json');
const OUT_FILE = path.join(ROOT, 'deployments', 'testnet.json');
const WASM_FILE = path.join(ROOT, 'target', 'wasm32v1-none', 'release', 'rootround.wasm');

const server = new rpc.Server(RPC_URL, { allowHttp: RPC_URL.startsWith('http://') });

// ------------------------------------------------------------------ utils

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

function loadState() {
  if (!fs.existsSync(STATE_FILE)) return null;
  return JSON.parse(fs.readFileSync(STATE_FILE, 'utf8'));
}
function saveState(state) {
  fs.mkdirSync(path.dirname(STATE_FILE), { recursive: true });
  fs.writeFileSync(STATE_FILE, JSON.stringify(state, null, 2));
}
function requireState() {
  const s = loadState();
  if (!s) throw new Error('No state yet. Run: node scripts/demo.mjs setup');
  return s;
}
const kpOf = (name, secret) => ({
  name,
  public: Keypair.fromSecret(secret).publicKey(),
  kp: Keypair.fromSecret(secret),
});

async function friendbot(publicKey) {
  const res = await fetch(`${FRIENDBOT_URL}?addr=${encodeURIComponent(publicKey)}`);
  const text = await res.text();
  if (!res.ok) {
    // 400 usually means the account already exists; funding is idempotent enough.
    if (text.includes('createAccountAlreadyExist') || text.includes('already exist')) return;
    throw new Error(`friendbot failed for ${publicKey}: ${res.status} ${text.slice(0, 200)}`);
  }
}

async function pollTx(hash, label) {
  let txr;
  for (let i = 0; i < 60; i++) {
    await sleep(1500);
    txr = await server.getTransaction(hash);
    if (txr.status === 'SUCCESS' || txr.status === 'FAILED') break;
  }
  if (!txr || txr.status !== 'SUCCESS') {
    throw new Error(`${label}: tx ${hash} status ${txr?.status} (see ${EXPLORER}/tx/${hash})`);
  }
  return txr;
}

/** Simulate, assemble, sign and submit one transaction; waits for its ledger. */
async function submit(kp, ops, label) {
  const account = await server.getAccount(kp.publicKey());
  let tx = new TransactionBuilder(account, { fee: BASE_FEE, networkPassphrase: PASSPHRASE })
    .addOperation(...ops)
    .setTimeout(120)
    .build();
  const sim = await server.simulateTransaction(tx);
  if (rpc.Api.isSimulationError(sim)) {
    throw new Error(`${label}: simulation failed: ${sim.error}`);
  }
  tx = rpc.assembleTransaction(tx, sim).build();
  tx.sign(kp);
  const send = await server.sendTransaction(tx);
  if (send.status !== 'PENDING' && send.status !== 'DUPLICATE') {
    throw new Error(`${label}: send failed: ${JSON.stringify(send)}`);
  }
  const txr = await pollTx(send.hash, label);
  const retval = txr.returnValue !== undefined ? scValToNative(txr.returnValue) : null;
  return { hash: send.hash, ledger: txr.ledger, createdAt: txr.createdAt, retval };
}

/** Read-only contract view through RPC simulation (no signature, no state change). */
async function view(sourcePublic, contractId, method, args = []) {
  const account = await server.getAccount(sourcePublic);
  const tx = new TransactionBuilder(account, { fee: BASE_FEE, networkPassphrase: PASSPHRASE })
    .addOperation(new Contract(contractId).call(method, ...args))
    .setTimeout(60)
    .build();
  const sim = await server.simulateTransaction(tx);
  if (rpc.Api.isSimulationError(sim)) throw new Error(`view ${method} failed: ${sim.error}`);
  return scValToNative(sim.result.retval);
}

const sc = {
  address: (a) => nativeToScVal(a, { type: 'address' }),
  u32: (v) => nativeToScVal(v, { type: 'u32' }),
  u64: (v) => nativeToScVal(BigInt(v), { type: 'u64' }),
  i128: (v) => nativeToScVal(BigInt(v), { type: 'i128' }),
  string: (v) => nativeToScVal(v, { type: 'string' }),
};

// --------------------------------------------------------------- phases

/** Round parameters used on testnet (amounts in stroops). */
const SANDBOX = {
  label: 'Sandbox round (open, interactive)',
  pool: 250n * ONE,
  windowSeconds: 30 * 24 * 3600, // stays open for 30 days
  capBps: 4500, // max 45% of the pool per project
  minDonation: 2n * ONE, // gifts below 2 XLM do not count toward matching
  minTotal: 30n * ONE, // counted + matching below 30 XLM -> no matching
  projects: [
    { key: 'p0', name: 'Soroban Study Circle — Seoul' },
    { key: 'p1', name: 'Builder Bootcamp — Lagos' },
    { key: 'p2', name: 'Anchor Workshop — Nairobi' },
    { key: 'p3', name: 'Campus Meetup — Manila' },
  ],
  // donor key -> [project id, amount in XLM]
  donations: [
    ['d1', 0, 50n],
    ['d2', 0, 20n],
    ['d3', 0, 20n],
    ['d4', 0, 20n],
    ['d5', 0, 20n],
    ['d1', 1, 40n],
    ['d2', 1, 40n],
    ['d6', 1, 40n],
    ['d3', 2, 15n],
    ['d4', 2, 15n],
    ['d7', 2, 1n], // below the 2 XLM min_donation: counts as donation, not for matching
    ['d5', 3, 8n],
    ['d8', 3, 6n],
  ],
};

const DEMO = {
  label: 'Completed demo round (whale vs crowd)',
  pool: 100n * ONE,
  windowSeconds: 150,
  capBps: 10_000,
  minDonation: 0n,
  minTotal: 0n,
  projects: [
    { key: 'p0', name: 'Whale-backed project' },
    { key: 'p1', name: 'Crowd-backed project' },
    { key: 'p2', name: 'Small project' },
  ],
  donations: [
    ['d1', 0, 100n], // one donor, 100 XLM
    ['d2', 1, 25n],
    ['d3', 1, 25n],
    ['d4', 1, 25n],
    ['d5', 1, 25n], // four donors, 25 XLM each (same total)
    ['d6', 2, 10n],
  ],
};

const ALL_DONORS = ['d1', 'd2', 'd3', 'd4', 'd5', 'd6', 'd7', 'd8'];
const ALL_OWNERS = ['p0', 'p1', 'p2', 'p3'];

async function setup() {
  let state = loadState();
  if (!state) {
    const adminKp = Keypair.random();
    state = {
      createdAt: new Date().toISOString(),
      admin: { public: adminKp.publicKey(), secret: adminKp.secret() },
      donors: {},
      owners: {},
      wasm: null,
      rounds: {},
    };
    for (const d of ALL_DONORS) {
      const k = Keypair.random();
      state.donors[d] = { public: k.publicKey(), secret: k.secret() };
    }
    for (const o of ALL_OWNERS) {
      const k = Keypair.random();
      state.owners[o] = { public: k.publicKey(), secret: k.secret() };
    }
    saveState(state);
    console.log('generated ephemeral testnet keys (saved to deployments/.state.json, git-ignored)');
    console.log('admin:', state.admin.public);
  }

  // Fund every account from the Friendbot (free testnet XLM).
  for (const pub of [state.admin.public, ...Object.values(state.donors).map((x) => x.public), ...Object.values(state.owners).map((x) => x.public)]) {
    await friendbot(pub);
  }
  console.log('friendbot: all accounts funded');

  // Upload the compiled wasm once.
  if (!state.wasm) {
    const wasm = fs.readFileSync(WASM_FILE);
    const sha256 = crypto.createHash('sha256').update(wasm).digest('hex');
    const r = await submit(state.admin.kp ?? Keypair.fromSecret(state.admin.secret), [Operation.uploadContractWasm({ wasm })], 'upload wasm');
    state.wasm = { sha256, size: wasm.length, uploadTx: r.hash, uploadLedger: r.ledger };
    saveState(state);
    console.log(`wasm uploaded: sha256=${sha256} tx=${r.hash}`);
  } else {
    console.log('wasm already uploaded:', state.wasm.sha256);
  }

  if (!state.rounds.sandbox) {
    state.rounds.sandbox = await deployRound(state, 'sandbox', SANDBOX);
    saveState(state);
  } else if (!state.rounds.sandbox.projectsAdded) {
    await addProjects(state, 'sandbox');
    saveState(state);
  } else {
    console.log('sandbox round already set up:', state.rounds.sandbox.contractId);
  }
  writePublic(state);
}

async function deployRound(state, key, cfg) {
  const adminKp = Keypair.fromSecret(state.admin.secret);
  const now = Math.floor(Date.now() / 1000);
  const start = key === 'demo' ? now - 5 : now - 30;
  const end = start + cfg.windowSeconds;
  const salt = crypto.randomBytes(32);
  const args = [
    sc.address(state.admin.public),
    sc.address(XLM_SAC),
    sc.i128(cfg.pool),
    sc.u64(start),
    sc.u64(end),
    sc.u32(cfg.capBps),
    sc.i128(cfg.minDonation),
    sc.i128(cfg.minTotal),
  ];
  const op = Operation.createCustomContract({
    address: new Address(state.admin.public),
    wasmHash: Buffer.from(state.wasm.sha256, 'hex'),
    salt,
    constructorArgs: args,
  });
  const r = await submit(adminKp, [op], `deploy ${key}`);
  const contractId = String(r.retval);
  const round = {
    contractId,
    deployTx: r.hash,
    deployLedger: r.ledger,
    params: {
      token: XLM_SAC,
      matchingPool: cfg.pool.toString(),
      start,
      end,
      capBps: cfg.capBps,
      minDonation: cfg.minDonation.toString(),
      minTotal: cfg.minTotal.toString(),
    },
    projectsAdded: false,
    projects: [],
    txs: [{ step: 'deploy', hash: r.hash, ledger: r.ledger }],
  };
  console.log(`deployed ${key} round: ${contractId} (tx ${r.hash})`);
  state.rounds[key] = round;
  saveState(state);
  await addProjects(state, key);
  return state.rounds[key];
}

async function addProjects(state, key) {
  const cfg = key === 'sandbox' ? SANDBOX : DEMO;
  const round = state.rounds[key];
  const adminKp = Keypair.fromSecret(state.admin.secret);
  for (const [i, p] of cfg.projects.entries()) {
    const owner = state.owners[p.key];
    const r = await submit(
      adminKp,
      [new Contract(round.contractId).call('add_project', sc.address(owner.public), sc.string(p.name))],
      `add_project ${key}#${i}`,
    );
    round.projects.push({ id: i, key: p.key, name: p.name, owner: owner.public, addTx: r.hash });
    round.txs.push({ step: `add_project:${i}`, hash: r.hash, ledger: r.ledger });
    console.log(`  ${key} project #${i} "${p.name}" -> ${owner.public.slice(0, 8)}… tx ${r.hash.slice(0, 12)}…`);
  }
  round.projectsAdded = true;
  saveState(state);
}

async function donateAll(state, key) {
  const cfg = key === 'sandbox' ? SANDBOX : DEMO;
  const round = state.rounds[key];
  round.donations = round.donations || [];
  const done = new Set(round.donations.map((d) => `${d.donorIndex}:${d.projectId}:${d.tx}`));
  for (const [i, [donorKey, projectId, xlm]] of cfg.donations.entries()) {
    const donor = state.donors[donorKey];
    if (!donor) throw new Error('unknown donor ' + donorKey);
    const id = `${i}:${donorKey}:${projectId}`;
    round.donationIds = round.donationIds || [];
    if (round.donationIds.includes(id)) {
      console.log(`  skip donation #${i} (already sent)`);
      continue;
    }
    const amount = (xlm * ONE).toString();
    const r = await submit(
      Keypair.fromSecret(donor.secret),
      [new Contract(round.contractId).call('donate', sc.address(donor.public), sc.u32(projectId), sc.i128(amount))],
      `donate ${key}#${i}`,
    );
    round.donationIds.push(id);
    round.donations.push({
      index: i,
      donorKey,
      donor: donor.public,
      projectId,
      amount,
      donorTotal: String(r.retval),
      tx: r.hash,
      ledger: r.ledger,
    });
    round.txs.push({ step: `donate:${donorKey}->p${projectId}:${xlm}XLM`, hash: r.hash, ledger: r.ledger });
    saveState(state);
    console.log(`  ${key} donation #${i}: ${donorKey} -> p${projectId} ${xlm} XLM tx ${r.hash.slice(0, 12)}…`);
  }
  saveState(state);
  writePublic(state);
  void done;
}

async function sandbox() {
  const state = requireState();
  if (!state.rounds.sandbox) throw new Error('run setup first');
  await donateAll(state, 'sandbox');
  writePublic(state);
}

async function demoOpen() {
  const state = requireState();
  if (!state.rounds.demo) {
    state.rounds.demo = await deployRound(state, 'demo', DEMO);
    saveState(state);
  }
  if (!state.rounds.demo.donations || state.rounds.demo.donations.length < DEMO.donations.length) {
    await donateAll(state, 'demo');
  }
  writePublic(state);
}

async function demoClose() {
  const state = requireState();
  const round = state.rounds.demo;
  if (!round) throw new Error('run demo-open first');
  const adminKp = Keypair.fromSecret(state.admin.secret);
  const now = Math.floor(Date.now() / 1000);
  const wait = round.params.end - now + 6; // ledger closes every ~5s
  if (wait > 0) {
    console.log(`waiting ${wait}s for the demo round to end…`);
    await sleep(wait * 1000);
  }
  if (!round.finalizeTx) {
    const r = await submit(adminKp, [new Contract(round.contractId).call('finalize')], 'finalize demo');
    round.finalizeTx = r.hash;
    round.finalizeLedger = r.ledger;
    round.txs.push({ step: 'finalize', hash: r.hash, ledger: r.ledger });
    saveState(state);
    console.log(`finalized demo round tx ${r.hash}`);
  }
  if (!round.payouts) round.payouts = [];
  for (const p of DEMO.projects) {
    const idx = round.projects.findIndex((x) => x.key === p.key);
    if (round.payouts.some((x) => x.projectId === idx)) continue;
    let r;
    try {
      r = await submit(adminKp, [new Contract(round.contractId).call('payout', sc.u32(idx))], `payout demo#${idx}`);
    } catch (e) {
      console.log(`  payout #${idx} skipped: ${String(e.message).slice(0, 160)}`);
      continue;
    }
    round.payouts.push({ projectId: idx, tx: r.hash, ledger: r.ledger, amount: String(r.retval) });
    round.txs.push({ step: `payout:${idx}`, hash: r.hash, ledger: r.ledger });
    saveState(state);
    console.log(`  payout #${idx}: ${Number(r.retval) / 1e7} XLM tx ${r.hash.slice(0, 12)}…`);
  }
  writePublic(state);
}

async function readRound(state, key) {
  const round = state.rounds[key];
  const r = await view(state.admin.public, round.contractId, 'get_round');
  const projects = await view(state.admin.public, round.contractId, 'get_projects');
  const preview = await view(state.admin.public, round.contractId, 'preview_matching');
  let balance = null;
  try {
    balance = String(await view(state.admin.public, XLM_SAC, 'balance', [sc.address(round.contractId)]));
  } catch (e) {
    balance = 'error: ' + e.message;
  }
  return { round: r, projects, preview, contractTokenBalance: balance };
}

function serialise(n) {
  if (typeof n === 'bigint') return n.toString();
  if (Array.isArray(n)) return n.map(serialise);
  if (n && typeof n === 'object') {
    const o = {};
    for (const [k, v] of Object.entries(n)) o[k] = serialise(v);
    return o;
  }
  return n;
}

async function writePublic(state) {
  const out = {
    project: 'RootRound',
    generatedAt: new Date().toISOString(),
    network: 'testnet',
    networkPassphrase: PASSPHRASE,
    rpcUrl: RPC_URL,
    horizonUrl: HORIZON_URL,
    explorer: EXPLORER,
    token: { address: XLM_SAC, symbol: 'XLM (native SAC)', decimals: 7 },
    wasm: state.wasm,
    deployer: state.admin.public,
    rounds: {},
  };
  for (const key of ['sandbox', 'demo']) {
    const round = state.rounds[key];
    if (!round) continue;
    const live = await readRound(state, key);
    out.rounds[key] = {
      role: key === 'sandbox' ? SANDBOX.label : DEMO.label,
      contractId: round.contractId,
      explorerUrl: `${EXPLORER}/contract/${round.contractId}`,
      deployTx: round.deployTx,
      deployLedger: round.deployLedger,
      params: round.params,
      projects: round.projects,
      donations: round.donations || [],
      finalizeTx: round.finalizeTx || null,
      payouts: round.payouts || [],
      transactions: round.txs,
      liveState: serialise(live),
    };
  }
  fs.mkdirSync(path.dirname(OUT_FILE), { recursive: true });
  fs.writeFileSync(OUT_FILE, JSON.stringify(out, null, 2));
  console.log(`wrote ${path.relative(ROOT, OUT_FILE)}`);
}

async function status() {
  const state = requireState();
  for (const key of ['sandbox', 'demo']) {
    if (!state.rounds[key]) continue;
    const live = await readRound(state, key);
    console.log(`\n== ${key} round ${state.rounds[key].contractId} ==`);
    console.log('round:', JSON.stringify(serialise(live.round)));
    console.log('preview:', JSON.stringify(serialise(live.preview)));
    console.log('contract token balance:', live.contractTokenBalance);
  }
  await writePublic(state);
}

const phases = { setup, sandbox, 'demo-open': demoOpen, 'demo-close': demoClose, status };
const cmd = process.argv[2];
if (!phases[cmd]) {
  console.error('usage: node scripts/demo.mjs <setup|sandbox|demo-open|demo-close|status>');
  process.exit(1);
}
phases[cmd]().catch((e) => {
  console.error('ERROR:', e.stack || e.message);
  process.exit(1);
});
