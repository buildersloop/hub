// ---------------------------------------------------------------- 決裁箱（V10.1。#78）
// 持ち主が決めることを、「🏛 経営」→「🏛 全体」の上に、種類ごとにまとめる：承認待ち・計画の承認待ち・組織の変更案・CLAUDE.md の変更案・会議の「持ち主が決めること」。
// 中身とボタンは、いまの部品と IPC をそのまま使う（承認・却下・反映・印は、いまどおり人の画面の IPC だけ。MCP からはできない。不変条件 2・16）。
// AI が書いた文（承認の行・計画・案・理由・CLAUDE.md の中身・質問）は、textContent だけで入れる（innerHTML は使わない）。
const IB_KINDS = [
  ['approvals', '承認待ち', '社長が、あなたの承認を待っているもの（お金・公開・push など）。承認すると、Hub に記録し、社長は実行してよくなります。'],
  ['plans', '計画の承認待ち', '計画を出して、端末で答えを待っている Claude Code です。答え（進める・直してもらう）は、端末に出ている選択肢で選びます（Hub は代わりに選びません）。'],
  ['orgprop', '組織の変更案', 'AI がまとめて出した、組織の形の変更です。出しただけでは何も変わりません。中身を見て、選んだ項目だけを反映するか、却下します。'],
  ['claudemd', 'CLAUDE.md の変更案', 'AI が出した、CLAUDE.md（その場所で起動した Claude Code が最初に読む指示書）の書き換えの案です。差分を見てから、反映か却下を選びます。'],
  ['news', 'ルール 2：ニュースの案を作れなかった・途中で止まった根', '社長が「📰」の印を付けた根を完了にしたのに、Hub がマーケティング部長へのニュースの案の指示を作れなかった・作る途中で止まったものです（理由つき。Hub は作り直しません）。途中で止まった根は、指示がもう台帳にあるかもしれないので、先に台帳で同じ題の指示を探します。あれば「印を外す」だけ。無いときや、作れなかった根は、理由を直してから、社長に新しい指示を頼むか、「印を外す」で、ここから消します。'],
  ['asks', '会議の「持ち主が決めること」', '経営会議で、社長があなたに聞いたことです。印（対応した・見送る）は、社長に知らせるだけで、承認ではありません。'],
  ['rules', '全社のルール（RULES.md）の変更', 'RULES.md が、あなたが確かめたあとに書き換えられました（配っているのは、確かめた版のまま）。または、Hub に控えた字が壊れて、配っていません。中身を見て、確かめ直すか、確かめた字でファイルを書き戻します。'],
  ['tasks', 'タスクの一覧が 2 つある事業', 'company/ に BACKLOG.md（前の名前）と TASK.md の両方があります。Hub と AI が読むのは TASK.md だけです。差を見て、どちらを残すかを決めてください。'],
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
    ...(warnCount ? [el('span', { className: 'ibwarn', textContent: `⚠ 見ておくもの ${warnCount} 件` })] : []));
  const d = el('details', { className: 'ibsec' + (any ? ' has' : ' zero'), open }, sum,
    el('div', { className: 'codim ibhelp', textContent: help }), ...kids);
  d.dataset.co = 'ib-' + k;
  // 人が開いた・たたんだときだけ覚える（描いたときの開き方は覚えない）
  sum.addEventListener('click', () => { ibUser[k] = !d.open; });
  return d;
}
const ibNone = () => el('div', { className: 'codim', textContent: 'いまは、ありません。' });
const ibErr = (what, e) => el('div', { className: 'cobox warn', textContent: `${what}を読めませんでした：${e}（「更新」で読み直します）` });

