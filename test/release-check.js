// 配る前の確かめ（docs/RELEASING.md）。部品は使わない。ファイルを読むだけで、書かない・外へ出さない。
// 1. exe の中に、利用者のフォルダのパス（\Users\・/Users/）が無いこと。組み立てた PC の利用者名が、exe に入らないように。
//    見つけたときは、数と、利用者名を伏せた前後だけを出す。
// 2. exe の中に、部品の置き場（CARGO_HOME）の実のパスが 0 回で、リポジトリの実のパスが、下の 1 回のほかに無いこと。組み立てたのと同じリポジトリ・同じ環境で動かす。
//    許す 1 回：<リポジトリの実のパス>\hub-rs（tauri が、custom-protocol なしの組み立てで、設定のフォルダの場所を文字で入れる。置き換えは効かない）。
//    UTF-8 で、字がぴったり同じで、前後に字がつながらず（後ろに \ や / が続けば、別のパス）、全部で 1 回のときだけ。/ 区切り・UTF-16・大文字小文字の違いも数え、1 つでもあれば「よくない」。
//    その字に、利用者名・メールの形・手元の禁止語（private/forbidden-words.txt。1 行に 1 語）が入っていれば「よくない」。どの語に当たったかは出さない。
// 3. PDB を渡したときは、PDB が exe と同じ組み立て（GUID・age）で、Hub の本体の関数の名前が入っていること。
// 使い方：node test/release-check.js <exe> [<PDB>]
//   すべて満たせば 0。満たさないものがあれば 1。読めないとき・使い方の誤りは 2（1 行で出す。渡したパスは出さず、エラーの種類だけ）。
'use strict';
const fs = require('fs');
const os = require('os');
const path = require('path');
const { exeId, pdbId, why } = require('./pdb-id.js');
const { cargoHomeOf } = require('./build-release.js');

