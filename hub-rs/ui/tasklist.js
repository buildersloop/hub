// ---------------------------------------------------------------- タスクの一覧のファイルの名前（company/BACKLOG.md → company/TASK.md。#497）
// 「タスクの一覧」（TASK.md）と、台帳の指示ごとの「指示書」（tasks/<番号>_TASK.md）は、画面の字でも呼び分ける。
// 名前を変える・戻すのは、人の画面だけ（company:taskRename・company:taskRestore。MCP には無い。不変条件 16）。中身は変えない・消さない。
// Hub は、まず TASK.md、無ければ BACKLOG.md を読む。両方あるときは、どちらを残すかを持ち主が決める（Hub は消さない・まとめない）。
// ファイルの中身は AI が書いた文なので、textContent だけで入れる（innerHTML は使わない）。

// 名前の行：前の名前なら「TASK.md に変える」、新しい名前なら「BACKLOG.md に戻す」。git に入っている company/ は、ボタンを出さない
// f：company:taskFiles の返事。done：変えたあとに、画面を開き直す所
function taskNameRow(f, done) {
  const old = f.file === 'BACKLOG.md';
  if (!f.file || f.both) return [];
  if (f.git !== false) {
    if (!old) return [];
    return [el('div', { className: 'codim', textContent: f.git ? 'タスクの一覧は、前の名前（BACKLOG.md）のままです。この事業の company/ は git に入っているので、Hub は触りません。この事業の課が、PR で「git mv company/BACKLOG.md company/TASK.md」をします（Hub は、どちらの名前でも読めます）。'
      : `タスクの一覧は、前の名前（BACKLOG.md）のままです。${f.gitWhy || 'git に入っていないことを確かめられません'}。Hub は名前を変えません（どちらの名前でも読めます）。` })];
  }
  const ask = old
    ? `「${f.name}」のタスクの一覧の名前を、BACKLOG.md から TASK.md に変えます（中身は変えません）。\n\n先に、組織のルールと、この事業の CLAUDE.md の「BACKLOG.md」の字を「TASK.md」に直しましたか？ 直していないと、AI が BACKLOG.md を作り直して、2 つになることがあります。\n\nよいですか？`
    : `「${f.name}」のタスクの一覧の名前を、TASK.md から BACKLOG.md に戻します（中身は変えません）。\n\nV10.2 までの Hub は BACKLOG.md だけを読みます。前の版に戻すときに使います。\n\nよいですか？`;
  const btn = el('button', { className: old ? 'on' : '', textContent: old ? 'TASK.md に名前を変える…' : 'BACKLOG.md に戻す…', title: '同じフォルダの中で、名前だけを変えます（中身は変えません・上書きしません）',
    onclick: async () => {
      if (!confirm(ask)) return;
      btn.disabled = true;
      const r = await window.hub.invoke(old ? 'company:taskRename' : 'company:taskRestore', f.id);
      btn.disabled = false;
      if (!r.ok) return toast(r.error);
      toast(`「${f.name}」のタスクの一覧を、${r.value.to} にしました`);
      done();
    } });
  return [el('div', { className: 'corow' }, el('span', { className: 'codim', textContent: old ? 'タスクの一覧は、前の名前（BACKLOG.md）のままです。' : 'ファイル：company/TASK.md' }), btn)];
}

// 両方あるとき：どちらを読んでいるかと、中身の差（BACKLOG.md にだけある行を先に）
function taskBothBox(f) {
  const box = el('div', { className: 'cobox warn' },
    el('div', { className: 'corow' }, el('b', { textContent: `⚠ ${f.name}：BACKLOG.md と TASK.md の両方があります` }), el('span', { className: 'grow' }),
      el('button', { textContent: 'フォルダを開く', onclick: () => api('company:openDir', f.id) })),
    el('div', { className: 'codim', textContent: 'Hub と AI が読んでいるのは TASK.md だけです。どちらを残すかを決めて、要る行を残すほうへ移してから、もう片方をフォルダから片付けてください（Hub は、消したり、まとめたりしません）。2 つあるあいだは、名前を変える・戻すは使えません。' }));
  box.dataset.taskboth = f.id;
  if (f.readError) {
    box.append(el('div', { className: 'costop', textContent: `中身を比べられません：${f.readError}` }));
    return box;
  }
  const lines = lineDiff(f.old, f.task);
  box.append(goneBox(goneLines(f.old, f.task), 'BACKLOG.md にだけある行'),
    lines ? el('details', {}, el('summary', { className: 'codim', textContent: `中身の差：TASK.md にだけある行 ${lines.filter((l) => l.t === '+').length}（緑）・BACKLOG.md にだけある行 ${lines.filter((l) => l.t === '-').length}（赤）` }),
      el('pre', { className: 'ibdiffpre' }, ...lines.map((l) => el('div', { className: l.t === '+' ? 'dadd' : l.t === '-' ? 'ddel' : 'dsame', textContent: `${l.t} ${l.s}` }))))
      : el('div', { className: 'codim', textContent: '行が多いため、差分は出せません（フォルダを開いて、2 つのファイルを比べてください）。' }));
  return box;
}

// 事業の画面の「タスクの一覧」の節に足す分
async function taskListInfo(id) {
  const r = await window.hub.invoke('company:taskFiles', id);
  if (!r.ok) return [el('div', { className: 'costop', textContent: `タスクの一覧のファイルのようすを読めませんでした：${r.error}` })];
  return r.value.both ? [taskBothBox(r.value)] : taskNameRow(r.value, () => openCompany(id));
}

// 事業のタブ：前の名前のままの事業を、1 か所に並べる（1 つずつ押す）
async function taskRenameList(live) {
  const olds = live.filter((b) => b.taskFile === 'BACKLOG.md');
  if (!olds.length) return [];
  const rs = await Promise.all(olds.map((b) => window.hub.invoke('company:taskFiles', b.id)));
  return [coH(`タスクの一覧の名前（BACKLOG.md → TASK.md）：前の名前のままの事業 ${olds.length}`),
    el('div', { className: 'codim', textContent: 'V10.3 から、タスクの一覧は TASK.md です。前の名前のままでも、そのまま読み書きできます。変える前に、組織のルールと、その事業の CLAUDE.md の字を直してください。' }),
    ...olds.map((b, i) => el('div', { className: 'coitem' }, el('div', { className: 'cotext' }, el('b', { textContent: b.name }),
      ...(rs[i].ok ? taskNameRow(rs[i].value, () => { coFocus = 'biz'; openCompany('all'); }) : [el('div', { className: 'costop', textContent: rs[i].error })]))))];
}

// 決裁箱：一覧が 2 つある事業
async function taskBothInbox(live) {
  const both = live.filter((b) => b.taskBoth);
  const rs = await Promise.all(both.map((b) => window.hub.invoke('company:taskFiles', b.id)));
  return { count: both.length, kids: both.length ? both.map((b, i) => (rs[i].ok ? taskBothBox(rs[i].value) : ibErr(`「${b.name}」のタスクの一覧`, rs[i].error))) : [ibNone()] };
}
