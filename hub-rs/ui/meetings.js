// ---------------------------------------------------------------- 日報・数字・経営会議（V10 の ③）
// 「持ち主が決めること」の印と「▶ 経営会議」は、人の画面だけ（IPC：org:meetingMark・org:meetingStart）。MCP からは付けられない・押せない（不変条件 16）。
// 日報・議題・議事録・決めたこと・持ち主に聞くことは、AI が書いた文：textContent・value だけで入れる（HTML として入れない）。
// 数字は、お金には換算しない（量とモデルだけ）。差し戻し・終えた仕事・止まった時間は、台帳から（指示を受けた人の付け先）。
let mtgPeriod = 'today';
const MTG_STATE = { draft: '下書き', open: '開催中', closed: '閉じた', timeout: '時間切れ', missing: '本文なし', broken: '本文が壊れていた' };
// 印は承認ではない（お金・公開・push などは、いまどおり、経営の承認だけで動く）
const MTG_NOT_APPROVAL = '印は承認ではありません。お金・公開・投稿・デプロイ・リリース・push などは、いまどおり、経営の承認（承認待ちの欄で、あなたが押す承認）だけで動きます。';
const MTG_MARK = { done: '✔ 対応した', skip: '― 見送る' };
const MTG_FIELDS = [['did', 'したこと'], ['results', '結果'], ['blocked', '止まっていること'], ['next', '次にすること'], ['ask', '上に頼みたいこと']];
const fmtTok = (n) => { n = Number(n) || 0; return n >= 1e6 ? `${(n / 1e6).toFixed(1)}M` : n >= 1e3 ? `${(n / 1e3).toFixed(1)}k` : String(n); };
const fmtAt = (ms) => { if (!ms) return '—'; const d = new Date(ms); return `${d.getMonth() + 1}/${d.getDate()} ${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`; };
const fmtMin = (m) => { m = Number(m) || 0; return m >= 60 ? `${Math.floor(m / 60)} 時間 ${m % 60} 分` : `${m} 分`; };
const orNone = (v) => (v === null || v === undefined ? '—' : String(v));
const signed = (n) => { n = Number(n) || 0; return n > 0 ? `+${fmtTok(n)}` : n < 0 ? `−${fmtTok(-n)}` : '±0'; };

function mtgRefresh() { coFocus = 'meetings'; openCompany('all'); }

// 数字の表の 1 行
function metricsRow(kind, g) {
  const t = g.total || {};
  const models = (g.usage || []).map((u) => `${u.model}：${u.replies}`).join('\n');
  const td = (v, cls) => el('td', { className: cls || '', textContent: v, style: 'white-space:nowrap' });
  return el('tr', {},
    td(kind, 'codim'),
    el('td', { style: 'min-width:130px' }, g.label || g.key || '', ...(g.businessName ? [el('span', { className: 'codim', textContent: `｜${g.businessName}` })] : [])),
    td(`${fmtTok(t.input)}／${fmtTok(t.output)}`),
    td(`${fmtTok(t.cacheWrite)}／${fmtTok(t.cacheRead)}`),
    el('td', { textContent: String(t.replies || 0), title: models || '（なし）' }),
    el('td', { className: 'codim', textContent: cutHead(models, 200) || '—', style: 'white-space:pre-line;min-width:190px' }),
    td(fmtMin(g.runMinutes)),
    td(String(g.made || 0)),
    td(String(g.peak || 0)),
    td(orNone(g.returns), g.returns === null ? 'codim' : ''),
    td(orNone(g.done), g.done === null ? 'codim' : ''),
    td(g.stalledMinutes === null || g.stalledMinutes === undefined ? '—' : fmtMin(g.stalledMinutes), g.stalledMinutes === null ? 'codim' : ''),
    td(g.subagents === 'missing' ? '⚠ 数えていない' : g.subagents === 'counted' ? '数えた' : '—', g.subagents === 'missing' ? 'coattn' : 'codim'));
}

function metricsTable(M) {
  const th = (t, title) => el('th', { textContent: t, title: title || '' });
  const rows = [metricsRow('全体', M.all), metricsRow('全社', M.hq),
    ...(M.depts || []).map((g) => metricsRow('部門', g)),
    ...(M.units || []).map((g) => metricsRow('課', g)),
    ...((M.noRole && M.noRole.total && (M.noRole.total.replies || M.noRole.runMinutes)) ? [metricsRow('役なし', M.noRole)] : [])];
  const per = (k, label) => el('button', { className: mtgPeriod === k ? 'on' : '', textContent: label, onclick: () => { mtgPeriod = k; mtgRefresh(); } });
  return el('div', {},
    el('div', { className: 'corow' }, el('b', { textContent: '数字' }), per('today', '今日'), per('7d', '7 日'), per('30d', '30 日'),
      el('span', { className: 'codim', textContent: `${M.from}〜${M.to}` })),
    el('div', { style: 'overflow-x:auto' }, el('table', { className: 'cotable' },
      el('tr', {}, th('区分'), th('名前'), th('入力／出力', 'token（キャッシュを除く）'), th('キャッシュ 書き／読み', 'token'), th('返事'), th('モデル（返事の数）'), th('動いた時間'), th('作った AI'), th('同時の最大'),
        th('差し戻し', '台帳：差し戻された数（指示を受けた人の付け先）'), th('終えた仕事', '台帳：完了・OK・工程の通過の数（指示を受けた人の付け先）'), th('止まった時間', '台帳：止まりの印が付いていた時間'), th('サブエージェント')),
      ...rows)),
    ...(M.warnings || []).map((w) => el('div', { className: 'cobox warn', textContent: w })),
    el('div', { className: 'codim', textContent: M.note || '' }));
}

