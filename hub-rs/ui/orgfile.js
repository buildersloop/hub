// ---------------------------------------------------------------- 組織のルールのファイル（事業の作業フォルダ。orgfile.rs）
// 置く・外す・中身が違うときにどうするかを決めるのは、人（この画面）だけ。ファイルの中身とセッションの名前は AI が書けるので、textContent だけで入れる（HTML にしない）。
let orgFiles = { items: [], warn: 0, running: 0 };

const ORG_BACK = 'Hub が書いた 2 つのファイルを、いまの組織のルールで書き直します（ルールのファイルの違う中身は、控えを取ります。Hub が書いていないものは、消しません）';

async function refreshOrgFiles() {
  const r = await window.hub.invoke('settings:orgFiles');
  if (r.ok) applyOrgFiles(r.value);
}
function applyOrgFiles(v) {
  const before = JSON.stringify(orgFiles);
  orgFiles = v || { items: [], warn: 0, running: 0 };
  if (JSON.stringify(orgFiles) !== before) { renderSide(); drawOrgFiles(); }
}

// 違いを見せる箱：Hub が書いていないもの（名前と中身）・.gitignore・ルールの文の順。ルールの文は、消える行を先に、そのあとに全体の差分
function orgFileDiff(v) {
  if (v.why) return [el('div', { className: 'cobox warn' },
    el('div', { textContent: `中身は見られません：${v.why}` }),
    el('div', { className: 'codim', textContent: 'リンクや読めないものは、自分で消すか、ほかの場所へ移してください（Hub は消しません）。そのあとで「Hub の中身に戻す」を押します。' }))];
  const ex = v.extras || [], other = ex.length || v.ignore != null;
  const full = (t) => el('pre', { className: 'ibdiffpre ibfull' }, ...String(t).split('\n').map((s) => el('div', { className: 'dadd', textContent: `+ ${s}` })));
  const head = [
    ...(ex.length ? [el('div', { className: 'cobox warn orgextra' },
      el('b', { textContent: `⚠ Hub のフォルダに、Hub が書いていないものが ${ex.length} つあります（Claude Code は、ここの .md もルールとして読みます）` }),
      ...ex.flatMap((x) => [el('div', { className: 'orgname', textContent: x.name }), x.text == null ? el('div', { className: 'codim', textContent: `中身は見せられません：${x.why}` }) : full(x.text)]),
      el('div', { className: 'codim', textContent: `Hub は、これを消しません。中を見て、自分で消すか、ほかの場所へ移してください。場所：${v.dir}` }))] : []),
    ...(v.ignore != null ? [el('div', { className: 'cobox warn orgextra' },
      el('b', { textContent: '⚠ Hub のフォルダの .gitignore が、Hub が書いたもの（「*」だけ）と違います。「Hub の中身に戻す」で書き直します' }),
      v.ignore ? full(v.ignore) : el('div', { className: 'codim', textContent: '空か、ありません' }))] : []),
  ];
  if (v.missing) return [...head, el('div', { className: 'cobox warn', textContent: 'ルールのファイルが、無くなっています。' })];
  if (other && v.now === v.hub) return [...head, el('div', { className: 'codim', textContent: 'ルールのファイルの文は、Hub の中身と同じです。' })];
  const gone = goneLines(v.hub, v.now), lines = lineDiff(v.hub, v.now);
  return [...head,
    goneBox(gone, 'Hub の中身から消えた行'),
    lines ? el('pre', { className: 'ibdiffpre' }, ...lines.map((l) => el('div', { className: l.t === '+' ? 'dadd' : l.t === '-' ? 'ddel' : 'dsame', textContent: `${l.t} ${l.s}` })))
      : el('pre', { className: 'ibdiffpre ibfull' }, ...String(v.now).split('\n').map((s) => el('div', { className: 'dsame', textContent: s }))),
    el('div', { className: 'codim', textContent: lines ? '緑が足された行、赤が消えた行です（Hub の中身とくらべて）。' : '差分を出せないほど大きいので、いまの中身の全文を出しています。' }),
  ];
}

