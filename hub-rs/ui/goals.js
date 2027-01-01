// ---------------------------------------------------------------- 事業ごとの方針（各事業の GOALS.md を、全社の GOALS.md の節に。#498）
// まとめる・戻す・下書きを見るのは、人の画面だけ（company:goalsMerge・company:goalsRestore・company:goalsDraft。MCP には無い。不変条件 16）。
// 下書きには、AI が書いたかもしれない事業の目標が入る。textContent・value だけで入れ、いまの全社の目標との差を見てから保存する。
let gmState = null;   // 下書き（画面を描き直しても残す）：{ d: company:goalsDraft の返事, text: 直した文 }
const GM_STATE = { none: '目標のファイルなし → 空の節', template: 'ひな形のまま → 空の節', verified: '確かめずみ → 中身を節に', unverified: '⚠ 未確認 → 中身を節に（未確認の印つき）' };

// 目標が画面の外で変わった事業（まとめた事業は、全社の事業の分だけで数える）
const goalsChanged = (b) => b.goalsVerified === false && b.goalsSource !== 'hq-section';

const goalsUnusedText = '事業の GOALS.md がありますが、使っていません（この事業の方針は、全社の目標の節を使います）。だれかが作り直したか、git に入っているため Hub が残したものです。要る行があれば全社の目標へ移してから、片付けてください。';
// 事業のタブ：使っていない GOALS.md のある事業
function goalsUnusedList(live) {
  const l = live.filter((b) => b.goalsUnused);
  return l.length ? [coH('⚠ 使っていない GOALS.md がある事業'), ...l.map((b) => el('div', { className: 'coitem warn' }, el('div', { className: 'cotext', textContent: `${b.name}：${goalsUnusedText}` }),
    el('div', { className: 'coacts' }, el('button', { textContent: '見る', onclick: () => openCompany(b.id) }))))] : [];
}

// 戻す（ids が null なら、まとめた事業の全部）
async function goalsRestore(ids, what) {
  if (!confirm(`${what}の目標を、事業の GOALS.md に戻します（ファイルの名前を戻します。中身は変えません）。\n\n全社の目標の節は残りますが、戻した事業には使いません。よいですか？`)) return;
  const v = await coDo('company:goalsRestore', [ids], '', coScope);
  if (!v) return;
  const bad = v.restored.filter((x) => !x.ok), note = v.restored.filter((x) => x.ok && x.note);
  toast(`戻しました（${v.restored.length - bad.length} 件）`);
  if (bad.length || note.length) alert([...bad.map((x) => `戻せませんでした（${x.id}）：${x.error}`), ...note.map((x) => `${x.id}：${x.note}`)].join('\n\n'));
}

// まとめた事業の画面：全社の目標の節（読むだけ）
function goalsPolicySec(c) {
  return coSection(`${c.goalsNote || c.goalsUnused ? '⚠ ' : ''}この事業の方針（全社の GOALS.md の「事業ごとの方針」の節）`, true,
    c.goalsNote ? el('div', { className: 'costop', textContent: `⚠ ${c.goalsNote}` }) : '',
    c.goalsUnused ? el('div', { className: 'costop', textContent: `⚠ ${goalsUnusedText}` }) : '',
    c.goals ? el('pre', { className: 'copre', textContent: c.goals }) : el('div', { className: 'codim', textContent: '（節がありません）' }),
    el('div', { className: 'corow' }, el('span', { className: 'codim', textContent: '直すのは、全社の目標の画面で。' }),
      c.hqInfo ? el('button', { textContent: '全社の目標を開く', onclick: () => openCompany(c.hqInfo.business) }) : '',
      el('button', { textContent: '事業の GOALS に戻す…', onclick: () => goalsRestore([c.id], `「${c.name}」`) })));
}