// ---- 承認の一覧：棚ごとに並べる。番号・棚・名指しの印は Hub が付け、要約・推し・どこへは社長（AI）が付ける（inbox.rs。付いても承認ではない）
const AP_SHELVES = [
  ['press', '押すだけ', '推しのとおりでよければ、「承認」を押すだけのものです。'],
  ['decide', '決める', '社長に聞いてから決めるものと、社長がまだ要約を付けていないものです。番号（決-数字）で、社長に聞けます。'],
  ['done', '済んだ（記録だけ）', '実行が終わったものと、あなたが「見た」を押したものです。押さなくてかまいません。'],
];
const AP_HEAD = 80;  // 要約の下に、いつも出す本文の頭の長さ
const apOpen = {};   // 棚（s:事業か全体:棚）と本文（b:番号）ごとに、人が開いた・たたんだ
// 節と印が合わない行：承認待ちの節の外（実行待ち・実行済みなど）にある [ ]
const apOdd = (x) => !x.checked && x.section !== 'pending';
// 承認の記録の無い行：記録の無い [x] と、節と印が合わない [ ]（Hub の inbox.rs の unrecorded と同じ）
const apUnrec = (x) => (x.checked ? !x.approvedInHub : apOdd(x));
// ⚠ 見ておくもの：承認の記録の無い行で、まだ「見た」を押していないもの（棚・節に関わらず数える。「あなたが決めるもの」の数には混ぜない）
const apWarn = (x) => apUnrec(x) && !x.looked;
// 事業の一覧の「承認待ち」の欄
const apCell = (b) => [b.pendingItems.length || '', b.unverifiedItems.filter(apWarn).length].map((n, i) => (i && n ? `⚠${n}` : n || '')).filter((v) => v !== '').join(' ');
// 上の「🏛 経営」のボタンの文字：決めるものの数を先に、⚠ の数を別に出す
function coBadge(v) {
  const u = Number(v.unverified) || 0;
  // 決裁箱の種類ごと（短い名前・くわしい名前・数）。0 件の種類は出さない
  const kinds = [['承認', '承認待ち', v.pending], ['計画', '計画の承認待ち', v.plans], ['組織', '組織の変更案', v.proposals], ['CLAUDE.md', 'CLAUDE.md の変更案', v.claudemd], ['ルール 2', 'ニュースの案を作れなかった・途中で止まった根', v.news], ['会議', '会議の「持ち主が決めること」', v.asks], ['RULES', '全社のルール（RULES.md）の変更', v.rules], ['一覧', 'タスクの一覧が 2 つある事業', v.tasks]]
    .filter((x) => Number(x[2]) > 0);
  const total = kinds.reduce((n, x) => n + Number(x[2]), 0);
  const parts = [...(v.globalStop ? ['⏸ 全体停止中'] : []), ...kinds.map((x) => `${x[0]} ${x[2]}`)];
  return {
    text: '🏛 経営' + (total ? ` 📥${total}` : '') + (u ? ` ⚠${u}` : '') + (parts.length ? `（${parts.join('・')}）` : ''),
    title: '経営：組織・台帳・経営会議・事業・設定と、決裁箱（あなたが決めること）'
      + (kinds.length ? `\n📥 あなたが決めるもの ${total} 件：${kinds.map((x) => `${x[1]} ${x[2]}`).join('・')}` : '\n📥 あなたが決めるもの：いまは、ありません')
      + (u ? `\n⚠ 見ておくもの ${u} 件：[x] になっているのに、画面の承認の記録が無い行です（決裁箱で中身を見て、「見た」か「承認として記録」を押すと、数から外れます）` : '') + (v.globalStop ? '\n⏸ 全体を停止しています' : ''),
    attn: total > 0 || u > 0 || !!v.globalStop,
    warn: u > 0,
  };
}
// 承認の行の文：番号・要約（無ければ本文）・推し・名指しの印。要約があるときの本文は「本文を開く」で（名指しの行は、最初から開いておく）
function apText(x, bname, showBiz) {
  const named = x.named || [];
  const date = el('span', { className: 'codim apdate', textContent: x.date || '' });
  const out = [el('div', { className: 'aphead' },
    x.no ? el('span', { className: 'apno', textContent: x.no, title: 'Hub が付けた番号です（全事業で 1 つの連番。文が変わると、新しい番号になります）' }) : '',
    showBiz ? el('span', { className: 'cotag', textContent: bname }) : '',
    el('span', { className: 'apmain' + (x.summary ? ' apsum' : ''), textContent: x.summary || x.text }), date)];
  const sub = [];
  if (x.pick) sub.push(el('span', { className: 'appick', textContent: `推し：${x.pick}` }));
  if (x.to) sub.push(el('span', { className: 'apto', textContent: `どこへ：${x.to}（社長が本文から選んだ）`, title: '社長（AI）が、本文の中から選んだ宛先です。本文と合っているかを確かめてください' }));
  // 会話で打つ形（toForm）は、会話での承認が効くあいだだけ、Hub が付ける
  if (x.to && x.toForm && x.no) sub.push(el('span', { className: 'codim', textContent: `会話では「${x.no} 承認 ${x.toForm}」`, title: '社長の入力欄に、自分でこの 1 行を打って Enter を押しても、承認できます（会話での承認が「入」のあいだだけ）' }));
  if (named.length) sub.push(el('span', { className: 'apflag', textContent: `⚑ 名指し：${named.join('・')}`, title: 'お金・公開・削除などに関わる行です。本文を読んでから決めてください（印は Hub が付けます。AI は外せません）' }));
  if (x.summary || x.pick || x.to) sub.push(el('span', { className: 'codim', textContent: '社長の要約（AI の文）' }));
  if (sub.length) out.push(el('div', { className: 'apsub' }, ...sub));
  if (x.summary) {
    const k = 'b:' + (x.no || x.key);
    // 要約と本文の食い違いに気づけるように、本文の頭は、たたんだままでも薄く出す
    const t = String(x.text || ''), head = [...t].slice(0, AP_HEAD).join('');
    const sum = el('summary', {}, el('span', { textContent: '本文' }), el('span', { className: 'apheadline', textContent: `：${head}${head.length < t.length ? '…' : ''}` }));
    const d = el('details', { className: 'apbody', open: k in apOpen ? apOpen[k] : named.length > 0 }, sum, el('div', { textContent: x.text }));
    sum.addEventListener('click', () => { apOpen[k] = !d.open; });
    out.push(d);
  }
  return out;
}
// 確かめの画面に出す文（要約ではなく、本文を出す）
const apAsk = (x) => `${x.no ? x.no + '　' : ''}${x.text}${(x.named || []).length ? `\n\n⚑ 名指し：${x.named.join('・')}${x.to ? `\nどこへ：${x.to}` : ''}` : ''}`;
// 棚ごとの節。list：{ b: 事業, x: 行, unv: 承認の記録の無い行 }。done：記録のある実行済みの数
// 見出しの件数：押すだけ・決める は、あなたが決めるものだけ。⚠（見ておくもの）は、別の数で出す
function apShelves(list, done, showBiz) {
  const row = (r) => (r.unv ? unverifiedRow : approvalRow)(r.b.id, r.b.name, r.x, showBiz);
  return AP_SHELVES.map(([k, label, help]) => {
    const rows = list.filter((r) => (r.x.shelf || 'decide') === k);
    const past = k === 'done';
    const extra = past ? Number(done) || 0 : 0;
    if (!rows.length && !extra) return null;
    const key = `s:${showBiz ? 'all' : 'biz'}:${k}`;
    const warn = rows.filter((r) => r.unv && !r.x.looked).length;
    const n = past ? rows.length + extra : rows.filter((r) => !r.unv).length;
    const sum = el('summary', {}, el('span', { className: 'apsname', textContent: label }), el('span', { className: 'ibn' + (past || !n ? ' zero' : ''), textContent: `${n} 件` }),
      ...(warn ? [el('span', { className: 'ibwarn', textContent: `⚠ 見ておくもの ${warn} 件` })] : []),
      ...(past ? [el('span', { className: 'codim', textContent: '押さなくてよい' })] : []));
    const d = el('details', { className: 'apshelf', open: key in apOpen ? apOpen[key] : !past }, sum,
      el('div', { className: 'codim aphelp', textContent: help }),
      ...rows.filter((r) => !r.unv || r.x.looked).map(row),
      ...(warn ? [el('div', { className: 'apwarnhead', textContent: `⚠ 見ておくもの ${warn} 件：承認の記録の無い行` }), ...[[UNV_WHY, (r) => !apOdd(r.x)], [ODD_WHY, (r) => apOdd(r.x)]].filter(([, f]) => rows.some((r) => r.unv && !r.x.looked && f(r))).map(([t]) => el('div', { className: 'codim aphelp', textContent: t }))] : []),
      ...rows.filter((r) => r.unv && !r.x.looked).map(row),
      ...(extra ? [el('div', { className: 'codim aphelp', textContent: `承認の記録がある実行済みは ${extra} 件です（中身は、事業の画面にあります）。` })] : []));
    d.dataset.shelf = k;
    sum.addEventListener('click', () => { apOpen[key] = !d.open; });
    return d;
  }).filter(Boolean);
}

