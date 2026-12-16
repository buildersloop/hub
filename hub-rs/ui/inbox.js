// ---------------------------------------------------------------- 決裁箱（V10.1。#78）
// 持ち主が決めることを、「🏛 経営」→「🏛 全体」の上に、種類ごとにまとめる：承認待ち・計画の承認待ち・組織の変更案・CLAUDE.md の変更案・会議の「持ち主が決めること」。
// 中身とボタンは、いまの部品と IPC をそのまま使う（承認・却下・反映・印は、いまどおり人の画面の IPC だけ。MCP からはできない。不変条件 2・16）。
// AI が書いた文（承認の行・計画・案・理由・CLAUDE.md の中身・質問）は、textContent だけで入れる（innerHTML は使わない）。
const IB_KINDS = [
  ['approvals', '承認待ち', '社長が、あなたの承認を待っているもの（お金・公開・push など）。承認すると、Hub に記録し、社長は実行してよくなります。'],
  ['plans', '計画の承認待ち', '計画を出して、端末で答えを待っている Claude Code です。答え（進める・直してもらう）は、端末に出ている選択肢で選びます（Hub は代わりに選びません）。'],
  ['orgprop', '組織の変更案', 'AI がまとめて出した、組織の形の変更です。出しただけでは何も変わりません。中身を見て、選んだ項目だけを反映するか、却下します。'],
  ['claudemd', 'CLAUDE.md の変更案', 'AI が出した、CLAUDE.md（その場所で起動した Claude Code が最初に読む指示書）の書き換えの案です。差分を見てから、反映か却下を選びます。'],
  ['asks', '会議の「持ち主が決めること」', '経営会議で、社長があなたに聞いたことです。印（対応した・見送る）は、社長に知らせるだけで、承認ではありません。'],
];
const ibUser = {};   // 種類ごとに、人が開いた（true）・たたんだ（false）。開き直しても、そのまま。件数が 0 の種類は、人が開いたとき・直前の操作の結果を見せるときだけ開く
const ibSeen = {};   // CLAUDE.md の変更案ごとに、差分を出したか（差分を見るまでは、反映を押せない）

// 決裁箱の 1 つの種類（たためる節。見出しに件数）
function ibSection(k, label, help, count, kids, warnCount, keepOpen) {
  const any = (count || 0) + (warnCount || 0) > 0;   // 記録の無い [x]（⚠）だけでも開く
  // 0 件でも開く：人が開いた（ibUser が true）・直前の操作の結果を見せる（keepOpen。組織の変更案をすべて反映したあと など）
  const open = ibUser[k] === true || ((any || keepOpen) && ibUser[k] !== false);
  const sum = el('summary', {}, el('span', { className: 'ibname', textContent: label }),
    el('span', { className: 'ibn' + (count ? '' : ' zero'), textContent: count === null ? '?' : `${count} 件` }),
    ...(warnCount ? [el('span', { className: 'ibwarn', textContent: `⚠ ${warnCount}` })] : []));
  const d = el('details', { className: 'ibsec' + (any ? ' has' : ' zero'), open }, sum,
    el('div', { className: 'codim ibhelp', textContent: help }), ...kids);
  d.dataset.co = 'ib-' + k;
  // 人が開いた・たたんだときだけ覚える（描いたときの開き方は覚えない）
  sum.addEventListener('click', () => { ibUser[k] = !d.open; });
  return d;
}
const ibNone = () => el('div', { className: 'codim', textContent: 'いまは、ありません。' });
const ibErr = (what, e) => el('div', { className: 'cobox warn', textContent: `${what}を読めませんでした：${e}（「更新」で読み直します）` });

