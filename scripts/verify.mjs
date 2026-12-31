#!/usr/bin/env node
/**
 * RootRound — independent testnet verification.
 *
 * Reads deployments/testnet.json and checks, against live Stellar testnet:
 *   1. every recorded transaction hash is a successful ledger transaction;
 *   2. the sandbox round's live state and on-chain matching preview match the
 *      expected allocations (computed independently by scripts/qf_reference.py);
 *   3. the completed demo round is finalized with the expected matching,
 *      payouts are marked paid, and only the 1-stroop rounding dust remains.
 *
 * Read-only: no keys needed, no transactions sent.
 * Usage: node scripts/verify.mjs
 */
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { BASE_FEE, Contract, Networks, TransactionBuilder, nativeToScVal, rpc, scValToNative } from '@stellar/stellar-sdk';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const data = JSON.parse(fs.readFileSync(path.join(ROOT, 'deployments', 'testnet.json'), 'utf8'));
const HORIZON = data.horizonUrl;
const server = new rpc.Server(data.rpcUrl);
const Network = Networks.TESTNET;

let pass = 0;
let fail = 0;
const check = (name, cond, detail = '') => {
  if (cond) { pass++; console.log(`  PASS  ${name}${detail ? ' — ' + detail : ''}`); }
  else { fail++; console.log(`  FAIL  ${name}${detail ? ' — ' + detail : ''}`); }
};
const s = (v) => String(v);

async function view(contractId, method, args = []) {
  const account = await server.getAccount(data.deployer);
  const tx = new TransactionBuilder(account, { fee: BASE_FEE, networkPassphrase: Network })
    .addOperation(new Contract(contractId).call(method, ...args))
    .setTimeout(60)
    .build();
  const sim = await server.simulateTransaction(tx);
  if (rpc.Api.isSimulationError(sim)) throw new Error(sim.error);
  return scValToNative(sim.result.retval);
}

async function checkTxs(label, round) {
  console.log(`\n[${label}] ${round.contractId}`);
  const hashes = [];
  if (round.deployTx) hashes.push(['deploy', round.deployTx]);
  for (const d of round.donations || []) hashes.push([`donate ${d.donorKey}->p${d.projectId}`, d.tx]);
  if (round.finalizeTx) hashes.push(['finalize', round.finalizeTx]);
  for (const p of round.payouts || []) hashes.push([`payout p${p.projectId}`, p.tx]);
  for (const [step, hash] of hashes) {
    const r = await server.getTransaction(hash);
    const ok = r.status === 'SUCCESS';
    check(`tx ${step}`, ok, `${hash.slice(0, 16)}… ledger ${r.ledger ?? '?'}`);
    if (ok && r.status === 'SUCCESS' && r.ledger) {
      const h = await fetch(`${HORIZON}/transactions/${hash}`);
      check(`horizon ${step}`, h.ok, `HTTP ${h.status}`);
    }
  }
}

async function checkSandbox() {
  const round = data.rounds.sandbox;
  const cid = round.contractId;
  const info = await view(cid, 'get_round');
  const projects = await view(cid, 'get_projects');
  const preview = await view(cid, 'preview_matching');
  const bal = await view(data.token.address, 'balance', [nativeToScVal(cid, { type: 'address' })]);

  check('sandbox is open (not finalized)', info.finalized === false);
  check('sandbox matching pool is 250 XLM', s(info.matching_pool) === '2500000000', s(info.matching_pool));
  check('sandbox total donated is 295 XLM', s(info.total_donated) === '2950000000', s(info.total_donated));
  check('sandbox has 4 projects', Number(info.project_count) === 4);
  check('sandbox donor counts [5,3,3,2]', projects.map((p) => Number(p.donor_count)).join(',') === '5,3,3,2', projects.map((p) => Number(p.donor_count)).join(','));
  check('p2 counted = 30 XLM (1 XLM gift below min donation excluded)', s(projects[2].counted) === '300000000', s(projects[2].counted));
  check('p2 donated = 31 XLM (small gift still belongs to project)', s(projects[2].donated) === '310000000', s(projects[2].donated));

  const expectedMatch = ['1125000000', '1125000000', '250000000', '0'];
  const gotMatch = preview.map((r) => s(r.matching));
  check('on-chain preview_matching matches qf_reference.py', gotMatch.join(',') === expectedMatch.join(','), gotMatch.join(','));

  check('contract holds pool + donations = 545 XLM', s(bal) === '5450000000', s(bal));
}

async function checkDemo() {
  const round = data.rounds.demo;
  const cid = round.contractId;
  const info = await view(cid, 'get_round');
  const projects = await view(cid, 'get_projects');
  const preview = await view(cid, 'preview_matching');
  const bal = await view(data.token.address, 'balance', [nativeToScVal(cid, { type: 'address' })]);

  check('demo round finalized', info.finalized === true);
  check('demo total matched = 999,999,999 stroops', s(info.total_matched) === '999999999', s(info.total_matched));
  check('demo leftover = 1 stroop', s(info.leftover) === '1', s(info.leftover));
  const expectedMatch = ['196078431', '784313725', '19607843'];
  const gotMatch = preview.map((r) => s(r.matching));
  check('demo matching matches qf_reference.py (whale vs crowd)', gotMatch.join(',') === expectedMatch.join(','), gotMatch.join(','));
  check('crowd project earns 4x the whale project matching', BigInt(gotMatch[1]) / BigInt(gotMatch[0]) === 4n);
  check('all three projects paid out', projects.every((p) => p.paid_out === true));
  check('contract holds only rounding dust (1 stroop)', s(bal) === '1', s(bal));
}

const main = async () => {
  await checkTxs('sandbox round', data.rounds.sandbox);
  await checkSandbox();
  await checkTxs('demo round', data.rounds.demo);
  await checkDemo();
  console.log(`\n${pass} passed, ${fail} failed`);
  process.exit(fail ? 1 : 0);
};
main().catch((e) => { console.error(e); process.exit(1); });
