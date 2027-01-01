// 配る exe と PDB が、同じ組み立てのものかを照らす（docs/RELEASING.md の手順 5）。部品は使わない。
// exe の中の記録（デバッグ情報の RSDS）の GUID・age と、PDB の情報の流れ（MSF 7.00 の stream 1）の GUID・age をくらべる。
// 使い方：node test/pdb-id.js <exe> <PDB>   … 合えば「合う」と出して 0 で終わる。違えば「違う」と出して 1。読めないときは 2（渡したパスは出さず、エラーの種類だけを出す）
'use strict';
const fs = require('fs');

const hex = (n, w) => n.toString(16).padStart(w, '0');
function guidAt(b, o) {
  const rest = [...b.subarray(o + 8, o + 16)].map((x) => hex(x, 2)).join('');
  return `${hex(b.readUInt32LE(o), 8)}-${hex(b.readUInt16LE(o + 4), 4)}-${hex(b.readUInt16LE(o + 6), 4)}-${rest.slice(0, 4)}-${rest.slice(4)}`.toUpperCase();
}

function exeId(file) {
  const b = fs.readFileSync(file);
  const pe = b.readUInt32LE(0x3c);
  if (b.toString('latin1', pe, pe + 4) !== 'PE\0\0') throw new Error('exe（PE）ではありません');
  const nsec = b.readUInt16LE(pe + 6);
  const opt = pe + 24;
  const dd = opt + (b.readUInt16LE(opt) === 0x20b ? 112 : 96);   // デバッグ情報の表は、6 番目の項目
  const rva = b.readUInt32LE(dd + 6 * 8);
  const size = b.readUInt32LE(dd + 6 * 8 + 4);
  const secs = opt + b.readUInt16LE(pe + 20);
  const off = (r) => {
    for (let i = 0; i < nsec; i++) {
      const s = secs + 40 * i;
      const vsz = b.readUInt32LE(s + 8); const va = b.readUInt32LE(s + 12); const raw = b.readUInt32LE(s + 20);
      if (r >= va && r < va + Math.max(vsz, 1)) return r - va + raw;
    }
    throw new Error('デバッグ情報の場所が見つかりません');
  };
  const o = off(rva);
  for (let i = 0; i < Math.floor(size / 28); i++) {
    const e = o + i * 28;
    if (b.readUInt32LE(e + 12) !== 2) continue;   // 2 = CodeView
    const p = b.readUInt32LE(e + 24);
    if (b.toString('latin1', p, p + 4) === 'RSDS') return { guid: guidAt(b, p + 4), age: b.readUInt32LE(p + 20) };
  }
  throw new Error('exe に PDB の記録（RSDS）がありません');
}

function pdbId(file) {
  const fd = fs.openSync(file, 'r');
  try {
    const rd = (pos, len) => { const x = Buffer.alloc(len); fs.readSync(fd, x, 0, len, pos); return x; };
    const sb = rd(0, 56);
    if (!sb.toString('latin1', 0, 24).startsWith('Microsoft C/C++ MSF 7.00')) throw new Error('PDB（MSF 7.00）ではありません');
    const bs = sb.readUInt32LE(32); const ndir = sb.readUInt32LE(44); const bmap = sb.readUInt32LE(52);
    const nblk = Math.ceil(ndir / bs);
    const map = rd(bmap * bs, 4 * nblk);
    const dir = Buffer.concat(Array.from({ length: nblk }, (_, i) => rd(map.readUInt32LE(4 * i) * bs, bs))).subarray(0, ndir);
    const n = dir.readUInt32LE(0);
    const sizes = Array.from({ length: n }, (_, i) => dir.readUInt32LE(4 + 4 * i));
    let pos = 4 + 4 * n;
    const blocks = [];
    for (const s of sizes) {
      const k = s === 0xffffffff ? 0 : Math.ceil(s / bs);
      blocks.push(Array.from({ length: k }, (_, i) => dir.readUInt32LE(pos + 4 * i)));
      pos += 4 * k;
    }
    const s1 = Buffer.concat(blocks[1].map((x) => rd(x * bs, bs))).subarray(0, sizes[1]);   // 版・時刻・age・GUID
    return { guid: guidAt(s1, 12), age: s1.readUInt32LE(8) };
  } finally {
    fs.closeSync(fd);
  }
}

// 読めなかったわけ：エラーの種類（ENOENT など）だけ。e.message には渡したパスが入るので、出さない
function why(e) { return e.code || '中身の形が違います'; }

if (require.main === module) {
  const [exe, pdb] = process.argv.slice(2);
  if (!exe || !pdb) { console.error('使い方：node test/pdb-id.js <exe> <PDB>'); process.exit(2); }
  let a; let b;
  try { a = exeId(exe); b = pdbId(pdb); } catch (e) { console.error(`読めません：${why(e)}`); process.exit(2); }
  const same = a.guid === b.guid && a.age === b.age;
  console.log(`exe：${a.guid}・age ${a.age}\nPDB：${b.guid}・age ${b.age}\n${same ? '合う' : '違う'}`);
  process.exit(same ? 0 : 1);
}
module.exports = { exeId, pdbId, why };
