// BuildersLoop Hub — 画面
const $ = (s, el = document) => el.querySelector(s);
// 決まった長さで切る。絵文字（2 つの UTF-16 の単位でできた文字）の途中では切らない（壊れた文字を出さない）
const cutHead = (s, n) => { let t = String(s ?? '').slice(0, Math.max(0, n)); if (/[\uD800-\uDBFF]$/.test(t)) t = t.slice(0, -1); return t; };
const el = (tag, props = {}, ...kids) => { const e = Object.assign(document.createElement(tag), props); kids.flat().forEach((k) => e.append(k)); return e; };
const S = { businesses: [], sessions: [], ui: {}, tabs: [], settings: {}, audit: [], current: '' };
const terms = new Map();   // sessionId -> { term, fit, pane, body, ro }
let focusId = null;
let prevView = (() => {
  try {
    const v = localStorage.getItem('bl-prev-view');
    return v === 'grid' || v === 'tabs' ? v : 'grid';
  } catch { return 'grid'; }
})();   // オフィスに入る前の表示（並べる／タブ）
function rememberPrevView(v) {
  if (v !== 'grid' && v !== 'tabs') return;
  if (prevView === v) return;
  prevView = v;
  try { localStorage.setItem('bl-prev-view', v); } catch { /* 覚えられなくても動く */ }
}
let attachSeq = 0;   // 出力の受け取りの頼みの番号（古い頼みで、新しい頼みを打ち消さない）

async function api(ch, ...a) {
  const r = await window.hub.invoke(ch, ...a);
  if (!r.ok) { toast(r.error); throw new Error(r.error); }
  return r.value;
}
function toast(msg) { const t = $('#toast'); t.textContent = msg; t.classList.remove('hidden'); clearTimeout(toast._t); toast._t = setTimeout(() => t.classList.add('hidden'), 4500); }
const bizOf = (id) => S.businesses.find((b) => b.id === id) || { name: '?', color: '#888' };
const sessOf = (id) => S.sessions.find((s) => s.id === id);

// ---------------------------------------------------------------- 状態の反映
function apply(ov) {
  if (ov.businesses) S.businesses = ov.businesses;
  if (ov.sessions) S.sessions = ov.sessions;
  if (ov.profiles) S.profiles = ov.profiles;
  // CLAUDE.md の変更案の数が変わったら、経営の印（決裁箱の数）も取り直す（15 秒ごとを待たない）
  if (ov.claudePending !== undefined && ov.claudePending !== S.claudePending) { const first = S.claudePending === undefined; S.claudePending = ov.claudePending; if (!first) setTimeout(refreshCompanyBadge, 0); }
  if (ov.ui) S.ui = ov.ui;
  if (S.ui.view === 'grid' || S.ui.view === 'tabs') rememberPrevView(S.ui.view);
  if (ov.settings) S.settings = ov.settings;
  if (S.ui.currentBusiness) S.current = S.ui.currentBusiness;
  // 現在の事業が見つからない（消した・古いデータ）：片付けていない最初の事業にする
  if (S.businesses.length && !S.businesses.some((b) => b.id === S.current)) S.current = (S.businesses.find((b) => !b.archived) || S.businesses[0]).id;
}
function dotClass(s) { return s.status === 'running' ? (s.working ? 'st-working' : 'st-running') : 'st-stopped'; }

// ---------------------------------------------------------------- サイドバー
// 左の一覧の並び（V10.1・#76）：org＝組織（社長・秘書／部門ごとに部門長と課〔課長・課員〕／役なし）、biz＝事業ごと（いままでの並び）。
// 選んだものは画面の設定（ui:set の sideView。Hub は org・biz だけを受ける）に覚える。選んでいなければ、全社の事業があるときは「組織」。
// 組織の並びの値は、読むだけの IPC（org:chart）から取る。取り直しは一覧の更新（2 秒）に合わせ、組織の並びが見えているときだけ。取り直した組織図が変わったときだけ、すぐに描き直す。
// 名前・課の名前・担当・指示の題は AI の文：textContent と title（属性の文字）だけで入れる（HTML にしない）。
let sideViewSet = null;   // 押した直後の選び方（Hub の知らせが届くまで、古い状態で戻さない）
function sideView() {
  if (sideViewSet && Date.now() - sideViewSet.at < 4000) return sideViewSet.v;
  const v = S.ui.sideView;
  return v === 'org' || v === 'biz' ? v : S.settings.hqBusiness ? 'org' : 'biz';
}
function setSideView(v) {
  if (v !== 'org' && v !== 'biz') return;
  sideViewSet = { v, at: Date.now() };
  S.ui.sideView = v;
  api('ui:set', { sideView: v }).catch(() => {});
  renderSide();
  if (v === 'org') refreshSideOrg(true);
}
let sideRenderLater = false;   // 事業の選択（組織の並び）を開いているあいだは描き直さない（開いた一覧が閉じないように）。閉じたら描き直す
function renderSide() {
  const side = $('#side');
  if (document.activeElement && document.activeElement.id === 'sideBiz' && side.contains(document.activeElement)) { sideRenderLater = true; return; }
  sideRenderLater = false;
  const view = sideView();
  const vbtn = (v, label, title) => el('button', { className: view === v ? 'on' : '', textContent: label, title, onclick: () => { if (sideView() !== v) setSideView(v); } });
  side.replaceChildren(
    el('button', { className: 'newbtn', textContent: '＋ 新規セッション', onclick: () => openNewSession() }),
    el('div', { className: 'row', style: 'display:flex;flex-wrap:wrap;gap:4px;margin-bottom:6px' },
      el('button', { textContent: '＋ 事業', title: '事業を追加', onclick: openBizEditorNew }),
      el('button', { textContent: '🗂 事業の設定', title: '事業の名前・作業フォルダ・色・メモ・登録フォルダ・CLAUDE.md（「🏛 経営」の「事業」のタブを開きます）。AI からの CLAUDE.md の変更案は、「🏛 経営」の決裁箱にあります', onclick: () => openBizManager(S.current) }),
      el('button', { textContent: '⚙ セットアップ担当', title: '初期設定（事業・プリセット・リンク・初期ターミナルの構成）を、対話で行う Claude Code を起動', onclick: () => api('session:setupAgent') }),
      el('button', { textContent: '📜 組織のルール' + (orgFiles.warn ? ` ⚠${orgFiles.warn}` : ''), title: '全セッションに渡す、あなたの組織のルール（例：使うアカウント）', style: (S.settings.orgRules || '') && !orgFiles.warn ? '' : 'border-color:#dcdcaa;color:#dcdcaa', onclick: openOrgRules }),
      ...(S.profiles || []).map((p) => el('button', { className: 'preset', textContent: `▶ ${p.by === 'agent' ? '🤖 ' : ''}${p.name}`, title: (p.description ? p.description + '\n' : '') + p.sessions.map((s) => `・${s.name}（${bizOf(s.business).name}）`).join('\n'),
        onclick: () => { if (confirm(`プロファイル「${p.name}」を実行します（${p.sessions.length} 件のセッションを一斉に起動／再開）。よいですか？`)) api('session:profileRun', p.name); } }))),
    ...orgFileAlerts(),
    el('div', { className: 'sideview', title: '左の一覧の並び方' },
      vbtn('org', '組織', '組織で並べる：社長・秘書、部門ごとに部門長と課（課長・課員）。役の無いセッションは、いちばん下の「役なし」に事業ごと'),
      vbtn('biz', '事業', '事業ごとに並べる（いままでの並び。事業のプリセット・リンク・メモも、ここに出ます）')),
    ...(view === 'org' ? [sideBizPicker(), ...orgSide()] : bizSide()));
}
// いまの事業（S.current）を選ぶ：ブラウザの新しいタブとログイン領域・上の「ログイン領域」の表示・新規セッションの最初の事業に効く
function setCurrentBiz(id) {
  if (!id) return;
  S.current = id;
  api('ui:set', { currentBusiness: id });
  renderSide();
  renderAcct();
}
// 組織の並びには事業の見出しが無いので、並びの上に、いまの事業の選択を置く（事業の並びでは、いままでどおり事業の見出しを押す）
function sideBizPicker() {
  const live = S.businesses.filter((b) => !b.archived);
  const has = live.some((b) => b.id === S.current);
  const dot = bizDot(has ? bizOf(S.current).color : '#555');
  // キーで選んだときは焦点を外さない（矢印キーで 1 つずつ選べるように。一覧の描き直しは、焦点が外れたとき〔renderSide が後回しにする〕）。
  // マウスで選んだときは、焦点を外して、すぐ一覧を描き直す（状態の印などが止まって見えないように）。印の色は、どちらでもすぐ変える
  let byPointer = false;
  const sel = el('select', { id: 'sideBiz', title: 'いまの事業：ブラウザの新しいタブとログイン領域・新規セッションの最初の事業に使います',
    onpointerdown: () => { byPointer = true; },
    onkeydown: () => { byPointer = false; },
    onchange: () => {
      const v = sel.value; if (!v) return;
      dot.style.background = bizOf(v).color || '#888';
      setCurrentBiz(v);
      if (byPointer) { byPointer = false; sel.blur(); }
    },
    onblur: () => { byPointer = false; if (sideRenderLater) renderSide(); } },
  ...(has ? [] : [el('option', { value: '', textContent: '（事業を選ぶ）' })]),
  ...live.map((b) => el('option', { value: b.id, textContent: b.name })));
  sel.value = has ? S.current : '';
  return el('div', { className: 'sidebiz' }, el('span', { className: 'sidebiz-l', textContent: 'いまの事業' }), dot, sel);
}
// 事業ごとの並び（いままでのまま）
function bizSide() {
  return S.businesses.filter((b) => !b.archived).map((b) => {
    const list = S.sessions.filter((s) => s.businessId === b.id);
    const head = el('div', { className: 'biz' + (S.current === b.id ? ' cur' : ''), onclick: () => setCurrentBiz(b.id) },
      el('span', { className: 'caret', textContent: collapsed.has('biz:' + b.id) ? '▸' : '▾', title: 'セッションの一覧を開閉', style: 'width:12px;color:#888', onclick: (e) => { e.stopPropagation(); toggleCollapsed('biz:' + b.id); } }), el('span', { className: 'dot', style: `background:${b.color}` }), el('span', { textContent: b.name, style: 'flex:1' }),
      ...bizCompanyBadge(b),
      el('span', { textContent: list.filter((s) => s.status === 'running').length ? `● ${list.filter((s) => s.status === 'running').length}` : '', style: 'color:#4ec9b0;font-size:11px' }));
    const hide = collapsed.has('biz:' + b.id);
    const rows = hide ? [] : list.map((s) => sessRow(s));
    const kids = [head, ...rows];
    if (S.current === b.id && !hide) kids.push(bizPanel(b));
    return el('div', {}, ...kids);
  });
}
// 組織の並びの人の状態：事業の並びの印（作業中・動作中・停止）に、確認待ち（org:chart の state）・休止・異常終了を足す
const SIDE_STATE = {
  asking: ['st-asking', '確認待ち（端末で答える）'], working: ['st-working', '作業中'], running: ['st-running', '動作中'],
  slept: ['st-slept', '休止中（連絡で起きる・続きから再開できる）'], crashed: ['st-crashed', '異常終了'], stopped: ['st-stopped', '停止中'],
};
function sideState(s, chartState) {
  if (s.status === 'running') return chartState === 'asking' ? 'asking' : s.working ? 'working' : 'running';
  const le = s.lastExit;
  if (le && le.reason === 'slept') return 'slept';
  if (le && le.reason === 'exited' && typeof le.code === 'number' && le.code !== 0) return 'crashed';   // Hub の was_crashed と同じ（終了コードが無ければ異常終了にしない）
  return 'stopped';
}
// セッションの 1 行。押すと端末を開く・ダブルクリックで名前を変える・右の操作（🔌 ⚙ 🏷 ■／▶ ✕）は、どちらの並びでも同じ。
// o は組織の並びだけ：tag＝役の札・duty＝担当（薄く）・order＝いまの指示（#番号。止まっていれば色を変える）・state＝org:chart の状態・roleLabel＝役の呼び名・lv＝字下げ
function sessRow(s, o) {
  const org = !!o;
  o = o || {};
  const ord = o.order;
  const st = org ? SIDE_STATE[sideState(s, o.state)] : null;
  const tip = (o.roleLabel ? `役：${o.roleLabel}\n` : '') + (o.duty ? `担当：${o.duty}\n` : '')
    + (ord ? `いまの指示：台帳 #${ord.no} ${ord.title}（${ord.stall ? `⚠ 止まり：${ord.stall}` : ord.stateLabel}）${ord.open > 1 ? `・ほかに ${ord.open - 1} 件` : ''}\n` : '')
    + (st ? `状態：${st[1]}\n` : '')
    + (s.role ? `役割：${s.role}\n` : '') + (s.dept ? `部門：${deptName(s.dept)}\n` : '') + (s.launch ? `起動の設定：${launchText(s.launch)}\n` : '') + `ID：${s.id}\n` + (s.note || s.cwd) + (s.inbox ? `\n預かっている連絡：${s.inbox} 件` : '');
  return el('div', { className: 'sess' + (org ? ' org' + (o.lv ? ' lv' + o.lv : '') + (o.duty ? ' hasduty' : '') : '') + (S.ui.open?.includes(s.id) ? ' open' : ''), title: tip, onclick: () => (S.ui.view === 'office' ? openFromOffice(s.id) : api('session:openPane', s.id)), ondblclick: () => rename(s) },
    el('span', { className: 'dot ' + (st ? st[0] : dotClass(s)) }),
    ...(o.tag ? [el('span', { className: 'stag', textContent: o.tag })] : []),
    el('span', { className: 'nm', textContent: (s.kind === 'shell' ? '⌨ ' : '') + (S.company && S.company.planSessions && S.company.planSessions[s.id] ? '📝 ' : '') + (DEPT_ICON[s.dept] || '') + s.name }),
    ...(org ? [el('span', { className: 'sduty', textContent: o.duty || '' })] : []),
    ...(ord ? [el('span', { className: 'sord' + (ord.stall ? ' stall' : ''), textContent: `#${ord.no}` + (ord.open > 1 ? '+' : '') })] : []),
    ...(s.inbox ? [el('span', { className: 'inbox', textContent: '📨' + s.inbox, title: `預かっている連絡：${s.inbox} 件（起動して、入力を受けられるようになると渡します）。押すと中身を見られます`, onclick: (e) => { e.stopPropagation(); openInbox(s); } })] : []),
    el('span', { className: 'acts' },
      ...(s.kind === 'claude' ? [el('button', { textContent: '🔌' + ((s.mcp || []).length ? (s.mcp || []).length : ''), title: 'MCP の接続（このセッションで使うサービスを選ぶ）', onclick: (e) => { e.stopPropagation(); openSessionMcp(s); } }),
        el('button', { textContent: '⚙', title: '起動の設定（モデル・effort・mode）' + (s.launch ? '：' + launchText(s.launch) : ''), onclick: (e) => { e.stopPropagation(); openSessionLaunch(s); } })] : []),
      el('button', { textContent: '🏷', title: '役割を設定（名簿に出る。他の AI が、あなたの役割を知るために使う）', onclick: (e) => { e.stopPropagation(); const r = prompt('役割（例：セキュリティ）', s.role || ''); if (r !== null) api('session:role', s.id, r); } }),
      s.status === 'running' ? el('button', { textContent: '■', title: '停止', onclick: (e) => { e.stopPropagation(); api('session:stop', s.id); } })
        : el('button', { textContent: '▶', title: '再開（続きから）', onclick: (e) => { e.stopPropagation(); api('session:start', s.id); } }),
      el('button', { textContent: '✕', title: '片付ける', onclick: (e) => { e.stopPropagation(); if (confirm(`「${s.name}」を片付けますか？（停止して、一覧から隠します。会話は残ります）`)) api('session:archive', s.id); } })));
}
// 組織の並び（org:chart を読むだけ。役を付ける・外すのは、いまどおり「🏛 経営」の画面）
const SIDE_ORG = { data: null, key: '', err: '', busy: false };
const sideOrgWanted = () => sideView() === 'org' && !document.hidden && !document.body.classList.contains('side-hidden');
async function refreshSideOrg(force) {
  if (!sideOrgWanted() || SIDE_ORG.busy) return;
  if (!force && !$('#modal').classList.contains('hidden')) return;   // 画面（モーダル）を開いているあいだは取りに行かない（閉じたら、次の回に取り直す）
  SIDE_ORG.busy = true;
  try {
    const r = await window.hub.invoke('org:chart');
    const key = r.ok ? JSON.stringify(r.value) : 'err:' + r.error;
    if (key === SIDE_ORG.key) return;
    SIDE_ORG.key = key;
    if (r.ok) { SIDE_ORG.data = r.value; SIDE_ORG.err = ''; } else SIDE_ORG.err = r.error || '読めませんでした';
    if (sideView() === 'org') renderSide();
  } catch (e) {
    // 呼び出しそのものの失敗も、印を出す（次の回に取り直す）
    const msg = String((e && e.message) || e || '読めませんでした');
    if (SIDE_ORG.err !== msg) { SIDE_ORG.err = msg; SIDE_ORG.key = 'err:' + msg; if (sideView() === 'org') renderSide(); }
  } finally { SIDE_ORG.busy = false; }
}
const SIDE_DEPTS = ['dev', 'qa', 'security', 'marketing'];
// たたんでいるか（defFold：既定でたたむもの。覚えるのは「開いた」印）
const sideFolded = (k, defFold) => (defFold ? !collapsed.has(k) : collapsed.has(k));
function sideHead(cls, key, defFold, kids, title) {
  return el('div', { className: 'oside-h ' + cls, title: title || 'クリックで開閉', onclick: () => toggleCollapsed(key) },
    el('span', { className: 'caret', textContent: sideFolded(key, defFold) ? '▸' : '▾' }), ...kids);
}
function bizDot(color) {
  const d = el('span', { className: 'dot' });
  d.style.background = color || '#888';   // 色は CSS の値として入れる（読めない値は入らない）
  return d;
}
function orgSide() {
  const C = SIDE_ORG.data;
  if (!C) {
    if (!SIDE_ORG.err) refreshSideOrg(true);
    return [el('div', { className: 'oside-note', textContent: SIDE_ORG.err ? `組織を読めませんでした：${SIDE_ORG.err}（「事業」の並びに切り替えられます）` : '組織を読んでいます…' })];
  }
  const live = new Set(S.businesses.filter((b) => !b.archived).map((b) => b.id));
  // 組織図の人（状態・いまの指示・担当・役の呼び名）。課の中の「部門のみ」・前の版の社長・候補も、役なしの行の印に使う
  const info = new Map();
  const note = (p) => { if (p && p.id && !info.has(p.id)) info.set(p.id, p); };
  [C.president, C.secretary, ...(C.heads || []).map((h) => h.head), ...(C.oldLeads || []), ...(C.headCandidates || [])].forEach(note);
  (C.units || []).forEach((u) => { note(u.chief); (u.members || []).forEach(note); (u.chiefCandidates || []).forEach(note); });
  const placed = new Set();
  const rowOf = (p, o) => { const s = p && sessOf(p.id); if (!s) return null; placed.add(s.id); return { s, p, o }; };
  const top = [rowOf(C.president, { tag: '社長' }), rowOf(C.secretary, { tag: '秘書' })];
  const depts = SIDE_DEPTS.map((k) => {
    const h = (C.heads || []).find((x) => x.dept === k) || {};
    const units = (C.units || []).filter((u) => u.dept === k).map((u) => ({ u,
      chief: rowOf(u.chief, { tag: '課長', lv: 2 }),
      members: (u.members || []).filter((m) => m.orgRole === 'member').map((m) => rowOf(m, { lv: 2 })).filter(Boolean) }));
    return { k, h, head: rowOf(h.head, { tag: '部門長' }), units };
  });
  // 部門を決めていない課（🏛 経営の組織図と同じ群。部門の値が読めない課も、ここ）：課長は付けられない。上の欄に出した人（社長・秘書・部門長など）は飛ばし、
  // 札は Hub が割り出した役から付ける（部門のみ・前の版の社長。役の無い人は札なし）
  const LOOSE_TAG = { dept: '部門のみ', oldLead: '前の社長' };
  const loose = (C.units || []).filter((u) => !SIDE_DEPTS.includes(u.dept)).map((u) => ({ u,
    members: (u.members || []).filter((m) => !placed.has(m.id)).map((m) => rowOf(m, { lv: 2, tag: LOOSE_TAG[m.orgRole] || '' })).filter(Boolean) }));
  const mk = (r) => sessRow(r.s, { state: r.p.state, order: r.p.order, duty: r.p.duty, roleLabel: r.p.orgRoleLabel, ...r.o });
  const empty = (t, lv) => el('div', { className: 'oside-empty' + (lv ? ' lv' + lv : ''), textContent: t });
  const counts = (rs) => {
    rs = rs.filter(Boolean);
    const run = rs.filter((r) => r.s.status === 'running').length, stall = rs.filter((r) => r.p.order && r.p.order.stall).length;
    return [...(stall ? [el('span', { className: 'ostall', textContent: `⚠${stall}`, title: `止まっている指示を持つ人：${stall}` })] : []),
      ...(run ? [el('span', { className: 'orun', textContent: `● ${run}`, title: `動いている：${run}／${rs.length}` })] : [])];
  };
  const out = [];
  // 一度読めたあとで読めなくなったら、前に読んだ組織図のまま、印を出す
  if (SIDE_ORG.err) out.push(el('div', { className: 'oside-warn', textContent: '⚠ 組織図を読めません（前に読んだものを出しています）', title: SIDE_ORG.err }));
  // 上：社長・秘書
  out.push(sideHead('top', 'org:top', false, [el('span', { className: 'onm', textContent: '社長・秘書' }), ...(C.hqName ? [el('span', { className: 'odim', textContent: C.hqName })] : []), ...counts(top)],
    `全社の事業${C.hqName ? `：${C.hqName}` : '（未定）'}　クリックで開閉`));
  if (!sideFolded('org:top')) {
    if (!C.hq) out.push(el('div', { className: 'oside-empty link', textContent: '全社の事業（全体・戦略）が決まっていません（押すと「🏛 経営」）', onclick: () => openCompany('all') }));
    else out.push(top[0] ? mk(top[0]) : empty('社長：まだいません'), top[1] ? mk(top[1]) : empty('秘書：まだいません'));
  }
  // 部門ごと：部門長、その下に課（課長・課員）
  for (const d of depts) {
    const key = 'org:dept:' + d.k;
    out.push(sideHead('dept', key, false, [el('span', { className: 'onm', textContent: ORG_DEPT_LABEL[d.k] }), ...counts([d.head, ...d.units.flatMap((x) => [x.chief, ...x.members])])]));
    if (sideFolded(key)) continue;
    out.push(d.head ? mk(d.head) : empty(d.h.stale ? '部門長：⚠ 効いていません（🏛 経営で付け直す）' : '部門長：いない'));
    if (!d.units.length) out.push(empty('課：なし'));
    for (const x of d.units) {
      const u = x.u, b = bizOf(u.business), ukey = 'org:unit:' + u.id;
      const lim = u.limit || 0, n = x.members.length;
      const label = `${u.name}｜${u.businessName || b.name}`;
      out.push(sideHead('unit', ukey, false, [bizDot(b.color), el('span', { className: 'onm', textContent: label }), ...counts([x.chief, ...x.members]),
        el('span', { className: 'ocount' + (lim && n >= lim ? ' full' : ''), textContent: `${n}/${lim || '—'}` })], `${label}\n課員 ${n}／上限 ${lim || '—'}　クリックで開閉`));
      if (sideFolded(ukey)) continue;
      out.push(x.chief ? mk(x.chief) : empty('課長：いない', 2), ...x.members.map(mk));
    }
  }
  if (loose.length) {
    out.push(sideHead('dept', 'org:dept:none', false, [el('span', { className: 'onm', textContent: '部門を決めていない課' }), ...counts(loose.flatMap((x) => x.members))],
      '課の部門は「🏛 経営」の組織で決めます（決めるまで、課長を付けられません）。クリックで開閉'));
    if (!sideFolded('org:dept:none')) {
      for (const x of loose) {
        const u = x.u, b = bizOf(u.business), ukey = 'org:unit:' + u.id;
        const label = `${u.name}｜${u.businessName || b.name}`;
        const why = u.dept ? `部門の値（${u.dept}）が使えないので、部門を決めていない課として出しています` : '部門を決めていません';
        out.push(sideHead('unit', ukey, false, [bizDot(b.color), el('span', { className: 'onm', textContent: label }), el('span', { className: 'otag', textContent: '部門なし' }), ...counts(x.members), el('span', { className: 'ocount', textContent: `${x.members.length} 人` })],
          `${label}\n${why}（「🏛 経営」の組織で決めます）　クリックで開閉`));
        if (sideFolded(ukey)) continue;
        out.push(...(x.members.length ? x.members.map(mk) : [empty('人：いない', 2)]));
      }
    }
  }
  // いちばん下：役なし（前の版の社長・部門のみ・役の無いセッション）を、事業ごとにたたんで置く
  const rest = S.sessions.filter((s) => !placed.has(s.id) && live.has(s.businessId));
  out.push(sideHead('none', 'org:none', false, [el('span', { className: 'onm', textContent: '役なし' }), el('span', { className: 'odim', textContent: `${rest.length} 人` })],
    '前の版の社長・部門のみ・役の無いセッション（事業ごと）。役を付けるのは「🏛 経営」の組織。クリックで開閉'));
  if (!sideFolded('org:none')) {
    for (const b of S.businesses.filter((x) => !x.archived)) {
      const list = rest.filter((s) => s.businessId === b.id);
      if (!list.length) continue;
      const bkey = 'org:noneopen:' + b.id;
      const rs = list.map((s) => {
        const p = info.get(s.id) || {};
        const role = p.orgRole || (s.kind !== 'claude' ? '' : s.dept === 'lead' ? 'oldLead' : SIDE_DEPTS.includes(s.dept) ? 'dept' : '');
        return { s, p, o: { lv: 2, tag: role === 'oldLead' ? '前の社長' : role === 'dept' ? '部門のみ' : '' } };
      });
      out.push(sideHead('nbiz', bkey, true, [bizDot(b.color), el('span', { className: 'onm', textContent: b.name }), ...counts(rs), el('span', { className: 'odim', textContent: `${list.length} 人` })], `${b.name}　クリックで開閉`));
      if (!sideFolded(bkey, true)) out.push(...rs.map(mk));
    }
    if (!rest.length) out.push(empty('なし'));
  }
  return out;
}
const collapsed = (() => { try { return new Set(JSON.parse(localStorage.getItem('bl-collapsed') || '[]')); } catch { return new Set(); } })();
function toggleCollapsed(id) { collapsed.has(id) ? collapsed.delete(id) : collapsed.add(id); try { localStorage.setItem('bl-collapsed', JSON.stringify([...collapsed])); } catch { /* 保存できなくても動く */ } renderSide(); }
function bizPanel(b) {
  const fold = el('div', { className: 'fold', textContent: (collapsed.has(b.id) ? '▸ ' : '▾ ') + 'プリセット・リンク・メモ', title: 'クリックで開閉', onclick: () => toggleCollapsed(b.id) });
  if (collapsed.has(b.id)) return el('div', { className: 'bpanel' }, fold);
  return el('div', { className: 'bpanel' }, fold, ...bizPanelKids(b));
}
// 事業の「プリセット・リンク・メモ」の中身（左の事業の並びと、「🏛 経営」の事業の画面で、同じ部品・同じ動き）。
// inModal：経営の画面の中。押したら、その画面を閉じて、作った端末・ブラウザを見せる
function bizPanelKids(b, inModal) {
  const done = () => { if (inModal) closeModal(); };
  const ta = el('textarea', { value: b.note || '', placeholder: '事業のメモ・申し送り', onblur: () => api('business:note', b.id, ta.value) });
  const kids = [];
  if (b.presets?.length) kids.push(el('div', { className: 'row' }, ...b.presets.map((p) => el('button', { className: 'preset', textContent: '▶ ' + (p.by === 'agent' ? '🤖 ' : '') + p.name, title: (p.by === 'agent' ? '【エージェントが作成：内容を確認してください】\n' : '') + p.prompt, onclick: () => { done(); api('session:create', { businessId: b.id, name: p.name, kind: 'claude', prompt: p.prompt, preset: p.name }); } }))));
  if (b.links?.length) kids.push(el('div', { className: 'row' }, ...b.links.map((l) => el('button', { textContent: '🌐 ' + l.name, onclick: () => { done(); api('browser:open', l.url, b.id); if (S.ui.dock === 'hidden') api('browser:mode', 'dock'); } }))));
  kids.push(ta);
  return kids;
}
function rename(s) { const n = prompt('セッションの名前', s.name); if (n) api('session:rename', s.id, n); }
// 預かっている連絡（停止中・起動の途中に、ほかのセッションから届いたもの）を見る・消す
async function openInbox(s) {
  const items = await api('session:inbox', s.id);
  modal([el('h3', { textContent: `📨 「${s.name}」宛ての預かり（${items.length} 件）` }),
    el('p', { textContent: '起動して、入力を受けられるようになると、まとめて渡します。確認の画面が出ているあいだは渡しません。' }),
    ...items.map((x) => el('pre', { style: 'white-space:pre-wrap;word-break:break-all;background:#1a1a1a;border:1px solid #333;border-radius:4px;padding:8px;max-height:200px;overflow:auto', textContent: `${new Date(x.at).toLocaleString()}\n${x.text}` })),
    el('div', { className: 'btns' },
      el('button', { textContent: '預かりを消す', onclick: async () => { if (confirm('預かっている連絡を、すべて消します。よいですか？（渡されません）')) { await api('session:inboxClear', s.id); closeModal(); toast('消しました'); } } }),
      el('button', { className: 'on', textContent: '閉じる', onclick: closeModal }))]);
}

