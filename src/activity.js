// 共同作業の可視化：各セッション（Claude Code）の会話の記録（.jsonl）から、「いま何をしているか」を自動で読み取り、
// 同じ場所を触っているセッションを検出する。セッション側の協力は、要らない（協力があれば、work_claim の宣言も使う）。
const fs = require('fs');

const EDIT_TOOLS = new Set(['Edit', 'Write', 'MultiEdit', 'NotebookEdit']);
// コマンドを動かす道具。Windows の Claude Code は、Bash のほかに PowerShell の道具も使う（有効なときは、こちらが主なシェル）。どちらも input.command に入る。
const SHELL_TOOLS = new Set(['Bash', 'PowerShell']);
const norm = (p) => String(p || '').replace(/\\/g, '/').replace(/\/+$/g, '').toLowerCase();
const dirOf = (p) => { const n = norm(p); const i = n.lastIndexOf('/'); return i > 0 ? n.slice(0, i) : n; };

function readTail(file, bytes = 700 * 1024) {
  const st = fs.statSync(file);
  const start = Math.max(0, st.size - bytes);
  const fd = fs.openSync(file, 'r');
  try {
    const buf = Buffer.alloc(st.size - start);
    fs.readSync(fd, buf, 0, buf.length, start);
    let s = buf.toString('utf8');
    if (start > 0) s = s.slice(s.indexOf('\n') + 1);   // 途中から始まる最初の行は捨てる
    return s;
  } finally { fs.closeSync(fd); }
}

const textOf = (content) => {
  if (typeof content === 'string') return content;
  if (!Array.isArray(content)) return '';
  return content.filter((c) => c && c.type === 'text').map((c) => c.text).join('\n');
};
// 会話の要約（/compact・自動の要約）：Claude Code は、要約の文を type:'user' の行として書く。Claude が書いた文なので、人の発言として扱わない。
// isVisibleInTranscriptOnly は、要約のほかの行にも付くことがあるため、人の発言から外すだけにし、「要約されました」の知らせは isCompactSummary の行だけで出す。
const isCompactSummary = (o) => !!o.isCompactSummary;
const isNotHuman = (o) => !!(o.isSidechain || o.isMeta || o.isCompactSummary || o.isVisibleInTranscriptOnly);
// 人が打った発言か（サブエージェント・要約・内部の行・<タグ> で始まる行は除く）
const humanText = (o) => {
  if (o.type !== 'user' || isNotHuman(o)) return '';
  const t = textOf((o.message || {}).content).trim();
  return t && !t.startsWith('<') ? t : '';
};

// 会話の記録から、最近の活動を取り出す
function readActivity(file, { sinceMs = 6 * 3600 * 1000 } = {}) {
  const out = { exists: false, edited: [], read: [], commands: [], lastUserPrompt: '', lastAssistantText: '', lastAt: 0, tools: 0 };
  if (!file || !fs.existsSync(file)) return out;
  out.exists = true;
  const now = Date.now();
  const edited = new Map(), read = new Map();
  for (const line of readTail(file).split('\n')) {
    if (!line.trim()) continue;
    let o;
    try { o = JSON.parse(line); } catch { continue; }
    const at = Date.parse(o.timestamp) || 0;
    if (at) out.lastAt = Math.max(out.lastAt, at);
    const msg = o.message || {};
    if (o.type === 'user') {
      const t = humanText(o);
      if (t) out.lastUserPrompt = cutHead(t, 400);
    } else if (o.type === 'assistant') {
      const t = textOf(msg.content).trim();
      if (t) out.lastAssistantText = cutHead(t, 600);
      for (const it of Array.isArray(msg.content) ? msg.content : []) {
        if (!it || it.type !== 'tool_use') continue;
        out.tools++;
        const inp = it.input || {};
        const f = inp.file_path || inp.notebook_path;
        if (EDIT_TOOLS.has(it.name) && f) edited.set(norm(f), { path: String(f), at });
        else if (it.name === 'Read' && f) read.set(norm(f), { path: String(f), at });
        else if (SHELL_TOOLS.has(it.name) && inp.command) out.commands.push({ command: cutHead(String(inp.command), 160), at });
      }
    }
  }
  const isRecent = (x) => !x.at || now - x.at < sinceMs;   // 時刻の無い行は、残す
  const recent = (m) => [...m.values()].filter(isRecent).sort((a, b) => b.at - a.at);
  out.edited = recent(edited).slice(0, 30);
  out.read = recent(read).slice(0, 10);
  // コマンドも、編集・読んだファイルと同じく、最近のものだけ（昨日の会話を再開したとき、昨日のコマンドを「実行：」に出さない）。並びは、記録の順の新しい順。
  out.commands = out.commands.filter(isRecent).slice(-6).reverse();
  return out;
}

// 見出しの時刻（hh:mm）。記録の時刻が無い・壊れている行（Claude Code 2.1.330 で、こうした行の再開の不具合が直った）は、
// "Invalid Date" の切れ端（[Inval]）や空の [] を出さず、時刻が分からないことを --:-- で示す。
const timeOf = (ts) => {
  const d = typeof ts === 'string' || typeof ts === 'number' ? new Date(ts) : null;
  return d && !Number.isNaN(d.getTime()) ? d.toTimeString().slice(0, 5) : '--:--';
};