// 会議の 1 件（AI の文は textContent だけ）
function meetingBox(m) {
  const kids = [el('div', { className: 'corow' },
    el('b', { textContent: `経営会議 #${m.no}` }),
    el('span', { className: m.state === 'open' ? 'coattn' : m.state === 'timeout' ? 'cowarn' : 'codim', textContent: MTG_STATE[m.state] || m.state || '' }),
    el('span', { className: 'codim', textContent: m.openedAt ? `${fmtAt(m.openedAt)}〜${m.closedAt ? fmtAt(m.closedAt) : ''}` : (m.agendaAt ? `議題 ${fmtAt(m.agendaAt)}` : '') }))];
  if (m.missing) { kids.push(el('div', { className: 'codim', textContent: m.note || '' })); return el('div', { className: 'cobox' }, ...kids); }
  if (m.agenda) kids.push(el('div', { className: 'codim', textContent: '議題' }), el('pre', { className: 'copre', textContent: m.agenda }));
  if (m.minutes) kids.push(el('div', { className: 'codim', textContent: '議事録の要点' }), el('pre', { className: 'copre', textContent: m.minutes }));
  if ((m.decisions || []).length) {
    kids.push(el('div', { className: 'codim', textContent: `決めたこと（${m.decisions.length} 件）` }),
      el('ul', {}, ...m.decisions.map((d) => el('li', { textContent: `${d.kind ? `［${d.kind}］` : ''}${d.text}${d.to ? `（相手：${d.to}）` : ''}${d.due ? `（期限：${d.due}）` : ''}` }))));
  }
  const vp = m.vsPrev && m.vsPrev.all;
  if (vp) kids.push(el('div', { className: 'codim', textContent: `前の会議（${m.vsPrev.prevDay || '?'}）の写しとの差：入力 ${signed(vp.input)}・出力 ${signed(vp.output)}・返事 ${signed(vp.replies)}・動いた時間 ${vp.runMinutes >= 0 ? '+' : ''}${vp.runMinutes} 分・作った AI ${vp.made >= 0 ? '+' : ''}${vp.made}${typeof vp.returns === 'number' ? `・差し戻し ${vp.returns >= 0 ? '+' : ''}${vp.returns}・終えた仕事 ${vp.done >= 0 ? '+' : ''}${vp.done}` : ''}` }));
  if ((m.askOwner || []).length) kids.push(el('div', { className: 'codim', textContent: `持ち主に聞くこと（${m.askOwner.length} 件）：上の「持ち主が決めること」で印を付けます` }));
  return el('div', { className: 'cobox' + (m.state === 'open' ? ' warn' : '') }, ...kids);
}

// 「持ち主が決めること」の 1 件（印は、人の画面だけ）。after：印を付けたあと（決裁箱からは、決裁箱に戻る）
function askRow(m, a, after = mtgRefresh) {
  const mark = (v, msg) => async () => {
    const r = await window.hub.invoke('org:meetingMark', m.id, a.idx, v);
    if (!r.ok) return toast(r.error);
    toast(msg);
    after();
  };
  return el('div', { className: 'coitem' + (a.mark ? ' ok' : ' warn') },
    el('div', { className: 'cotext' }, el('span', { className: 'cotag', textContent: `会議 #${m.no}` }), a.text,
      ...(a.mark ? [el('span', { className: 'codim', textContent: `　${MTG_MARK[a.mark] || a.mark}（${fmtAt(a.markedAt)}）` })] : [])),
    el('div', { className: 'coacts' }, ...(a.mark
      ? [el('button', { textContent: '印を外す', onclick: mark('', '印を外しました') })]
      : [el('button', { className: 'on', textContent: '対応した', title: `社長に「対応した」と知らせる印です。${MTG_NOT_APPROVAL}`, onclick: mark('done', '「対応した」にしました（社長は meeting_list で読みます。承認ではありません）') }),
        el('button', { textContent: '見送る', title: `社長に「見送る」と知らせる印です。${MTG_NOT_APPROVAL}`, onclick: mark('skip', '「見送る」にしました（社長は meeting_list で読みます）') })])));
}

function reportBox(r) {
  const lines = MTG_FIELDS.filter(([k]) => r[k]).map(([k, label]) => `■ ${label}\n${r[k]}`).join('\n\n');
  return el('div', { className: 'cobox' },
    el('div', { className: 'corow' }, el('b', { textContent: r.roleLabel || r.role || '' }), el('span', { textContent: r.name || '' }),
      el('span', { className: 'codim', textContent: `${fmtAt(r.at)}（${r.writes} 回目）` })),
    el('pre', { className: 'copre', textContent: lines || '（空）' }));
}