// 人の起動の前に聞く（shim.js が、起動を止めた答えを受けたときに呼ぶ）。起こしてよければ true
async function orgFileAsk(b) {
  const box = el('div', { id: 'orgask' });
  document.body.append(box);
  window.hub.invoke('browser:visible', false);
  let v = null;
  const load = async () => { const r = await window.hub.invoke('settings:orgFileShow', b.business); v = r.ok ? r.value : { now: '', hub: '', why: r.error, seen: '', pass: false }; };
  await load();
  return new Promise((done) => {
    const end = (go) => {
      box.remove();
      document.removeEventListener('keydown', onKey, true);
      if ($('#modal').classList.contains('hidden')) { window.hub.invoke('browser:visible', true); setTimeout(sendBounds, 30); }
      refreshOrgFiles();
      done(go);
    };
    const onKey = (e) => { if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); end(false); } };
    const draw = (msg) => {
      const no = el('button', { textContent: 'やめる', onclick: () => end(false) });
      const act = (label, title, cls, f) => el('button', { className: cls, textContent: label, title, onclick: async (e) => {
        for (const x of box.querySelectorAll('button')) x.disabled = true;
        const r = await f();
        if (r.ok) return end(true);
        await load();
        draw(r.error);
      } });
      box.replaceChildren(el('div', { className: 'card wide' },
        el('h3', { textContent: `⚠ 「${b.name}」の組織のルールのファイルが、Hub が書いたものと違います` }),
        el('p', { textContent: 'まだ起こしていません。作業フォルダのファイルは、Claude Code とサブエージェントが読みます。違いを見て、どうするかを選んでください。' }),
        ...(msg ? [el('div', { className: 'cobox warn', textContent: msg })] : []),
        el('div', { className: 'orgdiffs' }, ...orgFileDiff(v)),
        ...(v.pass ? [] : [el('div', { className: 'codim', textContent: '中身を見せられないものがあるので、「そのまま起こす」は出していません。' })]),
        el('div', { className: 'btns' }, no,
          ...(v.pass ? [act('そのまま起こす', 'いま見えている中身のまま起こします（1 分だけ効きます。中身が変わったら、もう一度聞きます）。押した時刻と中身の指紋を残します', '', () => window.hub.invoke('settings:orgFileAllow', b.business, v.seen))] : []),
          act('Hub の中身に戻して起こす', ORG_BACK, 'on', () => window.hub.invoke('settings:orgFilePlace', b.business)))));
      no.focus();
    };
    document.addEventListener('keydown', onKey, true);
    draw('');
  });
}

// 左の一覧の上の ⚠：止めているもの（AI の起動を断ったものは、どのセッションかも）
function orgFileAlerts() {
  return orgFiles.items.filter((x) => x.blocks).map((x) => el('div', { className: 'cobox warn orgalert' },
    el('div', { textContent: `⚠ 「${x.name}」の組織のルールのファイルが、Hub が書いたものと違います` }),
    ...(x.refused.length ? [el('div', { className: 'codim', textContent: `AI からの起動を断りました：${x.refused.map((r) => `「${r.name}」`).join('')}` })] : []),
    el('div', { className: 'corow' },
      el('button', { textContent: '中身を見る', onclick: openOrgRules }),
      el('button', { className: 'on', textContent: 'Hub の中身に戻す', title: ORG_BACK, onclick: (e) => orgFileAct(e.target, 'settings:orgFilePlace', x.id, 'Hub の中身に戻しました') }))));
}
async function orgFileAct(btn, ch, id, done) {
  btn.disabled = true;
  const r = await window.hub.invoke(ch, id);
  btn.disabled = false;
  if (!r.ok) { refreshOrgFiles(); return toast(r.error); }
  applyOrgFiles(r.value);
  toast(done);
}