// 直近の会話（人と Claude の発言）を、読みやすく取り出す（画面の再描画に影響されない）
function readConversation(file, maxChars = 6000) {
  if (!file || !fs.existsSync(file)) return '';
  const lines = [];
  const NOTE = '（ここで、会話が要約されました。要約の文は、人の発言ではないため省きます）';
  let lastNote = -1;   // 直前に出した知らせの位置（要約の行が続けて来ても、知らせは 1 行にする）
  for (const line of readTail(file, 500 * 1024).split('\n')) {
    if (!line.trim()) continue;
    let o;
    try { o = JSON.parse(line); } catch { continue; }
    const msg = o.message || {};
    const hhmm = timeOf(o.timestamp);
    if (o.type === 'user' && !o.isSidechain && isCompactSummary(o)) {
      if (lastNote < 0 || lastNote !== lines.length - 1) { lines.push(`[${hhmm}] ${NOTE}`); lastNote = lines.length - 1; }
    } else if (o.type === 'user') {
      const t = humanText(o);
      if (t) lines.push(`[${hhmm}] 人：${t}`);
    } else if (o.type === 'assistant') {
      const t = textOf(msg.content).trim();
      const tools = (Array.isArray(msg.content) ? msg.content : []).filter((c) => c && c.type === 'tool_use').map((c) => c.name);
      if (t) lines.push(`[${hhmm}] Claude：${t}`);
      if (tools.length) lines.push(`[${hhmm}]   （ツール：${tools.join('、')}）`);
    }
  }
  return fitLines(lines, maxChars);
}

// 発言（lines の 1 件）の単位で、末尾から収まるだけ残す。途中で切ると、先頭の発言の見出し（人／Claude）が消え、誰の発言か分からなくなるため。
const MORE = '（これより前の会話は省きました）';
const cutHead = (s, n) => { let t = s.slice(0, Math.max(0, n)); if (/[\uD800-\uDBFF]$/.test(t)) t = t.slice(0, -1); return t; };   // 絵文字の途中で切らない
function fitLines(lines, maxChars) {
  const all = lines.join('\n');
  if (all.length <= maxChars) return all;
  const kept = [];
  let len = MORE.length;
  for (let i = lines.length - 1; i >= 0 && len + 1 + lines[i].length <= maxChars; i--) { kept.unshift(lines[i]); len += 1 + lines[i].length; }
  if (kept.length) return [MORE, ...kept].join('\n');
  // 最後の 1 件だけで長すぎる：見出しが残るよう、その発言の先頭から出す
  const last = lines[lines.length - 1];
  const head = lines.length > 1 ? MORE + '\n' : '';
  return head.length + 1 < maxChars ? head + cutHead(last, maxChars - head.length - 1) + '…' : cutHead(last, maxChars - 1) + '…';
}

// 競合の検出：同じファイル（file）／同じフォルダ（area）を、別のセッションが最近、編集している。宣言（claim）の重なりも。
function findConflicts(items, { windowMs = 60 * 60 * 1000, now = Date.now() } = {}) {
  // items: [{ id, name, edited:[{path,at}], claims:[{areas:[...]}] }]
  const conflicts = [];
  for (let i = 0; i < items.length; i++) {
    for (let j = i + 1; j < items.length; j++) {
      const A = items[i], B = items[j];
      const ea = A.edited.filter((e) => !e.at || now - e.at < windowMs), eb = B.edited.filter((e) => !e.at || now - e.at < windowMs);
      const sameFiles = ea.filter((x) => eb.some((y) => norm(x.path) === norm(y.path))).map((x) => x.path);
      if (sameFiles.length) conflicts.push({ kind: 'file', a: { id: A.id, name: A.name }, b: { id: B.id, name: B.name }, paths: sameFiles });
      const dirsA = new Set(ea.map((x) => dirOf(x.path))), sameDirs = [...new Set(eb.map((y) => dirOf(y.path)).filter((d) => dirsA.has(d)))];
      const fileDirs = new Set(sameFiles.map(dirOf));
      const onlyDirs = sameDirs.filter((d) => !fileDirs.has(d));
      if (onlyDirs.length) conflicts.push({ kind: 'area', a: { id: A.id, name: A.name }, b: { id: B.id, name: B.name }, paths: onlyDirs });
      const ca = (A.claims || []).flatMap((c) => c.areas), cb = (B.claims || []).flatMap((c) => c.areas);
      const hit = ca.filter((x) => cb.some((y) => overlaps(x, y)));
      if (hit.length) conflicts.push({ kind: 'claim', a: { id: A.id, name: A.name }, b: { id: B.id, name: B.name }, paths: hit });
    }
  }
  return conflicts;
}
// 2 つの領域（ファイル／フォルダ）が重なるか（一方が他方の中にある）
function overlaps(a, b) {
  const x = norm(a), y = norm(b);
  return x === y || x.startsWith(y + '/') || y.startsWith(x + '/');
}

module.exports = { readActivity, readConversation, findConflicts, overlaps, norm, dirOf, cutHead };
