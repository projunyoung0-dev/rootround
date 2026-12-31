/* RootRound dashboard — reads live state from Stellar testnet RPC.
 * No wallet, no signing: every number shown here comes from a read-only
 * simulation of the deployed contract (or from the saved snapshot when the
 * RPC cannot be reached, which the page labels clearly). */
(() => {
  'use strict';
  const $ = (id) => document.getElementById(id);
  const S = window.StellarSdk;

  const app = {
    data: null,
    server: null,
    roundKey: 'sandbox',
    live: { sandbox: null, demo: null },
    liveOk: false,
    loadingKey: null,
  };

  const fmtXlm = (v, decimals = 7) => {
    try {
      const b = BigInt(v);
      const neg = b < 0n;
      const x = neg ? -b : b;
      const base = 10n ** BigInt(decimals);
      const whole = (x / base).toString().replace(/\B(?=(\d{3})+(?!\d))/g, ',');
      const frac = (x % base).toString().padStart(decimals, '0').replace(/0+$/, '');
      return `${neg ? '-' : ''}${whole}${frac ? '.' + frac : ''}`;
    } catch (e) {
      return String(v);
    }
  };
  const toBig = (v) => {
    if (typeof v === 'bigint') return v;
    if (typeof v === 'number') return BigInt(Math.round(v));
    return BigInt(String(v ?? 0));
  };
  const short = (s, n = 6) => (s && s.length > 2 * n + 1 ? `${s.slice(0, n)}…${s.slice(-n)}` : s || '');
  const tsUtc = (sec) => {
    const d = new Date(Number(sec) * 1000);
    return d.toISOString().replace('T', ' ').slice(0, 16) + ' UTC';
  };
  const xlmToStroops = (input) => {
    const s = String(input).trim();
    if (!/^\d+(\.\d+)?$/.test(s)) return null;
    const [w, f = ''] = s.split('.');
    if (f.length > 7) return null;
    return BigInt(w) * 10000000n + BigInt((f + '0000000').slice(0, 7));
  };
  const setText = (id, text) => { const el = $(id); if (el) el.textContent = text; };
  const esc = (s) => String(s).replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));

  // ---------------------------------------------------------------- RPC
  async function rpcView(contractId, method, args = []) {
    const account = await app.server.getAccount(app.data.deployer);
    const tx = new S.TransactionBuilder(account, {
      fee: S.BASE_FEE,
      networkPassphrase: app.data.networkPassphrase,
    })
      .addOperation(new S.Contract(contractId).call(method, ...args))
      .setTimeout(60)
      .build();
    const sim = await app.server.simulateTransaction(tx);
    if (S.rpc.Api.isSimulationError(sim)) throw new Error(sim.error || 'simulation failed');
    return S.scValToNative(sim.result.retval);
  }

  async function loadNetwork() {
    try {
      const latest = await app.server.getLatestLedger();
      app.liveOk = true;
      document.querySelector('.pill.live')?.classList.add('ok');
      document.querySelector('.pill.live')?.classList.remove('err');
      setText('net-status', 'Live · Stellar testnet RPC');
      setText('net-ledger', `Ledger ${Number(latest.sequence).toLocaleString()}`);
      setText('net-protocol', `Protocol ${latest.protocolVersion}`);
      setText('net-time', `Close ${tsUtc(latest.closeTime)}`);
      return true;
    } catch (e) {
      app.liveOk = false;
      document.querySelector('.pill.live')?.classList.add('err');
      setText('net-status', 'RPC unavailable');
      return false;
    }
  }

  async function loadRoundLive(key) {
    const round = app.data.rounds[key];
    const cid = round.contractId;
    const [info, projects, preview] = await Promise.all([
      rpcView(cid, 'get_round'),
      rpcView(cid, 'get_projects'),
      rpcView(cid, 'preview_matching'),
    ]);
    let balance = null;
    try {
      balance = await rpcView(app.data.token.address, 'balance', [
        S.nativeToScVal(cid, { type: 'address' }),
      ]);
    } catch (e) {
      balance = null;
    }
    return { info, projects, preview, balance: balance === null ? null : toBig(balance), live: true };
  }

  function snapshotFor(key) {
    const r = app.data.rounds[key];
    const ls = r.liveState;
    const projects = ls.projects.map((p) => ({ ...p }));
    const preview = ls.preview.map((p) => ({ ...p }));
    return { info: ls.round, projects, preview, balance: toBig(ls.contractTokenBalance), live: false };
  }

  async function ensureRound(key) {
    if (app.live[key]) return app.live[key];
    try {
      app.live[key] = await loadRoundLive(key);
    } catch (e) {
      console.warn('live read failed', e);
      app.live[key] = snapshotFor(key);
      app.liveOk = false;
    }
    return app.live[key];
  }

  // ------------------------------------------------------------ render
  function statusOf(info) {
    const now = BigInt(Math.floor(Date.now() / 1000));
    if (info.finalized) return { cls: 'final', text: 'Finalized · payouts open' };
    if (now < toBig(info.start)) return { cls: 'upcoming', text: 'Upcoming' };
    if (now >= toBig(info.end)) return { cls: 'ended', text: 'Window closed · ready to finalize' };
    return { cls: 'open', text: 'Open · accepting donations' };
  }

  function renderRound(key) {
    const roundCfg = app.data.rounds[key];
    const live = app.live[key];
    if (!live) return;
    const info = live.info;
    const decimals = Number(info.token_decimals || 7);
    const pool = toBig(info.matching_pool);
    const capBps = Number(info.cap_bps);
    const capLimit = (pool * BigInt(capBps)) / 10000n;
    const minDonation = toBig(info.min_donation);
    const minTotal = toBig(info.min_total);
    const previewByPid = new Map();
    for (const row of live.preview) previewByPid.set(Number(row.project_id), row);
    const totalPreviewMatch = live.preview.reduce((a, r) => a + toBig(r.matching), 0n);
    const totalDonated = toBig(info.total_donated);

    $('round-error').classList.add('hidden');
    $('round-body').classList.remove('hidden');

    setText('r-role', `${roundCfg.role}${live.live ? '' : ' · saved snapshot'}`);
    setText('r-name', info.finalized ? 'Finalized round' : (statusOf(info).cls === 'open' ? 'Open round' : 'Round'));
    setText('r-contract', roundCfg.contractId);
    $('r-explorer').href = roundCfg.explorerUrl;
    const badge = $('r-status');
    const st = statusOf(info);
    badge.className = `badge ${st.cls}`;
    badge.textContent = st.text;

    // Stats
    const stats = [
      { k: 'Matching pool', v: `${fmtXlm(pool, decimals)} XLM`, s: 'locked in the contract' },
      { k: 'Total donated', v: `${fmtXlm(totalDonated, decimals)} XLM`, s: `${live.projects.reduce((a, p) => a + Number(p.donor_count), 0)} donor gifts counted (unique donor×project)` },
      info.finalized
        ? { k: 'Matching allocated', v: `${fmtXlm(info.total_matched, decimals)} XLM`, s: `leftover ${fmtXlm(info.leftover, decimals)} XLM stays in contract` }
        : { k: 'Matching if finalized now', v: `${fmtXlm(totalPreviewMatch, decimals)} XLM`, s: 'computed live by preview_matching()' },
      { k: 'Contract balance', v: live.balance === null ? '—' : `${fmtXlm(live.balance, decimals)} XLM`, s: 'token balance of the contract' },
    ];
    $('r-stats').innerHTML = stats.map((s) => `
      <div class="stat"><div class="k">${esc(s.k)}</div><div class="v">${esc(s.v)}</div><div class="s">${esc(s.s)}</div></div>`).join('');

    const now = BigInt(Math.floor(Date.now() / 1000));
    const chips = [
      `Token: ${info.token_symbol} SAC (${short(info.token, 6)})`,
      `Cap: ${(capBps / 100).toFixed(2)}% of pool = ${fmtXlm(capLimit, decimals)} XLM per project`,
      `Min donation to count: ${fmtXlm(minDonation, decimals)} XLM`,
      `Min total for matching: ${fmtXlm(minTotal, decimals)} XLM`,
      `Window: ${tsUtc(info.start)} → ${tsUtc(info.end)}`,
      `${info.project_count} projects`,
    ];
    if (!info.finalized && now < toBig(info.end)) {
      const days = Number(toBig(info.end) - now) / 86400;
      chips.push(days >= 1 ? `closes in ${days.toFixed(1)} days` : `closes in ${Math.round(Number(toBig(info.end) - now))} s`);
    }
    $('r-params').innerHTML = chips.map((c) => `<span class="chip">${esc(c)}</span>`).join('');

    // Projects
    const rows = live.projects.map((p) => {
      const pid = Number(p.id);
      const row = previewByPid.get(pid) || {};
      const matching = toBig(row.matching ?? p.matching ?? 0);
      return { p, pid, matching };
    });
    const maxMatch = rows.reduce((m, r) => (r.matching > m ? r.matching : m), 0n);
    $('projects').innerHTML = rows.map(({ p, pid, matching }) => {
      const donated = toBig(p.donated);
      const counted = toBig(p.counted);
      const pct = maxMatch > 0n ? Number((matching * 1000n) / maxMatch) / 10 : 0;
      const flags = [];
      if (Number(p.paid_out)) flags.push('<span class="flag paid">paid out ✓</span>');
      if (matching > 0n && capBps < 10000 && matching >= capLimit) flags.push('<span class="flag cap">cap reached — excess redistributed</span>');
      if (donated > 0n && counted === 0n) flags.push('<span class="flag min">gifts below min donation — not counted</span>');
      if (!info.finalized && counted > 0n && matching === 0n && minTotal > 0n && counted < minTotal)
        flags.push('<span class="flag min">below min total — excluded from matching</span>');
      if (info.finalized && counted > 0n && matching === 0n) flags.push('<span class="flag min">no matching under the round rules</span>');
      const donorCount = Number(p.donor_count);
      const rootSum = toBig(p.root_sum);
      return `
      <div class="project">
        <div class="project-top">
          <div>
            <div class="project-name">#${pid} · ${esc(p.name)}</div>
            <div class="project-owner">owner ${esc(short(p.owner, 8))}</div>
          </div>
          <div class="project-match">${fmtXlm(matching, decimals)} XLM
            <small>${info.finalized ? 'matching (final)' : 'matching (live preview)'}</small>
          </div>
        </div>
        <div class="bar"><span style="width:${pct.toFixed(1)}%"></span></div>
        <div class="project-grid">
          <div class="pg"><div class="k">Donated</div><div class="v">${fmtXlm(donated, decimals)} XLM</div></div>
          <div class="pg"><div class="k">Counts for matching</div><div class="v">${fmtXlm(counted, decimals)} XLM</div></div>
          <div class="pg"><div class="k">Donors</div><div class="v">${donorCount}</div></div>
          <div class="pg"><div class="k">Σ √(donor total) ⟨×10⁹⟩</div><div class="v">${rootSum.toString().replace(/\B(?=(\d{3})+(?!\d))/g, ',')}</div></div>
          <div class="pg"><div class="k">${info.finalized ? 'Paid to project' : 'Total if finalized now'}</div><div class="v">${fmtXlm(donated + matching, decimals)} XLM</div></div>
        </div>
        ${flags.length ? `<div class="project-flags">${flags.join('')}</div>` : ''}
      </div>`;
    }).join('');

    const sumDonated = rows.reduce((a, r) => a + toBig(r.p.donated), 0n);
    $('r-totals').innerHTML = `
      <span>Σ donations <strong>${fmtXlm(sumDonated, decimals)} XLM</strong></span>
      <span>Σ matching ${info.finalized ? '<strong>' + fmtXlm(info.total_matched, decimals) + ' XLM</strong>' : '<strong>' + fmtXlm(totalPreviewMatch, decimals) + ' XLM</strong>'}</span>
      <span>Σ to projects <strong>${fmtXlm(sumDonated + (info.finalized ? toBig(info.total_matched) : totalPreviewMatch), decimals)} XLM</strong></span>`;
    setText('matching-source', info.finalized
      ? 'matching frozen by finalize() — read from contract storage'
      : 'matching computed live by the contract: preview_matching()');

    renderSimulator(key, info, rows);
    renderTxs(key);
  }

  function renderTxs(key) {
    const cfg = app.data.rounds[key];
    const txs = cfg.transactions || [];
    setText('tx-count', `${txs.length} transactions · all on Stellar testnet`);
    $('tx-list').innerHTML = txs.map((t, i) => `
      <div class="tx-row">
        <span class="n">${i + 1}</span>
        <span class="step">${esc(t.step || 'tx')}</span>
        <span class="ledger">ledger ${Number(t.ledger || 0).toLocaleString()}</span>
        <a href="${app.data.explorer}/tx/${t.hash}" target="_blank" rel="noopener">${short(t.hash, 6)} ↗</a>
      </div>`).join('');
  }

  // --------------------------------------------------------- simulator
  function renderSimulator(key, info, rows) {
    if (info.finalized) {
      $('sim-body').classList.add('hidden');
      $('sim-locked').classList.remove('hidden');
      return;
    }
    $('sim-body').classList.remove('hidden');
    $('sim-locked').classList.add('hidden');

    const cfg = app.data.rounds[key];
    const sel = $('sim-project');
    const prev = sel.value;
    sel.innerHTML = rows.map((r) => `<option value="${r.pid}">#${r.pid} · ${esc(r.p.name)}</option>`).join('');
    if (prev && rows.some((r) => String(r.pid) === prev)) sel.value = prev;

    const donors = [...new Set((cfg.donations || []).map((d) => d.donor))];
    $('sim-donors').innerHTML = donors.map((d) => `<option value="${d}"></option>`).join('');
    if (!$('sim-donor').value) $('sim-donor').value = donors[0] || '';

    const quick = [];
    const donorOf = (idx) => donors[idx % Math.max(donors.length, 1)] || '';
    if (key === 'sandbox' && donors.length >= 8) {
      quick.push({ label: 'Existing donor d8 adds 100 XLM to #3 Manila', pid: 3, donor: cfg.donations.find((d) => d.donorKey === 'd8')?.donor || donorOf(7), amount: '100' });
      quick.push({ label: 'Existing donor d1 adds 50 XLM to #2 Nairobi', pid: 2, donor: cfg.donations.find((d) => d.donorKey === 'd1')?.donor || donorOf(0), amount: '50' });
      quick.push({ label: 'Donor d6 gives 15 XLM to #2 Nairobi', pid: 2, donor: cfg.donations.find((d) => d.donorKey === 'd6')?.donor || donorOf(5), amount: '15' });
    } else {
      quick.push({ label: `Default donor adds 25 XLM to #${rows[0].pid}`, pid: rows[0].pid, donor: donorOf(0), amount: '25' });
    }
    $('sim-quick').innerHTML = quick.map((q, i) => `<button type="button" class="btn ghost small" data-q="${i}">${esc(q.label)}</button>`).join('');
    $('sim-quick').querySelectorAll('button').forEach((btn) => {
      btn.addEventListener('click', () => {
        const q = quick[Number(btn.dataset.q)];
        sel.value = String(q.pid);
        $('sim-donor').value = q.donor;
        $('sim-amount').value = q.amount;
        runSimulation();
      });
    });
  }

  async function runSimulation() {
    const key = app.roundKey;
    const cfg = app.data.rounds[key];
    const live = app.live[key];
    if (!live) return;
    const out = $('sim-result');
    const btn = $('btn-simulate');
    const pid = Number($('sim-project').value);
    const donor = $('sim-donor').value.trim();
    const amountStroops = xlmToStroops($('sim-amount').value);
    out.classList.remove('hidden');
    if (!/^G[A-Z2-7]{55}$/.test(donor)) {
      out.innerHTML = `<div class="err">Enter a valid Stellar public key (G…, 56 characters).</div>`;
      return;
    }
    if (amountStroops === null || amountStroops <= 0n) {
      out.innerHTML = `<div class="err">Enter a positive XLM amount (max 7 decimals).</div>`;
      return;
    }
    btn.disabled = true;
    out.innerHTML = `<div class="muted">Asking the contract… simulate_donation(#${pid}, ${esc(short(donor, 6))}, +${fmtXlm(amountStroops)} XLM)</div>`;
    try {
      const sim = await rpcView(cfg.contractId, 'simulate_donation', [
        S.nativeToScVal(pid, { type: 'u32' }),
        S.nativeToScVal(donor, { type: 'address' }),
        S.nativeToScVal(amountStroops, { type: 'i128' }),
      ]);
      const current = new Map(live.preview.map((r) => [Number(r.project_id), toBig(r.matching)]));
      const decimals = Number(live.info.token_decimals || 7);
      const rows = sim.map((r) => {
        const id = Number(r.project_id);
        const before = current.get(id) ?? 0n;
        const after = toBig(r.matching);
        const delta = after - before;
        const dcls = delta > 0n ? 'delta-up' : delta < 0n ? 'delta-down' : 'delta-zero';
        const ds = delta > 0n ? `+${fmtXlm(delta, decimals)}` : delta < 0n ? `−${fmtXlm(-delta, decimals)}` : '0';
        return `<tr>
          <td>#${id} ${esc(live.projects.find((p) => Number(p.id) === id)?.name || '')}</td>
          <td>${fmtXlm(before, decimals)}</td>
          <td>${fmtXlm(after, decimals)}</td>
          <td class="${dcls}">${ds}</td>
        </tr>`;
      }).join('');
      const totalAfter = sim.reduce((a, r) => a + toBig(r.matching), 0n);
      out.innerHTML = `
        <h4>Contract answer — if this donation were made before the round closed</h4>
        <table>
          <thead><tr><th>Project</th><th>Matching now (XLM)</th><th>Matching after (XLM)</th><th>Change</th></tr></thead>
          <tbody>${rows}</tbody>
        </table>
        <p class="muted" style="margin:10px 0 0;font-size:13px">
          Simulated matching total: <strong>${fmtXlm(totalAfter, decimals)} XLM</strong> of a ${fmtXlm(live.info.matching_pool, decimals)} XLM pool.
          This is a read-only simulation (no state change, nothing signed) computed by the deployed contract.
        </p>`;
    } catch (e) {
      out.innerHTML = `<div class="err">Contract rejected the simulation: ${esc(String(e.message || e).slice(0, 300))}</div>`;
    } finally {
      btn.disabled = false;
    }
  }

  // --------------------------------------------------------------- tabs
  async function showRound(key) {
    app.roundKey = key;
    document.querySelectorAll('.tab').forEach((t) => t.classList.toggle('active', t.dataset.round === key));
    $('loading').classList.remove('hidden');
    $('round-body').classList.add('hidden');
    $('round-error').classList.add('hidden');
    $('sim-result').classList.add('hidden');
    try {
      if (!app.server) throw new Error('RPC not initialised');
      await ensureRound(key);
      const live = app.live[key];
      if (!live) throw new Error('no live or snapshot state');
      if (!live.live) {
        $('fallback-banner').classList.remove('hidden');
      }
      renderRound(key);
      $('loading').classList.add('hidden');
    } catch (e) {
      $('loading').classList.add('hidden');
      const err = $('round-error');
      err.textContent = `Could not load round: ${e.message || e}`;
      err.classList.remove('hidden');
    }
  }

  async function refresh() {
    app.live = { sandbox: null, demo: null };
    $('btn-refresh').disabled = true;
    try {
      if (app.server) await loadNetwork();
      await showRound(app.roundKey);
    } finally {
      $('btn-refresh').disabled = false;
    }
  }

  async function init() {
    try {
      const res = await fetch(new URL('data/testnet.json', window.location.href), { cache: 'no-store' });
      if (!res.ok) throw new Error(`data/testnet.json ${res.status}`);
      app.data = await res.json();
    } catch (e) {
      $('loading').textContent = `Could not load data/testnet.json: ${e.message}`;
      return;
    }
    $('footer-data').textContent = `deployed ${tsUtc(Math.floor(new Date(app.data.generatedAt).getTime() / 1000))} · wasm ${short(app.data.wasm.sha256, 8)}`;
    try {
      app.server = new S.rpc.Server(app.data.rpcUrl);
    } catch (e) {
      app.server = null;
    }
    const ok = app.server ? await loadNetwork() : false;
    if (!ok) {
      document.querySelector('.pill.live')?.classList.add('err');
      setText('net-status', 'RPC unavailable — showing saved snapshot');
      $('fallback-banner').classList.remove('hidden');
    }
    document.querySelectorAll('.tab').forEach((t) => t.addEventListener('click', () => showRound(t.dataset.round)));
    $('btn-refresh').addEventListener('click', refresh);
    $('btn-simulate').addEventListener('click', runSimulation);
    $('btn-copy-contract').addEventListener('click', async () => {
      try {
        await navigator.clipboard.writeText(app.data.rounds[app.roundKey].contractId);
        $('btn-copy-contract').textContent = 'Copied ✓';
        setTimeout(() => ($('btn-copy-contract').textContent = 'Copy'), 1600);
      } catch (e) { /* clipboard needs https */ }
    });
    if (app.data.rounds.sandbox) await showRound('sandbox');
    else if (app.data.rounds.demo) await showRound('demo');
  }

  document.addEventListener('DOMContentLoaded', init);
})();