// あなたが承認して、まだ実行済みに移っていないもの（取り消しは、ここから）
function apDone(list) {
  const key = 's:all:ok';
  const sum = el('summary', {}, el('span', { className: 'apsname', textContent: '承認したもの（実行待ち）' }), el('span', { className: 'ibn zero', textContent: `${list.length} 件` }));
  const d = el('details', { className: 'apshelf', open: !!apOpen[key] }, sum, el('div', { className: 'codim aphelp', textContent: 'あなたが承認して、まだ実行済みに移っていないものです。実行される前なら、取り消せます（14 日たつと、承認は効かなくなります）。' }),
    ...list.map((r) => approvedRow(r.b.id, r.b.name, r.x, true)));
  d.dataset.shelf = 'ok';
  sum.addEventListener('click', () => { apOpen[key] = !d.open; });
  return d;
}

// 会話での承認の「入・切」（はじめは「切」。切り替えられるのは、この画面だけ）
function chatSwitch(c, stop) {
  if (!c) return [];
  const set = async (on) => {
    const r = await window.hub.invoke('company:chatApprove', on);
    if (!r.ok) { toast(r.error); return; }
    toast(`会話での承認を「${on ? '入' : '切'}」にしました`);
    openCompany('all');
  };
  const ask = chatAsk(c);
  const btn = c.on
    ? el('button', { textContent: '「切」にする', title: '社長の入力欄に打った「決-12 承認」を、使わないようにします', onclick: () => set(false) })
    : el('button', { textContent: '「入」にする…', disabled: !c.ready, title: c.ready ? '社長の入力欄に自分で打った「決-12 承認」を、承認として使えるようにします' : '組織のルールに、会話での承認の文がありません', onclick: () => { if (confirm(ask)) set(true); } });
  const row = el('div', { className: 'corow chatsw' }, el('span', { textContent: `💬 会話での承認：${c.on ? (stop ? '入（全体の停止中は効きません）' : '入') : '切'}` }), btn,
    el('span', { className: 'codim', textContent: c.on ? '社長の入力欄に、自分で「決-12 承認」と打って Enter を押すと、承認できます（⚑ 名指しの行は、その行の「会話では」に出ている形のまま）。' : '承認は、この画面のボタンだけです。' }));
  row.dataset.chat = c.on ? 'on' : 'off';
  return [row,
    ...(c.warn ? [el('div', { className: 'cobox warn', textContent: `⚠ ${c.warn}` })] : []),
    ...(!c.on && !c.ready ? [el('details', {}, el('summary', { className: 'codim', textContent: '「入」にするには、組織のルールの文を差し替えます' }), el('div', { className: 'codim', textContent: '左の「📜 組織のルール」で、経営の承認の文を、次の文に替えて保存すると、押せるようになります。' }), el('div', { className: 'cobox', textContent: c.rule }), el('button', { textContent: 'この文をコピー', onclick: () => copyText(c.rule) }))] : [])];
}
const chatAsk = (c) => `会話での承認を「入」にしますか？\n\nいまの組織のルールに、次の文があります：\n「${c.rule}」\n\n・社長の入力欄に、自分で打った「決-12 承認」（却下・取り消し も）が、この画面のボタンと同じに効きます。\n・入にしても、いまある承認は変わりません。\n・動いている社長に渡した役の文は、次に起動（再開）したときに変わります。\n・いつでも「切」に戻せます。`;
// ルール 2 のニュースの案の指示が無い根の見出し（Hub の newsStopped で分ける。台帳の画面〔renderer.js〕も使う）。
// 「先に台帳を見る」は、作っている途中で止まった根（sending。作られたかもしれない）だけ。作る前に止まった根（wait）は、指示が作られていない
function newsHead(o, ledger) {
  if (o.newsStopped === 'sending') return ledger ? 'ルール 2：途中で止まった' : '途中で止まった（先に台帳を見る）';
  if (o.newsStopped === 'wait') return ledger ? 'ルール 2：作る前に止まった' : '作る前に止まった（指示は作られていない）';
  return ledger ? 'ルール 2 の指示を作れなかった' : '作れなかった理由';
}

