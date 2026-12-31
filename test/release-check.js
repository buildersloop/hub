// 配る前の確かめ（docs/RELEASING.md）。部品は使わない。ファイルを読むだけで、書かない・外へ出さない。
// 1. exe の中に、利用者のフォルダのパス（\Users\・/Users/）が無いこと。組み立てた PC の利用者名が、exe に入らないように。
//    見つけたときは、数と、利用者名を伏せた前後だけを出す。
// 2. exe の中に、リポジトリの実のパスと、部品の置き場（CARGO_HOME）の実のパスが、0 回であること。組み立てたのと同じリポジトリ・同じ環境で動かす。
//    出すのは数だけで、パスそのものは出さない。
// 3. PDB を渡したときは、PDB が exe と同じ組み立て（GUID・age）で、Hub の本体の関数の名前が入っていること。
// 使い方：node test/release-check.js <exe> [<PDB>]
//   すべて満たせば 0。満たさないものがあれば 1。読めないとき・使い方の誤りは 2（1 行で出す。渡したパスは出さず、エラーの種類だけ）。
'use strict';
const fs = require('fs');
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
    for (const [label, dir] of [['リポジトリ', path.resolve(__dirname, '..')], ['部品の置き場（CARGO_HOME）', cargoHomeOf(process.env)]]) {
      const n = pathForms(dir).reduce((sum, p) => sum + countPath(bin, p), 0);
      console.log(`exe の中の${label}の実のパス：${n} 回`);
      if (n) ok = false;
    }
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
module.exports = { findUserPaths, countPath, pathForms, hubNames };