// ---------------------------------------------------------------- ターミナルの区画
// 表示の仕方：grid＝並べる（今までどおり）／tabs＝タブ（1つずつ。右・下に、もう1つ並べて分割できる）／office＝オフィス（上から見た事務所）
const openIds = () => (S.ui.open || []).filter((id) => sessOf(id));
function activeId(open = openIds()) { return open.includes(S.ui.active) ? S.ui.active : open[0]; }
function splitInfo(open = openIds()) { const sp = S.ui.split; return sp && open.includes(sp.id) && sp.id !== activeId(open) ? sp : null; }
function visibleIds(open = openIds()) {
  if (S.ui.view === 'office') return [];
  if (S.ui.view !== 'tabs') return open;
  const a = activeId(open), sp = splitInfo(open);
  return a ? (sp ? [a, sp.id] : [a]) : [];
}
async function openFromOffice(id) {
  const back = prevView === 'tabs' ? 'tabs' : 'grid';
  const patch = back === 'tabs'
    ? { view: back, active: id, ...(S.ui.split && S.ui.split.id === id ? { split: null } : {}) }
    : { view: back };
  await api('session:openPane', id);
  await api('ui:set', patch);
  // ui:update の到着より先に描画しても確実に区画が開き、入力の焦点が当たるようにする
  if (!Array.isArray(S.ui.open)) S.ui.open = [];
  if (!S.ui.open.includes(id)) S.ui.open = [...S.ui.open, id];
  Object.assign(S.ui, patch);
  focusId = id;
  renderPanes();
  const t = terms.get(id);
  if (t) t.term.focus();
}
let dragging = false;
function renderTabbar() {
  const bar = $('#tabbar');
  const view = S.ui.view === 'tabs' ? 'tabs' : S.ui.view === 'office' ? 'office' : 'grid';
  const tabsMode = view === 'tabs';
  bar.classList.toggle('hidden', !tabsMode);
  document.querySelectorAll('[data-view]').forEach((b) => b.classList.toggle('on', b.dataset.view === view));
  if (!tabsMode || dragging) return;
  const open = openIds(), act = activeId(open), sp = splitInfo(open);
  const move = (from, to) => { const o = open.filter((x) => x !== from); o.splice(o.indexOf(to) + (open.indexOf(from) < open.indexOf(to) ? 1 : 0), 0, from); api('ui:set', { open: o }); };
  const tabs = open.map((id) => {
    const s = sessOf(id);
    const t = el('div', { className: 'ptab' + (id === act ? ' active' : '') + (sp && sp.id === id ? ' second' : ''), draggable: true,
      style: `border-left:3px solid ${bizOf(s.businessId).color}`,   // 事業の色（同じ名前のタブが、どの事業か分かるように）
      title: `${s.name}（${bizOf(s.businessId).name}）\nクリック：開く／Ctrl+クリック：分割の相手にする／ドラッグ：並べ替え`,
      onclick: (e) => { if (e.ctrlKey && id !== act) api('ui:set', { split: { id, dir: (sp && sp.dir) || 'h' } }); else api('ui:set', { active: id, ...(sp && sp.id === id ? { split: null } : {}) }); },
      ondragstart: (e) => { dragging = true; e.dataTransfer.setData('text/plain', id); e.dataTransfer.effectAllowed = 'move'; },
      ondragend: () => { dragging = false; renderTabbar(); },
      ondragover: (e) => { e.preventDefault(); t.classList.add('over'); }, ondragleave: () => t.classList.remove('over'),
      ondrop: (e) => { e.preventDefault(); t.classList.remove('over'); dragging = false; const from = e.dataTransfer.getData('text/plain'); if (from && from !== id) move(from, id); else renderTabbar(); } },
      el('span', { className: 'dot ' + dotClass(s) }), el('span', { className: 'tn', textContent: s.name }),
      ...(s.inbox ? [el('span', { className: 'inbox', textContent: '📨' + s.inbox })] : []),
      el('b', { textContent: '✕', title: 'タブを閉じる（会話は動いたまま）', onclick: (e) => { e.stopPropagation(); api('session:closePane', id); } }));
    return t;
  });
  const dirBtn = (label, dir, title) => el('button', { textContent: label, title, className: sp && sp.dir === dir ? 'on' : '', onclick: () => {
    const other = (sp && sp.id) || open.find((x) => x !== act);
    if (!other) return toast('分割するには、もう1つ、開いているセッションが要ります');
    api('ui:set', { split: { id: other, dir } }); } });
  // タブが多いときは、タブの列だけを横に動かす（分割のボタンは、いつも右端に見える）
  const prevLeft = (bar.querySelector('.ptabs') || {}).scrollLeft || 0;
  const strip = el('div', { className: 'ptabs', onwheel: (e) => { if (e.deltaY && !e.shiftKey) { strip.scrollLeft += e.deltaY; e.preventDefault(); } } }, ...tabs);
  bar.replaceChildren(strip, dirBtn('◫ 右に分割', 'h', '開いているタブを、左右に並べる（Ctrl+クリックで、相手を選べます）'), dirBtn('⬓ 下に分割', 'v', '上下に並べる'),
    ...(sp ? [el('button', { textContent: '✕ 分割を解除', onclick: () => api('ui:set', { split: null }) })] : []));
  strip.scrollLeft = prevLeft;
  if (act !== renderTabbar.lastAct) {
    renderTabbar.lastAct = act;
    const actTab = strip.querySelector('.ptab.active');
    if (actTab) actTab.scrollIntoView({ block: 'nearest', inline: 'nearest' });
  }
}
function renderPanes() {
  const open = openIds();
  const vis = visibleIds(open);
  const grid = $('#grid');
  const officeMode = S.ui.view === 'office';
  const tabsMode = S.ui.view === 'tabs';
  const sp = tabsMode ? splitInfo(open) : null;
  grid.classList.toggle('hidden', officeMode);
  $('#office').classList.toggle('hidden', !officeMode);
  grid.style.gridTemplateColumns = tabsMode ? (sp && sp.dir === 'h' ? 'repeat(2, minmax(0,1fr))' : 'minmax(0,1fr)') : `repeat(${Math.min(S.ui.cols || 2, Math.max(1, open.length))}, minmax(0,1fr))`;
  grid.style.gridTemplateRows = tabsMode && sp && sp.dir === 'v' ? 'repeat(2, minmax(0,1fr))' : '';
  $('#empty').classList.toggle('hidden', officeMode || open.length > 0);
  renderTabbar();
  // Rust 版：端末（xterm）を持つのは、見えている区画だけ。見えていない区画（タブの裏）は、端末を持たず、出力も受け取らない。
  // 開いたときに、Hub が持っている控えから描き直す（セッションが多くても、画面のメモリと手間が増えない）。
  for (const [id, t] of terms) if (!vis.includes(id)) { t.ro.disconnect(); t.term.dispose(); t.pane.remove(); terms.delete(id); }
  const attachKey = vis.join(',');
  if (attachKey !== renderPanes.attached) { renderPanes.attached = attachKey; window.hub.invoke('pty:attach', vis, ++attachSeq); }
  for (const id of vis) {
    const s = sessOf(id);
    let t = terms.get(id);
    const created = !t;
    if (!t) t = makePane(s);
    t.pane.classList.toggle('focus', focusId === id);
    $('.pn', t.pane).textContent = `${s.name}　— ${bizOf(s.businessId).name}`;
    $('.dot', t.pane).className = 'dot ' + dotClass(s);
    t.over.classList.toggle('hidden', s.status === 'running');
    t.hold.classList.toggle('hidden', !(s.status === 'running' && s.rebuiltHold));
    const le = s.lastExit;
    $('.ovt', t.over).textContent = s.status === 'running' ? '' : !le ? '停止中'
      : le.reason === 'app-quit' ? '停止中（アプリを閉じたため止まりました。続きから再開できます）'
        : le.reason === 'stopped' ? '停止中（停止しました。続きから再開できます）'
          : le.reason === 'slept' ? '休止中（動きが無かったので、休ませました。仲間から連絡が来ると起きます。続きから再開もできます）'
          : le.reason === 'hub-crash' ? '停止中（Hub が正しく終わらなかったため止まりました。続きから再開できます）'
          : `停止中（セッションが終了しました。終了コード ${le.code}）`;
    if (grid.children[vis.indexOf(id)] !== t.pane) grid.insertBefore(t.pane, grid.children[vis.indexOf(id)] || null);   // 順序が違うときだけ動かす
    if (created && focusId === id && $('#modal').classList.contains('hidden')
        && !['TEXTAREA', 'INPUT', 'SELECT'].includes(document.activeElement && document.activeElement.tagName)) {
      t.term.focus();
    }
  }
  if (typeof officeSync === 'function') officeSync();
  fitAll();
}
// （Rust 版）出力を画面に書く。gen は起動ごとの番号：止めてから再開すると変わり、通しのバイト数は 0 から数え直す。
// 古い起動の出力は捨て、描き直しの控えにもう入っている分（end が、書いた所まで以下）も捨てる。
function feed(t, d, end, gen) {
  if (gen < t.gen) return;
  if (gen > t.gen) {
    // 再開した（新しい起動）：新しい端末は、空の画面として行 1 から描くので、古い出力を、さかのぼりへ押し出してから書く（重ならないように）
    if (t.gen) t.term.write('\r\n'.repeat(t.term.rows) + '\x1b[H');
    t.gen = gen; t.end = 0;
  }
  if (end <= t.end) return;
  t.end = end; t.term.write(d);
}
function makePane(s) {
  const term = new Terminal({ fontFamily: 'Cascadia Mono, Consolas, "Yu Gothic UI", monospace', fontSize: 13, cursorBlink: true, scrollback: 8000, allowProposedApi: true,
    theme: { background: '#1e1e1e', foreground: '#d4d4d4', cursor: '#4ec9b0', selectionBackground: '#264f78' } });
  const fit = new FitAddon.FitAddon();
  term.loadAddon(fit);
  const over = el('div', { className: 'pover' }, el('div', { className: 'ovt' }), el('button', { textContent: '▶ 続きから再開', onclick: () => api('session:start', s.id) }));
  const body = el('div', { className: 'pbody' }, over);
  // 端末の再現を作り直したあとの止め（Hub の rebuiltHold）：エージェントからの連絡だけを止めている。人が画面で確かめて外せる
  const hold = el('div', { className: 'phold hidden', title: 'Hub が、この会話の画面の写しを作り直しました。画面全体が描き直されるまで、エージェントからの連絡（文字・Enter）を止めています。あなたの入力は止めていません。' },
    el('span', { textContent: '⏸ 連絡を止めています（画面の作り直しのあと）' }),
    el('button', { textContent: '確かめて外す', onclick: () => { if (confirm('この区画の画面に、権限の確認（承認の質問）が出ていないのを見てから外してください。外すと、エージェントからの連絡を、また受け付けます。外しますか？')) api('session:rebuiltClear', s.id).catch(() => {}); } }));
  const pane = el('div', { className: 'pane', onmousedown: () => { focusId = s.id; document.querySelectorAll('.pane').forEach((p) => p.classList.toggle('focus', p === pane)); term.focus(); } },
    el('div', { className: 'phead', title: COPY_HELP }, el('span', { className: 'dot' }), el('span', { className: 'pn' }),
      el('button', { textContent: '■', title: '停止', onclick: () => api('session:stop', s.id) }),
      el('button', { textContent: '✕', title: '区画を閉じる（会話は動いたまま）', onclick: () => api('session:closePane', s.id) })), hold, body);
  $('#grid').append(pane);
  term.open(body);
  // loading：描き直しの控えを待っているあいだ、届いた出力をためる。end：画面に書いた出力の通しのバイト数（重なった分は書かない）
  const t = { userAt: 0, replaying: false, loading: true, pending: [], end: 0, gen: 0 };
  // Ctrl+C：文字を選んでいるときは「コピー」、選んでいないときは、今までどおり中断（Ctrl+Shift+C は、いつでもコピー）
  term.attachCustomKeyEventHandler((e) => {
    if (e.type !== 'keydown' || !e.ctrlKey || e.altKey || e.metaKey || e.code !== 'KeyC') return true;
    if (!term.hasSelection() && !e.shiftKey) return true;
    if (term.hasSelection()) { copyText(term.getSelection()); term.clearSelection(); }
    return false;
  });
  // 端末の中のプログラムが「コピー」を頼んだとき（OSC 52）。Claude Code は、画面全体の表示のとき、自分で選んだ文字を、これでコピーする。
  // 書き込みだけ受け付ける。読み出し（"?"）には答えない（クリップボードの中身を、端末の中のプログラムに渡さない）。
  // 受け付けるのは、Claude Code のセッションで、人がこの区画を直前（5 秒以内）に操作したときだけ。記録の再生中（区画を開き直したとき）は受け付けない。
  // シェルに出た、信頼できない出力（ファイルの表示など）が、クリップボードを書き換えないように。
  term.parser.registerOscHandler(52, (data) => {
    if (s.kind !== 'claude' || t.replaying || Date.now() - t.userAt > 5000) return true;
    const i = String(data).indexOf(';');
    const b64 = i >= 0 ? String(data).slice(i + 1) : '';
    if (!b64 || b64 === '?' || b64.length > 1400000) return true;
    try { const bin = atob(b64); const txt = new TextDecoder().decode(Uint8Array.from(bin, (c) => c.charCodeAt(0))); if (txt) copyText(txt); } catch { /* 壊れた値は無視 */ }
    return true;
  });
  // 打鍵の印：会話での承認（決-12 承認）は、人が自分で打った 1 行だけを使う。貼り付け・IME の確定・修飾キーつきの Enter を、Hub が見分けられるようにする（chatapprove.rs）
  const marks = typedMarks(body);
  // 右クリック：選んだ文字があればコピー、なければ貼り付け（Windows の端末と同じ）。
  // ただし、端末の中のプログラムがマウスを使っているとき（Claude Code の画面全体の表示）は、貼り付けない（そのプログラムが、右クリックを受け取る）。
  // シェルへの複数行の貼り付けは、そのまま実行されるので、確かめる。
  body.addEventListener('contextmenu', async (e) => {
    e.preventDefault();
    if (term.hasSelection()) { copyText(term.getSelection()); term.clearSelection(); return; }
    if (term.modes && term.modes.mouseTrackingMode && term.modes.mouseTrackingMode !== 'none') return;
    try {
      const r = await window.hub.invoke('ui:paste');
      if (!r.ok || !r.value) return;
      if (s.kind !== 'claude' && /[\r\n]/.test(r.value) && !confirm('改行を含む文を貼り付けます。シェルでは、そのまま実行されます。よいですか？\n\n' + cutHead(r.value, 300))) return;
      marks.paste(); term.paste(r.value);
    } catch { /* 貼り付けできなくても、何もしない */ }
  });
  // Ctrl+V の貼り付けも、シェルに改行を含む文を貼るときは確かめる（xterm より先に受け取る）
  body.addEventListener('paste', (e) => {
    const v = (e.clipboardData && e.clipboardData.getData('text/plain')) || '';
    if (s.kind !== 'claude' && /[\r\n]/.test(v) && !confirm('改行を含む文を貼り付けます。シェルでは、そのまま実行されます。よいですか？\n\n' + cutHead(v, 300))) { e.preventDefault(); e.stopPropagation(); }
  }, true);
  // 人がこの区画を操作した時刻（OSC 52 の受け付けに使う）
  const touch = () => { t.userAt = Date.now(); };
  body.addEventListener('mousedown', touch, true);
  body.addEventListener('mouseup', touch, true);
  body.addEventListener('keydown', touch, true);
  // （Rust 版）カーソルの位置・端末の種類の問い合わせには、Hub が答える。xterm の自動の答えは送らない（二重の答え・描き直しのときの古い答えを防ぐ）
  // 描き直しのあいだは、xterm の自動の答えを送らない（古い問い合わせへの答えになるため）
  term.onData((d) => { if (t.replaying) return; if (/^\x1b\[\d+;\d+R$/.test(d) || /^\x1b\[[?>][\d;]*c$/.test(d)) return; window.hub.invoke('pty:write', s.id, d, marks.take(d)); });
  term.onResize(({ cols, rows }) => window.hub.invoke('pty:resize', s.id, cols, rows));
  const ro = new ResizeObserver(() => { try { fit.fit(); } catch { /* 非表示中 */ } });
  ro.observe(body);
  Object.assign(t, { term, fit, pane, body, over, hold, ro });
  terms.set(s.id, t);
  // これまでの出力を描き直す（そのあいだは、OSC 52 などの「動作」を受け付けない）
  // （Rust 版）控えを頼むと、そのセッションの出力を受け取り始める。控えの通しのバイト数より前の出力は、控えに入っているので書かない
  window.hub.invoke('pty:snapshot', s.id, ++attachSeq).then((r) => {
    const v = (r.ok && r.value) || { text: '', end: 0, gen: 0 };
    try { fit.fit(); } catch { /* 非表示中 */ }   // 控えを書く前に、区画の大きさに合わせる（違う大きさで描き直さないように）
    t.replaying = true;
    term.write(v.text || '', () => { t.replaying = false; });
    t.end = v.end || 0; t.gen = v.gen || 0;
    for (const [d, e, g] of t.pending) feed(t, d, e, g);
    t.pending = []; t.loading = false;
    setTimeout(() => { try { fit.fit(); } catch {} }, 50);
  });
  return t;
}
const COPY_HELP = '文字のコピー：ドラッグで選んで Ctrl+C か右クリック。\nClaude Code の画面でドラッグしても選べないときは、Shift を押しながらドラッグ。\n貼り付け：Ctrl+V か右クリック（何も選んでいないとき）。';
async function copyText(text) {
  try { const r = await window.hub.invoke('ui:copy', text); if (r.ok) { toast('コピーしました'); return; } } catch { /* 下の方法へ */ }
  try { await navigator.clipboard.writeText(text); toast('コピーしました'); return; } catch { /* 下の方法へ */ }
  const ta = el('textarea', { value: text, style: 'position:fixed;left:-9999px' });
  document.body.append(ta); ta.select();
  try { document.execCommand('copy'); toast('コピーしました'); } catch { toast('コピーできませんでした'); }
  ta.remove();
}
function fitAll() { requestAnimationFrame(() => { terms.forEach((t) => { try { t.fit.fit(); } catch {} }); sendBounds(); }); }

// ---------------------------------------------------------------- ブラウザ（右のドック／小さな窓）
function renderDock() {
  const mode = S.ui.dock || 'dock';
  document.body.classList.toggle('dock-hidden', mode === 'hidden');
  document.body.classList.toggle('dock-mini', mode === 'mini');
  document.documentElement.style.setProperty('--dockw', (S.ui.dockWidth || 560) + 'px');
  document.querySelectorAll('[data-dock]').forEach((b) => b.classList.toggle('on', b.dataset.dock === mode));
  document.querySelectorAll('[data-cols]').forEach((b) => b.classList.toggle('on', Number(b.dataset.cols) === (S.ui.cols || 2)));
  const tabs = $('#tabs');
  tabs.replaceChildren(...S.tabs.map((t) => el('div', { className: 'tab' + (t.active ? ' active' : ''), title: t.url, onclick: () => api('browser:activate', t.id) },
    el('span', { textContent: (t.loading ? '⏳ ' : '') + (t.title || t.url || '新しいタブ') }), el('b', { textContent: '✕', onclick: (e) => { e.stopPropagation(); api('browser:close', t.id); } }))));
  const a = S.tabs.find((t) => t.active);
  if (a && document.activeElement !== $('#url')) $('#url').value = a.url === 'about:blank' ? '' : a.url;
  renderAcct();
  requestAnimationFrame(sendBounds);
}
function renderAcct() {
  const first = String(S.settings.orgRules || '').split('\n').map((l) => l.replace(/^[-*・]\s*/, '').trim()).find(Boolean);
  $('#acct').textContent = `ログイン領域：${bizOf(S.current).name}（事業ごとに分離）` + (first ? `　※${first}` : '');
}
function sendBounds() {
  const r = $('#browserHost').getBoundingClientRect();
  window.hub.invoke('browser:bounds', { x: r.left, y: r.top, width: r.width, height: r.height });
}

// ---------------------------------------------------------------- この版の変更点（#2）
// 同梱の CHANGELOG.md を、見出し・箇条書き・太字・コードだけの簡単な形で描く（HTML としては読まない）
function mdLite(text) {
  const inline = (s) => {
    const out = []; const re = /\*\*(.+?)\*\*|`([^`]+)`/g; let i = 0, m;
    while ((m = re.exec(s))) {
      if (m.index > i) out.push(s.slice(i, m.index));
      out.push(m[1] !== undefined ? el('strong', { textContent: m[1].replace(/`/g, '') }) : el('code', { className: 'inl', textContent: m[2] }));
      i = re.lastIndex;
    }
    if (i < s.length) out.push(s.slice(i));
    return out;
  };
  return String(text || '').split(/\r?\n/).map((l) => {
    const h = /^(#{1,4})\s+(.*)$/.exec(l);
    if (h) return el(h[1].length <= 2 ? 'h3' : 'h4', { style: 'margin:12px 0 4px' }, ...inline(h[2]));
    const b = /^(\s*)[-*]\s+(.*)$/.exec(l);
    if (b) return el('div', { style: `padding-left:${Math.min(b[1].length, 8) * 8 + 14}px;text-indent:-12px;margin:2px 0` }, '・', ...inline(b[2]));
    if (!l.trim()) return el('div', { style: 'height:6px' });
    return el('div', { style: 'margin:2px 0' }, ...inline(l));
  });
}
async function openChangelog(all = false) {
  const r = await api('ui:changelog');
  const whole = all || !r.section;
  modal([el('h3', { textContent: whole ? '📄 変更の記録（すべての版）' : `📄 ${r.name} の変更点` }),
    el('div', { style: 'font-size:13px;line-height:1.6' }, ...mdLite(whole ? r.full : r.section)),
    el('div', { className: 'btns' },
      r.section ? el('button', { textContent: whole ? `${r.name} だけ` : 'すべての版', onclick: () => openChangelog(!whole).catch(() => {}) }) : '',
      el('button', { className: 'on', textContent: '閉じる', onclick: closeModal }))], true);
}

// ---------------------------------------------------------------- モーダル
function modal(content, wide = false) {
  if (!bizSetLeaveOk()) return;   // 事業の設定の書きかけがあれば、置き換える前に確かめる
  const m = $('#modal');
  m.replaceChildren(el('div', { className: wide ? 'card wide' : 'card' }, content));
  m.classList.remove('hidden');
  window.hub.invoke('browser:visible', false);
}
function closeModal() { if (!bizSetLeaveOk()) return; $('#modal').classList.add('hidden'); window.hub.invoke('browser:visible', true); setTimeout(sendBounds, 30); }
function openNewSession() {
  const b0 = bizOf(S.current);
  const biz = el('select', {}, ...S.businesses.filter((b) => !b.archived).map((b) => el('option', { value: b.id, textContent: b.name, selected: b.id === S.current })));
  const name = el('input', { placeholder: '例：毎日のループ' });
  const kind = el('select', {}, el('option', { value: 'claude', textContent: 'Claude Code（会話を保存・再開できる）' }), el('option', { value: 'shell', textContent: 'シェル（PowerShell）' }));
  const preset = el('select', {}, el('option', { value: '', textContent: '（なし）' }));
  const prompt = el('textarea', { placeholder: '最初の指示（任意）。外部への送信・公開は、指示の中でも、人の承認が要ります。' });
  let chosen = null;
  const refill = () => { const b = bizOf(biz.value); preset.replaceChildren(el('option', { value: '', textContent: '（なし）' }), ...(b.presets || []).map((p, i) => el('option', { value: i, textContent: (p.by === 'agent' ? '🤖 ' : '') + p.name }))); };
  refill();
  biz.onchange = () => { refill(); if (chosen) { prompt.value = ''; chosen = null; } };
  preset.onchange = () => {
    const p = preset.value !== '' ? (bizOf(biz.value).presets || [])[preset.value] : null;
    if (p) { prompt.value = p.prompt; chosen = p; if (!name.value) name.value = p.name; }
    else if (chosen) { prompt.value = ''; chosen = null; }
  };
  modal([el('h3', { textContent: '新規セッション' }), el('label', { textContent: '事業' }), biz, el('label', { textContent: '名前' }), name, el('label', { textContent: '種類' }), kind,
    el('label', { textContent: 'プリセット' }), preset, el('label', { textContent: '最初の指示' }), prompt,
    el('div', { className: 'btns' }, el('button', { textContent: 'キャンセル', onclick: closeModal }),
      el('button', { className: 'on', textContent: '作成して起動', onclick: async () => { closeModal(); await api('session:create', { businessId: biz.value, name: name.value || undefined, kind: kind.value, prompt: prompt.value || undefined, preset: chosen ? chosen.name : undefined }); } }))]);
  name.focus();
}
async function openMcp() {
  const info = await api('mcp:info');
  modal([el('h3', { textContent: 'MCP：エージェントがこのアプリを操作する窓口' }),
    el('p', { textContent: `このアプリは、127.0.0.1:${info.port} で、MCP サーバーを開いています（この PC からのみ・トークン必須）。次のコマンドを、ターミナルで 1 回実行すると、Claude Code から、セッションの作成・読み取り・送信、ブラウザの操作、画面の撮影ができます。` }),
    el('code', { textContent: info.cmd.replace(/Bearer [0-9a-f]+/, 'Bearer ●●●●●●（コピーすると、本物が入ります）') }),
    el('p', { textContent: '※ 承認・確認だけの入力（y・はい・Enter のみ等）は、MCP から送れません。Claude Code の権限の承認は、人が、この画面で行います。' }),
    el('div', { className: 'btns' }, el('button', { textContent: '🔑 合言葉を作り直す…', title: '共通の合言葉を新しくする（押す前に確かめます）', onclick: () => openRegenToken(info) }),
      el('button', { textContent: 'コマンドをコピー', onclick: async () => { await api('mcp:copyCommand'); toast('コピーしました'); } }), el('button', { className: 'on', textContent: '閉じる', onclick: closeModal }))]);
}
// 共通の合言葉を作り直す（人だけ。MCP の道具には無い。新しい値は、画面に出さない。#227）
function regenTokenText(over) {
  return [
    '作り直すと、いまの合言葉は、すぐに使えなくなります。新しい合言葉は、画面に出しません（「コマンドをコピー」のときだけ、クリップボードに入ります）。',
    over ? 'Hub が起動したセッション（Claude Code）は、セッションごとの合言葉で動くので、そのまま使えます。'
      : 'Hub が起動したセッションも、登録した合言葉（claude mcp add）で Hub の MCP を使っています（「Hub の MCP だけ」で起動したものは、セッションごとの合言葉なので、そのまま使えます）。下の手順で登録し直してから、ほかの動いているセッションを再開してください。',
    'Hub の外で登録したもの（claude mcp add で入れたもの）は、次の手順で入れ直します：① この画面の「コマンドをコピー」 ② ターミナルで claude mcp remove buildersloop-hub -s user ③ コピーしたコマンドを貼って実行 ④ その Claude Code を起動し直す ⑤ ほかの文をコピーして、クリップボードを上書きする（クリップボードの履歴〔Win+V〕を使っていれば、その行も消す）。',
    '合言葉が、ほかの人や AI に知られたかもしれないとき（画面の写し・記録に出た・PC をなくした など）に使います。',
  ];
}
function openRegenToken(info) {
  modal([el('h3', { textContent: '🔑 共通の合言葉を作り直す' }),
    ...regenTokenText(!!info.override).map((t) => el('p', { textContent: t })),
    el('div', { className: 'btns' }, el('button', { textContent: 'やめる', onclick: openMcp }),
      el('button', { className: 'on', textContent: '作り直す', onclick: async () => {
        try { await api('mcp:regenToken'); toast('作り直しました。Hub の外で登録したものは、入れ直してください'); }
        catch (e) { toast('作り直せませんでした：' + ((e && e.message) || e)); }
        openMcp();
      } }))]);
}