// 決裁箱：「🏛 全体」の上に置く箱
async function coInbox(ov) {
  const live = ov.businesses;
  const [pl, cl, mr, op, orr] = await Promise.all([
    window.hub.invoke('company:plans', null),
    window.hub.invoke('business:pendingList'),
    window.hub.invoke('org:meetings', { limit: 10 }),
    typeof orgPropInbox === 'function' ? orgPropInbox() : { count: 0, nodes: [] },
    window.hub.invoke('org:orders', { newsStuck: true, limit: 300 }),   // ルール 2 の作れなかった根だけ（Hub の側で絞る。印の数と同じ判定）
  ]);
  const secs = {};
  // 1. 承認待ち（全事業。事業の画面の承認待ちと同じ行・同じボタン）を、棚ごとに。画面の承認の記録が無い行も、棚に入れる（⚠ の数は、決めるものの数と分ける）
  const pend = live.flatMap((b) => (b.pendingItems || []).map((x) => ({ b, x })));
  const unv = live.flatMap((b) => (b.unverifiedItems || []).map((x) => ({ b, x, unv: true })));
  const bad = live.filter((b) => b.error);
  const okd = live.flatMap((b) => (b.approvedItems || []).map((x) => ({ b, x })));
  secs.approvals = { count: pend.length, warn: unv.filter((r) => apWarn(r.x)).length, kids: [
    ...(bad.length ? [el('div', { className: 'cobox warn', textContent: `読めない事業があります：${bad.map((b) => b.name).join('、')}（その事業の承認待ちは、ここに出ていません）` })] : []),
    ...(pend.length ? [] : [ibNone()]),
    ...apShelves([...pend, ...unv], live.reduce((n, b) => n + (Number(b.doneCount) || 0), 0), true),
    ...(okd.length ? [apDone(okd)] : [])] };
  // 2. 計画の承認待ち（全事業）
  secs.plans = pl.ok ? { count: pl.value.length, kids: pl.value.length ? pl.value.map((p) => planBox(p, true)) : [ibNone()] } : { count: null, kids: [ibErr('計画の承認待ち', pl.error)] };
  // 3. 組織の変更案（orgprop.js）
  secs.orgprop = op.error ? { count: null, kids: [ibErr('組織の変更案', op.error)] } : { count: op.count, kids: op.nodes.length ? op.nodes : [ibNone()], keepOpen: !!op.keepOpen };
  // 4. CLAUDE.md の変更案（全事業）
  secs.claudemd = cl.ok ? { count: cl.value.length, kids: cl.value.length ? cl.value.map((p) => claudePendRow(p)) : [ibNone()] } : { count: null, kids: [ibErr('CLAUDE.md の変更案', cl.error)] };
  // 5. ルール 2 のニュースの案を作れなかった根（台帳の画面の口。理由は Hub の字）
  if (orr.ok) {
    const bad = ((orr.value && orr.value.orders) || []).filter((o) => o.kind === 'root' && o.news && o.newsError && !o.newsOrder);
    secs.news = { count: bad.length, kids: bad.length ? bad.map((o) => el('div', { className: 'cobox warn' },
      el('div', { className: 'corow' }, el('b', { textContent: `#${o.id}` }), el('span', { textContent: o.title }), el('span', { className: 'codim', textContent: `（${o.businessName || o.business}・${o.newsLabel}）` })),
      el('div', { textContent: `${newsHead(o)}：${o.newsError}` }),
      el('div', { className: 'corow' }, el('span', { className: 'grow' }), el('button', { textContent: '印を外す', onclick: async () => {
        if (!confirm(`台帳 #${o.id} のルール 2 の印を外しますか？（ここから消えます。ニュースの案が要るときは、社長に新しい指示を頼んでください）`)) return;
        const r = await window.hub.invoke('org:orderNews', o.id, '');
        if (!r.ok) return toast(r.error);
        ibRefresh('news');
      } })))) : [ibNone()] };
  } else secs.news = { count: null, kids: [ibErr('ルール 2 の根', orr.error)] };
  // 6. 会議の「持ち主が決めること」（印の無いもの。経営会議のタブと同じ行・同じ IPC）
  if (mr.ok) {
    const L = mr.value;
    const asks = (L.openAsks || []).map((x) => askRow({ id: x.id, no: x.no }, { idx: x.idx, text: x.text, mark: '' }, () => ibRefresh('asks')));
    const askOpen = Number(L.askOpen) || 0;
    secs.asks = { count: askOpen, kids: [
      ...(askOpen > asks.length ? [el('div', { className: 'cobox warn', textContent: `ほかに ${askOpen - asks.length} 件、本文をいま読めない会議があります（少し待ってから、開き直してください）。` })] : []),
      ...(asks.length ? asks : askOpen ? [] : [ibNone()]),
      el('div', { className: 'codim', textContent: '印を付けたもの・会議の中身・日報は、下の「経営会議」のタブにあります。' })] };
  } else secs.asks = { count: null, kids: [ibErr('会議の「持ち主が決めること」', mr.error)] };

  // 6. 全社のルール（RULES.md）が、確かめたあとに変わった（全社の事業の画面と同じ部品。crules.rs）
  if ((ov.rulesVerified === false || ov.rulesBroken) && ov.hq) {
    const rg = await window.hub.invoke('company:get', ov.hq);
    secs.rules = rg.ok ? { count: 1, kids: coRulesBox(rg.value, () => ibRefresh('rules')) } : { count: null, kids: [ibErr('全社のルール（RULES.md）', rg.error)] };
  } else secs.rules = { count: 0, kids: [ibNone()] };
  // 7. タスクの一覧が 2 つある事業（tasklist.js）
  secs.tasks = await taskBothInbox(live);

  const total = IB_KINDS.reduce((n, [k]) => n + (secs[k].count || 0), 0);
  const box = el('div', { className: 'cobox ibox' + (total || secs.approvals.warn ? ' warn' : '') });
  box.dataset.co = 'inbox';
  box.append(el('div', { className: 'corow' }, el('b', { textContent: total ? `📥 決裁箱：あなたが決めること ${total} 件` : '📥 決裁箱：いま、あなたが決めることはありません' }),
    ...(secs.approvals.warn ? [el('b', { className: 'ibwarnbig', textContent: `⚠ 見ておくもの ${secs.approvals.warn} 件`, title: '[x] になっているのに、あなたの承認の記録が無い行です。中身を見て、「見た」か「承認として記録」を押すと、数から外れます' })] : []),
    el('span', { className: 'codim', textContent: '承認・反映・却下・印は、あなただけが押せます（AI からはできません）。' })),
    ...chatSwitch(ov.chatApproveInfo, ov.globalStop),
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

// 消える行を、差分より先に並べる（決まりの行が、気づかれずに消えないように）。変わった行は、前の形がここに出る
function goneBox(gone, title) {
  if (!gone.length) return el('div', { className: 'codim ibcount', textContent: `${title}：ありません` });
  return el('div', { className: 'cobox warn ibgone' }, el('b', { textContent: `⚠ ${title} ${gone.length} 行（先に見てください。書き直した行は、前の形がここに出ます）` }),
    el('pre', { className: 'ibdiffpre' }, ...gone.map((s) => el('div', { className: 'ddel', textContent: `- ${s}` }))));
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
        goneBox(goneLines(cur.currentShown, cur.contentShown), '消える行'),
        el('pre', { className: 'ibdiffpre' }, ...lines.map((l) => el('div', { className: l.t === '+' ? 'dadd' : l.t === '-' ? 'ddel' : 'dsame', textContent: `${l.t} ${l.s}` }))));
    } else {
      // 差分を出せないほど大きい：差分の代わりに、案の全文（反映すると、このとおりになる）を出す。全文を出すまでは、反映を押せない
      const n = (t) => String(t || '').split('\n').length;
      diffBox.replaceChildren(
        el('div', { className: 'cobox warn ibcount', textContent: `差分を出せません（全文を表示）　${head}行が多いため、差分を出せません。下は、案の全文（${n(cur.contentShown)} 行。反映すると、ファイルはこのとおりになります）です。いまのファイルは ${cur.current ? n(cur.currentShown) + ' 行' : 'ありません'}。` }),
        ...where, ...(cur.invisible ? [markNote('この案の中身')] : []),
        goneBox(goneLines(cur.currentShown, cur.contentShown), '消える行'),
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