// 全社の事業の画面：まとめる・戻す
async function goalsMergeSec(c) {
  const box = el('div', {});
  const sec = coSection('事業ごとの方針にまとめる（各事業の GOALS.md → 全社の目標の節）', !!gmState, box);
  sec.dataset.co = 'goalsmerge';
  const load = async (ids) => {
    const r = await window.hub.invoke('company:goalsDraft', ids);
    if (!r.ok) { toast(r.error); return null; }
    return r.value;
  };
  const first = gmState ? gmState.d : await load(null);
  const draw = (d) => box.replaceChildren(...goalsMergeKids(d, load, draw));
  if (first) draw(first); else box.append(el('div', { className: 'costop', textContent: '事業の目標のようすを読めませんでした（「更新」で読み直します）' }));
  return sec;
}
function goalsMergeKids(d, load, draw) {
  const kids = [];
  if (d.merged.length) {
    kids.push(el('div', { className: 'corow' }, el('b', { textContent: `まとめた事業（${d.merged.length}）` }), el('span', { className: 'grow' }), el('button', { textContent: '全部を戻す…', onclick: () => goalsRestore(null, 'まとめた事業の全部') })),
      ...d.merged.map((m) => el('div', { className: 'coitem' + (m.unused ? ' warn' : '') }, el('div', { className: 'cotext' }, el('div', { textContent: `${m.name}（${m.id}）` }),
        el('div', { className: 'codim', textContent: `${fmtAt(m.at)}　${m.file ? `控え：company/${m.file}` : 'ファイルの名前は変えていない'}${m.unused ? '　⚠ 使っていない GOALS.md がある' : ''}` })),
      el('div', { className: 'coacts' }, el('button', { textContent: '戻す…', onclick: () => goalsRestore([m.id], `「${m.name}」`) })))));
  }
  if (!d.items.length) return [...kids, el('div', { className: 'codim', textContent: 'まとめていない事業は、ありません。' })];
  const checks = d.items.map((x) => ({ x, cb: el('input', { type: 'checkbox', checked: !!x.picked, disabled: !!x.error || !!gmState }) }));
  kids.push(el('div', { className: 'codim', textContent: '選んだ事業の目標を、全社の目標の「事業ごとの方針」の節にします。まとめたあとは、持ち主が確かめた全社の目標の節だけを、その事業のセッションに渡します。先に、組織のルールと事業の CLAUDE.md に、事業の GOALS.md を指す字があれば、直してください。' }),
    ...checks.map(({ x, cb }) => el('div', { className: 'coitem' }, el('label', { className: 'cocheck' }, cb, `${x.name}（${x.id}）`),
      el('div', { className: 'cotext' }, x.error ? el('div', { className: 'costop', textContent: `読めません：${x.error}` }) : el('div', { className: 'codim', textContent: GM_STATE[x.state] || x.state }),
        ...(x.keep ? [el('div', { className: 'codim', textContent: `GOALS.md の名前は変えません：${x.keep}` })] : []),
        ...(x.long ? [el('div', { className: 'costop', textContent: '⚠ 3000 字を超えています。超えた分は、セッションに渡りません（下書きで短くしてください）' })] : [])))));
  if (!gmState) {
    kids.push(el('div', { className: 'corow' }, el('button', { className: 'on', textContent: '下書きを作る', onclick: async () => {
      const ids = checks.filter((k) => k.cb.checked).map((k) => k.x.id);
      if (!ids.length) return toast('まとめる事業を選んでください');
      const v = await load(ids);
      if (!v) return;
      gmState = { d: v, text: v.text };
      draw(v);
    } }), el('span', { className: 'codim', textContent: 'まだ何も変わりません。次に、いまの全社の目標との差が出ます。' })));
    return kids;
  }
  // 下書き：いまの全社の目標との差（直すたびに出し直す）と、直せる文
  const ta = el('textarea', { className: 'cogoals', value: gmState.text, spellcheck: false });
  const diff = el('div', {});
  const redraw = () => {
    const lines = lineDiff(d.baseShow, ta.value);
    diff.replaceChildren(goneBox(goneLines(d.baseShow, ta.value), 'いまの全社の目標から消える行'),
      lines ? el('pre', { className: 'ibdiffpre' }, ...lines.map((l) => el('div', { className: l.t === '+' ? 'dadd' : l.t === '-' ? 'ddel' : 'dsame', textContent: `${l.t} ${l.s}` })))
        : el('div', { className: 'codim', textContent: '行が多いため、差分は出せません（下の文を、全部読んでください）。' }));
  };
  ta.oninput = () => { gmState.text = ta.value; };
  ta.onchange = redraw;
  redraw();
  const names = d.items.filter((x) => x.picked).map((x) => x.name);
  const save = el('button', { className: 'on', textContent: '保存してまとめる…', onclick: async () => {
    if (!confirm(`次の ${names.length} 事業の目標を、全社の目標にまとめます。\n${names.join('・')}\n\n下の文が、あなたが確かめた全社の目標になります。事業の GOALS.md は消さず、名前を変えて残します。よいですか？`)) return;
    save.disabled = true;
    const r = await window.hub.invoke('company:goalsMerge', ta.value, d.base, d.items.filter((x) => x.picked).map((x) => ({ id: x.id, sha: x.sha })));
    save.disabled = false;
    if (!r.ok) return toast(r.error);
    gmState = null;
    toast(`${r.value.merged.length} 事業の目標を、まとめました`);
    const note = r.value.merged.filter((x) => x.note);
    if (note.length) alert(`次の事業は、GOALS.md の名前を変えていません（使わないので、そのままでも動きます）。\n\n${note.map((x) => `${x.name}：${x.note}`).join('\n')}`);
    refreshCompanyBadge();
    openCompany(coScope);
  } });
  kids.push(el('div', { className: 'cosub', textContent: `下書き（${names.length} 事業）：いまの全社の目標との差` }),
    d.verified === true ? '' : el('div', { className: 'costop', textContent: d.base ? '⚠ いまの全社の目標は、あなたが画面で確かめた版ではありません。差だけでなく、下の文を全部読んでから保存してください（保存すると、全部が「確かめた目標」になります）。' : '全社の目標（GOALS.md）がまだ無いので、ひな形から作っています。' }),
    d.invisible ? el('div', { className: 'costop', textContent: '⚠ いまの全社の目標に、見えない文字があります（保存すると、除きます）。' }) : '',
    d.over ? el('div', { className: 'costop', textContent: '⚠ 全社の目標の長さの上限を超えています。短くしないと、保存できません。' }) : '',
    diff, el('div', { className: 'cosub', textContent: '保存する文（直せます。直すと、上の差も変わります）' }), ta,
    el('div', { className: 'corow' }, save, el('button', { textContent: '下書きをやめる', onclick: async () => { gmState = null; const v = await load(null); if (v) draw(v); } })));
  return kids.filter((k) => k !== '');
}
