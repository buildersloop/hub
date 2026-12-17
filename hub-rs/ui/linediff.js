// 消える行：前にあって後ろに無い行（同じ行が減った数だけ。空の行は除く）。場所が変わっただけの行は入れない。行の数が多くても使える
function goneLines(a, b) {
  const left = new Map();
  for (const x of String(b ?? '').split('\n')) { const k = x.trim(); left.set(k, (left.get(k) || 0) + 1); }
  return String(a ?? '').split('\n').filter((x) => {
    const k = x.trim(), n = left.get(k) || 0;
    if (!k || n > 0) { left.set(k, n - 1); return false; }
    return true;
  });
}
// ---------------------------------------------------------------- 行単位の差分（CLAUDE.md の変更案。決裁箱）
// 前と後ろの同じ行を先に除き、残りに LCS をかける（ふつうの大きい編集でも、差分を出せるように）。
// 残りが大きすぎる（行の数の積が LINE_DIFF_MAX を超える）ときは null を返す。呼ぶ側は、差分の代わりに案の全文を出す
// （「差分を見た」ことにして、中身を見ずに反映できるようにしない）。
// 戻り値：[{ t: ' ' | '+' | '-', s }] または null。画面（hub-rs/ui）と単体試験（test/unit.test.js）が使う
const LINE_DIFF_MAX = 4_000_000;
function lineDiff(a, b) {
  const A = String(a ?? '').split('\n'), B = String(b ?? '').split('\n');
  let s = 0;
  while (s < A.length && s < B.length && A[s] === B[s]) s++;
  let ea = A.length, eb = B.length;
  while (ea > s && eb > s && A[ea - 1] === B[eb - 1]) { ea--; eb--; }
  const X = A.slice(s, ea), Y = B.slice(s, eb);
  if (X.length * Y.length > LINE_DIFF_MAX) return null;
  // dp[i][j]：X[i..] と Y[j..] の共通の行の数（積が上の値までなので、短いほうは 2,000 行まで。Uint16 で足りる）
  const dp = Array.from({ length: X.length + 1 }, () => new Uint16Array(Y.length + 1));
  for (let i = X.length - 1; i >= 0; i--) for (let j = Y.length - 1; j >= 0; j--) dp[i][j] = X[i] === Y[j] ? dp[i + 1][j + 1] + 1 : Math.max(dp[i + 1][j], dp[i][j + 1]);
  const out = A.slice(0, s).map((x) => ({ t: ' ', s: x }));
  let i = 0, j = 0;
  while (i < X.length && j < Y.length) {
    if (X[i] === Y[j]) { out.push({ t: ' ', s: X[i] }); i++; j++; } else if (dp[i + 1][j] >= dp[i][j + 1]) out.push({ t: '-', s: X[i++] }); else out.push({ t: '+', s: Y[j++] });
  }
  while (i < X.length) out.push({ t: '-', s: X[i++] });
  while (j < Y.length) out.push({ t: '+', s: Y[j++] });
  for (const x of A.slice(ea)) out.push({ t: ' ', s: x });
  return out;
}
if (typeof module !== 'undefined') module.exports = { lineDiff, goneLines, LINE_DIFF_MAX };