async function coMeetings(ov) {
  const [mr, rr, lr] = await Promise.all([
    window.hub.invoke('org:metrics', mtgPeriod),
    window.hub.invoke('org:reports', { days: 1 }),
    window.hub.invoke('org:meetings', { limit: 10 }),
  ]);
  const kids = [el('p', { textContent: `部門長・課長・課員は、毎日の日報を Hub に出します（Hub が、出した人の役・課を確かめて付けます）。社長は 1 日 1 回、課の日報が出そろったら経営会議を開き、部門長の所見を聞いて決めます。あなたに決めてほしいことは「持ち主が決めること」に出ます。印（対応した・見送る）は、あなただけが付けられます（AI からは付けられません）。${MTG_NOT_APPROVAL}` })];
  const L = lr.ok ? lr.value : { items: [], open: null, askOpen: 0, openAsks: [] };
  // ▶ 経営会議（人が押したときだけ、Hub が書いた開会の指示を社長に渡す）
  const why = ov.globalStop ? '全体を停止しています' : L.open ? `会議 #${L.open.no} が開いています（${fmtAt(L.open.until)} に時間切れ）`
    : L.opensLeftToday === 0 ? `今日は、もう ${L.opensToday} 回開きました（1 日の上限）` : '';
  kids.push(el('div', { className: 'corow' },
    el('button', { className: 'on', textContent: '▶ 経営会議', disabled: !!why, style: why ? 'opacity:.45;cursor:not-allowed' : '',
      title: why || '社長に、Hub が書いた開会の指示を渡します（社長が動いていなければ、再開して渡します）。会議は 1 つだけで、開いたまま 2 時間で、Hub が時間切れとして閉じます。',
      onclick: async (e) => {
        const btn = e.currentTarget;
        btn.disabled = true;
        const r = await window.hub.invoke('org:meetingStart');
        btn.disabled = false;
        if (!r.ok) return toast(r.error);
        toast(r.value.message || '社長に、開会の指示を渡します');
        mtgRefresh();
      } }),
    el('span', { className: why ? 'coattn' : 'codim', textContent: why || '会議の段取り：秘書が議題 → 社長が開く → 部門長が所見 → 社長が決めて閉じる' })));
  // 持ち主が決めること：印の無いものは、会議の数に関わらずすべて（Hub が openAsks で返す）。印を付けたものは、新しい 10 件の会議の分だけ
  const open = (L.openAsks || []).map((x) => ({ m: { id: x.id, no: x.no }, a: { idx: x.idx, text: x.text, mark: '' } }));
  const done = L.items.flatMap((m) => (m.askOwner || []).filter((a) => a.mark).map((a) => ({ m, a })));
  const askOpen = Number(L.askOpen) || 0;
  kids.push(coH(`⚠ 持ち主が決めること（まだ ${askOpen} 件）`));
  if (askOpen > open.length) kids.push(el('div', { className: 'cobox warn', textContent: `ほかに ${askOpen - open.length} 件、本文をいま読めない会議があります（少し待ってから、開き直してください）。` }));
  if (!open.length && !done.length) kids.push(el('div', { className: 'codim', textContent: 'いまは、ありません。' }));
  kids.push(...open.map((x) => askRow(x.m, x.a)), ...done.slice(0, 10).map((x) => askRow(x.m, x.a)));
  // 数字
  kids.push(coH('数字（お金には換算しない）'));
  kids.push(mr.ok ? metricsTable(mr.value) : el('div', { className: 'cobox warn', textContent: mr.error }));
  // 会議の一覧
  kids.push(coH(`経営会議（新しい順に ${L.items.length} 件）`));
  if (!lr.ok) kids.push(el('div', { className: 'cobox warn', textContent: lr.error }));
  else if (!L.items.length) kids.push(el('div', { className: 'codim', textContent: 'まだ開いていません。' }));
  kids.push(...L.items.map(meetingBox));
  // 今日の日報
  const R = rr.ok ? (rr.value.days[0] || { day: '', items: [] }) : { day: '', items: [] };
  kids.push(coH(`今日の日報（${R.day}：${R.items.length} 件）`));
  if (!rr.ok) kids.push(el('div', { className: 'cobox warn', textContent: rr.error }));
  else if (R.error) kids.push(el('div', { className: 'cobox warn', textContent: R.error }));
  else if (!R.items.length) kids.push(el('div', { className: 'codim', textContent: 'まだ出ていません。' }));
  kids.push(...R.items.map(reportBox));
  const title = `📊 日報・数字・経営会議${askOpen ? `（⚠ 持ち主が決めること ${askOpen}）` : ''}${L.open ? '（会議中）' : ''}`;
  const sec = coSection(title, askOpen > 0 || !!L.open || coFocus === 'meetings', ...kids);
  sec.dataset.co = 'meetings';
  return sec;
}