// 「📜 組織のルール」の画面の、事業ごとの一覧
function orgFileSection() {
  const box = el('div', { id: 'orgfiles' });
  setTimeout(() => { drawOrgFiles(); refreshOrgFiles(); }, 0);
  return box;
}
function drawOrgFiles() {
  const box = $('#orgfiles');
  if (!box) return;
  const open = new Set([...box.querySelectorAll('details[open]')].map((d) => d.dataset.id));
  const row = (x) => {
    const on = x.state !== 'none';
    const ask = `「${x.name}」の作業フォルダに、組織のルールのファイルを置きます。\n\n${x.file}\n\n・CLAUDE.md は変えません。ふつうの git add では、git に入りません（Hub だけのフォルダに .gitignore を置きます）。\n・この事業の出し方を確かめてください：作業フォルダを、フォルダごと写す・まとめて出す（zip・コピー・配るものを作る道具など）事業では、.claude の中も一緒に出ます。\n\n置きますか？`;
    const view = el('details', { open: open.has(x.id) }, el('summary', { className: 'codim', textContent: '中身を見る' }));
    view.dataset.id = x.id;
    const fill = async () => {
      if (!view.open) return;
      const r = await window.hub.invoke('settings:orgFileShow', x.id);
      view.replaceChildren(view.firstChild, ...(r.ok ? orgFileDiff(r.value) : [el('div', { className: 'codim', textContent: r.error })]));
    };
    view.ontoggle = fill;
    return el('div', { className: 'cobox' + (x.warn ? ' warn' : '') },
      el('div', { className: 'corow' },
        el('b', { textContent: x.name + (x.archived ? '（片付けた事業）' : '') }),
        el('span', { className: 'grow codim', textContent: (x.warn ? '⚠ ' : '') + x.label }),
        ...(!on || (x.warn && !x.archived) ? [el('button', { className: x.warn ? 'on' : '', textContent: on ? 'Hub の中身に戻す' : '置く…', disabled: !on && !x.file, title: x.file, onclick: (e) => { if (on || confirm(ask)) orgFileAct(e.target, 'settings:orgFilePlace', x.id, on ? 'Hub の中身に戻しました' : '置きました'); } })] : []),
        ...(on ? [el('button', { textContent: '外す', title: 'Hub が書いたファイルを消します（違う中身のときは、控えを取ります。Hub が書いていないものがあれば、断ります）', onclick: (e) => { if (confirm(`「${x.name}」の作業フォルダから、組織のルールのファイルを外します。よいですか？`)) orgFileAct(e.target, 'settings:orgFileRemove', x.id, '外しました'); } })] : [])),
      ...(x.refused.length ? [el('div', { className: 'codim', textContent: `AI からの起動を断りました：${x.refused.map((r) => `「${r.name}」（${fmtTime(r.at)}）`).join('')}` })] : []),
      ...(x.passes.length ? [el('div', { className: 'codim', textContent: `「そのまま起こす」の記録：${x.passes.slice(-3).reverse().map((p) => `${fmtTime(p.at)}（中身の指紋 ${p.seen}）`).join('、')}` })] : []),
      ...(on ? [view] : []));
  };
  box.replaceChildren(
    el('h4', { textContent: '📄 作業フォルダのファイル（サブエージェントと、Hub の外の Claude Code にも届ける）' }),
    el('div', { className: 'codim', textContent: '「置く」を押した事業の作業フォルダの .claude/rules/buildersloop-hub/ に、Hub がこのルールを書きます。サブエージェントにも届きます（組み込みの Explore・Plan などを除く）。保存し直すと、Hub が書いたままのものは書き直します。書き換えられたり、ほかのものが足されたりしたら、勝手には直さず、ここと左の一覧に ⚠ を出し（1 分ごとにも見ます）、その事業のセッションを起こす前に止めます。' }),
    // 全社のルールの控えを、ファイルに書いていないわけ（書けない字があるとき。組織のルールの分は書いている）
    ...(orgFiles.rulesSkip ? [el('div', { className: 'cobox warn', textContent: `⚠ ${orgFiles.rulesSkip}` })] : []),
    ...orgFiles.items.map(row),
    el('div', { className: 'corow', style: 'margin-top:10px' },
      el('span', { className: 'grow codim', textContent: '動いているセッションには、保存しただけでは届きません。' }),
      el('button', { textContent: `動いているセッションに知らせる（${orgFiles.running} 件）`, disabled: !orgFiles.running || !(S.settings.orgRules || '').trim(), title: '保存してあるルールの全文を、入力を受けられるようになったら渡します（停止中の事業を除く）',
        onclick: async (e) => {
          if (!confirm(`動いている Claude Code ${orgFiles.running} 件に、保存してある組織のルールの全文を渡します（それぞれの使用量を少し使います）。よいですか？`)) return;
          e.target.disabled = true;
          const r = await window.hub.invoke('settings:orgRulesNotify');
          e.target.disabled = false;
          toast(r.ok ? `${r.value.sent} 件に知らせます${r.value.busy ? `（ほかの連絡を渡している途中の ${r.value.busy} 件は、あとでもう一度）` : ''}` : r.error);
        } })));
  for (const d of box.querySelectorAll('details[open]')) d.ontoggle();
}