// 決裁箱：「🏛 全体」の上に置く箱
async function coInbox(ov) {
  const live = ov.businesses;
  const [pl, cl, mr, op] = await Promise.all([
    window.hub.invoke('company:plans', null),
    window.hub.invoke('business:pendingList'),
    window.hub.invoke('org:meetings', { limit: 10 }),
    typeof orgPropInbox === 'function' ? orgPropInbox() : { count: 0, nodes: [] },
  ]);
  const secs = {};
  // 1. 承認待ち（全事業。事業の画面の承認待ちと同じ行・同じボタン）。画面の承認の記録が無い [x] も、ここに出す
  const pend = live.flatMap((b) => (b.pendingItems || []).map((x) => approvalRow(b.id, b.name, x, true)));
  const unv = live.flatMap((b) => (b.unverifiedItems || []).map((x) => unverifiedRow(b.id, b.name, x, true)));
  const bad = live.filter((b) => b.error);
  secs.approvals = { count: pend.length, warn: unv.length, kids: [
    ...(bad.length ? [el('div', { className: 'cobox warn', textContent: `読めない事業があります：${bad.map((b) => b.name).join('、')}（その事業の承認待ちは、ここに出ていません）` })] : []),
    ...(pend.length ? pend : [ibNone()]),
    ...(unv.length ? [coH(`⚠ 画面の承認の記録が無い [x]（${unv.length} 件）`), ...unv] : [])] };
  // 2. 計画の承認待ち（全事業）
  secs.plans = pl.ok ? { count: pl.value.length, kids: pl.value.length ? pl.value.map((p) => planBox(p, true)) : [ibNone()] } : { count: null, kids: [ibErr('計画の承認待ち', pl.error)] };
  // 3. 組織の変更案（orgprop.js）
  secs.orgprop = op.error ? { count: null, kids: [ibErr('組織の変更案', op.error)] } : { count: op.count, kids: op.nodes.length ? op.nodes : [ibNone()], keepOpen: !!op.keepOpen };
  // 4. CLAUDE.md の変更案（全事業）
  secs.claudemd = cl.ok ? { count: cl.value.length, kids: cl.value.length ? cl.value.map((p) => claudePendRow(p)) : [ibNone()] } : { count: null, kids: [ibErr('CLAUDE.md の変更案', cl.error)] };
  // 5. 会議の「持ち主が決めること」（印の無いもの。経営会議のタブと同じ行・同じ IPC）
  if (mr.ok) {
    const L = mr.value;
    const asks = (L.openAsks || []).map((x) => askRow({ id: x.id, no: x.no }, { idx: x.idx, text: x.text, mark: '' }, () => ibRefresh('asks')));
    const askOpen = Number(L.askOpen) || 0;
    secs.asks = { count: askOpen, kids: [
      ...(askOpen > asks.length ? [el('div', { className: 'cobox warn', textContent: `ほかに ${askOpen - asks.length} 件、本文をいま読めない会議があります（少し待ってから、開き直してください）。` })] : []),
      ...(asks.length ? asks : askOpen ? [] : [ibNone()]),
      el('div', { className: 'codim', textContent: '印を付けたもの・会議の中身・日報は、下の「経営会議」のタブにあります。' })] };
  } else secs.asks = { count: null, kids: [ibErr('会議の「持ち主が決めること」', mr.error)] };

  const total = IB_KINDS.reduce((n, [k]) => n + (secs[k].count || 0), 0);
  const box = el('div', { className: 'cobox ibox' + (total ? ' warn' : '') });
  box.dataset.co = 'inbox';
  box.append(el('div', { className: 'corow' }, el('b', { textContent: total ? `📥 決裁箱：あなたが決めること ${total} 件` : '📥 決裁箱：いま、あなたが決めることはありません' }),
    el('span', { className: 'codim', textContent: '承認・反映・却下・印は、あなただけが押せます（AI からはできません）。' })),
    ...IB_KINDS.map(([k, label, help]) => ibSection(k, label, help, secs[k].count, secs[k].kids, secs[k].warn, secs[k].keepOpen)));
  // 「🏛 経営」のボタンの数も、いま読んだ数にそろえる（経営の画面を開くと、Hub は上の数の覚えを捨てる）
  refreshCompanyBadge();
  return box;
}
// 決裁箱の中で操作したあと：同じ種類の節を見せて、経営の画面を開き直す
function ibRefresh(k) {
  coFocus = 'ib-' + k;
  refreshCompanyBadge();
  openCompany('all');
}

