// 前回、Hub が正しく終わらなかったとき（#225）：止まったセッションの再開を、人に聞く。
// 押すまで、どのセッションも起こさない（自動では起こさない。MCP の道具は無い。IPC は人の画面だけ）。
// 課長・課員は、既定では選ばない（起こすのは、持ち主が選んだときだけ）。停止中の事業のセッションは、停止中と出し、既定では選ばない（行ごとに選んだときだけ）。
// 行は 1 セッションずつ（あとで、行ごとに「どの会話の記録で再開するか」を足せる形。#215）。
'use strict';

const CRASH_ORG = ['chief', 'member'];
const CRASH_ROLE = { president: '社長', secretary: '秘書', head: '部門長', chief: '課長', member: '課員' };
// 課長・課員か（既定では選ばない）
function crashIsOrg(r) { return CRASH_ORG.includes(r.org); }
// 既定で選ぶもの：課長・課員のほか（withOrg なら、課長・課員も）。停止中の事業のものは、どちらでも選ばない
function crashPicks(rows, withOrg) { return rows.filter((r) => !r.stopped && (withOrg || !crashIsOrg(r))).map((r) => r.id); }
// 止まった時刻：最後に印を書いた時刻から、書き直す間のうち
function crashWhen(info) {
  if (!info.at) return '時刻は分かりません';
  const f = (ms) => new Date(ms).toLocaleString('ja-JP', { month: 'numeric', day: 'numeric', hour: '2-digit', minute: '2-digit' });
  return `${f(info.at)}〜${f(info.at + (info.beatSec || 30) * 1000)} ごろ`;
}
function crashHead(info) {
  return `前回、Hub が正しく終わりませんでした（止まったのは ${crashWhen(info)}）。そのとき動いていたセッション ${info.rows.length} 件が、止まっています。まとめて再開しますか？`;
}
function crashResultText(res) {
  const ok = res.results.filter((x) => x.ok).length;
  const ng = res.results.filter((x) => !x.ok);
  return ng.length ? `${ok} 件を再開しました。再開できなかったもの ${ng.length} 件：${ng.map((x) => x.error).join('／')}` : `${ok} 件を再開しました。`;
}
// bizName：事業の名前（画面の S から）。call：IPC（試験では差し替える）
function openCrash(info, bizName, call) {
  const rows = info.rows;
  const boxes = new Map();
  const nOrg = rows.filter((r) => crashIsOrg(r) && !r.stopped).length;
  const nStopped = rows.filter((r) => r.stopped).length;
  const picked = new Set(crashPicks(rows, false));
  const go = el('button', { className: 'on' });
  const sync = () => {
    const n = rows.filter((r) => boxes.get(r.id).checked).length;
    go.textContent = `▶ 選んだ ${n} 件を再開`;
    go.disabled = n === 0;
  };
  const list = el('div', { className: 'crash-list' }, ...rows.map((r) => {
    const b = el('input', { type: 'checkbox', checked: picked.has(r.id), onchange: sync });
    boxes.set(r.id, b);
    const sub = [CRASH_ROLE[r.org] || '', bizName(r.businessId), r.stopped ? '⏸ 停止中' : ''].filter(Boolean).join('・');
    return el('label', { className: 'crash-row' }, b, el('span', { textContent: ` ${r.name}` }), el('span', { className: 'codim', textContent: sub ? `　${sub}` : '' }));
  }));
  const withOrg = el('input', { type: 'checkbox', checked: false });
  withOrg.onchange = () => { for (const r of rows) if (crashIsOrg(r) && !r.stopped) boxes.get(r.id).checked = withOrg.checked; sync(); };
  go.onclick = async () => {
    const ids = rows.filter((r) => boxes.get(r.id).checked).map((r) => r.id);
    if (!ids.length) return;
    go.disabled = true;
    try {
      const res = await call('session:crashResume', ids);
      toast(crashResultText(res));
      if (res.info) openCrash(res.info, bizName, call); else closeModal();
    } catch { go.disabled = false; }
  };
  const later = el('button', { textContent: 'あとで（いまは再開しない）', onclick: async () => { try { await call('session:crashDismiss'); } finally { closeModal(); } } });
  modal([
    el('h3', { textContent: '⚠ 前回、Hub が正しく終わりませんでした' }),
    el('p', { textContent: crashHead(info) }),
    nOrg ? el('label', { className: 'crash-org' }, withOrg, el('span', { textContent: ` 課長・課員も再開する（${nOrg} 件。既定では再開しません）` })) : '',
    list,
    nStopped ? el('p', { className: 'codim', textContent: `⏸ 停止中の事業のセッションが ${nStopped} 件あります。既定では選びません（再開するときは、行ごとに選びます）。` }) : '',
    el('p', { className: 'codim', textContent: '押すまで、どのセッションも起こしません。あとで再開するときは、それぞれの区画の「▶ 続きから再開」から。' }),
    el('div', { className: 'btns' }, later, go),
  ]);
  sync();
}