// ---------------------------------------------------------------- 軽さ（Rust 版）：メモリの使い方と、軽くする設定（人だけが変える）
const MEM = { at: 0, byId: {}, hub: 0, total: 0 };
async function refreshMemory() {
  if (document.hidden) return;
  const r = await window.hub.invoke('ui:memory');
  if (!r.ok) return;
  MEM.at = Date.now(); MEM.hub = r.value.hub.mb; MEM.total = r.value.totalMb;
  MEM.byId = Object.fromEntries(r.value.sessions.map((x) => [x.id, x]));
  const b = $('#btnLight');
  if (b) b.textContent = `軽さ ${MEM.total}MB`;
}
async function openLight() {
  await refreshMemory();
  const mins = el('input', { type: 'number', min: 0, max: 1440, value: S.settings.sleepIdleMin || 0, style: 'width:80px' });
  const low = el('input', { type: 'checkbox', checked: !!S.settings.lowMemory });
  const rows = S.sessions.filter((s) => s.kind === 'claude').map((s) => {
    const m = MEM.byId[s.id];
    const mode = el('input', { type: 'checkbox', checked: s.mcpMode === 'hub-only', title: 'Hub が渡す MCP（Hub 自身・接続）だけで起動する。Playwright など、ユーザー設定の MCP を、このセッションでは起動しない（次の起動から）' });
    mode.onchange = () => api('session:mcpMode', s.id, mode.checked ? 'hub-only' : 'all');
    return el('tr', {},
      el('td', { textContent: s.name }),
      el('td', { textContent: s.status === 'running' ? `${m ? m.mb : '…'} MB` : (s.lastExit && s.lastExit.reason === 'slept' ? '休止中' : '停止中'), style: 'text-align:right' }),
      el('td', {}, el('label', {}, mode, ' Hub の MCP だけ')),
      el('td', {}, s.status === 'running' ? el('button', { textContent: '休ませる', title: '止める（会話は残る。連絡が来たら起こす・▶ で続きから再開）', onclick: async () => { await api('session:sleep', s.id); closeModal(); } }) : ''));
  });
  modal([el('h3', { textContent: '軽さ：メモリの使い方と、軽くする設定' }),
    el('p', { textContent: `Hub 自身（画面を含む）：${MEM.hub} MB ／ 全体：${MEM.total} MB。claude は、1 つで 500MB ほど使います（会話が長いほど大きい）。動いていない会話を休ませるのが、いちばん効きます。` }),
    el('table', { style: 'width:100%;border-collapse:collapse;font-size:13px' }, el('tr', {}, el('th', { textContent: 'セッション', style: 'text-align:left' }), el('th', { textContent: 'メモリ' }), el('th', { textContent: 'MCP' }), el('th', {})), ...rows),
    el('label', {}, '休ませる：', mins, ' 分、動きが無い会話を止める（0＝しない。画面に開いている会話・確認の画面が出ている会話・作業中の会話・裏でコマンドやサーバーを動かしている会話は止めない。仲間から連絡が来たら起こす。Hub を開き直したあとは起こさない）'),
    el('p', { textContent: '※ 裏のサブエージェントや、待ち合わせ（あとで起きる約束）は見分けられません。そうした使い方をする会話があるときは、分数を長めにするか、0（しない）にしてください。', style: 'color:#d7ba7d;font-size:12px' }),
    el('label', {}, low, ' 省メモリの設定（使い終わったメモリを、すぐ返す。少しだけ効く。次の起動から）'),
    el('div', { className: 'btns' }, el('button', { textContent: '閉じる', onclick: closeModal }),
      el('button', { className: 'on', textContent: '保存', onclick: async () => { const v = await api('settings:light', { sleepIdleMin: Number(mins.value) || 0, lowMemory: low.checked }); S.settings = { ...S.settings, ...v }; closeModal(); toast('保存しました'); } }))]);
}

// ---------------------------------------------------------------- 組織のルール（人だけが変える。全セッションの自己紹介・セットアップ担当・CLAUDE.md の雛形に入る）
function openOrgRules() {
  const ta = el('textarea', { value: S.settings.orgRules || '', style: 'height:180px', placeholder: '1 行に 1 つ。例：\n使うアカウントは example-work のみ（個人のアカウントは使わない）。\n外部への投稿・送信は、内容を見せて、名指しの承認のあとだけ。' });
  modal([el('h3', { textContent: '📜 組織のルール' }),
    el('p', { textContent: 'ここに書いたルールは、Hub が起動するすべての Claude Code（自己紹介）・セットアップ担当・CLAUDE.md の雛形に入ります。エージェント（MCP）からは、読めますが、変えられません。' }),
    ta,
    el('p', { style: 'color:#8a8a8a;font-size:12px', textContent: '変えたあとに起動・再開したセッションから効きます（動いているセッションには、下の「知らせる」を押したときだけ届きます）。2000 文字まで。' }),
    el('div', { className: 'btns' }, el('button', { textContent: 'キャンセル', onclick: closeModal }),
      el('button', { className: 'on', textContent: '保存', onclick: async () => {
        const r = await window.hub.invoke('settings:orgRules', ta.value);
        if (!r.ok) return toast(r.error);
        S.settings = r.value; renderSide(); renderAcct(); toast('保存しました'); refreshOrgFiles(); drawOrgFiles(); } })),
    orgFileSection()], true);
  ta.focus();
}

// ---------------------------------------------------------------- 事業の管理（事業・フォルダ・CLAUDE.md）
// 行単位の差分 lineDiff は linediff.js（決裁箱と単体試験が使う）
const fmtTime = (t) => new Date(t).toLocaleString('ja-JP', { hour12: false });

async function openBizEditorNew() {
  const f = (ph) => el('input', { placeholder: ph });
  const id = f('id（英小文字・数字・-・_ ／ 例：newapp）'), name = f('名前（例：新しいアプリ）'), cwd = f('作業フォルダ（実在するフォルダ。例：C:\\work\\newapp）');
  const color = el('input', { type: 'color', value: '#9cdcfe' }), note = el('textarea', { placeholder: '事業のメモ（任意）' });
  modal([el('h3', { textContent: '＋ 事業を追加' }), el('label', { textContent: 'id' }), id, el('label', { textContent: '名前' }), name, el('label', { textContent: '作業フォルダ' }), cwd,
    el('label', { textContent: '色' }), color, el('label', { textContent: 'メモ' }), note,
    el('p', { textContent: '追加したあと、「🏛 経営」の「事業」のタブ（事業の設定）で、CLAUDE.md の雛形を入れられます。' }),
    el('div', { className: 'btns' }, el('button', { textContent: 'キャンセル', onclick: closeModal }),
      el('button', { className: 'on', textContent: '追加', onclick: async () => { const r = await window.hub.invoke('business:upsert', { id: id.value.trim(), name: name.value.trim(), cwd: cwd.value.trim() || undefined, color: color.value, note: note.value });
        if (!r.ok) return toast(r.error); closeModal(); S.current = id.value.trim(); await api('ui:set', { currentBusiness: S.current }); openBizManager(S.current); } }))]);
  id.focus();
}

