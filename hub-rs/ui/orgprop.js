// ---------------------------------------------------------------- 組織の変更案（V10.1。#77。docs/v10-1-orgprop.md）
// AI が MCP の org_propose でまとめて出した案を、持ち主が「🏛 経営」→「🏛 全体」の決裁箱（inbox.js）で見て、選んだ項目だけを反映する・却下する。
// 反映・却下は、人の画面の IPC（org:proposalApply・org:proposalReject）だけ。AI からはできない（不変条件 16 の例外 ④）。
// 題・理由・名前・担当範囲・目標は、AI が書いた文：必ず textContent で入れる（innerHTML は使わない）。
let opOpen = '';     // 開いている案の id（全体の画面を開き直しても、開いたまま）
let opLast = null;   // 直前の反映・却下の結果 { id, r }（開き直したあとに出す）
const opPick = {};   // 案ごとに、人が選んだ・外した項目（idx → true/false。開き直しても、そのまま）
const opRead = {};   // 案ごとに、全文を開いた目標の項目（開くまでは選べない。全文を読まずに反映しない）
const OP_STATE = { pending: '待ち', partial: '一部だけ反映した', applied: '反映した', rejected: '却下', expired: '期限切れ' };
const opIsOpen = (p) => p.state === 'pending' || p.state === 'partial';
const opAt = (ms) => { if (!ms) return '—'; const d = new Date(ms); return `${d.getMonth() + 1}/${d.getDate()} ${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`; };
const opCut = (t, n) => { const s = String(t || ''); return s.length > n ? s.slice(0, n) + '…' : s; };
const opWho = (p) => `${p.byRole ? p.byRole + '「' : '「'}${p.byName}」（${p.byBusiness}）`;

function opRefresh(id) {
  opOpen = id || '';
  coFocus = 'ib-orgprop';
  refreshCompanyBadge();
  openCompany('all');
}

// 決裁箱の「組織の変更案」の中身：{ count（待ちの案の数）, nodes, error, keepOpen }。決まった案は、たたんで下に。
// keepOpen：直前の反映・却下の結果（opLast）を出している案を開いている（すべて反映して 0 件になっても、節をたたまずに結果を見せる）
async function orgPropInbox() {
  const r = await window.hub.invoke('org:proposals');
  if (!r.ok) return { count: null, nodes: [], error: r.error };
  const list = r.value.items || [];
  if (!list.length) opOpen = '';
  const open = list.filter(opIsOpen);
  const done = list.filter((p) => !opIsOpen(p));
  const nodes = [];
  for (const p of open) nodes.push(await opRow(p));
  if (done.length) {
    if (!open.length) nodes.push(el('div', { className: 'codim', textContent: 'いま待っている案は、ありません。' }));
    const sec = el('details', { className: 'opdone' }, el('summary', { textContent: `決まった案（${done.length}）` }));
    for (const p of done) sec.append(await opRow(p));
    if (done.some((p) => p.id === opOpen)) sec.open = true;
    nodes.push(sec);
  }
  const keepOpen = !!(opLast && opOpen && opLast.id === opOpen && list.some((p) => p.id === opOpen));
  return { count: open.length, nodes, keepOpen };
}

// 一覧の 1 行（押すと、その下に中身を開く）
async function opRow(p) {
  const wrap = el('div', { className: 'opwrap' });
  const detail = el('div', { className: 'opdetail' });
  const st = el('span', { className: 'opstate ' + p.state, textContent: OP_STATE[p.state] || p.state });
  const title = el('span', { className: 'optitle', textContent: `#${p.no} ${p.title}`, title: p.title });
  const meta = el('div', { className: 'codim opmeta', textContent: `出した人：${opWho(p)}・${opAt(p.at)}・項目 ${p.count}${p.applied ? `（反映 ${p.applied}）` : ''}${opIsOpen(p) ? `・期限 ${opAt(p.expiresAt)}` : p.decidedAt ? `・決まった ${opAt(p.decidedAt)}` : ''}${p.failed ? '・⚠ 失敗した項目あり' : ''}` });
  const reason = el('div', { className: 'opreason', textContent: '理由：' + opCut(p.reason, 160), title: p.reason });
  const toggle = el('button', { textContent: opOpen === p.id ? '閉じる' : '開く' });
  toggle.onclick = async () => {
    if (opOpen === p.id && detail.childElementCount) { opOpen = ''; detail.replaceChildren(); toggle.textContent = '開く'; return; }
    opOpen = p.id;
    toggle.textContent = '閉じる';
    detail.replaceChildren(el('div', { className: 'codim', textContent: '読んでいます…' }));
    detail.replaceChildren(...await opDetail(p.id));
  };
  wrap.append(el('div', { className: 'coitem' + (opIsOpen(p) ? ' warn' : '') },
    el('div', { className: 'cotext' }, el('div', { className: 'corow' }, st, title), meta, reason),
    el('div', { className: 'coacts' }, toggle)), detail);
  if (opOpen === p.id) detail.append(...await opDetail(p.id));
  return wrap;
}