// 利用者のフォルダの形：UTF-8（1 バイトずつ）と UTF-16LE（2 バイトずつ）の両方。大文字・小文字と、\ と / の向きを区別しない
function findUserPaths(buf) {
  const hits = [];
  const scan = (text, kind) => {
    const re = /[\\/]users[\\/]/gi;
    let m;
    while ((m = re.exec(text))) {
      const after = text.slice(m.index + m[0].length);
      const user = after.match(/^[^\\/\0"'<>|\r\n]*/)[0];
      const rest = after.slice(user.length).match(/^[^\0"'<>|\r\n]{0,48}/)[0];
      hits.push({ kind, at: m.index, sample: `${text.slice(Math.max(0, m.index - 3), m.index)}${m[0]}（利用者）${rest}` });
    }
  };
  scan(buf.toString('latin1'), 'UTF-8');
  for (const start of [0, 1]) scan(buf.subarray(start, buf.length - ((buf.length - start) % 2)).toString('utf16le'), 'UTF-16');
  return hits;
}

// 決まったフォルダのパスが、何回入っているか：UTF-8 と UTF-16LE の両方。大文字・小文字と、\ と / の向き、区切りの重なり（\\）を区別しない
function countPath(buf, dir) {
  const norm = (s) => s.toLowerCase().replace(/[\\/]+/g, '/');
  const count = (text, p) => norm(text).split(norm(p).replace(/\/$/, '')).length - 1;
  let n = count(buf.toString('latin1'), Buffer.from(dir, 'utf8').toString('latin1'));
  for (const start of [0, 1]) n += count(buf.subarray(start, buf.length - ((buf.length - start) % 2)).toString('utf16le'), dir);
  return n;
}

// 調べる形：書いたとおりのパスと、リンクをたどった実のパス（同じなら 1 つ）。フォルダが無ければ、投げる（確かめられないのに「0 回」と言わない）
function pathForms(dir) { return [...new Set([path.resolve(dir), fs.realpathSync.native(dir)].map((x) => x.toLowerCase()))]; }

// 手元の禁止語（公開しないファイル。test/unit.test.js の公開用の検査と同じ読み方）。ファイルが無ければ null
function forbiddenWords(root) {
  let t;
  try { t = fs.readFileSync(path.join(root, 'private', 'forbidden-words.txt'), 'utf8'); } catch (e) { if (e.code === 'ENOENT') return null; throw e; }
  return t.split(/\r?\n/).map((w) => w.trim()).filter((w) => w && !w.startsWith('#'));
}

// リポジトリの実のパスが入っている数（total。形を問わない）と、許す 1 回か（allowed）。
// 前後に字がつながるか：半角の字か、UTF-8 の 2〜3 バイトの字が隣にあるか（文字の並びの隣は、NUL とは限らないので、NUL は条件にしない）
// tainted：許す字に、利用者名・メールの形・禁止語が入っている
function repoMark(buf, root, { user, words }) {
  const text = path.join(fs.realpathSync.native(root), 'hub-rs');
  const total = pathForms(root).reduce((sum, p) => sum + countPath(buf, p), 0);
  const b = Buffer.from(text, 'utf8');
  const at = buf.indexOf(b);
  const before = buf.toString('latin1', Math.max(0, at - 3), Math.max(0, at)); const after = buf.toString('latin1', at + b.length, at + b.length + 3);
  const joined = /(?:[\x20-\x7e]|[\xc2-\xdf][\x80-\xbf]|[\xe0-\xef][\x80-\xbf]{2})$/.test(before) || /^(?:[\x20-\x7e]|[\xc2-\xdf][\x80-\xbf]|[\xe0-\xef][\x80-\xbf]{2})/.test(after);
  const allowed = total === 1 && at >= 0 && !joined;
  const low = text.toLowerCase();
  const tainted = allowed && (/[^\s\\/@]+@[^\s\\/@]+\.[a-z]/i.test(text) || [user, ...(words || [])].some((w) => w && low.includes(w.toLowerCase())));
  return { total, allowed, tainted, ok: total === 0 || (allowed && !tainted) };
}

// Hub の本体の関数の名前（crate の名前で始まるもの）の数。PDB の中の名前は、読める形（buildersloop_hub_v10::hub::Hub::…）で入る
function hubNames(buf) {
  const names = new Set();
  const re = /buildersloop_hub_v\d+::[A-Za-z0-9_:<>]+/g;
  let m;
  const text = buf.toString('latin1');
  while ((m = re.exec(text))) names.add(m[0]);
  return [...names];
}

if (require.main === module) {
  const [exe, pdb] = process.argv.slice(2);
  if (!exe) { console.error('使い方：node test/release-check.js <exe> [<PDB>]'); process.exit(2); }
  let ok = true;
  try {
    const bin = fs.readFileSync(exe);
    const hits = findUserPaths(bin);
    console.log(`exe の中の利用者のフォルダのパス：${hits.length} か所${hits.length ? `（UTF-8 ${hits.filter((h) => h.kind === 'UTF-8').length}・UTF-16 ${hits.filter((h) => h.kind === 'UTF-16').length}）` : ''}`);
    for (const h of hits.slice(0, 5)) console.log(`  例：${h.sample}`);
    if (hits.length) ok = false;
    const homes = pathForms(cargoHomeOf(process.env)).reduce((sum, p) => sum + countPath(bin, p), 0);
    console.log(`exe の中の部品の置き場（CARGO_HOME）の実のパス：${homes} 回`);
    if (homes) ok = false;
    const root = path.resolve(__dirname, '..');
    const words = forbiddenWords(root);
    const repo = repoMark(bin, root, { user: os.userInfo().username, words });
    console.log(`exe の中のリポジトリの実のパス：${repo.total} 回${repo.allowed ? '（tauri が入れる、許した 1 回）' : repo.total ? '（許すのは、tauri が入れる決まった形の 1 回だけ）' : ''}`);
    if (repo.tainted) console.log('  許した 1 回の字に、利用者名・メールの形・禁止語のどれかが入っています。別の場所で組み立ててください');
    if (!words) console.log('  手元の禁止語は、見ていません（private/forbidden-words.txt がありません）');
    if (!repo.ok) ok = false;
    if (pdb) {
      const a = exeId(exe); const b = pdbId(pdb);
      const same = a.guid === b.guid && a.age === b.age;
      console.log(`PDB の番号：${same ? '合う' : '違う'}（exe ${a.guid}・age ${a.age}／PDB ${b.guid}・age ${b.age}）`);
      const names = hubNames(fs.readFileSync(pdb));
      console.log(`PDB の中の Hub の本体の関数の名前：${names.length} 個${names.length ? `（例：${names.slice(0, 3).join('、')}）` : ''}`);
      if (!same || !names.length) ok = false;
    }
  } catch (e) {
    console.error(`読めません：${why(e)}`);
    process.exit(2);
  }
  console.log(ok ? 'よい' : 'よくない');
  process.exit(ok ? 0 : 1);
}
module.exports = { findUserPaths, countPath, pathForms, forbiddenWords, repoMark, hubNames };