// CLAUDE.md の変更案の 1 件：差分を見る → 反映する（差分〔出せないときは案の全文〕を出しているあいだだけ押せる）・却下
function claudePendRow(p) {
  const seen = ibSeen[p.id];
  const box = el('div', { className: 'cobox ibmd' + (p.invisible || p.fileInvisible ? ' warn' : '') });
  box.dataset.pend = p.id;
  const diffBox = el('div', { className: 'ibdiff hidden' });
  const show = el('button', { textContent: seen ? '差分を閉じる' : '差分を見る' });
  const ok = el('button', { className: 'on', textContent: '反映する…', disabled: true, title: '差分（出せないときは案の全文）を出しているあいだだけ押せます' });
  let cur = null;   // 読んだ差分（反映の確かめに使う）
  const load = async () => {
    show.disabled = true;
    ok.disabled = true;
    const r = await window.hub.invoke('business:pendingGet', p.id);
    show.disabled = false;
    if (!r.ok) { toast(r.error); return; }
    cur = r.value;
    const lines = lineDiff(cur.currentShown, cur.contentShown);
    const head = cur.current ? '' : '（いまは、ファイルがありません。反映すると作ります）　';
    const where = cur.fileInvisible ? [markNote('ファイルの場所')] : [];
    if (lines) {
      const add = lines.filter((l) => l.t === '+').length, del = lines.filter((l) => l.t === '-').length;
      diffBox.replaceChildren(
        el('div', { className: 'codim ibcount', textContent: `${head}足す行 ${add}・消す行 ${del}　緑が足す行、赤が消す行です。` }),
        ...where, ...(cur.invisible ? [markNote('この案の中身')] : []),
        el('pre', { className: 'ibdiffpre' }, ...lines.map((l) => el('div', { className: l.t === '+' ? 'dadd' : l.t === '-' ? 'ddel' : 'dsame', textContent: `${l.t} ${l.s}` }))));
    } else {
      // 差分を出せないほど大きい：差分の代わりに、案の全文（反映すると、このとおりになる）を出す。全文を出すまでは、反映を押せない
      const n = (t) => String(t || '').split('\n').length;
      diffBox.replaceChildren(
        el('div', { className: 'cobox warn ibcount', textContent: `差分を出せません（全文を表示）　${head}行が多いため、差分を出せません。下は、案の全文（${n(cur.contentShown)} 行。反映すると、ファイルはこのとおりになります）です。いまのファイルは ${cur.current ? n(cur.currentShown) + ' 行' : 'ありません'}。` }),
        ...where, ...(cur.invisible ? [markNote('この案の中身')] : []),
        el('pre', { className: 'ibdiffpre ibfull' }, ...String(cur.contentShown || '').split('\n').map((s) => el('div', { className: 'dsame', textContent: s }))));
    }
    diffBox.classList.remove('hidden');
    ibSeen[p.id] = true;
    ok.disabled = false;
    show.textContent = '差分を閉じる';
  };
  show.onclick = () => {
    // 閉じたら、反映も押せなくする（見ているあいだだけ押せる）
    if (!diffBox.classList.contains('hidden')) { diffBox.classList.add('hidden'); show.textContent = '差分を見る'; ibSeen[p.id] = false; ok.disabled = true; return; }
    load();
  };
  ok.onclick = async () => {
    if (!cur || diffBox.classList.contains('hidden')) return toast('先に、差分を見てください');
    const warn = (cur.invisible ? `\n\n⚠ この案には、見えない文字（${INV_MARK} の所）があります。見た目と中身が違うおそれがあります。` : '')
      + (cur.fileInvisible ? `\n\n⚠ ファイルの場所に、見えない文字（${INV_MARK} の所）があります。思っている場所と違うおそれがあります。` : '');
    if (!confirm(`この変更案を、CLAUDE.md に書き込みます（${p.businessName}）。\n${cur.fileShown || p.file || ''}\n\n以後、その場所で起動する Claude Code が、これを読みます。元の内容は、バックアップに残ります。差分を確かめましたか？${warn}`)) return;
    ok.disabled = true;
    const r = await window.hub.invoke('business:pendingApply', p.id);
    if (!r.ok) { ok.disabled = false; return toast(r.error); }
    delete ibSeen[p.id];
    toast(r.value && r.value.backup ? '反映しました（バックアップ済み）' : '反映しました（新しく作りました）');
    ibRefresh('claudemd');
  };
  const no = el('button', { textContent: '却下', onclick: async () => {
    if (!confirm(`この変更案を却下します（${p.businessName}）。CLAUDE.md は変わりません。よいですか？`)) return;
    const r = await window.hub.invoke('business:pendingReject', p.id);
    if (!r.ok) return toast(r.error);
    delete ibSeen[p.id];
    toast('却下しました');
    ibRefresh('claudemd');
  } });
  box.append(
    el('div', { className: 'corow' }, el('span', { className: 'cotag', textContent: p.businessName + (p.archived ? '（片付け済み）' : '') }),
      el('b', { textContent: `🤖 ${p.by === 'agent' ? 'AI' : p.by === 'human' ? '人' : p.by} の変更案` }),
      el('span', { className: 'codim', textContent: `${fmtTime(p.at)}・案は ${p.lines} 行` }), el('span', { className: 'grow' }), show, ok, no),
    el('div', { className: 'codim ibpath', textContent: p.file || '', title: p.file || '' }),
    el('div', { className: 'ibreason', textContent: '理由：' + (p.reason || '（なし）') }),
    ...(p.invisible ? [el('div', { className: 'costop', textContent: `⚠ この案には、見えない文字（幅のない文字・文字の向きの制御）があります。差分では ${INV_MARK} で見せます。見た目と中身が違うおそれがあります。` })] : []),
    ...(p.fileInvisible ? [markNote('ファイルの場所')] : []),
    ...(hasMark(p.reason) ? [markNote('理由')] : []),
    diffBox);
  if (seen) load();
  return box;
}
