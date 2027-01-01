// 配る exe を組み立てる（docs/RELEASING.md の手順 2）。部品は使わない。
// cargo build --release --locked に、パスの置き換え（--remap-path-prefix）を付けて動かす。
// exe に入る場所の文字（panic の場所など）から、組み立てた PC の利用者名・フォルダの名前を消すため：
//   部品の置き場（CARGO_HOME。無ければ ~/.cargo） → /cargo
//   リポジトリの場所                              → /hub
//   組み立ての出力先（--target-dir か CARGO_TARGET_DIR。リポジトリの外のとき） → /target
// 置き換えは CARGO_ENCODED_RUSTFLAGS で渡す（空白や日本語を含むパスでも切れない。Git Bash と PowerShell で同じに動く）。
// 注意：CARGO_ENCODED_RUSTFLAGS を入れると、.cargo/config(.toml) の rustflags は使われない。config に rustflags を足すときは、ここにも足すこと（黙って落ちる）。
// 実のパスは出さない（利用者名が入るため）。
// TAURI_CONFIG が入っていれば止める：tauri が tauri.conf.json に重ねるので、単体試験の見ていない設定（devUrl・devCsp など）が exe に入りうる。
// 使い方（リポジトリの直下で）：node test/build-release.js [cargo build に足す引数…]   例：--target-dir D:\out
'use strict';
const path = require('path');
const os = require('os');
const { spawnSync } = require('child_process');

// 部品の置き場（CARGO_HOME。無ければ ~/.cargo）
function cargoHomeOf(env) { return path.resolve(env.CARGO_HOME || path.join(os.homedir(), '.cargo')); }

function remapFlags(env, root, args) {
  const cargoHome = cargoHomeOf(env);
  const pairs = [[cargoHome, '/cargo'], [path.resolve(root), '/hub']];
  const i = args.indexOf('--target-dir');
  const target = i >= 0 ? args[i + 1] : (args.find((a) => a.startsWith('--target-dir=')) || '').slice('--target-dir='.length) || env.CARGO_TARGET_DIR;
  if (target) {
    const t = path.resolve(root, target);
    if (path.relative(path.resolve(root), t).startsWith('..') || path.isAbsolute(path.relative(path.resolve(root), t))) pairs.push([t, '/target']);
  }
  return pairs.map(([from, to]) => `--remap-path-prefix=${from}=${to}`);
}

// 組み立てを止める環境変数。その名前だけを返す（無ければ null）。値は返さない。名前の大文字・小文字は区別しない（Windows と同じ）
// TAURI_CONFIG は、空でも止める（tauri は空でも読み、中身の形の誤りで落ちる）
function blockedEnv(env) {
  const has = (name, emptyToo) => Object.keys(env).some((k) => k.toUpperCase() === name && (emptyToo || env[k]));
  if (has('RUSTFLAGS') || has('CARGO_ENCODED_RUSTFLAGS')) return 'RUSTFLAGS';
  if (has('TAURI_CONFIG', true)) return 'TAURI_CONFIG';
  return null;
}

if (require.main === module) {
  const blocked = blockedEnv(process.env);
  if (blocked === 'RUSTFLAGS') console.error('止めます：RUSTFLAGS か CARGO_ENCODED_RUSTFLAGS が入っています（パスの置き換えと混ざらないよう、外してから動かしてください）');
  if (blocked === 'TAURI_CONFIG') console.error('止めます：TAURI_CONFIG が入っています（tauri の設定に重なり、確かめていない設定が exe に入らないよう、外してから動かしてください）');
  if (blocked) process.exit(2);
  const root = path.resolve(__dirname, '..');
  const extra = process.argv.slice(2);
  const flags = remapFlags(process.env, root, extra);
  console.log(`パスの置き換え：部品の置き場 → /cargo・リポジトリ → /hub${flags.length > 2 ? '・組み立ての出力先 → /target' : ''}`);
  const r = spawnSync('cargo', ['build', '--release', '--locked', '--manifest-path', path.join(root, 'hub-rs', 'Cargo.toml'), ...extra], {
    stdio: 'inherit',
    env: { ...process.env, CARGO_ENCODED_RUSTFLAGS: flags.join('\x1f') },
    shell: false,
  });
  if (r.error) { console.error(`cargo を動かせません：${r.error.message}`); process.exit(2); }
  process.exit(r.status === null ? 1 : r.status);
}
module.exports = { remapFlags, cargoHomeOf, blockedEnv };