// ---------------------------------------------------------------- 事業の設定（V10.1・#78：前の「🗂 事業の管理」を、「🏛 経営」の「事業」のタブへ移した）
// 事業の追加・名前・作業フォルダ・色・メモ・登録フォルダ・CLAUDE.md の編集。人の画面だけ（IPC：business:*）。
// AI が出した CLAUDE.md の変更案は、決裁箱（inbox.js）で、差分を見て反映・却下する（不変条件 2）。
let bizSetId = '';          // 事業の設定で選んでいる事業（開き直しても、そのまま）
const bizSetDir = {};       // 事業ごとに、CLAUDE.md で選んでいる場所
// 事業の設定の書きかけ（保存していない名前・作業フォルダ・色・メモ・CLAUDE.md）。経営の画面の描き直し（決裁箱の操作・タブ・「更新」・事業のボタン・
// 「＋ 事業を追加」・閉じる）の前に確かめる。いま出している事業の設定に書きかけがあるかを返す関数（出していなければ null）
let bizSetDirty = null;
function bizSetLeaveOk() {
  if (!bizSetDirty || !bizSetDirty()) return true;
  if (!confirm('事業の設定に、保存していない書きかけ（名前・作業フォルダ・色・メモ・CLAUDE.md のどれか）があります。画面を描き直すと、消えます。よいですか？\n（「キャンセル」なら、いまの画面のまま残します）')) return false;
  bizSetDirty = null;
  return true;
}
// 左の一覧の「🗂 事業の設定」・事業を追加したあと：「🏛 経営」の「事業」のタブの、事業の設定を開く（全社の事業が無くても開ける）
function openBizManager(bid) {
  if (bid) bizSetId = bid;
  coTab = 'biz';
  coFocus = 'bizset';
  openCompany('all');
}
async function reloadState() {
  const r = await window.hub.invoke('state:get');
  if (r.ok) { apply(r.value); renderSide(); renderAcct(); }
}
async function coBizSettings() {
  const box = el('div', { className: 'cobox bizset' });
  box.dataset.co = 'bizset';
  const draw = async () => box.replaceChildren(...await bizSetBody(draw));
  await draw();
  return box;
}
async function bizSetBody(draw) {
  const head = el('div', { className: 'corow' }, el('b', { textContent: '🗂 事業の設定' }),
    el('span', { className: 'codim', textContent: '名前・作業フォルダ・色・メモ・登録フォルダ・CLAUDE.md。ここは人の画面だけです（AI は、CLAUDE.md を変更案として出すだけ）。' }),
    el('span', { className: 'grow' }), el('button', { textContent: '＋ 事業を追加', onclick: openBizEditorNew }));
  const all = S.businesses;
  if (!all.length) return [head, el('div', { className: 'codim', textContent: '事業が、まだありません。「＋ 事業を追加」から作れます。' })];
  const cur = all.find((b) => b.id === (bizSetId || S.current)) || all[0];
  bizSetId = cur.id;
  let mdDirty = () => false;   // CLAUDE.md の書きかけ（保存していない変更）があるか（下で決める）
  const name = el('input', { value: cur.name }), cwd = el('input', { value: cur.cwd }), color = el('input', { type: 'color', value: /^#[0-9a-f]{6}$/i.test(cur.color) ? cur.color : '#9cdcfe' });
  const note = el('textarea', { value: cur.note || '' });
  const color0 = color.value;
  const fieldsDirty = () => name.value !== cur.name || cwd.value !== cur.cwd || color.value !== color0 || note.value !== (cur.note || '');
  // この欄の中の操作で描き直す前に確かめる（md：CLAUDE.md の書きかけだけ見る。保存する欄の値は消えないとき）。確かめたら、外の確かめはもうしない
  const leave = (mdOnly) => {
    const md = mdDirty(), f = !mdOnly && fieldsDirty();
    if (!md && !f) return true;
    if (!confirm(`${[f ? '名前・作業フォルダ・色・メモ' : '', md ? 'CLAUDE.md' : ''].filter(Boolean).join('と、')}の書きかけ（保存していない変更）は、消えます。よいですか？`)) return false;
    bizSetDirty = null;
    return true;
  };
  const sel = el('select', { className: 'bizsel' }, ...all.map((b) => el('option', { value: b.id, textContent: b.name + (b.archived ? '（片付け済み）' : ''), selected: b.id === cur.id })));
  sel.onchange = () => { if (!leave()) { sel.value = cur.id; return; } bizSetId = sel.value; draw(); };
  // 保存したら、上の表・事業のボタンと、下の欄（作業フォルダ・登録フォルダ・CLAUDE.md の読み込み先）を、保存した値で描き直す。
  // 作業フォルダが変わったら、CLAUDE.md を新しい場所で読み直す（読み終えるまで「CLAUDE.md を保存」は押せない）
  const save = el('button', { className: 'on', textContent: '保存' });
  save.onclick = async () => {
    if (!leave(true)) return;
    const moved = cwd.value.trim() !== cur.cwd;
    save.disabled = true;
    const r = await window.hub.invoke('business:upsert', { id: cur.id, name: name.value, cwd: cwd.value, color: color.value, note: note.value });
    save.disabled = false;
    if (!r.ok) return toast(r.error);
    bizSetDirty = null;   // 欄の値は保存した（CLAUDE.md の書きかけは、上で確かめた）
    await reloadState();
    toast(moved ? '保存しました（作業フォルダが変わったので、登録フォルダと CLAUDE.md を、新しい場所で読み直します）' : '保存しました');
    if (moved) delete bizSetDir[cur.id];
    coFocus = 'bizset';
    openCompany('all');
  };
  const arch = el('button', { textContent: cur.archived ? '一覧に戻す' : '片付ける（隠す）', onclick: async () => {
    if (!cur.archived && !confirm(`「${cur.name}」を、一覧から隠しますか？（消えません。セッションと会話は残ります）`)) return;
    if (!leave()) return;
    const r = await window.hub.invoke('business:archive', cur.id, !cur.archived);
    if (!r.ok) return toast(r.error);
    bizSetDirty = null;
    await reloadState();
    coFocus = 'bizset';
    openCompany('all');
  } });

  // 登録フォルダ
  const dirs = cur.dirs || [{ label: '作業フォルダ', path: cur.cwd }];
  const redraw = async () => { bizSetDirty = null; await reloadState(); draw(); };
  const dirRows = dirs.map((d, i) => el('div', { className: 'bizdir' },
    el('span', { className: 'bizdirl', textContent: d.label, title: d.label }), el('code', { className: 'bizdirp', textContent: d.path }),
    el('button', { textContent: '開く', onclick: () => api('business:dirOpen', cur.id, i) }),
    i === 0 ? '' : el('button', { textContent: '外す', onclick: async () => { if (!leave()) return; const r = await window.hub.invoke('business:dirDelete', cur.id, d.label); if (!r.ok) return toast(r.error); redraw(); } })));
  const nl = el('input', { className: 'bizdirnl', placeholder: 'ラベル（例：ソース（正））' }), np = el('input', { placeholder: 'フォルダのパス' });
  const addDir = el('div', { className: 'bizdiradd' }, nl, np, el('button', { textContent: '追加', onclick: async () => {
    if (!leave()) return;
    const r = await window.hub.invoke('business:dirUpsert', cur.id, nl.value.trim(), np.value.trim()); if (!r.ok) return toast(r.error); redraw(); } }));

  // CLAUDE.md（その場所の、いまのファイルを読んで、人が書く。AI の変更案は、決裁箱）
  const lr = await window.hub.invoke('business:claudeList', cur.id);
  const info = lr.ok ? lr.value : { files: [], parents: [], pending: [] };
  const dirSel = el('select', {}, ...info.files.map((f) => el('option', { value: f.dir, textContent: `${f.label}　${f.exists ? `（${f.bytes} バイト）` : '（まだない）'}` })));
  if (bizSetDir[cur.id] && info.files.some((f) => f.dir === bizSetDir[cur.id])) dirSel.value = bizSetDir[cur.id];
  const ta = el('textarea', { className: 'bizmd' });
  const status = el('div', { className: 'codim bizmdst' });
  let loaded = null;   // 読み込んだ中身（書きかけの判定）
  mdDirty = () => loaded !== null && ta.value !== loaded;
  bizSetDirty = () => ta.isConnected && (fieldsDirty() || mdDirty());
  const saveMd = el('button', { className: 'on', textContent: 'CLAUDE.md を保存（バックアップつき）', disabled: true });
  const tmpl = el('button', { textContent: '雛形を入れる', disabled: true });
  let lastDir = dirSel.value;
  const load = async () => {
    saveMd.disabled = true; tmpl.disabled = true; loaded = null;
    const want = dirSel.value;
    status.textContent = '読み込んでいます…';
    const r = await window.hub.invoke('business:claudeGet', cur.id, want);
    if (dirSel.value !== want) return;   // 読んでいるあいだに、別の場所を選んだ
    if (!r.ok) { status.textContent = r.error; ta.value = ''; return; }
    ta.value = r.value.content;
    loaded = ta.value;
    status.textContent = r.value.exists ? `読み込みました：${r.value.file}` : `まだありません：${r.value.file}（雛形を入れて、保存すると作られます）`;
    saveMd.disabled = false; tmpl.disabled = false;
  };
  dirSel.onchange = () => { if (!leave(true)) { dirSel.value = lastDir; return; } lastDir = dirSel.value; bizSetDir[cur.id] = dirSel.value; load(); };
  saveMd.onclick = async () => {
    if (!confirm('CLAUDE.md を、この内容で書き込みます。以後、その場所で起動する Claude Code が、これを読みます。よいですか？（元の内容は、バックアップに残ります）')) return;
    saveMd.disabled = true;
    const r = await window.hub.invoke('business:claudeSet', cur.id, dirSel.value, ta.value);
    if (!r.ok) { saveMd.disabled = false; return toast(r.error); }
    toast(r.value.backup ? '保存しました（バックアップ済み）' : '作成しました');
    bizSetDir[cur.id] = dirSel.value;
    // 上の欄（名前など）に書きかけがあれば、描き直さずに、読み込んだ中身だけを保存した値にする（書きかけを消さない）
    if (fieldsDirty()) { loaded = ta.value; status.textContent = `保存しました：${r.value.file || ''}`; saveMd.disabled = false; return; }
    bizSetDirty = null;
    draw();
  };
  tmpl.onclick = async () => { const r = await window.hub.invoke('business:claudeTemplate', cur.id); if (r.ok) { ta.value = r.value; toast('雛形を入れました（保存するまで、書き込まれません）'); } else toast(r.error); };
  const hist = el('button', { textContent: 'バックアップ一覧', onclick: async () => { const r = await window.hub.invoke('business:claudeBackups', cur.id); toast(r.ok && r.value.length ? r.value.slice(0, 5).join(' ／ ') : 'バックアップはまだありません'); } });
  const pend = info.pending || [];
  load();
  return [head,
    el('div', { className: 'corow' }, el('span', { className: 'codim', textContent: '事業' }), sel, ...(cur.archived ? [el('span', { className: 'cowarn', textContent: '片付け済み（一覧に出ていません）' })] : [])),
    el('div', { className: 'bizgrid' }, el('label', { textContent: '名前' }), name, el('label', { textContent: '作業フォルダ' }), cwd, el('label', { textContent: '色' }), color, el('label', { textContent: 'メモ（事業の申し送り）' }), note),
    el('div', { className: 'corow' }, save, arch),
    el('h4', { className: 'coh', textContent: '登録フォルダ（エージェントが読めるのは、ここに登録した中だけ）' }), ...dirRows, addDir,
    el('h4', { className: 'coh', textContent: 'CLAUDE.md（その場所で起動した Claude Code が、最初に読む指示書）' }),
    ...(lr.ok ? [] : [el('div', { className: 'costop', textContent: 'CLAUDE.md の場所を読めませんでした：' + lr.error })]),
    ...(pend.length ? [el('div', { className: 'cobox warn corow' }, el('span', { textContent: `この事業の CLAUDE.md に、AI からの変更案が ${pend.length} 件あります。差分を見て、反映か却下を選ぶのは、上の「決裁箱」です。` }), el('span', { className: 'grow' }),
      el('button', { textContent: '決裁箱で見る', onclick: () => { ibUser.claudemd = true; const s = $('#modal [data-co="ib-claudemd"]'); if (s) { s.open = true; s.scrollIntoView({ block: 'start' }); } } }))] : []),
    ...(info.parents.length ? [el('div', { className: 'coattn bizpar', textContent: '親フォルダにも、CLAUDE.md があります（これも読まれます）：' + info.parents.join('、') })] : []),
    dirSel, status, ta, el('div', { className: 'corow' }, saveMd, tmpl, hist)];
}

// ---------------------------------------------------------------- 共同作業ボード
let lastBoard = null;
function badge(b) {
  const n = (b.conflicts || []).length;
  const btn = $('#btnBoard');
  btn.textContent = n ? `⚠ 競合 ${n}` : '共同作業';
  btn.style.background = n ? '#7a2e22' : '';
  btn.style.borderColor = n ? '#e0674d' : '';
}
async function refreshBoard() {
  if (document.hidden) return lastBoard;
  const r = await window.hub.invoke('ui:board');
  if (r.ok) { lastBoard = r.value; badge(r.value); }
  return lastBoard;
}
function minutes(m) { return m == null ? '' : m < 1 ? 'いま' : `${m}分前`; }
async function openBoard() {
  const b = await refreshBoard();
  if (!b) return;
  const rows = b.sessions.filter((s) => s.status === 'running' || s.editing.length || s.claims.length).map((s) => el('div', { style: 'margin:8px 0;padding:8px;border:1px solid #444;border-radius:6px' },
    el('div', { style: 'font-weight:700' }, `${s.working ? '● ' : '○ '}${s.name}　`, el('span', { style: 'color:#8a8a8a;font-weight:400', textContent: `${bizOf(s.business).name} ／ ${s.status === 'running' ? '動作中' : '停止中'}` })),
    s.doing ? el('div', { style: 'color:#8a8a8a;font-size:12px;margin-top:3px', textContent: '指示：' + cutHead(s.doing, 110) }) : '',
    s.editing.length ? el('div', { style: 'font-size:12px;margin-top:4px', textContent: '編集：' + s.editing.slice(0, 6).map((e) => `${e.path.split(/[\\/]/).slice(-2).join('/')}（${minutes(e.minutesAgo)}）`).join('、') }) : '',
    s.claims.length ? el('div', { style: 'font-size:12px;color:#dcdcaa', textContent: '宣言：' + s.claims.map((c) => c.areas.join('、') + (c.summary ? `（${c.summary}）` : '')).join(' ／ ') }) : '',
    s.commands.length ? el('div', { style: 'font-size:11px;color:#8a8a8a', textContent: '実行：' + s.commands.join(' ｜ ') }) : ''));
  const conf = (b.conflicts || []).map((c) => el('div', { style: 'margin:6px 0;padding:8px;border:1px solid #e0674d;border-radius:6px;background:#3a2420' },
    el('div', { style: 'font-weight:700;color:#e0674d', textContent: `⚠ ${c.kind === 'file' ? '同じファイル' : c.kind === 'area' ? '同じフォルダ' : '宣言の重なり'}：${c.a.name} と ${c.b.name}` }),
    el('div', { style: 'font-size:12px', textContent: c.paths.slice(0, 5).join('\n') })));
  modal([el('h3', { textContent: '共同作業ボード' }),
    el('p', { textContent: '各セッションの会話の記録から、いま何をしているかを自動で読み取っています。同じ場所を触っていたら、競合として出ます。' }),
    ...(conf.length ? conf : [el('p', { style: 'color:#4ec9b0', textContent: '✔ いまのところ、競合はありません。' })]),
    ...(rows.length ? rows : [el('p', { textContent: '動いているセッションがありません。' })]),
    el('div', { className: 'btns' }, el('button', { textContent: '更新', onclick: openBoard }), el('button', { className: 'on', textContent: '閉じる', onclick: closeModal }))]);
}

// ---------------------------------------------------------------- MCP の接続（サービスを選んで、セッションごとにつなぐ）
async function openConnManager() {
  const conns = await api('mcp:conns');
  const cat = await api('mcp:catalog');
  const rows = conns.map((c) => el('div', { style: 'display:flex;gap:6px;align-items:center;margin:4px 0;padding:6px 8px;border:1px solid #444;border-radius:6px' },
    el('div', { style: 'flex:1;min-width:0' },
      el('div', { style: 'font-weight:700', textContent: c.name }),
      el('div', { style: 'font-size:12px;color:#8a8a8a;overflow:hidden;text-overflow:ellipsis;white-space:nowrap', textContent: c.type === 'http' ? c.url : `${c.command} ${(c.args || []).join(' ')}` }),
      el('div', { style: 'font-size:12px;color:' + (c.ok ? '#4ec9b0' : '#e0674d'), textContent: c.ok ? '✔ 設定済み' : '⚠ 秘密の値が未設定：' + c.secretNames.filter((n) => !c.secretSet.includes(n)).join('、') })),
    el('button', { textContent: '編集', onclick: () => openConnEditor(c, cat.find((x) => x.id === c.catalogId)) }),
    el('button', { textContent: '削除', onclick: async () => { if (!confirm(`接続「${c.name}」を削除します。使っているセッションからも外れます。よいですか？`)) return; await api('mcp:connDelete', c.id); openConnManager(); } })));
  const sel = el('select', {}, ...cat.map((x) => el('option', { value: x.id, textContent: x.label })));
  const note = el('div', { style: 'font-size:12px;color:#8a8a8a;margin-top:4px', textContent: cat[0].note });
  sel.onchange = () => { note.textContent = cat.find((x) => x.id === sel.value).note; };
  modal([el('h3', { textContent: 'MCP の接続' }),
    el('p', { textContent: 'ここで、つなぐサービスを登録します。どのセッションで使うかは、セッションの行の「🔌」で選びます（セッションごとに、別々に）。秘密の値（トークン）は、この PC の暗号化された場所に保存し、画面にも、AI にも、出しません。' }),
    ...(rows.length ? rows : [el('p', { textContent: 'まだ、接続がありません。下から追加します。' })]),
    el('h4', { textContent: '＋ サービスを追加', style: 'margin:14px 0 4px;color:#8a8a8a' }),
    el('div', { style: 'display:flex;gap:6px' }, sel, el('button', { className: 'on', textContent: '追加', onclick: () => openConnEditor(null, cat.find((x) => x.id === sel.value)) })), note,
    el('div', { className: 'btns' }, el('button', { className: 'on', textContent: '閉じる', onclick: closeModal }))]);
}
function openConnEditor(c, tmpl) {
  tmpl = tmpl || {};
  const type = c ? c.type : tmpl.type;
  const name = el('input', { value: c ? c.name : (tmpl.id && !/^(custom|fetch)/.test(tmpl.id) ? tmpl.id : ''), placeholder: '名前（英数字・-・_）。例：github' });
  const url = el('input', { value: c ? c.url : (tmpl.url || ''), placeholder: 'https://…/mcp' });
  const command = el('input', { value: c ? c.command : (tmpl.command || ''), placeholder: 'コマンド（例：cmd）' });
  const args = el('textarea', { value: (c ? c.args : (tmpl.args || [])).join('\n'), placeholder: '引数（1行に1つ）', style: 'height:84px' });
  const pe = c ? { ...(c.plainEnv || {}) } : {};
  for (const k of tmpl.plainEnvNames || []) if (!(k in pe)) pe[k] = '';
  const plain = el('textarea', { value: Object.entries(pe).map(([k, v]) => `${k}=${v}`).join('\n'), placeholder: '秘密でない環境変数（1行に KEY=値）', style: 'height:60px' });
  const names = el('input', { value: (c ? c.secretNames : (tmpl.secretNames || [])).join(', '), placeholder: type === 'http' ? '秘密の値にするヘッダー名（例：Authorization）' : '秘密の値にする環境変数名（例：GITHUB_PERSONAL_ACCESS_TOKEN）' });
  const box = el('div', {});
  const inputs = {};
  const renderSecrets = () => {
    box.replaceChildren();
    for (const n of names.value.split(',').map((x) => x.trim()).filter(Boolean)) {
      const already = c && (c.secretSet || []).includes(n);
      const inp = inputs[n] || (inputs[n] = el('input', { type: 'password', autocomplete: 'off', spellcheck: false }));
      inp.placeholder = already ? '設定済み（空のままなら、変えません）' : (type === 'http' ? '値（例：Bearer xxxx）' : '値（トークンなど）');
      box.append(el('label', { textContent: n }), inp);
    }
  };
  names.oninput = renderSecrets;
  renderSecrets();
  const save = async () => {
    const secrets = {};
    for (const [k, v] of Object.entries(inputs)) if (v.value && names.value.split(',').map((x) => x.trim()).includes(k)) secrets[k] = v.value;
    const plainEnv = {};
    for (const ln of plain.value.split('\n')) { const m = ln.match(/^\s*([A-Z_][A-Z0-9_]*)\s*=\s*(.*)$/); if (m && m[2] !== '') plainEnv[m[1]] = m[2]; }
    const payload = { id: c ? c.id : undefined, name: name.value.trim(), catalogId: c ? c.catalogId : (tmpl.id || null), type, secretNames: names.value.split(',').map((x) => x.trim()).filter(Boolean), secrets,
      ...(type === 'http' ? { url: url.value.trim() } : { command: command.value.trim(), args: args.value.split('\n').map((x) => x.trim()).filter(Boolean), plainEnv }) };
    const r = await window.hub.invoke('mcp:connUpsert', payload);
    if (!r.ok) return toast(r.error);
    toast('保存しました（秘密の値は、暗号化して保存）');
    openConnManager();
  };
  modal([el('h3', { textContent: (c ? '接続を編集：' : '接続を追加：') + (tmpl.label || '') }),
    tmpl.note ? el('p', { textContent: tmpl.note }) : '',
    el('label', { textContent: '名前' }), name,
    ...(type === 'http' ? [el('label', { textContent: 'URL' }), url] : [el('label', { textContent: 'コマンド' }), command, el('label', { textContent: '引数（1行に1つ）' }), args, el('label', { textContent: '環境変数（秘密でないもの）' }), plain]),
    el('label', { textContent: type === 'http' ? '秘密にするヘッダー名（カンマ区切り）' : '秘密にする環境変数名（カンマ区切り）' }), names, box,
    el('div', { className: 'btns' }, el('button', { textContent: '戻る', onclick: openConnManager }), el('button', { className: 'on', textContent: '保存', onclick: save }))]);
  name.focus();
}
async function openSessionMcp(s) {
  const info = await api('session:mcpGet', s.id);
  const checks = info.conns.map((c) => ({ c, box: el('input', { type: 'checkbox', checked: info.ids.includes(c.id), style: 'width:auto' }) }));
  modal([el('h3', { textContent: `MCP の接続：${s.name}` }),
    el('p', { textContent: 'このセッションで使うサービスを選びます。選んだものだけが、このセッションにつながります（ほかのセッションには、影響しません）。' }),
    ...(checks.length ? checks.map(({ c, box }) => el('label', { style: 'display:flex;gap:8px;align-items:center;margin:6px 0;color:#d4d4d4;font-size:13px' }, box, el('span', { textContent: `${c.name}　${c.ok ? '' : '（⚠ 秘密の値が未設定）'}` })))
      : [el('p', { textContent: 'まだ、接続がありません。先に「接続」で登録してください。' })]),
    s.status === 'running' ? el('p', { style: 'color:#dcdcaa', textContent: '※ 動いているセッションに反映するには、再起動が要ります（会話は、続きから再開されます）。' }) : '',
    el('div', { className: 'btns' }, el('button', { textContent: '接続の管理', onclick: openConnManager }), el('button', { textContent: 'キャンセル', onclick: closeModal }),
      el('button', { className: 'on', textContent: '保存', onclick: async () => {
        await api('session:mcpSet', s.id, checks.filter((x) => x.box.checked).map((x) => x.c.id));
        closeModal();
        if (s.status === 'running' && confirm('いますぐ、このセッションを再起動しますか？（会話は、続きから再開されます）')) { await api('session:stop', s.id); setTimeout(() => api('session:start', s.id).catch(() => {}), 2500); }
        else toast('保存しました');
      } }))]);
}

// ---------------------------------------------------------------- 会話の記録（人の画面だけ。MCP からは読めない）
function fmtClock(at) {
  if (!at) return '--:--:--';
  const d = new Date(at);
  return Number.isNaN(d.getTime()) ? String(at).slice(11, 19) || '--:--:--' : d.toTimeString().slice(0, 8);
}
// ツールの名前の一覧を、出た順に「Bash×3、Read」の形にまとめる
function toolSummary(tools) {
  const m = new Map();
  for (const t of tools || []) m.set(t, (m.get(t) || 0) + 1);
  return [...m].map(([t, n]) => (n > 1 ? `${t}×${n}` : t)).join('、');
}
async function openChatLog() {
  const info = await api('chatlog:info');
  const toggle = el('input', { type: 'checkbox', checked: !!info.enabled, style: 'width:auto' });
  const toggleLbl = el('span', { textContent: info.enabled ? '残す' : '残さない' });
  toggle.onchange = async () => {
    const next = await api('chatlog:set', { enabled: toggle.checked });
    toggleLbl.textContent = next.enabled ? '残す' : '残さない';
    S.settings.chatLog = next.enabled;
    toast(next.enabled ? '会話の記録を「残す」にしました' : '会話の記録を「残さない」にしました');
  };
  const daySel = el('select', { style: 'min-width:130px' });
  const fillDays = (days, keep) => {
    daySel.replaceChildren(...(days.length ? days.map((d) => el('option', { value: d, textContent: d })) : [el('option', { value: '', textContent: '（記録なし）' })]));
    if (keep && days.includes(keep)) daySel.value = keep;
  };
  fillDays(info.days || []);

  const bizSel = el('select', { style: 'max-width:180px' },
    el('option', { value: '', textContent: 'すべての事業' }),
    ...S.businesses.map((b) => el('option', { value: b.id, textContent: b.name })));
  const sessSel = el('select', { style: 'max-width:180px' });
  const fillSessions = () => {
    const prev = sessSel.value;
    const bid = bizSel.value;
    const list = S.sessions.filter((s) => !bid || s.businessId === bid);
    sessSel.replaceChildren(el('option', { value: '', textContent: 'すべてのセッション' }), ...list.map((s) => el('option', { value: s.id, textContent: s.name })));
    if (list.some((s) => s.id === prev)) sessSel.value = prev;
  };
  fillSessions();
  const qInp = el('input', { placeholder: '言葉で探す', style: 'flex:1;min-width:160px' });
  const stat = el('div', { style: 'color:#8a8a8a;font-size:12px;margin:4px 0' });
  const listBox = el('div', { className: 'cl-list' });

  const kindLabel = (r) => {
    if (r.kind === 'user') return [r.fromAgent ? '人(連絡)' : '人', 'cl-k-user'];
    if (r.kind === 'claude') return ['Claude', 'cl-k-claude'];
    if (r.kind === 'tools') return ['ツール', 'cl-k-tools'];
    if (r.kind === 'send') return ['連絡', 'cl-k-send'];
    if (r.kind === 'summary') return ['要約', 'cl-k-summary'];
    return [r.kind || '', ''];
  };
  const statusLabel = (st) => st === 'queued' ? '[預かり]' : st === 'delivered' ? '[配達]' : '[送信]';

  let seq = 0;
  const load = async () => {
    const my = ++seq;
    const day = daySel.value;
    if (!day) {
      stat.textContent = '記録はまだありません。';
      listBox.replaceChildren(el('div', { style: 'color:#8a8a8a;padding:12px;text-align:center', textContent: '会話の記録はまだありません（5 秒ごとに自動で写します）。' }));
      return;
    }
    const rows = await api('chatlog:read', { day, business: bizSel.value || undefined, session: sessSel.value || undefined, q: qInp.value.trim() || undefined, limit: 2000 });
    if (my !== seq) return;
    stat.textContent = `${day}：${rows.length} 件を表示（新しい順・最大 2000 件）`;
    if (!rows.length) {
      listBox.replaceChildren(el('div', { style: 'color:#8a8a8a;padding:12px;text-align:center', textContent: '条件に合う記録はありません。' }));
      return;
    }
    listBox.replaceChildren(...rows.map((r) => {
      const [kl, kc] = kindLabel(r);
      const who = r.kind === 'send' ? `${r.from || '不明'} → ${r.to || ''}` : (r.name || '');
      const body = r.kind === 'tools' ? toolSummary(r.tools) : r.kind === 'send' ? `${statusLabel(r.status)} ${r.text || ''}` : (r.text || '');
      const tip = [r.businessName, r.role ? `役割：${r.role}` : '', r.session ? `ID：${r.session}` : ''].filter(Boolean).join(' ／ ');
      return el('div', { className: 'cl-row' },
        el('span', { className: 'cl-time', textContent: fmtClock(r.at), title: r.at || '' }),
        el('span', { className: 'cl-name', textContent: who, title: tip }),
        el('span', { className: 'cl-kind ' + kc, textContent: kl }),
        el('span', { className: 'cl-text', textContent: body }));
    }));
  };

  let timer = null;
  daySel.onchange = load;
  bizSel.onchange = () => { fillSessions(); load(); };
  sessSel.onchange = load;
  qInp.oninput = () => { clearTimeout(timer); timer = setTimeout(load, 200); };
  qInp.onkeydown = (e) => { if (e.key === 'Enter') { clearTimeout(timer); load(); } };

  const reloadBtn = el('button', { textContent: '更新', onclick: async () => { const cur = daySel.value; const fresh = await api('chatlog:info'); fillDays(fresh.days || [], cur); load(); } });
  const openDirBtn = el('button', { textContent: 'フォルダを開く', onclick: () => api('chatlog:openDir') });

  modal([
    el('h3', { textContent: '📒 会話の記録' }),
    el('div', { style: 'display:flex;flex-wrap:wrap;gap:10px;align-items:center;justify-content:space-between;margin-bottom:6px' },
      el('label', { style: 'display:inline-flex;gap:6px;align-items:center;margin:0;color:#d4d4d4;font-size:13px;cursor:pointer' }, toggle, '会話を記録する（', toggleLbl, '）'),
      el('div', { style: 'display:flex;gap:6px;align-items:center' }, openDirBtn)),
    el('div', { style: 'font-size:12px;color:#8a8a8a;word-break:break-all;margin-bottom:4px', textContent: `置き場：${info.dir}（${info.sourceLabel || ''}）` }),
    el('div', { style: 'font-size:11px;color:#8a8a8a;margin-bottom:8px', textContent: '※ 人の発言・Claude の返事・使ったツールの名前・AI 同士の連絡を残します（ツールの引数や結果・thinking は残しません）。MCP からは読めません。秘密の値が入りうるため、フォルダの扱いに注意してください。' }),
    el('div', { className: 'cl-bar' }, daySel, bizSel, sessSel, qInp, reloadBtn),
    stat,
    listBox,
    el('div', { className: 'btns' }, el('button', { className: 'on', textContent: '閉じる', onclick: closeModal }))
  ], true);
  load();
}

// ---------------------------------------------------------------- 経営（全体・戦略部門・秘書と、事業ごとの管理）
// 形は、各事業の作業フォルダの company/（GOALS・TASK〔タスクの一覧〕・DECISIONS・APPROVALS・reports・STOP）。社長（Claude Code）が読み書きする。
// 人（オーナー）の仕事（目標を書く・承認／却下・緊急停止・日報を読む・社長と秘書の起動）を、ここで行う。エージェント（MCP）からは、読むだけ。
// AI が書いた文（やること・判断の記録・承認待ち・日報・計画の本文）は、Hub が見えない文字を ⟦?⟧ の印にして渡す。ここでは textContent でだけ出す。
// V10：社長は全社で 1 人（全体・戦略の事業の hq）。前の版の「事業の社長」（lead）は役なし（新しくは付けない）
const DEPT_OPTS = [['', '（部門なし）'], ['lead', '前の版の社長'], ['hq', '社長'], ['secretary', '秘書'], ['dev', '開発部'], ['qa', '品質保証部'], ['security', 'セキュリティ部'], ['marketing', 'マーケティング部']];
const DEPT_ICON = { lead: '👔 ', hq: '★ ', secretary: '✎ ' };
const HQ_ONLY_DEPTS = ['hq', 'secretary'];   // 全体・戦略の事業の中だけに置ける部門
const INV_MARK = '⟦?⟧';
const deptName = (d) => (DEPT_OPTS.find((x) => x[0] === d) || ['', ''])[1];
let coScope = 'all';
let coFocus = '';     // 経営の画面を開き直したときに見せる節（data-co の値）
const coDraft = {};   // 目標の書きかけ（事業 id → { text, base }）。画面を描き直しても残す
async function refreshCompanyBadge() {
  if (document.hidden) return;
  const r = await window.hub.invoke('company:badge');
  if (!r.ok) return;
  const changed = JSON.stringify(S.company) !== JSON.stringify(r.value);
  S.company = r.value;
  const t = coBadge(r.value);
  const b = $('#btnCompany');
  b.textContent = t.text;
  b.title = t.title;
  b.classList.toggle('attn', t.attn);
  b.classList.toggle('warnmark', t.warn);
  if (changed && $('#modal').classList.contains('hidden')) renderSide();
}
// 左の一覧の事業の行に出す、経営の印（計画・承認待ち・記録の無い [x]・停止）
function bizCompanyBadge(b) {
  const cb = S.company && S.company.by && S.company.by[b.id];
  const t = cb ? `${cb.plans ? '📝' + cb.plans : ''}${cb.pending ? '📋' + cb.pending : ''}${cb.unverified ? '⚠' + cb.unverified : ''}${cb.stopped ? '⏸' : ''}` : '';
  if (!t) return [];
  return [el('span', { className: 'bizco', textContent: t,
    title: `経営：${cb.plans ? `計画の承認待ち ${cb.plans} 件・` : ''}承認待ち ${cb.pending} 件${cb.unverified ? `・画面の承認の記録が無い [x] ${cb.unverified} 件` : ''}${cb.stopped ? '・停止中' : ''}（押すと「🏛 経営」）`,
    onclick: (e) => { e.stopPropagation(); openCompany(b.id); } })];
}
// 打鍵の印（body：端末の入れ物。xterm より先に、捕まえる段階で見る）。take(d)：onData の文字に付ける印
//  paste：貼り付け（Ctrl+V・メニュー・右クリック）／ime：IME で確定した文字（確定の文字と同じときだけ）／other：修飾キーつきの Enter など。印の無い 2 文字以上の塊は、Hub が会話での承認に使わない
function typedMarks(body) {
  let src = '', comp = '', ime = '', timer = 0, imeTimer = 0;
  // 同じ出来事の中で届く文字にだけ付ける（遅れて外す：付きすぎても、その行を使わないだけ）
  const set = (v) => { src = v; clearTimeout(timer); timer = setTimeout(() => { src = ''; }, 0); };
  body.addEventListener('paste', () => set('paste'), true);
  body.addEventListener('drop', () => set('paste'), true);
  body.addEventListener('keydown', (e) => { if (e.key === 'Enter' && (e.shiftKey || e.ctrlKey || e.altKey || e.metaKey)) set('other'); }, true);
  // IME の確定：WebView2（Chromium）は compositionend にだけ人の操作の印（isTrusted）を付けないので、その前の compositionupdate（印が付く）の文字と同じときだけ使う。
  // xterm は、確定の文字を、compositionend のあと（0 ミリ秒後）に送る。送られた文字が、確定の文字とちょうど同じときだけ、印を付ける（続けて打った文字が混ざれば、付かない）
  body.addEventListener('compositionstart', () => { comp = ''; }, true);
  body.addEventListener('compositionupdate', (e) => { if (e.isTrusted) comp = e.data || ''; }, true);
  body.addEventListener('compositionend', (e) => { ime = e.data && e.data === comp ? comp : ''; comp = ''; clearTimeout(imeTimer); imeTimer = setTimeout(() => { ime = ''; }, 50); }, true);
  return {
    paste: () => set('paste'),
    take: (d) => {
      if (src) return src;
      if (ime && d === ime) { ime = ''; return 'ime'; }
      return null;
    },
  };
}
const coH = (t) => el('h4', { className: 'coh', textContent: t });
// 全社の必ず守るルール（RULES.md。全社の事業の画面と、決裁箱で使う。crules.rs）：あなたが確かめた版（控え）だけを、全セッションに配る。
// 保存・確かめは、人の画面の IPC だけ（company:setRules・company:ackRules。MCP からはできない）。RULES.md の字は AI も書けるので、textContent だけで入れる
const coRulesDraft = {};   // 書きかけ（d：{ text, base }）。画面を描き直しても残す
function coRulesBox(c, after) {
  const file = c.rulesFile == null ? null : String(c.rulesFile), copy = String(c.rules || '');
  const dr = coRulesDraft.d;
  const ta = el('textarea', { className: 'cogoals', value: dr ? dr.text : (file ?? copy), spellcheck: false });
  // 保存の base：画面に出したファイルの中身（無いファイルは ""。null は渡さない。開いたあとに書かれたものを上書きしないため）
  ta.oninput = () => { coRulesDraft.d = { text: ta.value, base: coRulesDraft.d ? coRulesDraft.d.base : (file ?? '') }; };
  const run = async (ask, ch, args, msg) => {
    if (!confirm(ask)) return;
    const r = await window.hub.invoke(ch, ...args);
    if (!r.ok) return toast(r.error);
    delete coRulesDraft.d; toast(msg); after();
  };
  const at = c.rulesAt ? new Date(c.rulesAt).toLocaleString() : '';
  const state = c.rulesBroken ? el('div', { className: 'costop', textContent: '⚠ Hub に控えた字が壊れています（字と指紋が合わない など）。いまは、どのセッションにも配っていません。中身を見て「保存して確かめる」か「いまのファイルを確かめる」で、確かめ直してください。' })
    : c.rulesVerified === true ? el('div', { className: 'codim', textContent: `あなたが ${at} に確かめた版を、全セッションに配っています（自己紹介・最初の指示・組織のルールのファイルの、組織のルールのすぐあと。次に起動・再開したときから）。` })
    : c.rulesVerified === false ? el('div', { className: 'costop', textContent: `⚠ RULES.md が、${at} に確かめたあとに変わりました。配っているのは、確かめた版のままです。下の差を見て、いまのファイルを確かめ直すか、確かめた字でファイルを書き戻してください。` })
      : el('div', { className: 'costop', textContent: 'まだ確かめていません（いまは、どのセッションにも配っていません）。中身を見て「保存して確かめる」か「いまのファイルを確かめる」を押すと、その字を全セッションに配ります。' });
  let diff = [];
  if (c.rulesVerified === false && copy && file != null) {
    const lines = lineDiff(copy, file);
    diff = [goneBox(goneLines(copy, file), '確かめた版から消えた行'),
      lines ? el('pre', { className: 'ibdiffpre' }, ...lines.map((l) => el('div', { className: l.t === '+' ? 'dadd' : l.t === '-' ? 'ddel' : 'dsame', textContent: `${l.t} ${l.s}` })))
        : el('pre', { className: 'ibdiffpre ibfull' }, ...file.split('\n').map((x) => el('div', { className: 'dsame', textContent: x }))),
      el('div', { className: 'codim', textContent: lines ? '緑が足された行、赤が消えた行です（確かめた版とくらべて）。' : '差分を出せないほど大きいので、いまのファイルの全文を出しています。' })];
  } else if (c.rulesVerified === false && copy && file == null) {
    diff = [el('div', { className: 'costop', textContent: 'RULES.md が、無くなっているか、読めません。「確かめた字でファイルを書き戻す」で、確かめた版を書き直せます。' })];
  }
  const cando = file != null && c.rulesVerified !== true && !dr && !c.rulesFileInvisible;
  return [state,
    c.rulesFileError ? el('div', { className: 'costop', textContent: `RULES.md を読めません：${c.rulesFileError}` }) : '',
    c.rulesFileSkip ? el('div', { className: 'costop', textContent: `⚠ ${c.rulesFileSkip}` }) : '',
    c.rulesFileInvisible ? el('div', { className: 'costop', textContent: '⚠ RULES.md に、見えない文字（幅のない文字・文字の向きの制御など）があります。見た目と中身が違うおそれがあるので、「いまのファイルを確かめる」は使えません。中身を見て「保存して確かめる」と、見えない文字を除いて保存します。' }) : '',
    dr && dr.base !== (file ?? '') ? el('div', { className: 'costop', textContent: '⚠ 書きかけのあとに、RULES.md が変わりました。このままでは保存できません。「書きかけを捨てる」で、いまの内容を読み直してください。' })
      : dr ? el('div', { className: 'codim', textContent: '（保存していない書きかけがあります）' }) : '',
    ...diff,
    el('div', { className: 'codim', textContent: `組織のルールと食い違うときは、組織のルールが先です（RULES.md で、組織のルールの例外は作れません）。${c.rulesMax} 文字まで。` }),
    ta,
    el('div', { className: 'corow' },
      el('button', { className: 'on', textContent: '保存して確かめる', onclick: () => run('この字を RULES.md に保存して、あなたが確かめた版として、全セッションに配ります（次に起動・再開したときから）。よいですか？', 'company:setRules', [ta.value, (dr ? dr.base : file) ?? ''], '保存して、確かめました') }),
      dr ? el('button', { textContent: '書きかけを捨てる', onclick: () => { delete coRulesDraft.d; after(); } }) : '',
      cando ? el('button', { textContent: 'いまのファイルを確かめる', title: '上に出ているいまの RULES.md を、あなたが確かめた版として記録し、配ります', onclick: () => run('いまの RULES.md（上に出ている字）を、あなたが確かめた版として、全セッションに配ります。よいですか？', 'company:ackRules', [file], '確かめました') }) : '',
      c.rulesVerified === false && copy && !dr ? el('button', { textContent: '確かめた字でファイルを書き戻す', onclick: () => run('RULES.md を、あなたが前に確かめた字で書き戻します（いまのファイルの変更は消えます）。よいですか？', 'company:setRules', [copy, file ?? ''], '書き戻しました') }) : ''),
  ];
}
const coSection = (title, open, ...kids) => el('details', { className: 'cosec', open: !!open }, el('summary', { textContent: title }), ...kids.filter((k) => k !== ''));
const hasMark = (t) => String(t || '').includes(INV_MARK);
const markNote = (what) => el('div', { className: 'costop', textContent: `⚠ ${what}に、見えない文字（幅のない文字・文字の向きの制御）があります（${INV_MARK} の所）。見た目と中身が違うおそれがあります。` });
// 画面の操作を 1 つ行い、結果を出して、経営の画面を開き直す
async function coDo(ch, args, okMsg, reopen) {
  const r = await window.hub.invoke(ch, ...args);
  if (!r.ok) { toast(r.error); return null; }
  if (okMsg) toast(okMsg);
  refreshCompanyBadge();
  openCompany(reopen || coScope);
  return r.value;
}
function approvalRow(bid, bname, x, showBiz) {
  return el('div', { className: 'coitem' + (x.invisible ? ' warn' : '') },
    el('div', { className: 'cotext' }, ...apText(x, bname, showBiz),
      x.invisible ? el('div', { className: 'costop', textContent: `⚠ 見えない文字（幅のない文字・文字の向きの制御）があります（${INV_MARK} の所）。見た目と中身が違うおそれがあるので、承認できません。却下して、社長に書き直してもらってください。` }) : ''),
    el('div', { className: 'coacts' },
      el('button', { className: 'on', textContent: '承認', disabled: !!x.invisible, onclick: () => { if (confirm(`次を承認します。社長は、これを実行してよくなります。\n\n${apAsk(x)}\n\nよいですか？`)) coDo('company:approve', [bid, x.key], '承認しました（Hub に記録しました）'); } }),
      el('button', { textContent: '却下', onclick: () => { if (confirm(`次を却下します（APPROVALS.md から、この行を消します）。\n\n${apAsk(x)}\n\nよいですか？`)) coDo('company:reject', [bid, x.key], '却下しました'); } })));
}
// あなたが承認した行（実行待ち・実行済み）：どこで承認したか（画面・会話の 1 行）と、取り消し（まだ使われていない承認だけ）
function approvedRow(bid, bname, x, showBiz) {
  const a = x.approval || {};
  const how = a.by === 'chat' ? `会話で承認：「${a.words}」` : '画面で承認';
  return el('div', { className: 'coitem ok' },
    el('div', { className: 'cotext' }, ...apText(x, bname, showBiz),
      el('div', { className: 'codim', textContent: `✔ ${x.section === 'done' ? '実行済み' : '実行待ち'}　${how}${a.at ? `　${fmtAt(a.at)}` : ''}${a.to ? `　どこへ：${a.to}` : ''}` })),
    x.section === 'done' ? '' : el('div', { className: 'coacts' },
      el('button', { textContent: '取り消す', title: 'まだ実行されていない承認を取り消し、承認待ちに戻します', onclick: () => { if (confirm(`次の承認を取り消します。行は、承認待ちに戻ります（社長がもう動き始めていることがあります。急ぐときは、⏸ 停止も使ってください）。\n\n${apAsk(x)}\n\nよいですか？`)) coDo('company:revoke', [bid, x.key], '承認を取り消しました'); } })));
}
const UNV_WHY = '[x] になっていますが、使える承認の記録がありません（手で [x] にした・以前からある・承認なしで実行済みにした・同じ承認を 2 回以上使った・使わないまま期限（14 日）が過ぎた・AI が書き換えた、のどれかです）。社長は、記録の無いものを実行しません。';
const ODD_WHY = '[ ]（承認の印なし）のまま、承認待ちの節の外（実行待ち・実行済みなど）にあります。承認の無いまま実行したか、行の移し間違いのおそれがあります。社長に、番号で聞いてください。';
function unverifiedRow(bid, bname, x, showBiz) {
  const odd = apOdd(x), why = odd ? ODD_WHY : UNV_WHY;
  return el('div', { className: 'coitem' + (x.looked ? '' : ' unrec') },
    el('div', { className: 'cotext' }, ...apText(x, bname, showBiz),
      x.looked ? el('div', { className: 'codim', textContent: `見ました（${fmtAt(x.looked)}）。${odd ? '節と印が合いません' : '承認の記録はありません'}`, title: why })
        : el('div', { className: 'costop', textContent: odd ? `⚠ 節と印が合わない（${{ approved: '実行待ち', done: '実行済み' }[x.section] || '承認待ちの外'}の節に、[ ] のまま）` : '⚠ [x] ですが、あなたの承認の記録がありません', title: why }),
      x.invisible ? el('div', { className: 'costop', textContent: `⚠ 見えない文字があります（${INV_MARK} の所）。見た目と中身が違うおそれがあります。` }) : ''),
    el('div', { className: 'coacts' },
      odd ? '' : el('button', { textContent: '承認として記録', title: '中身を確かめて、あなたが承認したものとして、Hub に記録します', onclick: () => { if (confirm(`次を、あなたが承認したものとして記録します。${x.section === 'done' ? '（実行済みの記録が付くだけで、もう一度実行はされません）' : '社長は、これを実行してよくなります。'}\n\n${apAsk(x)}\n\nよいですか？`)) coDo('company:acknowledge', [bid, x.key], '記録しました'); } }),
      x.looked ? '' : el('button', { textContent: '見た', title: '⚠ の数から外すだけです。承認ではありません', onclick: () => { if (confirm(`次の行を「見た」にします。⚠ の数から外れます。承認ではありません（承認の記録は付かず、社長は、これを実行してよくはなりません）。\n\n${apAsk(x)}\n\nよいですか？`)) coDo('company:looked', [bid, x.key, x.place || ''], '「見た」にしました（承認ではありません）'); } })));
}
const runText = (who) => (who ? `${who.name}（${who.status === 'running' ? '動作中' : '停止中'}）` : '');
function leadBtn(b) {
  const stopped = !!(b.stopped || b.globalStop);
  return el('button', { className: 'on', textContent: '▶ 社長を動かす', disabled: stopped, style: stopped ? 'opacity:.45;cursor:not-allowed' : '',
    title: stopped ? '停止中です。停止を解いてから始めます' : '社長（全社で 1 人）を起動（いなければ作る）して、Hub が書いた「始めてください」の指示を渡します。動いていれば、前に出すだけです。',
    onclick: async (e) => {
      const btn = e.currentTarget;
      btn.disabled = true; // 返事が来るまで、二度押しさせない
      const r = await window.hub.invoke('company:startLead', b.id);
      btn.disabled = false;
      if (!r.ok) return toast(r.error);
      closeModal();
      toast(r.value.action === 'running' ? `「${r.value.name}」は、もう動いています` : r.value.action === 'resumed' ? `「${r.value.name}」を再開して、始めるよう頼みました` : `「${r.value.name}」を作って、始めるよう頼みました`);
    } });
}
// 秘書（オーナー付きの補佐）：全体・戦略の事業だけ。人の画面だけが起動する（AI からは起動しない）。
function secretaryBtn(b) {
  const stopped = !!(b.stopped || b.globalStop);
  return el('button', { className: 'on', textContent: '▶ 秘書を起動', disabled: stopped, style: stopped ? 'opacity:.45;cursor:not-allowed' : '',
    title: stopped ? '停止中です。停止を解いてから起動します' : '秘書を起動します（いなければ作る・いれば続きから再開）。Hub が書いた「まとめを作ってください」の指示を渡します。動いていれば、前に出すだけです。秘書は、全事業の日報・承認待ち・計画の承認待ちを読んで、あなたが読む「まとめ」を作ります。承認・却下・停止はしません。',
    onclick: async (e) => {
      const btn = e.currentTarget;
      btn.disabled = true; // 返事が来るまで、二度押しさせない
      const r = await window.hub.invoke('company:startSecretary', b.id);
      btn.disabled = false;
      if (!r.ok) return toast(r.error);
      closeModal();
      toast(r.value.action === 'running' ? `「${r.value.name}」は、もう動いています` : r.value.action === 'resumed' ? `「${r.value.name}」を再開して、まとめを頼みました` : `「${r.value.name}」を作って、まとめを頼みました`);
    } });
}
const STOP_HELP = '緊急停止：停止中は、AI からの、セッションの起動・入力・連絡を、Hub が断ります（人の画面の操作は、そのまま）。社長・全体・戦略部門・秘書は、停止を見たら、作業をせずに終えます。';
const askKill = (what) => confirm(`いま動いている、${what}の Claude Code のセッションも止めますか？\n\nOK：止める（会話は保存され、あとで再開できます）\nキャンセル：動かしたままにする（AI からの入力は、Hub が断ります）`);
function stopBtn(b) {
  const on = !!b.stopped;
  return el('button', { className: on ? 'on' : '', textContent: on ? '▶ 停止を解く' : '⏸ 停止', title: STOP_HELP,
    onclick: () => {
      if (on) {
        if (!confirm(`「${b.name}」の停止を解きます。この事業への、AI からのセッションの起動・入力・連絡を、また受け付けます。よいですか？`)) return;
        return coDo('company:setStop', [b.id, false, false], '再開しました');
      }
      if (!confirm(`「${b.name}」を停止します。この事業への、AI からのセッションの起動・入力・連絡を、Hub が断ります。よいですか？`)) return;
      coDo('company:setStop', [b.id, true, askKill('この事業')], '停止しました');
    } });
}
function globalStopBtn(on) {
  return el('button', { className: on ? 'on' : '', textContent: on ? '▶ 全体の停止を解く' : '⏸ 全体を停止', title: STOP_HELP,
    onclick: () => {
      if (on) {
        if (!confirm('全体の停止を解きます。すべての事業で、AI からのセッションの起動・入力・連絡を、また受け付けます（事業ごとの停止は、そのまま）。よいですか？')) return;
        return coDo('company:setGlobalStop', [false, false], '全体を再開しました');
      }
      if (!confirm('全体（すべての事業）を停止します。すべての事業で、AI からのセッションの起動・入力・連絡を、Hub が断ります。よいですか？')) return;
      coDo('company:setGlobalStop', [true, askKill('すべての事業')], '全体を停止しました');
    } });
}
// 全体・戦略に指定する：その事業に社長がいれば、全体・戦略部門に移すか、部門を外すかを聞く
async function setHqFlow(id) {
  const g = await window.hub.invoke('company:get', id);
  const lead = g.ok && (g.value.departments || []).find((x) => x.dept === 'lead');
  const leadTo = lead && confirm(`この事業には「前の版の社長」（${lead.name}）がいます。全体・戦略の事業には、全社の社長（1 人）を置きます。\n\nOK：${lead.name} を、全社の社長にする\nキャンセル：${lead.name} の部門を外す`) ? 'hq' : '';
  const v = await coDo('company:setHq', [id, leadTo], '決めました', 'all');
  if (v && v.notice) alert(v.notice);
}
function installBtn(b) {
  return el('button', { className: 'on', textContent: '仕組みを入れる', title: '作業フォルダの company/ に、GOALS・TASK（タスクの一覧）・DECISIONS・APPROVALS・reports を作ります（あるファイルは、そのまま）',
    onclick: () => {
      if (!confirm(`「${b.name}」の作業フォルダに company/ を作り、管理のファイル（GOALS・TASK〔タスクの一覧〕・DECISIONS・APPROVALS・reports）を入れます。あるファイルは、上書きしません。よいですか？\n\n${b.dir}`)) return;
      coDo('company:install', [b.id], '入れました', b.id);
    } });
}
async function openCompany(scope = coScope) {
  if (!bizSetLeaveOk()) return;   // 事業の設定の書きかけがあれば、描き直す前に確かめる
  const r = await window.hub.invoke('company:overview');
  if (!r.ok) return toast(r.error);
  const ov = r.value;
  if (scope !== 'all' && !ov.businesses.some((b) => b.id === scope)) scope = 'all';
  // 同じ事業の画面を開き直すとき（部門・課を選んだあと など）は、読んでいた所を保つ
  const prevCard = $('#modal').classList.contains('hidden') ? null : $('#modal .card.cowide');
  const keepTop = prevCard && coScope === scope ? prevCard.scrollTop : 0;
  coScope = scope;
  const chip = (id, label, extra) => el('button', { className: 'cochip' + (scope === id ? ' on' : ''), onclick: () => openCompany(id) }, label, ...(extra ? [el('span', { className: 'cobadge', textContent: extra })] : []));
  const chips = el('div', { className: 'cochips' }, chip('all', '🏛 全体'),
    ...ov.businesses.map((b) => chip(b.id, (b.hq ? '★ ' : '') + b.name, [(b.pendingItems || []).length ? `承認 ${b.pendingItems.length}` : '', (b.unverifiedItems || []).some(apWarn) ? `⚠${b.unverifiedItems.filter(apWarn).length}` : '', b.stopped || b.globalStop ? '⏸' : ''].filter(Boolean).join(' '))));
  const body = scope === 'all' ? await coAll(ov) : await coBiz(scope);
  modal([el('h3', { textContent: '🏛 経営' }), chips, ...body,
    el('div', { className: 'btns' }, el('button', { textContent: '更新', onclick: () => openCompany(coScope) }), el('button', { className: 'on', textContent: '閉じる', onclick: closeModal }))], true);
  const card = $('#modal .card');
  card.classList.add('cowide');
  // 同じ画面で操作したあとは、読んでいた所を保つ。課の作る・変える画面などから戻ったときは、その節を見せる（全体の画面は、coAll が節のあるタブを選ぶ）
  const focus = coFocus && $(`#modal [data-co="${coFocus}"]`);
  coFocus = '';
  if (keepTop) card.scrollTop = keepTop;
  else if (focus) focus.scrollIntoView({ block: 'start' });
}
// ---------------------------------------------------------------- 経営の全体の画面（V10 ④）：上に組織図、下にタブ（組織／台帳／経営会議／日報／事業／設定）
// 作り直しは最小限：いまある節を、タブに振り分けた。選んだタブは覚えておき、操作のあとに開き直しても、同じタブを見せる（coFocus → タブ）。
let coTab = 'org';
const CO_TABS = [['org', '組織'], ['ledger', '台帳'], ['meeting', '経営会議'], ['reports', '日報'], ['biz', '事業'], ['settings', '設定']];
const CO_FOCUS_TAB = { org: 'org', ledger: 'ledger', settings: 'settings', limits: 'settings', meetings: 'meeting', reports: 'reports', biz: 'biz', bizset: 'biz' };
const HQ_MIN_AI = 6;   // 全社の事業に要る AI の数（社長・秘書・部門長 4 人）
let coTabRender = null;   // いまのタブだけを描き直す（台帳の絞り込み・木を開く。画面全体は開き直さない）
async function coAll(ov) {
  const live = ov.businesses;
  const hq = live.find((b) => b.hq);
  if (coFocus && CO_FOCUS_TAB[coFocus]) coTab = CO_FOCUS_TAB[coFocus];
  const [cr, sr] = await Promise.all([window.hub.invoke('org:chart'), window.hub.invoke('ui:officeOrg')]);
  const O = cr.ok ? cr.value : null;
  const sum = sr.ok ? sr.value : { openOrders: 0, stalledOrders: 0, asks: 0, meeting: null, units: [] };
  const L = ov.agentLimits || {};
  const hqSt = hq && (L.businesses || []).find((x) => x.id === hq.id);
  const hqLow = !!(hqSt && !hqSt.unset && hqSt.limit > 0 && hqSt.limit < HQ_MIN_AI);
  const out = [el('p', { textContent: 'あなた（オーナー）の仕事は、目標を書く・承認する・日報を読む、の 3 つです。社長（Claude Code）は全社で 1 人で、全体・戦略に指定した事業にいます。社長は部門長に、部門長は課長に、課長は課員に頼みます（Hub が関係を確かめて、台帳に記録します）。秘書は、あなた付きの補佐です（承認・却下・停止はしません）。' }),
    el('div', { className: 'cobox' + (ov.globalStop ? ' stop' : '') }, el('div', { className: 'corow' }, el('b', { textContent: ov.globalStop ? '⏸ 全体を停止しています' : '全体の緊急停止' }),
      el('span', { className: 'codim', textContent: 'すべての事業で、AI からのセッションの起動・入力・連絡を、Hub が断ります（人の画面の操作は、そのまま）。' }), el('span', { className: 'grow' }), globalStopBtn(ov.globalStop)))];
  // V10.1：決裁箱（inbox.js）。持ち主が決めること（承認待ち・計画・組織の変更案・CLAUDE.md の変更案・会議）を、種類ごとに、組織図の上にまとめる
  out.push(await coInbox(ov));
  out.push(O ? orgChart(O, sum) : el('div', { className: 'cobox warn', textContent: cr.error }));
  const badge = {
    ledger: sum.stalledOrders ? `⚠ ${sum.stalledOrders}` : sum.openOrders ? String(sum.openOrders) : '',
    meeting: [sum.meeting ? '● 会議中' : '', sum.asks ? `⚠ ${sum.asks}` : ''].filter(Boolean).join(' '),
    biz: live.some((b) => goalsChanged(b) || b.goalsUnused) ? '⚠' : '',
    settings: hqLow || (L.businesses || []).some((x) => x.over) || L.overTotal ? '⚠' : '',
  };
  const body = el('div', { className: 'cotabbody' });
  const ctx = { hq, live, hqLow, hqSt };
  const tabs = CO_TABS.map(([k, label]) => {
    const b = el('button', { className: 'cotab' + (coTab === k ? ' on' : ''), onclick: () => show(k) }, label,
      ...(badge[k] ? [el('span', { className: 'cobadge' + (badge[k].includes('⚠') ? ' warn' : ''), textContent: badge[k] })] : []));
    b.dataset.tab = k;
    return b;
  });
  let drawSeq = 0;   // 描き直しの番号（読み込みのあいだに、別のタブ・同じタブの描き直しが来たら、古い結果は捨てる）
  const show = async (k) => {
    if (!bizSetLeaveOk()) return;   // 事業のタブの、事業の設定の書きかけ
    const my = ++drawSeq;
    coTab = k;
    tabs.forEach((b) => b.classList.toggle('on', b.dataset.tab === k));
    const kids = await coTabBody(k, ov, O, ctx);
    if (my === drawSeq && coTab === k) body.replaceChildren(...kids);
  };
  coTabRender = () => show(coTab);
  body.append(...await coTabBody(coTab, ov, O, ctx));
  out.push(el('div', { className: 'cotabs' }, ...tabs), body);
  return out;
}
async function coTabBody(k, ov, O, x) {
  if (k === 'org') return [coHqBox(ov, x.hq, x.live), O ? coOrg(ov, O) : el('div', { className: 'cobox warn', textContent: '組織図を読めませんでした（「更新」で読み直します）' }), coUnitMake()];
  if (k === 'ledger') return [await coLedger(O)];
  if (k === 'meeting') { const s = await coMeetings(ov); s.open = true; return [s]; }
  if (k === 'reports') return [await coReports(ov, O, x)];
  if (k === 'biz') return coBizTab(x.live);
  return [...(x.hqLow ? [el('div', { className: 'cobox warn', textContent: `⚠ 全社の事業「${x.hq.name}」の AI の枠が ${x.hqSt.limit} です。社長・秘書・部門長 4 人で ${HQ_MIN_AI} 人が要ります（足りないと、AI から部門長を起こせないことがあります）。下の「AI の枠」で、${HQ_MIN_AI} 以上にするのがおすすめです。` })] : []),
    await coLaunchSettings(ov), coLimits(ov)];
}
// 全体・戦略の事業（社長・秘書の起動・全体の目標）
function coHqBox(ov, hq, live) {
  if (!hq) {
    const sel = el('select', { style: 'width:auto' }, ...live.map((b) => el('option', { value: b.id, textContent: b.name })));
    return el('div', { className: 'cobox warn' },
      el('div', { textContent: '「全体・戦略」にする事業が、まだ決まっていません。全体の目標・日報・承認は、その事業の作業フォルダの company/ に置きます（ほかの事業と同じ形）。社長・秘書・部門長は、この事業に置きます。' }),
      el('div', { className: 'corow' }, sel, el('button', { className: 'on', textContent: '全体・戦略にする', onclick: () => { if (sel.value) setHqFlow(sel.value); } }), el('button', { textContent: '＋ 事業を追加', onclick: openBizEditorNew })));
  }
  return el('div', { className: 'cobox' + (ov.globalStop ? ' stop' : '') },
    el('div', { className: 'corow' }, el('b', { textContent: `★ 全体・戦略：${hq.name}` }),
      el('span', { className: 'codim', textContent: '社長：' + (runText(hq.lead) || 'まだいません') + '　秘書：' + (runText(hq.secretary) || 'まだいません') }), el('span', { className: 'grow' }),
      ...(hq.installed ? [leadBtn(hq), secretaryBtn(hq)] : [installBtn(hq)]),
      el('button', { textContent: '全体の目標・日報', onclick: () => openCompany(hq.id) }),
      el('button', { textContent: '指定を外す', title: '全体・戦略の事業の指定を外します（ファイルは消えません。社長・秘書の部門は外れ、部門長は役から外れます）', onclick: () => { if (confirm('全体・戦略の事業の指定を外しますか？（ファイルは消えません。社長・秘書の部門は外れ、部門長は役から外れます）')) coDo('company:setHq', [''], '外しました', 'all').then((v) => { if (v && v.notice) alert(v.notice); }); } })),
    hq.goals ? el('pre', { className: 'copre', textContent: cutHead(hq.goals, 700) }) : el('div', { className: 'codim', textContent: '全体の目標（GOALS.md）が、まだありません。「全体の目標・日報」から書けます。' }));
}
// 事業のタブ：事業ごとの様子（押すと、その事業の画面）・目標の変わった事業・事業の設定（承認待ち・計画・記録の無い [x] は、上の決裁箱）
async function coBizTab(live) {
  const th = (t) => el('th', { textContent: t });
  const rows = live.map((b) => el('tr', { className: 'corow-click', title: 'クリックで、この事業の管理（目標・承認・停止・日報）を開く', onclick: () => openCompany(b.id) },
    el('td', {}, el('span', { className: 'dot', style: `background:${b.color};display:inline-block;margin-right:6px` }), (b.hq ? '★ ' : '') + b.name),
    ...(b.error ? [el('td', { colSpan: 6, className: 'cowarn', textContent: '読めません：' + b.error })]
      : !b.installed ? [el('td', { colSpan: 6, className: 'codim', textContent: 'まだ仕組みがありません（company/ なし）' })]
        : [el('td', { textContent: b.counts.doing }), el('td', { textContent: b.counts.todo }), el('td', { className: b.counts.blocked ? 'cowarn' : '', textContent: b.counts.blocked || '' }),
          el('td', { className: apCell(b) ? 'coattn' : '', textContent: apCell(b), title: b.unverifiedItems.some(apWarn) ? '⚠：[x] なのに承認の記録が無い行と、節と印が合わない行（見ておくもの）' : '' }),
          el('td', { textContent: b.latestReport ? b.latestReport.replace(/\.md$/, '') : '—' }),
          el('td', { className: b.stopped || b.globalStop ? 'cowarn' : '', textContent: b.stopped || b.globalStop ? '⏸ 停止中' : '' })]),
    el('td', { textContent: b.lead ? `${b.lead.status === 'running' ? '●' : '○'} ${b.lead.name}${b.hq ? '' : '（前の版）'}` : '—' })));
  const out = [el('div', { className: 'codim', textContent: '事業の名前を押すと、その事業の画面（目標・承認・停止・計画の承認待ち・日報・組織）を開きます。上の事業のボタンからも開けます。承認待ち・計画の承認待ち・CLAUDE.md の変更案は、上の「決裁箱」にまとめています。' }),
    el('div', { className: 'coscroll' }, el('table', { className: 'cotable' }, el('tr', {}, th('事業'), th('進行中'), th('未着手'), th('ブロック'), th('承認待ち'), th('最新の日報'), th('停止'), th('社長')), ...rows))];
  const gch = live.filter(goalsChanged);
  if (gch.length) out.push(coH('⚠ 目標が、画面の外で変わった事業'), ...gch.map((b) => el('div', { className: 'coitem warn' }, el('div', { className: 'cotext', textContent: `${b.name}：GOALS.md が、最後に画面で保存した内容と違います。` }), el('div', { className: 'coacts' }, el('button', { textContent: '見る', onclick: () => openCompany(b.id) })))));
  out.push(...goalsUnusedList(live));
  out.push(...await taskRenameList(live));
  out.push(await coBizSettings());
  return out;
}
// ---------------------------------------------------------------- 全社の組織（V10）：社長・秘書・部門長・課長・課員
// 部門長・課長を付ける・外す・起動するのは、人の画面だけ（IPC：org:setHead・org:setChief・org:startRole・org:clearOldLead・session:unit）。MCP は読むだけ（不変条件 16）。
// 役は Hub が、そのつど割り出す（保存した値が合わなくなったら、役なし）。名前・課の名前・題・担当は、textContent・value だけで差し込む。
const ORG_DEPT_LABEL = { dev: '開発部', qa: '品質保証部', security: 'セキュリティ部', marketing: 'マーケティング部' };
const GATE_LABEL = { qa: '品質保証', security: 'セキュリティ' };
const gatesText = (g) => ((g || []).length ? g.map((k) => GATE_LABEL[k] || k).join(' → ') : 'なし');
const personText = (p) => (p ? `${p.status === 'running' ? '●' : '○'} ${p.name}` : '');
const ORG_ROLE_SHORT = { president: '社長', secretary: '秘書', head: '部門長', chief: '課長', member: '課員', dept: '部門のみ' };
// 組織の操作を 1 つ行い、全体の画面の組織のタブに戻る
async function orgDo(ch, args, okMsg) {
  coFocus = 'org';
  const v = await coDo(ch, args, '', 'all');
  if (!v) { coFocus = ''; return null; }
  toast(v.message || okMsg);
  return v;
}
function orgStartBtn(kind, key, label, stopped, why) {
  return el('button', { className: 'on', textContent: '▶ 起動', disabled: !!(stopped || why), style: stopped || why ? 'opacity:.45;cursor:not-allowed' : '',
    title: why || (stopped ? '停止中です。停止を解いてから起動します' : `${label}を起動します（いなければ作って、役を付けます。いれば続きから再開）。Hub が書いた「始める準備」の指示を渡します。仕事は、あなたが頼みます。`),
    onclick: async (e) => {
      const btn = e.currentTarget;
      btn.disabled = true;   // 返事が来るまで、二度押しさせない
      const r = await window.hub.invoke('org:startRole', kind, key);
      btn.disabled = false;
      if (!r.ok) return toast(r.error);
      coFocus = 'org';
      toast(r.value.action === 'running' ? `「${r.value.name}」は、もう動いています` : r.value.action === 'resumed' ? `「${r.value.name}」を再開しました` : `「${r.value.name}」を作って、${label}にして、起動しました`);
      openCompany('all');
    } });
}
// 組織図（V10 ④）：持ち主 ── 社長〔秘書〕／部門長／課〔担当の事業・課長・課員 n/上限〕／人〔状態・いまの指示・モデル・担当〕。
// 人を押すと、端末を開く・⚙（起動の設定）・役を外す が出る（役を外すのは、いまの IPC：org:setHead・org:setChief・session:unit）。
function orgOrderLine(o) {
  if (!o) return '';
  return el('div', { className: 'orgorder' + (o.stall ? ' stall' : ''), title: `台帳 #${o.no}：${o.title}（${o.stateLabel}${o.stall ? `・止まり：${o.stall}` : ''}）${o.open > 1 ? `　ほかに ${o.open - 1} 件` : ''}` },
    el('span', { className: 'orgono', textContent: `#${o.no}` }), el('span', { className: 'orgotitle', textContent: o.title }),
    el('span', { className: o.stall ? 'cowarn' : 'codim', textContent: o.stall ? `⚠ ${o.stall}` : o.stateLabel }),
    ...(o.open > 1 ? [el('span', { className: 'codim', textContent: `+${o.open - 1}` })] : []));
}
// 組織図の人の状態（org:chart の state。見るだけ）：印の色と説明
const ORG_STATE = {
  running: ['st-running', '動作中'], asking: ['st-asking', '確認待ち（端末で答える）'], slept: ['st-slept', '休止中（連絡で起きる・続きから再開できる）'],
  crashed: ['st-crashed', '異常終了'], stopped: ['st-stopped', '停止中'],
};
function orgPerson(p, opts = {}) {
  const acts = el('div', { className: 'orgacts' });
  acts.hidden = true;
  const openTerm = () => { closeModal(); if (S.ui.view === 'office') openFromOffice(p.id); else api('session:openPane', p.id); };
  const gear = () => { const s = sessOf(p.id); if (s) openSessionLaunch(s); else toast('セッションが見つかりません'); };
  acts.append(el('button', { textContent: '端末を開く', onclick: openTerm }), el('button', { textContent: '⚙ 起動の設定', onclick: gear }),
    opts.off ? el('button', { textContent: '役を外す', onclick: opts.off }) : el('span', { className: 'codim', textContent: opts.offNote || '' }));
  const head = el('div', { className: 'orgp' + (p.order && p.order.stall ? ' stall' : ''), title: `${p.orgRoleLabel ? p.orgRoleLabel + '：' : ''}${p.name}${p.model ? `（モデル ${p.model}）` : ''}${p.duty ? `　担当：${p.duty}` : ''}\n押すと、端末を開く・起動の設定・役を外す`, onclick: () => { acts.hidden = !acts.hidden; } },
    el('span', { className: 'dot ' + (ORG_STATE[p.state] || ORG_STATE[p.status === 'running' ? 'running' : 'stopped'])[0], title: (ORG_STATE[p.state] || ORG_STATE[p.status === 'running' ? 'running' : 'stopped'])[1] }),
    el('span', { className: 'orgrole', textContent: opts.label || ORG_ROLE_SHORT[p.orgRole] || '' }),
    el('span', { className: 'orgname', textContent: p.name }),
    ...(p.model ? [el('span', { className: 'orgmodel', textContent: p.model })] : []),
    ...(p.duty ? [el('span', { className: 'orgduty', textContent: p.duty })] : []));
  return el('div', { className: 'orgpw' }, head, orgOrderLine(p.order), acts);
}
const orgEmpty = (t) => el('div', { className: 'orgpw' }, el('div', { className: 'orgp empty', textContent: t }));
function orgUnit(u) {
  const b = bizOf(u.business);
  const mem = (u.members || []).filter((m) => m.orgRole !== 'chief');
  const n = mem.filter((m) => m.orgRole === 'member').length;
  const lim = u.limit || 0;
  const offMember = (m) => () => {
    if (!confirm(`「${m.name}」を、課「${u.name}」から外します（部門だけに戻ります。次の起動・再開から効きます）。よいですか？`)) return;
    coFocus = 'org';
    coDo('session:unit', [m.id, ''], `「${m.name}」を課から外しました`, 'all').then((v) => { if (!v) coFocus = ''; });
  };
  const box = el('div', { className: 'orgunit' },
    el('div', { className: 'orgunithd', title: `${u.name}｜${u.businessName || b.name}` },
      el('span', { className: 'orguname', textContent: `${u.name}｜${u.businessName || b.name}` }),
      el('span', { className: 'orgucount' + (lim && n >= lim ? ' full' : ''), textContent: `課員 ${n}/${lim || '—'}` })),
    u.chief ? orgPerson(u.chief, { label: '課長', off: () => { if (confirm(`課「${u.name}」の課長を外します（課員として課に残ります）。よいですか？`)) orgDo('org:setChief', [u.id, ''], '課長を外しました'); } })
      : orgEmpty('課長：いない'),
    ...mem.map((m) => orgPerson(m, { label: m.orgRole === 'member' ? '課員' : '部門のみ', off: offMember(m) })),
    ...((u.warn || []).length ? [el('div', { className: 'cowarn orgwarn', textContent: '⚠ ' + u.warn[0], title: u.warn.join('\n') })] : []));
  box.style.borderLeftColor = b.color || '#888';   // 事業の色の帯
  return box;
}
function orgChart(O, sum) {
  const toTab = (k) => () => { const b = $(`#modal .cotab[data-tab="${k}"]`); if (b) b.click(); };
  const hqNote = '社長・秘書の役は、全体・戦略の事業の画面の「部門」で変えます';
  const top = el('div', { className: 'orgtop' },
    el('div', { className: 'orgowner', textContent: '👤 持ち主（あなた）' }), el('span', { className: 'orgline', textContent: '──' }),
    O.president ? orgPerson(O.president, { offNote: hqNote }) : orgEmpty(O.hq ? '社長：まだいません' : '社長：全体・戦略の事業が未定'),
    O.secretary ? orgPerson(O.secretary, { offNote: hqNote }) : orgEmpty('秘書：まだいません'),
    el('span', { className: 'grow' }),
    ...(sum.meeting ? [el('span', { className: 'orgmeet', textContent: `● 経営会議 #${sum.meeting.no} 中` })] : []),
    el('button', { className: 'orgask' + (sum.asks ? ' on' : ''), textContent: `⚠ 持ち主が決めること ${sum.asks || 0}`, title: '経営会議のタブで、印（対応した・見送る）を付けます', onclick: toTab('meeting') }));
  const units = O.units || [];
  const cols = ['dev', 'qa', 'security', 'marketing'].map((k) => {
    const h = (O.heads || []).find((x) => x.dept === k) || { label: `${ORG_DEPT_LABEL[k]}長` };
    const us = units.filter((u) => u.dept === k);
    return el('div', { className: 'orgdept' },
      el('div', { className: 'orgdepthd', textContent: ORG_DEPT_LABEL[k] }),
      h.head ? orgPerson(h.head, { label: '部門長', off: () => { if (confirm(`${h.label}を外します（セッションは残ります）。よいですか？`)) orgDo('org:setHead', [k, ''], `${h.label}を外しました`); } })
        : orgEmpty(h.stale ? '部門長：⚠ 効いていません' : '部門長：いない'),
      ...us.map(orgUnit),
      ...(us.length ? [] : [el('div', { className: 'codim orgnone', textContent: '課：なし' })]));
  });
  const loose = units.filter((u) => !ORG_DEPT_LABEL[u.dept]);
  if (loose.length) cols.push(el('div', { className: 'orgdept' }, el('div', { className: 'orgdepthd', textContent: '部門を決めていない課' }), ...loose.map(orgUnit)));
  return el('div', { className: 'orgchart' }, top, el('div', { className: 'orgdepts' }, ...cols));
}
function coOrg(ov, O) {
  const stopped = !!ov.globalStop;
  const th = (t) => el('th', { textContent: t });
  const td = (...k) => el('td', {}, ...k);
  const dim = (t) => el('span', { className: 'codim', textContent: t });
  const kids = [el('p', { textContent: '社長（全社で 1 人）→ 部門長（全社の事業に置く）→ 課長（課ごとに 1 人）→ 課員、の順に頼みます。役を付ける・外す・起動するのは、あなた（人）だけです（AI からは付けられません）。付けた役は、次の起動・再開から、自己紹介に入ります。AI どうしの文で「仕事」として受けるのは、直属の上からの【指示】（Hub が関係を確かめて台帳に記録したもの）だけで、ほかは相談・報告として読みます。課員は、課長が作ります（選べるモデル・effort と課員の上限は、「設定」のタブで決めます）。' })];
  if (!O.hq) {
    kids.push(el('div', { className: 'cobox warn', textContent: '先に、「全体・戦略」にする事業を決めてください。社長・秘書・部門長は、その事業に置きます。' }));
  } else {
    // 部門長
    const cands = O.headCandidates || [];
    const heads = (O.heads || []).map((h) => {
      const cur = h.head ? h.head.id : '';
      const sel = el('select', { style: 'width:auto;max-width:220px' }, el('option', { value: '', textContent: '（いない）' }),
        ...cands.map((p) => el('option', { value: p.id, textContent: `${p.name}（${p.orgRoleLabel || '部門なし'}）`, selected: p.id === cur })));
      const set = el('button', { textContent: '決める', onclick: () => {
        const v = sel.value;
        if (v === cur) return toast('変わっていません');
        const p = cands.find((x) => x.id === v);
        if (!confirm(v ? `「${p ? p.name : v}」を${h.label}にします。部門は${ORG_DEPT_LABEL[h.dept]}になり、課からは外れます（次の起動・再開から、自己紹介に入ります）。よいですか？` : `${h.label}を外します（セッションは残ります）。よいですか？`)) { sel.value = cur; return; }
        orgDo('org:setHead', [h.dept, v], v ? `${h.label}を決めました` : `${h.label}を外しました`);
      } });
      return el('tr', {}, td(el('b', { textContent: h.label })),
        td(h.head ? el('span', { className: 'cobreak', textContent: personText(h.head) }) : dim('いない'), ...(h.stale ? [el('span', { className: 'cowarn', textContent: ' ⚠ 付けた人が、いまは部門長として効いていません（片付けた・部門を変えた・全社の事業を移した）' })] : [])),
        td(sel, set), td(orgStartBtn('head', h.dept, h.label, stopped)));
    });
    kids.push(el('div', { className: 'cosub', textContent: `部門長（全社の事業「${O.hqName}」の Claude Code から選びます。いなければ「▶ 起動」で作ります）` }),
      el('div', { className: 'coscroll' }, el('table', { className: 'cotable' }, el('tr', {}, th('部門'), th('部門長'), th('付ける・外す'), th('')), ...heads)));
  }
  // 課と課長
  const units = O.units || [];
  const unitRows = units.map((u) => {
    const cc = u.chiefCandidates || [];
    const cur = u.chief ? u.chief.id : '';
    let chiefPick;
    if (!u.dept) chiefPick = dim(`課の部門を決めると、課長を付けられます${u.deptCandidate ? `（候補：${ORG_DEPT_LABEL[u.deptCandidate]}）` : ''}`);
    else {
      const sel = el('select', { style: 'width:auto;max-width:220px' }, el('option', { value: '', textContent: '（いない）' }),
        ...cc.map((p) => el('option', { value: p.id, textContent: `${p.name}（${p.orgRoleLabel || '部門なし'}）`, selected: p.id === cur })));
      const set = el('button', { textContent: '決める', onclick: () => {
        const v = sel.value;
        if (v === cur) return toast('変わっていません');
        const p = cc.find((x) => x.id === v);
        if (!confirm(v ? `「${p ? p.name : v}」を、課「${u.name}」の課長にします。課に入り、部門は${ORG_DEPT_LABEL[u.dept]}になります（次の起動・再開から、自己紹介に入ります）。よいですか？` : `課「${u.name}」の課長を外します（課員として課に残ります）。よいですか？`)) { sel.value = cur; return; }
        orgDo('org:setChief', [u.id, v], v ? '課長を決めました' : '課長を外しました');
      } });
      chiefPick = el('span', {}, sel, set);
    }
    const edit = el('button', { textContent: '変える', title: '課の名前・担当範囲・部門・工程・既定の起動を変えます', onclick: async () => {
      const g = await window.hub.invoke('company:get', u.business);
      if (!g.ok) return toast(g.error);
      const cu = (g.value.units || []).find((x) => x.id === u.id);
      if (!cu) return toast('課が見つかりません');
      openUnitEditor(g.value, cu, 'all');
    } });
    return el('tr', {}, td(el('b', { className: 'cobreak', textContent: u.name }), el('div', { className: 'codim cobreak', textContent: u.businessName })),
      td(u.dept ? el('span', { textContent: ORG_DEPT_LABEL[u.dept] || u.dept }) : el('span', { className: 'cowarn', textContent: '⚠ 決めていない' })),
      td(u.chief ? el('div', { className: 'cobreak', textContent: personText(u.chief) }) : '', chiefPick),
      td(el('span', { textContent: gatesText(u.gates) + (u.gatesSet ? '' : '（既定）') })),
      td(el('span', { textContent: `${(u.members || []).filter((m) => m.orgRole === 'member').length}／${u.limit || '—'} 人` })),
      td(edit, orgStartBtn('chief', u.id, `課「${u.name}」の課長`, stopped, u.dept ? '' : '先に、課の部門を決めてください'),
        ...(u.warn || []).map((w) => el('div', { className: 'cowarn', textContent: '⚠ ' + w }))));
  });
  kids.push(el('div', { className: 'cosub', textContent: '課と課長（課を作るのは下の「＋ 課を作る」か、各事業の「組織（課）」。メンバーを入れるのは、各事業の「組織（課）」）' }),
    unitRows.length ? el('div', { className: 'coscroll' }, el('table', { className: 'cotable' }, el('tr', {}, th('課'), th('部門'), th('課長'), th('工程'), th('課員／上限'), th('')), ...unitRows))
      : dim('課が、まだありません。下の「＋ 課を作る」か、各事業の画面の「組織（課）」で作れます。'));
  // 前の版の社長（役なし）：課長にするか、役を外す
  const olds = O.oldLeads || [];
  if (olds.length) {
    kids.push(el('div', { className: 'cosub', textContent: '前の版の「事業の社長」（V10 では役なし。AI からは起動されません）：課長にするか、役を外してください' }),
      ...olds.map((p) => {
        const us = units.filter((u) => u.business === p.business && u.dept && !u.chief);
        const sel = el('select', { style: 'width:auto' }, ...us.map((u) => el('option', { value: u.id, textContent: `${u.name}（${ORG_DEPT_LABEL[u.dept]}）` })));
        return el('div', { className: 'corow' }, el('span', { textContent: personText(p) }), dim(bizOf(p.business).name || p.business), el('span', { className: 'grow' }),
          ...(us.length ? [sel, el('button', { textContent: '課長にする', onclick: () => {
            const u = us.find((x) => x.id === sel.value);
            if (u && confirm(`「${p.name}」を、課「${u.name}」の課長にします。部門は${ORG_DEPT_LABEL[u.dept]}になります。よいですか？`)) orgDo('org:setChief', [u.id, p.id], '課長にしました');
          } })] : [dim('（課長のいない、部門を決めた課が、この事業にありません）')]),
          el('button', { textContent: '役を外す', onclick: () => { if (confirm(`「${p.name}」の役（前の版の社長）を外して、部門なしにします。よいですか？`)) orgDo('org:clearOldLead', [p.id], '役を外しました'); } }));
      }));
  }
  const sec = coSection(`部門長・課長を付ける・外す・起動：部門長 ${(O.heads || []).filter((h) => h.head).length}／${(O.heads || []).length}・課 ${units.length}${olds.length ? `・⚠ 前の版の社長 ${olds.length}` : ''}`, true, ...kids);
  sec.dataset.co = 'org';
  return sec;
}
// 課を作る（部門・担当の事業・名前・範囲・工程・課の既定のモデルと effort）。作る画面は、事業の「組織（課）」と同じもの（company:unitUpsert）
function coUnitMake() {
  const bizs = S.businesses.filter((b) => !b.archived);
  const sel = el('select', { style: 'width:auto;max-width:260px' }, ...bizs.map((b) => el('option', { value: b.id, textContent: b.name })));
  return el('div', { className: 'cobox' }, el('div', { className: 'corow' }, el('b', { textContent: '＋ 課を作る' }),
    el('span', { className: 'codim', textContent: '担当の事業' }), sel,
    el('button', { className: 'on', textContent: '作る…', disabled: !bizs.length, onclick: async () => {
      const g = await window.hub.invoke('company:get', sel.value);
      if (!g.ok) return toast(g.error);
      openUnitEditor(g.value, null, 'all');
    } }),
    el('span', { className: 'codim', textContent: '（次の画面で、名前・担当範囲・部門・工程・課の既定のモデルと effort を決めます）' })));
}
// ---------------------------------------------------------------- 台帳（V10 の ②・④）
// 一覧（課・メンバー・段階・事業で絞る。止まっているものを先に、理由つき）。1 件を押すと、根から子までの木・工程の帯・履歴・TASK の行。
// 持ち主の操作は、取り消しとメモだけ（OK・通過・完了は、役の仕事なので、画面からは付けない）。題・メモ・名前は AI が書いたデータ：textContent・value だけで入れる。
const ORDER_STATE_CLS = { reported: 'coattn', review: 'coattn', returned: 'cowarn', done: 'codim', canceled: 'codim' };
const gateName = (k) => (k === 'review' ? '社長の確認' : (ORG_DEPT_LABEL[k] || k).replace(/部$/, ''));
const ORDER_STATES = [['open', '開いている'], ['all', 'すべて'], ['requested', '依頼'], ['started', '着手'], ['reported', '報告'], ['returned', '差し戻し'], ['review', '社長の確認'], ['done', '完了'], ['canceled', '取り消し']];
const HIST_LABEL = { instruct: '依頼', start: '着手', report: '報告', ok: 'OK', return: '差し戻し', pass: '工程の通過', done: '完了', cancel: '取り消し', memo: 'メモ', gates: '工程', undo: '戻した', notDelivered: '渡さなかった', news: 'ルール 2 の印', rule2: 'ルール 2' };
const ledgerF = { state: 'open', business: '', unit: '', member: '' };
let ledgerRef = 0;   // 開いている木（指示の番号）
// ルール 2（#461 PR 5）の印：根だけ。開いている根は付け外し、閉じた根は、作れなかったときに外す（決裁箱から消える）だけ
const NEWS_KINDS = [['', '印なし'], ['release', '📰 新しい版'], ['business', '📰 新しい事業']];
function orderNewsActs(o, compact) {
  if (o.kind !== 'root') return [];
  // 一覧の行（折り返さない列）は、短い印だけ（くわしい字は title）。付け外しは、木を開いたとき
  if (compact) {
    if (!o.news && !o.newsOrder && !o.newsError) return [];
    const why = o.newsOrder ? `${o.newsLabel}のニュースの案 #${o.newsOrder} を作った` : o.newsMaking ? 'ルール 2：ニュースの案の指示を作っています' : o.newsError ? `${newsHead(o, true)}：${o.newsError}` : `ルール 2 の印：${o.newsLabel}`;
    return [el('span', { className: o.newsError && !o.newsOrder ? 'cowarn' : 'codim', title: why, textContent: o.newsError && !o.newsOrder ? '📰⚠' : '📰' })];
  }
  const out = [];
  if (o.newsOrder) out.push(el('span', { className: 'codim', textContent: `📰 ${o.newsLabel}のニュースの案 #${o.newsOrder} を作った` }));
  if (o.newsMaking) out.push(el('span', { className: 'codim', textContent: '📰 ルール 2：ニュースの案の指示を作っています' }));
  if (o.newsError) out.push(el('span', { className: 'cowarn', textContent: `📰 ${newsHead(o, true)}：${o.newsError}` }));
  if (!['done', 'canceled'].includes(o.state)) {
    const sel = el('select', { style: 'width:auto', title: 'ルール 2：この根を社長が完了にすると、Hub がマーケティング部長へ、ニュースの案の指示を作ります（公開・投稿はしません）' },
      ...NEWS_KINDS.map(([v, t]) => el('option', { value: v, textContent: t, selected: (o.news || '') === v })));
    sel.addEventListener('change', async () => {
      const t = NEWS_KINDS.find((x) => x[0] === sel.value)[1];
      if (!confirm(`台帳 #${o.id} のルール 2 の印を「${t}」にしますか？\n\n印のある根を社長が完了にすると、Hub が、社長からマーケティング部長へ、ニュースの案の指示を作ります（公開・投稿はしません。外に出すのは、あなたの名指しの承認のあと）。`)) { sel.value = o.news || ''; return; }
      coFocus = 'ledger';
      if (!(await coDo('org:orderNews', [o.id, sel.value], 'ルール 2 の印を変えました', 'all'))) coFocus = '';
    });
    out.push(el('span', { className: 'codim', textContent: 'ルール 2' }), sel);
  } else if (o.news && !o.newsOrder) {
    out.push(el('button', { textContent: '印を外す', title: '作れなかった印を外します（決裁箱から消えます。Hub は作り直しません）', onclick: async () => {
      if (!confirm(`台帳 #${o.id} のルール 2 の印を外しますか？（決裁箱から消えます。ニュースの案が要るときは、社長に新しい指示を頼んでください）`)) return;
      coFocus = 'ledger';
      if (!(await coDo('org:orderNews', [o.id, ''], '印を外しました', 'all'))) coFocus = '';
    } }));
  }
  return out;
}
function orderActs(o, compact) {
  const acts = [...orderNewsActs(o, compact)];
  if (!['done', 'canceled'].includes(o.state)) {
    acts.push(el('button', { textContent: '取り消す', title: '開いている子の指示も、取り消します', onclick: async () => {
      const note = prompt(`台帳 #${o.id} を取り消します（開いている子の指示も取り消します）。メモ（任意。200 字まで）：`, '');
      if (note === null) return;
      coFocus = 'ledger';
      if (!(await coDo('org:orderCancel', [o.id, note], `#${o.id} を取り消しました`, 'all'))) coFocus = '';
    } }));
  }
  acts.push(el('button', { textContent: 'メモ', onclick: async () => {
    const note = prompt(`台帳 #${o.id} に、メモを残します（200 字まで）：`, '');
    if (!note) return;
    coFocus = 'ledger';
    if (!(await coDo('org:orderMemo', [o.id, note], 'メモを残しました', 'all'))) coFocus = '';
  } }));
  return acts;
}
// 1 件の木（根から子まで）：工程の帯・各指示の履歴・完了条件・TASK の行
// 指示書（Hub が台帳から作った company/tasks/<番号>_TASK.md）。本文は AI の文を含むデータなので、文字として出す。
// 本文を返すのは、人の画面の口（org:orders の ref）だけ（MCP の共通の合言葉には返さない）
function ledgerTaskBox(t) {
  const head = `指示書：${t.relPath || ''}（sha256 ${String(t.sha || '').slice(0, 16)}）`
    + (t.changed ? '　⚠ Hub が書いたものと違います（見回りが Hub の控えで書き戻します）' : '')
    + (t.readAt ? `　受けた人が読んだ：${fmtAt(t.readAt)}` : '');
  const d = el('details', { className: 'ldtask' }, el('summary', { className: t.changed ? 'cowarn' : 'codim', textContent: head }));
  if (typeof t.text === 'string') d.append(el('pre', { className: 'cobreak', style: 'white-space:pre-wrap;line-height:1.6;max-height:360px;overflow:auto;margin:4px 0', textContent: t.text }));
  else if (t.textError) d.append(el('div', { className: 'cowarn', textContent: t.textError }));
  return d;
}
function ledgerTree(list, ref) {
  const close = el('button', { textContent: '閉じる', onclick: () => { ledgerRef = 0; if (coTabRender) coTabRender(); } });
  if (!list.length) return el('div', { className: 'cobox warn' }, el('div', { className: 'corow' }, el('span', { textContent: `台帳 #${ref} が見つかりません（閉じて 30 日を過ぎた記録は、データのフォルダの org/ に移しています）` }), el('span', { className: 'grow' }), close));
  const ids = new Set(list.map((o) => o.id));
  const root = list.find((o) => o.kind === 'root') || list.reduce((a, b) => (a.id < b.id ? a : b));
  const kidsOf = (id) => list.filter((o) => o.id !== root.id && (o.parent === id || (id === root.id && !ids.has(o.parent)))).sort((a, b) => a.id - b.id);
  const gates = [...(root.gates || []), 'review'];
  const cur = root.state === 'done' ? gates.length : gates.indexOf(root.gate || '');
  const band = gates.flatMap((g, i) => [...(i ? [el('span', { className: 'codim', textContent: '→' })] : []),
    el('span', { className: 'ldgate' + (root.state === 'canceled' ? '' : i < cur ? ' done' : i === cur ? ' cur' : ''), textContent: (i < cur && root.state !== 'canceled' ? '✓ ' : '') + gateName(g) })]);
  const seen = new Set();
  const node = (o, depth) => {
    if (seen.has(o.id)) return [];
    seen.add(o.id);
    const det = el('details', { className: 'ldnode' + (o.stalled ? ' stall' : '') + (o.id === ref ? ' sel' : ''), open: o.id === ref });
    det.style.marginLeft = `${Math.min(depth, 6) * 14}px`;
    det.append(el('summary', {}, el('b', { textContent: `#${o.id}` }), ' ', el('span', { className: 'ldtitle', textContent: o.title }),
      el('span', { className: 'codim', textContent: `　${o.kindLabel}・${o.from.name || '—'} → ${o.to.name || '—'}` }),
      el('span', { className: ORDER_STATE_CLS[o.state] || '', textContent: `　${o.stateLabel}${o.resultLabel && ['reported', 'done'].includes(o.state) ? `（${o.resultLabel}）` : ''}` }),
      ...(o.stalled ? [el('span', { className: 'cowarn', textContent: `　⚠ ${o.stalled.label}（${fmtAt(o.stalled.since)} から）` })] : [])),
      ...(o.doneWhen ? [el('div', { className: 'codim cobreak', textContent: `完了条件：${o.doneWhen}` })] : []),
      ...(o.backlog ? [el('div', { className: 'codim cobreak', textContent: `TASK の行（タスクの一覧）：${o.backlog}` })] : []),
      ...(o.task ? [ledgerTaskBox(o.task)] : []),
      ...(o.to.duty ? [el('div', { className: 'codim cobreak', textContent: `受けた人の担当：${o.to.duty}` })] : []),
      el('div', { className: 'ldhist' }, ...(o.history || []).map((h) => el('div', { className: 'coline', textContent: `${fmtAt(h.at)}　${h.whoName || h.who}　${HIST_LABEL[h.what] || h.what}${h.note ? `「${h.note}」` : ''}` }))),
      el('div', { className: 'corow' }, ...orderActs(o)));
    return [det, ...kidsOf(o.id).flatMap((k) => node(k, depth + 1))];
  };
  const nodes = node(root, 0);
  const rest = list.filter((o) => !seen.has(o.id)).sort((a, b) => a.id - b.id).flatMap((o) => node(o, 1));
  return el('div', { className: 'cobox ldtree' },
    el('div', { className: 'corow' }, el('b', { textContent: `台帳 #${root.id} の木（${list.length} 件）` }), el('span', { className: 'codim', textContent: root.businessName || root.business || '' }), el('span', { className: 'grow' }), close),
    el('div', { className: 'corow ldgates' }, el('span', { className: 'codim', textContent: '工程：' }), ...band),
    ...nodes, ...rest);
}
async function coLedger(O) {
  const f = { state: ledgerF.state, limit: 300 };
  if (ledgerF.business) f.business = ledgerF.business;
  if (ledgerF.unit) f.unit = ledgerF.unit;
  const [lr, tr] = await Promise.all([window.hub.invoke('org:orders', f), ledgerRef ? window.hub.invoke('org:orders', { ref: ledgerRef }) : Promise.resolve(null)]);
  const L = lr.ok ? lr.value : { orders: [], total: 0 };
  const all = L.orders || [];
  const orders = ledgerF.member ? all.filter((o) => o.from.id === ledgerF.member || o.to.id === ledgerF.member) : all;
  // 絞り込み（選んだら、このタブだけを描き直す）
  const fsel = (key, opts) => {
    const s = el('select', { style: 'width:auto;max-width:200px' }, ...opts.map(([v, t]) => el('option', { value: v, textContent: t, selected: v === ledgerF[key] })));
    s.onchange = () => { ledgerF[key] = s.value; if (coTabRender) coTabRender(); };
    return s;
  };
  const people = new Map();
  all.forEach((o) => [o.from, o.to].forEach((p) => { if (p.id && p.id !== 'owner' && p.id !== 'hub' && p.name) people.set(p.id, p.name); }));
  if (ledgerF.member && !people.has(ledgerF.member)) people.set(ledgerF.member, (sessOf(ledgerF.member) || {}).name || ledgerF.member);
  const units = (O && O.units) || [];
  const filters = el('div', { className: 'corow' },
    el('span', { className: 'codim', textContent: '段階' }), fsel('state', ORDER_STATES),
    el('span', { className: 'codim', textContent: '事業' }), fsel('business', [['', 'すべて'], ...S.businesses.filter((b) => !b.archived || b.id === ledgerF.business).map((b) => [b.id, b.name])]),
    el('span', { className: 'codim', textContent: '課' }), fsel('unit', [['', 'すべて'], ...units.map((u) => [u.id, `${u.name}｜${u.businessName}`])]),
    el('span', { className: 'codim', textContent: 'メンバー' }), fsel('member', [['', 'すべて'], ...[...people].map(([id, n]) => [id, n])]));
  const stallN = orders.filter((o) => o.stalled).length;
  const rows = orders.map((o) => el('tr', { className: 'corow-click' + (o.id === ledgerRef ? ' cosel' : ''), title: '押すと、根から子までの木・工程・履歴を開きます',
    onclick: (e) => { if (e.target.closest('button')) return; ledgerRef = o.id; if (coTabRender) coTabRender(); } },
    el('td', { style: 'white-space:nowrap', textContent: `#${o.id}` + (o.parent ? `／親 #${o.parent}` : '') }),
    el('td', {}, el('div', { className: 'cobreak', textContent: o.title }),
      el('div', { className: 'codim cobreak', textContent: [o.kindLabel, o.businessName || o.business, o.unitName].filter(Boolean).join('・') })),
    el('td', {}, el('div', { className: 'cobreak', textContent: `${o.from.name || '—'} → ${o.to.name || '—'}` }), el('div', { className: 'codim cobreak', textContent: `${o.from.role || '役なし'} → ${o.to.role || '役なし'}` })),
    el('td', { className: ORDER_STATE_CLS[o.state] || '', style: 'white-space:nowrap', textContent: o.stateLabel + (o.resultLabel && ['reported', 'done'].includes(o.state) ? `（${o.resultLabel}）` : '')
      + (!o.returns ? '' : o.state === 'returned' ? `（${o.returns} 回目）` : `（差し戻し ${o.returns} 回）`) }),
    el('td', { textContent: o.kind === 'root' ? `${(o.gates || []).map(gateName).join(' → ')} → 社長の確認` : '' }),
    el('td', { className: o.stalled ? 'cowarn' : '', textContent: o.stalled ? `⚠ ${o.stalled.label}（${fmtAt(o.stalled.since)} から）` : '' }),
    el('td', { style: 'white-space:nowrap' }, ...orderActs(o, true))));
  const th = (t) => el('th', { textContent: t, style: 'white-space:nowrap' });
  const tree = tr ? (tr.ok ? ledgerTree(tr.value.orders || [], ledgerRef) : el('div', { className: 'cobox warn', textContent: tr.error })) : '';
  const sec = coSection(`台帳：${orders.length} 件${stallN ? `・⚠ 止まっている ${stallN}` : ''}`, true,
    el('div', { className: 'codim', textContent: '台帳は、社長 → 部門長 → 課長 → 課員の指示と報告の記録です。Hub が関係（直属の上から下へ・受けた人から出した人へ・工程の引き継ぎ）を確かめて記録し、【指示】【報告】の見出しを付けます。ここでは、取り消すことと、メモを残すことだけができます（OK・通過・完了は、役の仕事です）。止まっている印は、Hub が 1 分ごとに付けるだけで、自動では何もしません。止まりの時間は「設定」のタブで決めます。' }),
    filters, tree,
    el('div', { className: 'cosub', textContent: `指示の一覧（${L.total || 0} 件${ledgerF.member ? `のうち、${people.get(ledgerF.member) || ''} が出した・受けたもの ${orders.length} 件` : ''}。止まっているものを先に、新しい順。300 件まで。押すと木を開きます）` }),
    ...(!lr.ok ? [el('div', { className: 'cowarn', textContent: lr.error })] : []),
    rows.length ? el('div', { className: 'coscroll' }, el('table', { className: 'cotable' }, el('tr', {}, th('番号'), th('題'), th('出した人 → 受けた人'), th('段階'), th('工程'), th('止まり'), th('')), ...rows))
      : el('div', { className: 'codim', textContent: ledgerF.state === 'open' && !ledgerF.business && !ledgerF.unit && !ledgerF.member ? '開いている指示は、ありません。社長が部門長に頼むと、ここに載ります。' : '当てはまる指示は、ありません。' }));
  sec.dataset.co = 'ledger';
  return sec;
}
// AI が選べる起動の設定（モデル・effort・課員の上限）と、止まりの時間・工程の決まり（V10 の ②。「設定」のタブ）
// 変えるのは、人の画面だけ（IPC：org:setAgentLaunch・org:setStall・org:setNews）。MCP は読むだけ。
async function coLaunchSettings(ov) {
  const sr = await window.hub.invoke('org:settings');
  if (!sr.ok) return el('div', { className: 'cobox warn', textContent: sr.error });
  const S2 = sr.value;
  const A = S2.agentLaunch || {};
  const dim = (t) => el('div', { className: 'codim', textContent: t });
  // 選べるモデル（, で区切る）・effort・課員の上限
  const modelsIn = el('input', { type: 'text', value: (A.models || []).join(', '), placeholder: '（空＝課長はモデルを選べない）', style: 'width:280px;max-width:100%' });
  const effIn = {};
  const effBox = el('span', {}, ...(A.effortsAll || []).map((k) => {
    effIn[k] = el('input', { type: 'checkbox', checked: (A.efforts || []).includes(k) });
    return el('label', { className: 'cocheck', style: 'margin-right:8px' }, effIn[k], k);
  }));
  const memIn = el('input', { type: 'number', min: '1', max: '20', step: '1', value: String(A.membersPerUnit || 4), style: 'width:64px' });
  const saveLaunch = el('button', { className: 'on', textContent: '起動の設定を保存', onclick: async () => {
    if (memIn.validity && memIn.validity.badInput) { toast('課員の上限が、数として読めません（1〜20）'); return; }
    const models = modelsIn.value.split(/[,、\s]+/).map((x) => x.trim()).filter(Boolean);
    const efforts = Object.entries(effIn).filter(([, c]) => c.checked).map(([k]) => k);
    coFocus = 'settings';
    const v = await coDo('org:setAgentLaunch', [{ models, efforts, membersPerUnit: Number(memIn.value) }], '保存しました（次の課員の作成・起動から効きます）', 'all');
    if (!v) coFocus = '';
  } });
  const resetLaunch = el('button', { textContent: '既定に戻す', title: `モデル：${(A.modelsDefault || []).join('・')}／effort：max を除くすべて／課員の上限 4 人`, onclick: async () => {
    if (!confirm('選べるモデル・effort・課員の上限を、既定に戻します。よいですか？')) return;
    coFocus = 'settings';
    const v = await coDo('org:setAgentLaunch', [{ reset: true }], '既定に戻しました', 'all');
    if (!v) coFocus = '';
  } });
  // 止まりの時間（分）と、開発の仕事にいつもセキュリティを通すか
  const stall = S2.stall || {};
  const stallKeys = [['requested', '受けていない'], ['started', '長い作業'], ['reported', '確認待ち'], ['gate', '工程の待ち']];
  const stIn = {};
  for (const [k] of stallKeys) stIn[k] = el('input', { type: 'number', min: '1', max: '10080', step: '1', value: String(stall[k] || ''), style: 'width:72px' });
  const secIn = el('input', { type: 'checkbox', checked: !!S2.securityAlways });
  const saveStall = el('button', { className: 'on', textContent: '止まりの時間・工程を保存', onclick: async () => {
    const o = { securityAlways: secIn.checked };
    for (const [k, label] of stallKeys) {
      if (stIn[k].validity && stIn[k].validity.badInput) { toast(`「${label}」の時間が、数として読めません（1〜10080 分）`); return; }
      if (stIn[k].value.trim()) o[k] = Number(stIn[k].value);
    }
    coFocus = 'settings';
    const v = await coDo('org:setStall', [o], '保存しました', 'all');
    if (!v) coFocus = '';
  } });
  // ルール 2（#461 PR 5）：ニュースの案を作る事業（空なら、Hub は指示を作らず、社長への返事と決裁箱に出す）
  const bizs = (ov && ov.businesses) || [];
  const newsSel = el('select', { style: 'width:auto;max-width:100%' }, el('option', { value: '', textContent: '（決めない：ルール 2 の指示を作らない）' }),
    ...bizs.map((b) => el('option', { value: b.id, textContent: b.name, selected: S2.newsBusiness === b.id })));
  const saveNews = el('button', { className: 'on', textContent: 'ニュースの事業を保存', onclick: async () => {
    coFocus = 'settings';
    const v = await coDo('org:setNews', [newsSel.value], '保存しました', 'all');
    if (!v) coFocus = '';
  } });
  const sec = coSection(`AI が選べるモデル・effort・課員の上限 ${A.membersPerUnit || 4} 人・止まりの時間`, true,
    el('div', { className: 'cosub', textContent: '課長が課員を作るときに選べるもの（AI からは変えられません）' }),
    el('div', { className: 'corow' }, el('b', { textContent: 'モデル' }), modelsIn, el('span', { className: 'codim', textContent: '（, で区切る。英数字・.・-・_）' })),
    el('div', { className: 'corow' }, el('b', { textContent: 'effort' }), effBox),
    el('div', { className: 'corow' }, el('b', { textContent: '課員の上限（課ごと・片付けていない課員）' }), memIn, el('span', { className: 'grow' }), resetLaunch, saveLaunch),
    dim('課長が選んだモデル・effort は、起動・再開のたびに、いまの一覧で確かめ直します（一覧から外したものは渡さず、課の既定になります）。権限のモードは、AI からは選べません。'),
    el('div', { className: 'cosub', textContent: '止まりの印を付けるまでの時間（分）と、工程の決まり' }),
    el('div', { className: 'corow' }, ...stallKeys.flatMap(([k, label]) => [el('span', { textContent: label }), stIn[k]])),
    el('div', { className: 'corow' }, el('label', { className: 'cocheck' }, secIn, '開発の仕事には、いつもセキュリティの工程を通す'), el('span', { className: 'grow' }), saveStall),
    el('div', { className: 'cosub', textContent: 'ルール 2：新しい版・新しい事業のニュースの案を作る事業' }),
    el('div', { className: 'corow' }, newsSel, el('span', { className: 'grow' }), saveNews),
    dim('社長が「📰 新しい版／新しい事業」の印を付けた根を完了にすると、Hub が、社長からマーケティング部長へ、この事業でニュースの案の指示を作ります（工程：マーケ → 品質保証 → 社長の確認）。公開・投稿はしません。外に出すのは、あなたの名指しの承認のあとです。'));
  sec.dataset.co = 'settings';
  return sec;
}
// AI が動かせる数の枠と、全体・戦略部門が依頼を送れる事業（#62）。変えるのは、人の画面だけ（IPC：company:setLimits）。MCP は読むだけ。
// 枠に達した事業では、AI からの起動・再開を Hub が断る（人の「▶」は止めない。超えて動いている事業には ⚠ を出す）。値は textContent・value だけで入れる。
function coLimits(ov) {
  const L = ov.agentLimits || { businesses: [], byBusiness: {}, hqTargets: [], hqAll: true };
  const numIn = (v, ph) => el('input', { type: 'number', min: '0', max: '200', step: '1', value: v ? String(v) : '', placeholder: ph, style: 'width:72px' });
  const perIn = numIn(L.perBusiness, 'なし');
  const totIn = numIn(L.total, 'なし');
  const byIn = {};
  const tgtIn = {};
  const by = L.byBusiness || {};
  const targets = L.hqTargets || [];
  const stOf = (id) => (L.businesses || []).find((x) => x.id === id) || { running: 0, limit: 0 };
  const stateText = (st) => st.unset
    ? `● 枠が未定（AI は起動できない）　動いている AI ${st.running}`
    : `${st.over ? '⚠ 超えています　' : st.full ? '● 枠いっぱい　' : ''}動いている AI ${st.running}／枠 ${st.limit ? st.limit : 'なし'}`;
  const anyOver = (L.businesses || []).some((x) => x.over) || L.overTotal;
  const th = (t) => el('th', { textContent: t });
  // 全体・戦略部門・秘書の送り先：「全事業に送れる」は、はっきりしたスイッチにする（チェックを全部外しても、全事業には広がらない）
  const allIn = el('input', { type: 'checkbox', checked: !!L.hqAll });
  const scopeNote = el('div', { className: 'codim' });
  const syncScope = () => {
    Object.values(tgtIn).forEach((c) => { c.disabled = allIn.checked; });
    const n = Object.values(tgtIn).filter((c) => c.checked).length;
    scopeNote.className = allIn.checked || n ? 'codim' : 'coattn';
    scopeNote.textContent = allIn.checked
      ? '全体・戦略部門と秘書は、全事業に依頼を送れます（下のチェックは、スイッチを切ったときに使います）。'
      : n ? 'チェックした事業と、全体・戦略の事業だけに送れます。'
        : 'どこにも送れません（全体・戦略の事業だけ）。送りたい事業にチェックを付けるか、「全事業に送れる」を入れてください。';
  };
  allIn.onchange = syncScope;
  const rows = ov.businesses.map((b) => {
    const st = stOf(b.id);
    // 0（この事業だけ枠なし）も "0" として出す。AI が作った事業は、数を書くまで「未定」（AI からは起動できない）
    byIn[b.id] = numIn(Object.prototype.hasOwnProperty.call(by, b.id) ? String(by[b.id]) : '', st.agentMade ? '未定' : '既定');
    let tgt;
    if (b.hq) tgt = el('span', { className: 'codim', textContent: '（全体・戦略の事業。いつでも送れる）' });
    else {
      tgtIn[b.id] = el('input', { type: 'checkbox', checked: targets.includes(b.id) });
      tgtIn[b.id].onchange = syncScope;
      tgt = el('label', { className: 'cocheck' }, tgtIn[b.id], '送れる');
    }
    return el('tr', {},
      el('td', {}, el('span', { className: 'dot', style: `background:${b.color};display:inline-block;margin-right:6px` }), (b.hq ? '★ ' : '') + b.name,
        ...(st.agentMade ? [el('span', { className: 'cotag', style: 'margin-left:6px', textContent: 'AI が作った事業', title: '枠を使っているあいだは、この事業の枠に数を書いて保存するまで、AI からは起動できません（既定の枠を引き継ぎません）' })] : [])),
      el('td', { className: st.over ? 'cowarn' : st.full ? 'coattn' : '', textContent: stateText(st) }),
      el('td', {}, byIn[b.id]),
      el('td', {}, tgt));
  });
  syncScope();
  const saveBtn = el('button', { className: 'on', textContent: '枠を保存',
    onclick: async () => {
      // 数として読めない入力（type=number の欄は、value が空になる）を、黙って「枠なし」にしない
      const named = [['全体の枠', totIn], ['事業ごとの枠（既定）', perIn], ...ov.businesses.map((b) => [`「${b.name}」の枠`, byIn[b.id]])];
      const bad = named.find(([, inp]) => inp && inp.validity && inp.validity.badInput);
      if (bad) { toast(`${bad[0]}が、数として読めません。0〜200 の整数で書いてください（空欄・0 は枠なし）`); bad[1].focus(); return; }
      const o = {
        perBusiness: perIn.value.trim(),
        total: totIn.value.trim(),
        byBusiness: Object.fromEntries(Object.entries(byIn).map(([id, inp]) => [id, inp.value.trim()])),
        hqAll: allIn.checked,
        hqTargets: Object.entries(tgtIn).filter(([, c]) => c.checked).map(([id]) => id),
      };
      saveBtn.disabled = true;
      coFocus = 'limits';
      const v = await coDo('company:setLimits', [o], 'AI の枠を保存しました（AI からの、次の起動・再開・依頼から効きます）', 'all');
      if (!v) { coFocus = ''; saveBtn.disabled = false; }
    } });
  const sec = coSection(`AI の枠：動いている AI ${L.running || 0}／全体の枠 ${L.total ? L.total : 'なし'}${anyOver ? '　⚠ 超えています' : ''}`, true,
    el('div', { className: 'codim', textContent: '枠に達した事業では、AI からのセッションの起動・再開（作る・続きから再開・プロファイル・セットアップ担当・連絡で起こす）を、Hub が理由をつけて断ります。人の「▶」は止めません（超えて動いている事業には ⚠ を出します）。空欄・0 は枠なし。数は「動いている Claude Code」（起動の途中を含む）で数えます。' }),
    el('div', { className: 'codim', textContent: '全体の枠も決めるのがおすすめです（事業ごとの枠だけでは、事業の数だけ AI が増えられます）。AI が作った事業は、枠を使っているあいだ、その事業の枠に数を書いて保存するまで、AI からは起動できません。' }),
    el('div', { className: 'cobox' + (L.overTotal ? ' warn' : '') },
      el('div', { className: 'corow' },
        el('b', { textContent: '全体の枠' }), totIn,
        el('span', { className: L.overTotal ? 'cowarn' : L.fullTotal ? 'coattn' : 'codim', textContent: stateText({ running: L.running || 0, limit: L.total, over: L.overTotal, full: L.fullTotal }) }),
        el('span', { className: 'grow' }),
        el('b', { textContent: '事業ごとの枠（既定）' }), perIn)),
    el('table', { className: 'cotable' }, el('tr', {}, th('事業'), th('いま'), th('この事業の枠（空欄＝既定・0＝枠なし）'), th('全体・戦略部門・秘書が依頼を送れる')), ...rows),
    el('div', { className: 'corow' }, el('label', { className: 'cocheck' }, allIn, '全体・戦略部門と秘書は、全事業に依頼を送れる（制限しない）')),
    ...(L.hqTargetsBroken ? [el('div', { className: 'cowarn', textContent: 'hub.json の送り先（hqTargets）が読めません。いまは、どこにも送れません（保存すると、画面の選び方で直ります）。' })] : []),
    scopeNote,
    el('div', { className: 'codim', textContent: '送り先の制限は、Hub が確かめた送り主（全体・戦略部門と秘書）からの依頼・連絡・セッションの作成に効きます。片付けた事業の選び方は、保存しても残ります。枠と送り先は、AI からは変えられません（MCP は読むだけ）。' }),
    el('div', { className: 'btns' }, saveBtn));
  sec.dataset.co = 'limits';
  return sec;
}
async function coBiz(id) {
  const r = await window.hub.invoke('company:get', id);
  if (!r.ok) return [el('div', { className: 'cobox warn', textContent: r.error })];
  const c = r.value;
  if (c.error) return [el('div', { className: 'cobox warn', textContent: '読めません：' + c.error })];
  const out = [el('div', { className: 'cobox' + (c.stopped || c.globalStop ? ' stop' : '') },
    el('div', { className: 'corow' }, el('b', { textContent: (c.hq ? '★ 全体・戦略　' : '') + c.name }), el('code', { className: 'copath', textContent: c.dir, title: c.dir }), el('span', { className: 'grow' }),
      ...(c.installed ? (c.hq ? [leadBtn(c), secretaryBtn(c)] : []) : [installBtn(c)]), stopBtn(c), el('button', { textContent: 'フォルダを開く', onclick: () => api('company:openDir', c.id) })),
    el('div', { className: 'codim', textContent: c.hq ? '社長：' + (runText(c.lead) || 'まだいません（「▶」で作ります）') + '　秘書：' + (runText(c.secretary) || 'まだいません（「▶ 秘書を起動」で作ります）')
      : 'この事業の仕事は、課（課長・課員）が受け持ちます（V10 では、事業ごとの社長はいません。社長は全社で 1 人）。' + (c.lead ? `前の版の社長「${runText(c.lead)}」は役なしです（「🏛 全体」の組織で、課長にするか、役を外してください）。` : '') }),
    c.globalStop ? el('div', { className: 'costop', textContent: '⏸ 全体が停止中です。AI からの起動・入力・連絡を、Hub が断っています。' }) : c.stopped ? el('div', { className: 'costop', textContent: '⏸ この事業は停止中です。AI からの起動・入力・連絡を、Hub が断っています。' }) : '')];
  const bb = S.businesses.find((x) => x.id === c.id);
  if (bb) out.push(coBizBox(bb));
  const pl = await window.hub.invoke('company:plans', c.id);
  if (pl.ok && pl.value.length) out.push(coSection(`📝 計画の承認待ち（${pl.value.length}）`, true, ...pl.value.map((p) => planBox(p))));
  if (!c.installed) {
    out.push(el('p', { textContent: 'この事業には、まだ経営のファイル（company/）がありません。「仕組みを入れる」で作ると、社長が使えるようになります。' }));
    if (c.goalsSource === 'hq-section') out.push(goalsPolicySec(c));   // ファイルの無い事業も、方針の節と「戻す」は出す
    out.push(coDepts(c));
    // 課は、仕組みを入れた事業で使う。前に作った課が残っていれば、変える・消すために出す
    if ((c.units || []).some((u) => u.business === c.id)) out.push(coUnits(c));
    return out;
  }
  // 承認
  const pend = c.approvals.filter((x) => x.section === 'pending' && !x.checked);
  const unv = c.approvals.filter(apUnrec);
  const ok = c.approvals.filter((x) => x.checked && x.approvedInHub);
  const warn = unv.filter(apWarn).length;   // 承認の記録の無い行のうち、まだ「見た」を押していないもの
  out.push(coSection(`承認待ち（${pend.length}）${warn ? `　⚠ 見ておくもの ${warn} 件` : ''}`, true,
    ...(pend.length ? [] : [el('div', { className: 'codim', textContent: '承認待ちは、ありません。' })]),
    ...apShelves([...pend.map((x) => ({ b: c, x })), ...unv.map((x) => ({ b: c, x, unv: true }))], c.doneCount, false),
    ...(ok.length ? [el('div', { className: 'cosub', textContent: 'あなたが承認したもの（新しい 10 件）' })] : []),
    ...ok.slice(-10).reverse().map((x) => approvedRow(c.id, c.name, x, false))));
  // 目標（書きかけは、画面を描き直しても残す。書きかけのあとにファイルが変わったら、保存させない）
  const dr = coDraft[c.id];
  const goals = el('textarea', { className: 'cogoals', value: dr ? dr.text : c.goals, spellcheck: false });
  goals.oninput = () => { coDraft[c.id] = { text: goals.value, base: coDraft[c.id] ? coDraft[c.id].base : c.goals }; };
  const saveGoals = async () => {
    const r = await window.hub.invoke('company:setGoals', c.id, goals.value, coDraft[c.id] ? coDraft[c.id].base : c.goals);
    if (!r.ok) return toast(r.error);
    delete coDraft[c.id]; toast('保存しました'); refreshCompanyBadge(); openCompany(c.id);
  };
  // まとめた事業は、全社の目標の節を見せるだけ（goals.js）
  if (c.goalsSource === 'hq-section') out.push(goalsPolicySec(c));
  else out.push(coSection('目標（GOALS.md：オーナーが書く）', !!dr || c.goalsVerified === false || !c.goals.trim(),
    c.goalsVerified === false ? el('div', { className: 'costop', textContent: '⚠ 目標が、最後に画面で保存・確認した内容と違います（画面の外で変わりました）。中身を確かめてください。' }) : '',
    c.goalsInvisible ? el('div', { className: 'costop', textContent: '⚠ 目標に、見えない文字（幅のない文字・文字の向きの制御など）があります。見た目と中身が違うおそれがあるので、「いまの内容を確かめた」は使えません。中身を見て「目標を保存」すると、見えない文字を除いて保存します。' }) : '',
    dr && dr.base !== c.goals ? el('div', { className: 'costop', textContent: '⚠ 書きかけのあとに、目標のファイルが変わりました。このままでは保存できません。「書きかけを捨てる」で、いまの内容を読み直してください。' })
      : dr ? el('div', { className: 'codim', textContent: '（保存していない書きかけがあります）' }) : '',
    goals,
    el('div', { className: 'corow' }, el('button', { className: 'on', textContent: '目標を保存', onclick: saveGoals }),
      dr ? el('button', { textContent: '書きかけを捨てる', onclick: () => { delete coDraft[c.id]; openCompany(c.id); } }) : '',
      c.goalsVerified === false && !dr && !c.goalsInvisible ? el('button', { textContent: 'いまの内容を確かめた', title: '上に出ている内容を、あなたが確かめた目標として記録します', onclick: () => coDo('company:ackGoals', [c.id, c.goals], '記録しました') }) : '')));
  if (c.hq) out.push(await goalsMergeSec(c));
  // 全社の必ず守るルール（全社の事業だけ。目標の隣。crules.rs）
  if (c.rulesMax) out.push(coSection('📘 全社のルール（RULES.md：あなたが確かめた版だけを、全セッションに配る）', c.rulesVerified !== true || !!coRulesDraft.d,
    ...coRulesBox(c, () => { refreshCompanyBadge(); openCompany(c.id); })));
  // タスクの一覧（TASK.md。前の名前は BACKLOG.md。社長・課長が書いた文。見えない文字は ⟦?⟧ の印）
  const lines = (label, list) => (list.length ? [el('div', { className: 'cosub', textContent: `${label}（${list.length}）` }),
    ...list.map((x) => el('div', { className: 'coline' + (hasMark(x.text) ? ' warn' : '') }, x.dept ? el('span', { className: 'cotag', textContent: x.dept }) : '', x.prio ? el('span', { className: 'coprio ' + x.prio, textContent: x.prio }) : '', el('span', { textContent: x.text })))] : []);
  const tDept = el('select', { style: 'width:auto' }, ...['', 'dev', 'qa', 'security', 'marketing'].map((v) => el('option', { value: v, textContent: v || '（部門なし）' })));
  const tPrio = el('select', { style: 'width:auto' }, ...['P1', 'P2', 'P3'].map((v) => el('option', { value: v, textContent: v, selected: v === 'P2' })));
  const tText = el('input', { placeholder: 'タスクの内容（1 行）', style: 'flex:1;width:auto;min-width:220px' });
  out.push(coSection(`${c.taskBoth ? '⚠ ' : ''}タスクの一覧（進行中 ${c.counts.doing}・未着手 ${c.counts.todo}・ブロック ${c.counts.blocked}・完了 ${c.counts.done}）`, true,
    ...await taskListInfo(c.id),
    ...lines('進行中', c.backlog.doing), ...lines('未着手', c.backlog.todo), ...lines('ブロック中', c.backlog.blocked), ...lines('完了（最近）', c.backlog.done.slice().reverse()),
    el('div', { className: 'corow', style: 'margin-top:8px' }, tDept, tPrio, tText,
      el('button', { textContent: '＋ 未着手に足す', onclick: () => { if (!tText.value.trim()) return toast('内容を書いてください'); coDo('company:addTask', [c.id, { dept: tDept.value, prio: tPrio.value, text: tText.value }], '足しました'); } }))));
  // 判断の記録・日報（AI が書いた文。見えない文字は ⟦?⟧ の印）
  out.push(coSection(`判断の記録（DECISIONS.md・新しい順 ${c.decisions.length} 件）`, false,
    ...(c.decisions.some(hasMark) ? [markNote('判断の記録')] : []),
    ...(c.decisions.length ? c.decisions.map((d) => el('div', { className: 'coline' + (hasMark(d) ? ' warn' : ''), textContent: d })) : [el('div', { className: 'codim', textContent: 'まだありません。' })])));
  const repText = c.latest[0] ? c.latest[0].text : 'まだ日報がありません。';
  const repBox = el('pre', { className: 'copre', textContent: repText });
  const repWarn = markNote('この日報');
  repWarn.classList.toggle('hidden', !hasMark(repText));
  const repSel = el('select', { style: 'width:auto' }, ...c.reports.map((n) => el('option', { value: n, textContent: n.replace(/\.md$/, '') })));
  repSel.onchange = async () => {
    const x = await window.hub.invoke('company:report', c.id, repSel.value);
    repBox.textContent = x.ok ? x.value : x.error;
    repWarn.classList.toggle('hidden', !(x.ok && hasMark(x.value)));
  };
  out.push(coSection(`日報（reports/・${c.reports.length} 件）${c.hq ? '：秘書のまとめは「…-secretary」' : ''}`, false, c.reports.length ? repSel : '', repWarn, repBox));
  out.push(coDepts(c));
  out.push(coUnits(c));
  return out;
}
// 事業の「プリセット・リンク・メモ」（V10.1・#76）：左の一覧の「組織」の並びには事業の箱が無いので、事業の画面に同じ箱を出す
// （左の「事業」の並びの箱と同じ部品・同じ動き。押したら、この画面を閉じて、作った端末・開いたブラウザを見せる）
function coBizBox(b) {
  const n = (b.presets || []).length, m = (b.links || []).length;
  // 最初はたたむ（頭のすぐ下にあるので、開いていると承認待ちが下に押される）。開いた印は、この PC の画面に覚える
  const sec = coSection(`プリセット・リンク・メモ（プリセット ${n}・リンク ${m}）`, !sideFolded('co:bizbox', true),
    ...(n || m ? [] : [el('div', { className: 'codim', textContent: 'プリセット・リンクは、まだありません（「⚙ セットアップ担当」に頼むと足せます）。' })]),
    el('div', { className: 'bpanel cobpanel' }, ...bizPanelKids(b, true)));
  sec.dataset.co = 'bizbox';
  sec.addEventListener('toggle', () => {
    if (sec.open === !sideFolded('co:bizbox', true)) return;
    sec.open ? collapsed.add('co:bizbox') : collapsed.delete('co:bizbox');
    try { localStorage.setItem('bl-collapsed', JSON.stringify([...collapsed])); } catch { /* 保存できなくても動く */ }
  });
  return sec;
}
function coDepts(c) {
  const rows = (c.departments || []).filter((x) => x.kind === 'claude').map((x) => {
    // 全体・戦略の事業：社長は置かない。ほかの事業：全体・戦略部門・秘書は置かない（いまの値は、そのまま出す）
    // V10：前の版の社長（lead）は、新しくは付けない（いまの値は、そのまま出す）
    const opts = DEPT_OPTS.filter(([v]) => v === x.dept || (v !== 'lead' && (c.hq || !HQ_ONLY_DEPTS.includes(v))));
    const sel = el('select', { style: 'width:auto' }, ...opts.map(([v, l]) => el('option', { value: v, textContent: l, selected: v === x.dept })));
    sel.onchange = () => coDo('session:dept', [x.id, sel.value], '部門を変えました（次の起動・再開から効きます）');
    return el('div', { className: 'corow' }, el('span', { className: 'dot ' + (x.status === 'running' ? 'st-running' : 'st-stopped') }), el('span', { style: 'flex:1', textContent: (DEPT_ICON[x.dept] || '') + x.name }),
      el('span', { className: 'codim', textContent: launchText(x.launch) }), el('button', { textContent: '⚙', title: '起動の設定（モデル・effort・mode）', onclick: () => openSessionLaunch(sessOf(x.id) || { id: x.id, name: x.name }) }), sel);
  });
  return coSection(`部門（この事業の Claude Code：${rows.length}）`, !rows.some((r) => r.querySelector('select').value),
    el('p', { textContent: '部門を決めると、Hub が、そのセッションの自己紹介に、部門の決まり（社長の「1 サイクルの流れ」・開発部の報告の形・秘書のまとめの形 など）と、役（部門長・課長・課員）を入れます。次の起動・再開から効きます。社長・秘書は、人がここで決めます（AI からは付けられません）。部門長・課長は、「🏛 全体」の組織で付けます。' + (c.hq ? '秘書は、全体・戦略の事業にだけ置けます。' : '') }),
    ...rows,
    el('div', { className: 'cosub', textContent: '部門ごとの既定（モデル・effort・mode）：社長が部門のセッションを作る・起こすと、この設定で起動します。セッションの ⚙ の設定が、これより優先します。AI（社長など）が部門を付けたセッションには、mode は plan だけが効きます（ほかの mode は、人が作った・人が部門を付けたセッションだけ）。' }),
    deptLaunchTable(c),
    el('div', { className: 'corow', style: 'margin-top:6px' }, el('button', { textContent: '足りない部門を作る（開発・品質保証・セキュリティ・マーケティング）',
      onclick: () => { if (confirm('この事業に、まだいない部門のセッションを作ります（起動はしません。社長が仕事を振るときに起こします）。よいですか？')) coDo('company:createDepts', [c.id], '作りました'); } })));
}

// ---------------------------------------------------------------- 組織（課。部門の下の組織。#61）
// 課を作る・変える・消す、セッションを課に入れる・外すのは、人の画面だけ（IPC：company:unitUpsert・company:unitDelete・session:unit）。MCP は読むだけ（不変条件 16）。
// 課の名前・担当範囲・セッションの名前は、textContent・value だけで差し込む（HTML にしない）。
const UNIT_DEPTS = ['dev', 'qa', 'security', 'marketing'];   // 課に入れる部門（Hub の AGENT_DEPTS と同じ）
const UNIT_LATER = '次の起動・再開から効きます';
const UNIT_NOTE = '課を変えても、動いているセッションには届きません（次の起動・再開から、自己紹介に入ります）。';
const unitServesText = (u) => ((u.serves || []).length
  ? u.serves.map((id) => { const b = S.businesses.find((x) => x.id === id); return b ? b.name + (b.archived ? '（片付けた事業）' : '') : id; }).join('・')
  : '全事業');
function unitCard(c, u, editable) {
  const vis = c.units || [];
  const checks = (u.checks || []).map((x) => (x.inside ? '課の中' : x.name + ((vis.find((v) => v.id === x.id) || {}).shared ? '（全社）' : '')));
  const members = u.members || [];
  const line = (k, ...v) => el('div', { className: 'counitline' }, el('span', { className: 'codim', textContent: k + '：' }), ...v);
  const del = async () => {
    const n = members.length;
    if (!confirm(`課「${u.name}」を消します。\n\n${n ? `メンバー ${n} 人は、課なし（部門だけ）に戻ります。` : 'メンバーは、いません。'}ほかの課の「通す先」からも、この課を外します。動いているセッションには、次の起動・再開から効きます。\n\nよいですか？`)) return;
    coFocus = 'units';
    const v = await coDo('company:unitDelete', [u.id], '', c.id);
    if (!v) { coFocus = ''; return; }   // 断られた：次に開く画面を、組織の節に飛ばさない
    const m = v.members || 0;   // 実際に課なしに戻った人数（Hub が返す）
    toast(`課「${u.name}」を消しました${m ? `（${m} 人は、課なしに戻りました）` : ''}`);
  };
  const chief = u.chief ? members.find((m) => m.id === u.chief) : null;
  return el('div', { className: 'cobox counit' + (u.shared ? ' shared' : '') },
    el('div', { className: 'corow' }, el('b', { textContent: u.name }),
      u.shared ? el('span', { className: 'cotag coshared', textContent: '全社（前の版）' }) : '',
      !editable ? el('span', { className: 'codim', textContent: `（全体・戦略の事業「${bizOf(u.business).name}」に置いた課）` }) : '',
      el('span', { className: 'grow' }),
      ...(editable ? [el('button', { textContent: '変える', onclick: () => openUnitEditor(c, u) }), el('button', { textContent: '消す', onclick: del })] : [])),
    line('担当範囲', el('span', { textContent: u.scope || '決めていない' })),
    line('部門', u.dept ? el('span', { textContent: u.deptLabel || u.dept }) : el('span', { className: 'cowarn', textContent: '⚠ 決めていない（決めるまで、課の人は「部門のみ」で、課長を付けられません）' })),
    line('課長', el('span', { textContent: chief ? chief.name : 'いない（「🏛 全体」の組織で付けます）' })),
    line('通す工程', el('span', { textContent: gatesText(u.gates) })),
    ...(checks.length ? [line('前の版の通す先', el('span', { className: 'codim', textContent: checks.join(' → ') + '（V10 では使いません。残してあります）' }))] : []),
    line('メンバー', ...(members.length
      ? members.map((m) => el('span', { className: 'counitm' }, el('span', { className: 'dot ' + (m.status === 'running' ? 'st-running' : 'st-stopped') }), el('span', { textContent: `${m.name}（${m.deptLabel || '部門なし'}）` })))
      : [el('span', { className: 'codim', textContent: editable ? 'まだいません（下の「メンバー」で入れます）' : 'まだいません' })])),
    u.shared ? line('全社で共有・受け持つ事業', el('span', { textContent: unitServesText(u) })) : '');
}
function coUnits(c) {
  const units = c.units || [];
  const own = units.filter((u) => u.business === c.id);
  const fromHq = units.filter((u) => u.business !== c.id);   // この事業を受け持つ、全社で共有の課（読むだけ）
  const unitName = (id) => (own.find((u) => u.id === id) || {}).name || '';
  // 選べない理由（部門の名前は、左に出している）
  const why = (x) => (!x.dept ? '選べません（上の「部門」で、開発部・品質保証部・セキュリティ部・マーケティング部のどれかにすると、選べます）'
    : !x.deptLabel ? '選べません（部門が、この事業では効いていません）'
      : '課に入れない部門です（入れるのは、開発部・品質保証部・セキュリティ部・マーケティング部）');
  const rows = (c.departments || []).filter((x) => x.kind === 'claude').map((x) => {
    let pick;
    if (!UNIT_DEPTS.includes(x.dept) || !x.deptLabel) pick = el('span', { className: 'codim', textContent: why(x) });
    else if (!own.length) pick = el('span', { className: 'codim', textContent: '（課がまだありません）' });
    else {
      pick = el('select', { style: 'width:auto' }, el('option', { value: '', textContent: '（課なし）' }), ...own.map((u) => el('option', { value: u.id, textContent: u.name, selected: u.id === x.unit })));
      pick.onchange = async () => {
        const r = await coDo('session:unit', [x.id, pick.value], pick.value ? `「${x.name}」を課「${unitName(pick.value)}」に入れました（${UNIT_LATER}）` : `「${x.name}」を課から外しました（${UNIT_LATER}）`);
        if (r === null) pick.value = x.unit || '';   // 断られた：選択を元に戻す
      };
    }
    return el('div', { className: 'corow' }, el('span', { className: 'dot ' + (x.status === 'running' ? 'st-running' : 'st-stopped') }),
      el('span', { style: 'flex:1', textContent: (DEPT_ICON[x.dept] || '') + x.name }), el('span', { className: 'codim', textContent: x.deptLabel || '部門なし' }), pick);
  });
  const sec = coSection(`組織（課）：${own.length ? `${own.length} 課` : 'なし'}${fromHq.length ? `・全社の課 ${fromHq.length}` : ''}`, units.length > 0 || coFocus === 'units',
    el('p', { textContent: '部門の下に「課」を置けます（任意）。課ごとに、部門・担当範囲・通す工程（品質保証・セキュリティ）を決めて、同じ部門のセッションを入れます（課の部門と違う人は、「部門のみ」として扱います）。課長は「🏛 全体」の組織で付けます。前の版の「通す先」「全社で共有」は、V10 では使いません（消さずに残してあります）。' }),
    el('div', { className: 'codim', textContent: UNIT_NOTE }),
    ...own.map((u) => unitCard(c, u, true)),
    el('div', { className: 'corow' }, el('button', { className: 'on', textContent: '＋ 課を作る', onclick: () => openUnitEditor(c, null) })),
    ...(fromHq.length ? [el('div', { className: 'cosub', textContent: `前の版で「全社で共有」にした課（V10 では、共有の決まりは使いません。ここでは読むだけ。変えるのは、全体・戦略の事業「${bizOf(fromHq[0].business).name}」で）` }), ...fromHq.map((u) => unitCard(c, u, false))] : []),
    el('div', { className: 'cosub', textContent: `メンバー（この事業の Claude Code：${rows.length}）：課を選ぶと、その課に入ります` }),
    ...(rows.length ? rows : [el('div', { className: 'codim', textContent: 'この事業には、Claude Code のセッションがありません。' })]));
  sec.dataset.co = 'units';
  return sec;
}
// 課を作る・変える（c：company:get の中身、u：変える課。作るときは null。back：'all' なら、全体の画面の組織のタブに戻る）
// V10：部門・通す工程・課の既定の起動（モデル・effort。mode は持たない）を決める。前の版の「通す先」「全社で共有」は送らない（Hub が今の値を残す）
function openUnitEditor(c, u, back) {
  const ret = back === 'all' ? 'all' : c.id;
  const focusKey = back === 'all' ? 'org' : 'units';
  const name = el('input', { value: u ? u.name : '', maxLength: 40, placeholder: '例：開発1課' });
  const scope = el('input', { value: u ? u.scope : '', maxLength: 200, placeholder: '例：画面（ui/）と設定の変更' });
  const dept = el('select', { style: 'width:auto' }, el('option', { value: '', textContent: '（決めていない）' }),
    ...UNIT_DEPTS.map((k) => el('option', { value: k, textContent: ORG_DEPT_LABEL[k], selected: !!(u && u.dept === k) })));
  // 通す工程：既定（開発の課は品質保証）か、選ぶ
  const gDef = el('input', { type: 'checkbox', checked: !(u && u.gatesSet) });
  const gBox = Object.fromEntries(['qa', 'security'].map((k) => [k, el('input', { type: 'checkbox', checked: !!(u && u.gatesSet && (u.gates || []).includes(k)) })]));
  const syncGates = () => Object.values(gBox).forEach((x) => { x.disabled = gDef.checked; });
  gDef.onchange = syncGates;
  syncGates();
  const L = (u && u.launch) || {};
  const mk = (opts, v) => el('select', { style: 'width:auto' }, ...opts.map(([k, l]) => el('option', { value: k, textContent: l, selected: k === (v || '') })),
    ...(v && !opts.some(([k]) => k === v) ? [el('option', { value: v, textContent: v, selected: true })] : []));
  const model = mk(MODEL_OPTS, L.model), effort = mk(EFFORT_OPTS, L.effort);
  const old = u ? [...((u.checks || []).length ? [`通す先：${u.checks.map((x) => (x.inside ? '課の中' : x.name)).join(' → ')}`] : []), ...(u.shared ? [`全社で共有（受け持つ事業：${unitServesText(u)}）`] : [])] : [];
  const save = async () => {
    if (!name.value.trim()) return toast('課の名前を書いてください');
    if (u && u.chief && u.dept !== dept.value && !confirm('課の部門を変えると、いまの課長は外れます（課員として残ります）。よいですか？')) return;
    const o = { name: name.value, scope: scope.value, dept: dept.value,
      gates: gDef.checked ? 'default' : Object.keys(gBox).filter((k) => gBox[k].checked),
      launch: { model: model.value, effort: effort.value } };
    if (u) o.id = u.id;
    coFocus = focusKey;
    saveBtn.disabled = true;   // 二重に押させない（返事が来るまで）
    const v = await coDo('company:unitUpsert', [c.id, o], `課を${u ? '変えました' : '作りました'}（動いているセッションには、${UNIT_LATER}）`, ret);
    if (!v) { coFocus = ''; saveBtn.disabled = false; }   // 断られた：入力を残して、この画面のまま
  };
  const saveBtn = el('button', { className: 'on', textContent: u ? '保存' : '作る', onclick: save });
  modal([el('h3', { textContent: `${u ? '課を変える' : '課を作る'}：${c.name}` }),
    el('label', { textContent: '名前（1 行・40 文字まで）' }), name,
    el('label', { textContent: '担当範囲（1 行・200 文字まで）：この課に振る仕事' }), scope,
    el('label', { textContent: '部門（課の人は、この部門のセッション。決めるまで、課長を付けられません）' }), dept,
    el('label', { textContent: '通す工程（完了の前に確かめる部門）' }),
    el('div', { className: 'corow' }, el('label', { className: 'cocheck' }, gDef, '既定（開発の課は品質保証・ほかは、なし）'),
      ...Object.keys(gBox).map((k) => el('label', { className: 'cocheck' }, gBox[k], GATE_LABEL[k]))),
    el('label', { textContent: '課の既定の起動（課長が課員を作る・起こすときに使う。mode は、ここでは決めません）' }),
    el('div', { className: 'corow' }, el('span', { className: 'codim', textContent: 'モデル' }), model, el('span', { className: 'codim', textContent: 'effort' }), effort),
    ...(old.length ? [el('div', { className: 'codim', textContent: `前の版の設定（V10 では使いません。保存しても、消さずに残します）：${old.join('／')}` })] : []),
    el('p', { textContent: UNIT_NOTE + 'メンバーの出し入れは、経営の画面の「組織（課）」、課長は「🏛 全体」の組織で行います。' }),
    el('div', { className: 'btns' }, el('button', { textContent: 'キャンセル', onclick: () => { coFocus = focusKey; openCompany(ret); } }), saveBtn)]);
  name.focus();
}

// ---------------------------------------------------------------- 起動の設定（モデル・effort・mode）と、計画（plan mode）の承認
// どちらも、人の画面だけ。起動の設定は、事業の部門ごとの既定に、セッションごとの設定を重ねる。次の起動・再開から効く。
const MODEL_OPTS = [['', '（既定のまま）'], ['opus', 'opus'], ['sonnet', 'sonnet'], ['haiku', 'haiku'], ['fable', 'fable']];
const EFFORT_OPTS = [['', '（既定のまま）'], ['low', 'low'], ['medium', 'medium'], ['high', 'high'], ['xhigh', 'xhigh'], ['max', 'max']];
const MODE_OPTS = [['', '（既定のまま）'], ['plan', 'plan：計画を見て、承認してから動く'], ['manual', 'manual：毎回、確認する'], ['acceptEdits', 'acceptEdits：ファイルの編集は確認なし'], ['auto', 'auto：安全かを AI が判断して進める']];
const launchText = (L) => [L && L.model, L && L.effort && `effort ${L.effort}`, L && L.mode].filter(Boolean).join('・') || '既定のまま';
function launchPicker(cur = {}, compact = false) {
  const mk = (opts, v) => el('select', { style: 'width:auto' }, ...opts.map(([k, l]) => el('option', { value: k, textContent: l, selected: k === (v || '') })));
  const model = mk([...MODEL_OPTS, ...(cur.model && !MODEL_OPTS.some(([k]) => k === cur.model) ? [[cur.model, cur.model]] : []), ['__other', 'その他（名前を入れる）…']], cur.model);
  model.onchange = () => {
    if (model.value !== '__other') return;
    const n = (prompt('モデルの名前（例：claude-opus-5-5）') || '').trim();
    if (!n) { model.value = cur.model || ''; return; }
    model.insertBefore(el('option', { value: n, textContent: n }), model.lastChild);
    model.value = n;
  };
  const effort = mk(EFFORT_OPTS, cur.effort), mode = mk(MODE_OPTS, cur.mode);
  const lbl = (t) => el('span', { className: 'codim', textContent: t });
  const row = el('div', { className: 'corow' }, ...(compact ? [model, effort, mode] : [lbl('モデル'), model, lbl('effort'), effort, lbl('mode'), mode]));
  return { row, selects: [model, effort, mode], get: () => ({ model: model.value === '__other' ? '' : model.value, effort: effort.value, mode: mode.value }) };
}
async function openSessionLaunch(s) {
  const info = await api('session:launchGet', s.id);
  const p = launchPicker(info.session);
  modal([el('h3', { textContent: `起動の設定：${s.name}` }),
    el('p', { textContent: 'このセッションの Claude Code を、どのモデル・effort・mode で起動するかを決めます。「既定のまま」の項目は、部門の既定（🏛 経営 → 部門）を使い、それも無ければ Claude Code の既定を使います。次の起動・再開から効きます。' }),
    info.deptLabel ? el('p', { className: 'codim', textContent: `部門（${info.deptLabel}）の既定：${launchText(info.dept)}` }) : '',
    p.row,
    el('p', { className: 'codim', textContent: `いま効いている設定：${launchText(info.effective)}。mode を plan にすると、計画を立てて、あなたの承認を待ってから動きます（計画は「🏛 経営」で読めます。答えは、端末で選びます）。権限の確認を省く mode は、Hub からは選べません。` }),
    el('div', { className: 'btns' }, el('button', { textContent: 'キャンセル', onclick: closeModal }),
      el('button', { className: 'on', textContent: '保存', onclick: async () => {
        const r = await window.hub.invoke('session:launchSet', s.id, p.get());
        if (!r.ok) return toast(r.error);
        closeModal();
        if (r.value.running && confirm('いますぐ、このセッションを再起動しますか？（会話は、続きから再開されます）')) { await api('session:stop', s.id); setTimeout(() => api('session:start', s.id).catch(() => {}), 2500); }
        else toast('保存しました（次の起動・再開から効きます）');
      } }))]);
}
// 計画の承認待ち：計画の本文を読む。答え（進める・直してもらう）は、端末の選択肢で、人が選ぶ（Hub は、代わりに選ばない）。
function planBox(p, showBiz) {
  return el('div', { className: 'cobox' + (p.invisible || p.truncated ? ' warn' : '') },
    el('div', { className: 'corow' }, showBiz ? el('span', { className: 'cotag', textContent: bizOf(p.businessId).name }) : '', el('b', { textContent: `📝 ${p.name}` }),
      p.dept ? el('span', { className: 'codim', textContent: p.dept }) : '', el('span', { className: 'grow' }),
      el('button', { className: 'on', textContent: '端末を開いて答える', onclick: () => { closeModal(); if (S.ui.view === 'office') openFromOffice(p.id); else api('session:openPane', p.id); } })),
    p.invisible ? el('div', { className: 'costop', textContent: `⚠ 計画の本文に、見えない文字があります（${INV_MARK} の所）。人と AI で、見え方が違うおそれがあります。端末の表示でも確かめてください。` }) : '',
    p.truncated ? el('div', { className: 'costop', textContent: '⚠ 計画が長いので、途中までを出しています。続きは、端末で確かめてください。' }) : '',
    el('pre', { className: 'copre', textContent: p.plan }),
    el('div', { className: 'codim', textContent: '答え（進める・直してもらう）は、端末に出ている選択肢で選んでください。Hub は、代わりに選びません。' }));
}
// 部門ごとの既定（モデル・effort・mode）。社長が部門のセッションを作る・起こすと、この設定で起動する。
function deptLaunchTable(c) {
  const depts = [...(c.hq ? ['hq', 'secretary'] : ['lead']), 'dev', 'qa', 'security', 'marketing'];
  const rows = depts.map((d) => {
    const p = launchPicker((c.deptLaunch || {})[d] || {}, true);
    p.selects.forEach((sel) => sel.addEventListener('change', () => {
      if (sel.value === '__other') return;
      const L = p.get();
      if (sel === p.selects[2] && (L.mode === 'auto' || L.mode === 'acceptEdits') && !confirm(`${deptName(d)}の既定の mode を ${L.mode} にします。この部門のセッションは、${L.mode === 'auto' ? 'AI の判断で、確認を減らして' : 'ファイルの編集を、確認なしで'}動きます。\n\nこの部門は、社長など、ほかの AI からの依頼（Hub が送り主を確かめたもの）でも動きます。効くのは、人が作った・人が部門を付けたセッションだけです（AI が部門を付けたセッションには、plan だけ）。よいですか？`)) { sel.value = ((c.deptLaunch || {})[d] || {}).mode || ''; return; }
      coDo('company:setDeptLaunch', [c.id, d, L], `${deptName(d)}の既定を保存しました（次の起動・再開から効きます）`);
    }));
    return el('tr', {}, el('td', { textContent: deptName(d) }), el('td', {}, p.row));
  });
  return el('table', { className: 'cotable' }, el('tr', {}, el('th', { textContent: '部門' }), el('th', { textContent: 'モデル・effort・mode' })), ...rows);
}

// ---------------------------------------------------------------- ログ
function addLog(e) {
  const box = $('#log');
  const t = new Date(e.t).toTimeString().slice(0, 8);
  box.append(el('div', {}, `${t} `, el('span', { className: 'src', textContent: `[${e.source}] ${e.tool}` }), ` ${e.summary}`));
  box.scrollTop = box.scrollHeight;
}

// ---------------------------------------------------------------- 起動
async function init() {
  apply(await api('state:get'));
  (await api('state:get')).audit.forEach(addLog);
  S.tabs = await api('browser:tabs');
  // 狭い画面では「BuildersLoop Hub」だけを隠し、版の名前（押すと変更点）は残す
  if (S.settings.version) { $('.brand').replaceChildren('◆ ', el('span', { className: 'bn', textContent: 'BuildersLoop Hub ' }), S.settings.version); $('.brand').title = (S.settings.inheritedFrom ? `${S.settings.inheritedFrom} の設定を引き継いで始めた版\n` : '') + '押すと、この版の変更点を見られます'; }
  $('.brand').style.cursor = 'pointer';
  $('.brand').onclick = () => openChangelog().catch(() => {});
  renderSide(); renderPanes(); renderDock();
  refreshOrgFiles();   // 組織のルールのファイルを照らす（違えば、左の一覧に ⚠）
  // お知らせ（版の引き継ぎ・自己紹介や MCP を渡せなかったこと）：長めに出す
  const notice = (m) => { toast(m); clearTimeout(toast._t); toast._t = setTimeout(() => $('#toast').classList.add('hidden'), 12000); };
  if ((S.settings.notices || []).length) notice(S.settings.notices.join('　'));
  // 前回、Hub が正しく終わらなかったとき：止まったセッションの再開を聞く（押すまで起こさない。#225）
  api('session:crashInfo').then((c) => { if (c) openCrash(c, (id) => (S.businesses.find((b) => b.id === id) || {}).name || '', api); }).catch(() => {});
  window.hub.on('ui:notice', notice);
  window.hub.on('ui:orgFiles', applyOrgFiles);
  window.hub.on('pty:data', (id, d, end, gen) => {
    const t = terms.get(id);
    if (!t) return;
    if (t.loading) { t.pending.push([d, end, gen]); return; }
    feed(t, d, end, gen);
  });
  window.hub.on('pty:exit', () => {});
  window.hub.on('session:update', (s) => { const i = S.sessions.findIndex((x) => x.id === s.id); if (i >= 0) S.sessions[i] = s; else S.sessions.push(s); renderSide(); renderPanes(); });
  window.hub.on('ui:update', (ov) => { apply(ov); renderSide(); renderPanes(); renderDock(); refreshSideOrg(); });
  window.hub.on('ui:focus', (id) => {
    focusId = id;
    if (S.ui.view === 'tabs' && !visibleIds().includes(id)) { S.ui.active = id; api('ui:set', { active: id }); }   // 左のリストから開いたものを、前面にする
    renderPanes(); const t = terms.get(id); if (t) t.term.focus();
  });
  window.hub.on('browser:tabs', (tabs) => { S.tabs = tabs; renderDock(); });
  window.hub.on('audit:entry', addLog);
  document.querySelectorAll('[data-cols]').forEach((b) => b.onclick = () => api('ui:set', { cols: Number(b.dataset.cols) }));
  document.querySelectorAll('[data-view]').forEach((b) => b.onclick = () => {
    rememberPrevView(b.dataset.view);
    api('ui:set', { view: b.dataset.view });
  });
  document.querySelectorAll('[data-dock]').forEach((b) => b.onclick = () => api('browser:mode', b.dataset.dock));
  $('#btnMcp').onclick = openMcp;
  $('#btnChatLog').onclick = openChatLog;
  $('#btnLight').onclick = openLight;
  refreshMemory(); setInterval(refreshMemory, 15000);
  $('#btnConn').onclick = openConnManager;
  $('#btnBoard').onclick = openBoard;
  setInterval(refreshBoard, 5000);
  refreshBoard();
  $('#btnCompany').onclick = () => openCompany();
  setInterval(refreshCompanyBadge, 15000);
  refreshCompanyBadge();
  $('#btnLog').onclick = () => { $('#log').classList.toggle('hidden'); fitAll(); };
  // 左の一覧（サイドバー）を、たたむ／開く。この PC の画面だけに覚える。
  const setSide = (hidden) => {
    document.body.classList.toggle('side-hidden', hidden);
    $('#btnSide').title = hidden ? '左の一覧を開く' : '左の一覧をたたむ';
    try { localStorage.setItem('bl-side-hidden', hidden ? '1' : ''); } catch { /* 覚えられなくても動く */ }
    fitAll();
    if (!hidden) refreshSideOrg(true);   // たたんでいたあいだは、組織を取りに行っていない
  };
  let sideHidden = false;
  try { sideHidden = localStorage.getItem('bl-side-hidden') === '1'; } catch { /* 既定は開く */ }
  setSide(sideHidden);
  $('#btnSide').onclick = () => setSide(!document.body.classList.contains('side-hidden'));
  $('#bBack').onclick = () => api('browser:back'); $('#bFwd').onclick = () => api('browser:forward'); $('#bReload').onclick = () => api('browser:reload');
  $('#bNew').onclick = () => api('browser:open', 'about:blank', S.current).then(() => $('#url').focus());
  $('#bMini').onclick = () => api('browser:mode', S.ui.dock === 'mini' ? 'dock' : 'mini');
  $('#url').onkeydown = async (e) => {
    if (e.key !== 'Enter') return;
    let v = $('#url').value.trim();
    if (!v) return;
    if (!/^https?:\/\//i.test(v)) v = /\s/.test(v) || !v.includes('.') ? 'https://www.google.com/search?q=' + encodeURIComponent(v) : 'https://' + v;
    if (!S.tabs.length) await api('browser:open', v, S.current); else await api('browser:navigate', v);
  };
  window.addEventListener('resize', fitAll);
  new ResizeObserver(sendBounds).observe($('#browserHost'));
  async function refreshState() {   // 「出力中」の表示を更新（非表示中・入力中は触らない）
    if (document.hidden) return;
    // 左の一覧の「組織」の並び：同じ間隔で取り直す（見えているときだけ・変わったときだけ描き直す。端末に打っているあいだも、役と指示の印を新しくする）
    refreshSideOrg();
    if (['TEXTAREA', 'INPUT', 'SELECT'].includes(document.activeElement && document.activeElement.tagName)) return;
    if (!$('#modal').classList.contains('hidden')) return;
    const r = await window.hub.invoke('state:get');
    if (r.ok) { apply(r.value); renderSide(); renderPanes(); }
  }
  setInterval(refreshState, 2000);
  document.addEventListener('visibilitychange', () => {
    if (document.hidden) return;
    refreshState();
    refreshBoard();
    refreshMemory();
    refreshCompanyBadge();
  });
  fitAll();
}
init();