// 1 件の中身：項目ごとに「いま → 案」とチェック。反映する（確かめの窓）・却下
async function opDetail(id) {
  const r = await window.hub.invoke('org:proposalGet', id);
  if (!r.ok) return [el('div', { className: 'costop', textContent: r.error })];
  const v = r.value, p = v.proposal;
  const out = [];
  if (opLast && opLast.id === id) {
    const x = opLast.r;
    out.push(el('div', { className: 'cobox ' + (x.failed ? 'warn' : 'opok'), textContent: (x.failed ? '⚠ ' : '✔ ') + x.message }));
  }
  // 反映できない案（前の版で受けた、上限を超える案・記録が合わない案）：理由を出し、反映のボタンを押せなくする（却下はできる）
  if (v.blocked) out.push(el('div', { className: 'cobox warn', textContent: '⚠ ' + v.blocked }));
  out.push(el('div', { className: 'opfull' }, el('div', { className: 'codim', textContent: '理由（AI が書いた文）' }), el('div', { className: 'opreasonfull', textContent: p.reason })));
  const boxes = [];
  const pick = opPick[id] || (opPick[id] = new Map());
  const read = opRead[id] || (opRead[id] = new Set());
  const needWarn = new Map();   // 起動の項目 → 「前の項目を外したので、止まる見込み」の印（選び方で出し入れする。画面だけ。反映のときは、いまどおり失敗にする）
  const items = v.items.map((it) => {
    const live = !it.applied && v.open;
    const isGoals = it.type === 'goals';
    // 最初から選ぶのは、止まる見込みの ⚠ が無く、目標でない項目だけ（目標は、全文を開いてから選べる）
    const dflt = live && !it.stop && !isGoals;
    const cb = el('input', { type: 'checkbox', checked: live && (pick.has(it.idx) ? pick.get(it.idx) : dflt), disabled: !live || (isGoals && !read.has(it.idx)) });
    cb.dataset.idx = it.idx;
    if (it.stop) cb.dataset.stop = '1';
    cb.addEventListener('change', () => pick.set(it.idx, cb.checked));
    if (live) boxes.push(cb);
    const res = it.result ? el('div', { className: it.result.state === 'applied' ? 'opres ok' : 'opres ng', textContent: (it.result.state === 'applied' ? '✔ 反映した：' : '✖ 失敗：') + it.result.msg + `（${opAt(it.result.at)}）` }) : '';
    let goals = '';
    if (isGoals) {
      const nextTxt = it.nextText === null || it.nextText === undefined ? '（決まった案なので、案の全文は残していません。字数とハッシュだけ）' : it.nextText;
      goals = el('details', { className: 'opgoals' }, el('summary', { textContent: live && !read.has(it.idx) ? '目標の全文（いま／案）を開く — 開くと、この項目を選べます' : '目標の全文（いま／案）' }),
        el('div', { className: 'opgoalsgrid' },
          el('div', {}, el('div', { className: 'codim', textContent: 'いま' }), el('pre', { className: 'copre', textContent: it.nowText === null || it.nowText === undefined ? '（なし）' : it.nowText })),
          el('div', {}, el('div', { className: 'codim', textContent: '案' }), el('pre', { className: 'copre', textContent: nextTxt }))));
      goals.addEventListener('toggle', () => {
        if (!goals.open || !live || read.has(it.idx)) return;
        read.add(it.idx);
        cb.disabled = false;
        goals.querySelector('summary').textContent = '目標の全文（いま／案）';
      });
    }
    // 起動の項目が頼る前の項目（needs：組ごとに、どれか 1 つを選ぶ）。外すと、反映のときに、画面で見せた人と違って止まる
    const nw = el('div', { className: 'costop hidden' });
    if (live && it.type === 'start' && (it.needs || []).length) needWarn.set(it.idx, { it, nw });
    return el('div', { className: 'opitem' + (it.applied ? ' done' : '') + (it.warn.length ? ' warn' : '') },
      el('label', { className: 'opck' }, cb),
      el('div', { className: 'cotext' },
        el('div', { className: 'corow' }, el('span', { className: 'cotag', textContent: `${it.idx + 1}. ${it.typeLabel}` }), el('b', { className: 'cobreak', textContent: it.target })),
        // 反映した項目は、「いま」が反映後の形になるので、案だけを出す
        it.applied
          ? el('div', { className: 'opchg' }, el('span', { className: 'opnow', textContent: '案：' }), el('span', { className: 'opnext', textContent: it.next }))
          : el('div', { className: 'opchg' }, el('span', { className: 'opnow', textContent: it.now }), el('span', { className: 'oparrow', textContent: '→' }), el('span', { className: 'opnext', textContent: it.next })),
        ...it.warn.map((w) => el('div', { className: 'costop', textContent: '⚠ ' + w })), nw, goals, res));
  });
  out.push(el('div', { className: 'codim', textContent: `反映の順：${v.order.join(' → ')}（同じ種類は、案の順）。途中で失敗したら、そこで止まります（反映した項目は、そのまま。直して、もう一度押せます）。` }), ...items);
  if (!v.open) {
    out.push(el('div', { className: 'codim', textContent: `この案は、${OP_STATE[p.state] || p.state}です（もう反映・却下できません）。` }));
    return out;
  }
  const count = el('span', { className: 'codim opcount' });
  const byIdx = new Map(v.items.map((it) => [it.idx, it]));
  const lim = v.limits || { total: 0, running: 0 };
  const limText = lim.total > 0 ? `${Math.max(0, lim.total - lim.running)}（動いている ${lim.running} ／ 枠 ${lim.total}。反映は人の操作なので、枠では止めません）` : `枠なし（動いている ${lim.running}）`;
  // 選んだ項目の、起動の数・新しく作るセッションの数
  const tally = () => {
    const sel = boxes.filter((b) => b.checked).map((b) => byIdx.get(Number(b.dataset.idx)));
    return { n: sel.length, starts: sel.filter((it) => it.starts).length, creates: sel.filter((it) => it.creates).length };
  };
  const checked = (i) => boxes.some((b) => b.checked && Number(b.dataset.idx) === i);
  const sync = () => {
    for (const [i, { it, nw }] of needWarn) {
      const miss = checked(i) ? it.needs.find((g) => !g.some(checked)) : null;
      nw.classList.toggle('hidden', !miss);
      if (miss) nw.textContent = `⚠ 前の項目を外したので、止まる見込み（項目 ${miss.map((x) => x + 1).join('・')} ${miss.length > 1 ? 'のどれか' : ''}も選んでください）`;
    }
    const t = tally();
    count.textContent = `選んだ項目：${t.n} / ${boxes.length}・起動 ${t.starts}・新しく作るセッション ${t.creates}・全体の枠の残り ${lim.total > 0 ? Math.max(0, lim.total - lim.running) : '枠なし'}`;
  };
  boxes.forEach((b) => b.addEventListener('change', sync));
  sync();
  const rank = (it) => v.order.indexOf(it.typeLabel);   // 確かめの窓は、反映する順に並べる
  const applyBtn = el('button', { className: 'on', textContent: '反映する…', disabled: !!v.blocked, title: v.blocked ? 'このままでは反映できません（却下して、AI に出し直してもらってください）' : '' });
  applyBtn.onclick = async () => {
    const picks = boxes.filter((b) => b.checked).map((b) => Number(b.dataset.idx));
    if (!picks.length) return toast('反映する項目を選んでください');
    const lines = v.items.filter((it) => picks.includes(it.idx)).sort((a, b) => rank(a) - rank(b) || a.idx - b.idx).map((it) => `・${it.typeLabel}　${opCut(it.target, 40)}：${opCut(it.now, 40)} → ${opCut(it.next, 60)}${it.warn.length ? '（⚠ ' + opCut(it.warn.join('／'), 60) + '）' : ''}`);
    const shown = lines.length > 25 ? [...lines.slice(0, 25), `…ほか ${lines.length - 25} 項目`] : lines;
    const t = tally();
    if (!confirm(`起動 ${t.starts} 件・新しく作るセッション ${t.creates} 件・全体の枠の残り：${limText}\n\n組織の変更案 #${p.no}「${opCut(p.title, 40)}」の、次の ${picks.length} 項目を、この順に反映します（${OP_STATE[p.state]}の案）。\n\n${shown.join('\n')}\n\n項目ごとに、いつもの画面の操作と同じ確かめをして行います。途中で失敗したら、そこで止まります。よいですか？`)) return;
    applyBtn.disabled = true;
    const x = await window.hub.invoke('org:proposalApply', id, picks, v.seen);
    applyBtn.disabled = !!v.blocked;
    if (!x.ok) { toast(x.error); return; }
    opLast = { id, r: x.value };
    toast(x.value.message);
    opRefresh(id);
  };
  const rejectBtn = el('button', { textContent: '却下' });
  rejectBtn.onclick = async () => {
    if (!confirm(`組織の変更案 #${p.no}「${opCut(p.title, 40)}」を却下します${p.applied ? '（反映した項目は、そのまま残ります）' : ''}。よいですか？`)) return;
    const x = await window.hub.invoke('org:proposalReject', id);
    if (!x.ok) { toast(x.error); return; }
    opLast = { id, r: x.value };
    toast(x.value.message);
    opRefresh(id);
  };
  out.push(el('div', { className: 'corow opbtns' },
    // 「すべて選ぶ」は、選べる項目のうち、止まる見込みの ⚠ が無いものだけ（目標は、全文を開いたあと）
    el('button', { textContent: 'すべて選ぶ', onclick: () => { boxes.forEach((b) => { if (b.disabled || b.dataset.stop) return; b.checked = true; b.dispatchEvent(new Event('change')); }); } }),
    el('button', { textContent: '選ばない', onclick: () => { boxes.forEach((b) => { b.checked = false; b.dispatchEvent(new Event('change')); }); } }),
    count, el('span', { className: 'grow' }), rejectBtn, applyBtn));
  return out;
}
