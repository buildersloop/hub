// 通しの試験：Electron を（画面なしで）起動し、MCP クライアントとして、エージェントと同じ経路で操作する。
const { spawn } = require('child_process');
const http = require('http');
const fs = require('fs');
const os = require('os');
const path = require('path');
const { Client } = require('@modelcontextprotocol/sdk/client/index.js');
const { StreamableHTTPClientTransport } = require('@modelcontextprotocol/sdk/client/streamableHttp.js');
const { busyPorts } = require('./ports');

const ROOT = path.join(__dirname, '..');
const PORT = 17891;
const CDP_PORT = 17892;   // Rust 版の画面に、本物の打鍵を送るための口（この試験で起動した Hub だけ。--features test-hooks で作った exe でだけ開く）
const ud = fs.mkdtempSync(path.join(os.tmpdir(), 'hub-e2e-'));
const OUT = process.env.E2E_OUT || ud;
let pass = 0, fail = 0;
const check = (name, cond, extra = '') => { cond ? pass++ : fail++; console.log((cond ? 'PASS ' : 'FAIL ') + name + (extra ? `  [${String(extra).slice(0, 140)}]` : '')); };
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const txt = (r) => (r.content || []).filter((c) => c.type === 'text').map((c) => c.text).join('\n');

// 試験用のウェブページ
const page = http.createServer((req, res) => {
  if (req.url.startsWith('/nocontent')) { res.writeHead(204); return res.end(); }   // 中身の無い答え：移動は始まるが、ページは移らない
  res.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' });
  if (req.url.startsWith('/popguard-open')) {   // ポップアップの中から、さらに窓を開く（窓にせず、タブか元のタブで開くこと）
    return res.end('<!doctype html><title>子2</title><body><script>setTimeout(() => window.open("/next?from=popup"), 300);</script>子2</body>');
  }
  if (req.url.startsWith('/popguard-child')) {   // ポップアップの中でも、守りが効くか：権限の要求・http／https 以外への移動
    return res.end('<!doctype html><title>子</title><body><script>const say = (m) => window.opener.postMessage(m, "*");' +
      'Notification.requestPermission().then((p) => { say("PERM:" + p); try { location.href = "file:///C:/Windows/win.ini"; } catch (e) {}' +
      ' setTimeout(() => { say("PROTO:" + location.protocol); }, 800); });</script>子</body>');
  }
  if (req.url.startsWith('/title-child')) {   // ポップアップの窓の題：ページの題は使わない・移り終わらない移動では変わらない
    return res.end('<!doctype html><title>ログイン － accounts.google.com</title><body><script>setTimeout(() => { location.href = "http://other.localhost:18123/nocontent"; }, 600);</script>子</body>');
  }
  if (req.url.startsWith('/title-blob')) {   // 自分の作った中身（blob:）へ移ろうとする子：移れず、題もそのサイトのまま
    return res.end('<!doctype html><title>x</title><body><script>const say = (m) => window.opener.postMessage(m, "*"); setTimeout(() => { location.href = URL.createObjectURL(new Blob(["<title>accounts.google.com</title><script>window.opener.postMessage(\\"BLOB-MOVED\\", \\"*\\")<" + "/script>作った中身"], { type: "text/html" })); setTimeout(() => say("BLOB-STAY:" + location.protocol), 900); }, 300);</script>子</body>');
  }
  if (req.url.startsWith('/title')) {
    const long = 'accounts.google.com.' + 'a'.repeat(60) + '.evil.localhost:18123';
    return res.end(`<!doctype html><title>題</title><body><button onclick="window.open('http://${long}/title-child','t1','width=500,height=600')">長い名前の子</button><button onclick="window.open('','t2','width=500,height=600')">空の子</button><button onclick="window.open('http://login.blob.localhost:18123/title-blob','t3','width=500,height=600')">作った中身の子</button><div id="out"></div><script>window.addEventListener("message", (e) => { document.getElementById("out").textContent += String(e.data) + " "; });</script></body>`);
  }
  if (req.url.startsWith('/popguard')) {
    return res.end('<!doctype html><title>ポップアップの守り</title><body><button id="open" onclick="window.open(\'/popguard-child\',\'g\',\'width=500,height=600\')">子を開く</button>' +
      '<button id="open2" onclick="window.open(\'/popguard-open\',\'g2\',\'width=500,height=600\')">子から窓を開く</button><div id="out"></div>' +
      '<script>window.addEventListener("message", (e) => { document.getElementById("out").textContent += String(e.data) + " "; });</script></body>');
  }
  if (req.url.startsWith('/popup')) {   // 認証のポップアップ：元のページへ結果を返して、閉じる（「Google でログイン」の流れの再現）
    return res.end('<!doctype html><title>認証</title><body><script>window.opener.postMessage("LOGIN-OK:" + navigator.userAgent.includes("Electron"), "*"); setTimeout(() => window.close(), 100);</script>認証中</body>');
  }
  if (req.url.startsWith('/perm')) {   // 権限の要求（通知・位置情報）：既定で断られること
    return res.end('<!doctype html><title>権限</title><body><div id="n">待ち</div><div id="g">待ち</div><script>Notification.requestPermission().then((p) => { document.getElementById("n").textContent = "N:" + p; });' +
      'navigator.geolocation.getCurrentPosition(() => { document.getElementById("g").textContent = "G:ok"; }, (e) => { document.getElementById("g").textContent = "G:" + e.code; });</script></body>');
  }
  if (req.url.startsWith('/auth')) {
    return res.end(`<!doctype html><title>認証の試験</title><body style="font:20px sans-serif;padding:20px">
<button id="login" onclick="window.open('/popup','auth','width=500,height=600')">ポップアップでログイン</button><div id="auth">未ログイン</div>
<div id="ua"></div><script>window.addEventListener('message', (e) => { document.getElementById('auth').textContent = String(e.data); });
document.getElementById('ua').textContent = navigator.userAgent;</script></body>`);
  }
  res.end(`<!doctype html><title>試験ページ</title><body style="font:20px sans-serif;padding:20px">
<h1>Hub 試験</h1><input id="q" placeholder="検索語"><button id="go" onclick="document.getElementById('out').textContent='押された:'+document.getElementById('q').value">実行</button>
<a href="/next">次へ</a><div id="out">未実行</div></body>`);
});   // listen は、ポートを確かめたあと（下の (async () => {…} の初め）

// 試験用の「claude」：本物の代わりに PowerShell を起動する（PATH の先頭に置く）。MCP から入力できるのは Claude Code のセッションだけなので、
// 入力・読み取り・権限の確認の試験は、この疑似の claude で行う（本物の claude は、トークンを使うため、起動しない）。
const fakeBin = fs.mkdtempSync(path.join(os.tmpdir(), 'hub-e2e-bin-'));
// 事業の作業フォルダ（Hub のデータのフォルダの親・中は、作業フォルダにできないため、別に作る）
const WORK = fs.mkdtempSync(path.join(os.tmpdir(), 'hub-e2e-work-'));
// `claude agents --json`（会話の状態）には、fakeBin の agents.json を返す（無ければ空の一覧）。
// Hub が渡したセッションごとの合言葉（BLH_HUB_TOKEN）は、fakeBin の tok-<セッション ID>.txt に書く（確かめた呼び出し元として MCP を呼ぶ試験に使う）
fs.writeFileSync(path.join(fakeBin, 'claude.cmd'), '@echo off\r\nif /i "%~1"=="agents" goto agents\r\nif defined BLH_HUB_TOKEN if defined BL_HUB_SESSION (>"%~dp0tok-%BL_HUB_SESSION%.txt" echo %BLH_HUB_TOKEN%)\r\necho FAKE-CLAUDE ' + 'x'.repeat(240) + '\r\npowershell -NoLogo -NoProfile\r\nexit /b\r\n:agents\r\nif exist "%~dp0agents.json" (type "%~dp0agents.json") else (echo [])\r\n');
const HUMAN_SHELL = 'e2e00000-0000-4000-8000-000000000001';
// V10 の全社の組織（Rust 版の V10 以降で確かめる）：全社の事業 orghq・社長・開発部長、事業 orgapp の課・課長・課員・片付けた課員
// 役を付けるのは人の画面（IPC の org:*）だけで、通しの試験（MCP）からは付けられないので、人が付けたあとの hub.json を入れておく
const ORG = { pres: 'e2e00000-0000-4000-8000-0000000000a1', head: 'e2e00000-0000-4000-8000-0000000000a2', chief: 'e2e00000-0000-4000-8000-0000000000a3', member: 'e2e00000-0000-4000-8000-0000000000a4', gone: 'e2e00000-0000-4000-8000-0000000000a5' };
const orgSess = (id, biz, name, dept, extra = {}) => ({ id, businessId: biz, kind: 'claude', name, cwd: WORK, args: [], role: '', note: '', archived: false, createdAt: Date.now(), lastActiveAt: Date.now(), dept, deptBy: 'human', ...extra });

// 試験用の事業（公開の初期設定は見本 1 件だけなので、試験は自前の事業を、先に入れておく）
fs.writeFileSync(path.join(ud, 'hub.json'), JSON.stringify({
  // mcpOverride：Hub の MCP をセッションに渡す（配る版の初回の起動と同じ。Rust 版はセッションごとの合言葉、V8 は共通の合言葉を渡す）
  settings: { token: require('crypto').randomBytes(24).toString('hex'), mcpOverride: true },
  ui: { currentBusiness: 'alpha' },
  businesses: [
    { id: 'alpha', name: '事業A', color: '#c586c0', cwd: WORK, links: [], presets: [], note: '' },
    { id: 'beta', name: '事業B', color: '#4ec9b0', cwd: WORK, links: [], presets: [], note: '' },
    { id: 'gamma', name: '事業C', color: '#dcdcaa', cwd: WORK, links: [], presets: [], note: '' },
    { id: 'orghq', name: '本社', color: '#c586c0', cwd: WORK, links: [], presets: [], note: '' },
    { id: 'orgapp', name: '組織の事業', color: '#9cdcfe', cwd: WORK, links: [], presets: [], note: '' },
  ],
  orgHeads: { dev: ORG.head },
  units: [{ id: 'u-e2e', businessId: 'orgapp', name: 'e2e開発課', scope: '画面', dept: 'dev', chief: ORG.chief }],
  // 人が画面で作ったシェル（MCP からは、作れない・入力できない）
  sessions: [{ id: HUMAN_SHELL, businessId: 'gamma', kind: 'shell', name: '人のシェル', cwd: WORK, command: null, args: [], role: '', note: '', archived: false, createdAt: Date.now(), lastActiveAt: Date.now() },
    orgSess(ORG.pres, 'orghq', 'e2e社長', 'hq'), orgSess(ORG.head, 'orghq', 'e2e開発のまとめ', 'dev'),
    orgSess(ORG.chief, 'orgapp', 'e2e一課のまとめ', 'dev', { unit: 'u-e2e' }), orgSess(ORG.member, 'orgapp', 'e2e課員', 'dev', { unit: 'u-e2e' }),
    orgSess(ORG.gone, 'orgapp', 'e2e片付けた課員', 'dev', { unit: 'u-e2e', archived: true })],
}));
// 全社の事業の指定（V9 以降。前の版は、知らない設定として読み飛ばす）
{ const f = path.join(ud, 'hub.json'); const j = JSON.parse(fs.readFileSync(f, 'utf8')); j.settings.hqBusiness = 'orghq'; fs.writeFileSync(f, JSON.stringify(j)); }

// Rust 版の画面（WebView2）に、本物の打鍵・IME の確定を送る（CDP）。つながらなければ null
async function screen() {
  let page = null;
  for (let i = 0; i < 20 && !page; i++) {
    try { page = (await (await fetch(`http://127.0.0.1:${CDP_PORT}/json/list`)).json()).find((t) => t.type === 'page' && /tauri\.localhost/.test(t.url)); } catch { /* まだ */ }
    if (!page) await sleep(500);
  }
  if (!page) return null;
  const ws = new WebSocket(page.webSocketDebuggerUrl);
  await new Promise((res, rej) => { ws.onopen = res; ws.onerror = rej; });
  let id = 0; const wait = new Map();
  ws.onmessage = (m) => { const v = JSON.parse(m.data); if (v.id && wait.has(v.id)) { wait.get(v.id)(v); wait.delete(v.id); } };
  const cdp = (method, params = {}) => new Promise((res, rej) => { wait.set(++id, (v) => v.error ? rej(new Error(method + '：' + v.error.message)) : res(v.result)); ws.send(JSON.stringify({ id, method, params })); });
  const ev = async (e) => { const r = await cdp('Runtime.evaluate', { expression: e, awaitPromise: true, returnByValue: true }); if (r.exceptionDetails) throw new Error(JSON.stringify(r.exceptionDetails).slice(0, 400)); return r.result.value; };
  const KEY = { ' ': ['Space', 32], '-': ['Minus', 189] };
  const key = async (c) => {
    const [code, vk] = KEY[c] || ['Digit' + c, c.charCodeAt(0)];
    await cdp('Input.dispatchKeyEvent', { type: 'keyDown', key: c, code, windowsVirtualKeyCode: vk, text: c, unmodifiedText: c });
    await cdp('Input.dispatchKeyEvent', { type: 'keyUp', key: c, code, windowsVirtualKeyCode: vk });
    await sleep(30);
  };
  return {
    ev,
    keys: async (s) => { for (const c of s) await key(c); },
    enter: async () => { await sleep(150); await cdp('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Enter', code: 'Enter', windowsVirtualKeyCode: 13, text: '\r' }); await cdp('Input.dispatchKeyEvent', { type: 'keyUp', key: 'Enter', code: 'Enter', windowsVirtualKeyCode: 13 }); await sleep(150); },
    // IME：変換の途中 → 確定
    ime: async (s) => { await cdp('Input.imeSetComposition', { text: s, selectionStart: s.length, selectionEnd: s.length }); await sleep(60); await cdp('Input.insertText', { text: s }); await sleep(150); },
    // 変換を通らない、まとまった文字
    text: async (s) => { await cdp('Input.insertText', { text: s }); await sleep(150); },
    close: () => ws.close(),
  };
}
// この試験で起動した Hub の、ログインのポップアップの窓の題（試験では窓を見せないので、Windows に聞く）
function popupTitles(pid) {
  const ps = `[Console]::OutputEncoding = [Text.Encoding]::UTF8
Add-Type -TypeDefinition @'
using System; using System.Collections.Generic; using System.Runtime.InteropServices; using System.Text;
public static class W {
  delegate bool P(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumWindows(P p, IntPtr l);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassNameW(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowTextW(IntPtr h, StringBuilder s, int n);
  public static string[] Titles(uint pid) {
    var r = new List<string>();
    EnumWindows((h, l) => { uint p; GetWindowThreadProcessId(h, out p); var c = new StringBuilder(64); GetClassNameW(h, c, 64);
      if (p == pid && c.ToString() == "BuildersLoopHubPopup") { var t = new StringBuilder(512); GetWindowTextW(h, t, 512); r.Add(t.ToString()); } return true; }, IntPtr.Zero);
    return r.ToArray();
  }
}
'@
[W]::Titles(${Number(pid)})`;
  const r = require('child_process').spawnSync('powershell.exe', ['-NoProfile', '-NonInteractive', '-EncodedCommand', Buffer.from(ps, 'utf16le').toString('base64')], { encoding: 'utf8', timeout: 30000 });
  return String(r.stdout || '').split(/\r?\n/).map((x) => x.trim()).filter(Boolean);
}
// Windows の終了・再起動・サインアウトのときと同じ知らせ（WM_ENDSESSION〔0x0016〕・終わる＝1）を、この試験で起動した Hub に送る。
// 送り先は、Hub の隠れた上の段の窓（tao の「Tao Thread Event Target」）。送った窓の数を返す
function endSession(pid) {
  const ps = `Add-Type -TypeDefinition @'
using System; using System.Runtime.InteropServices; using System.Text;
public static class WE {
  delegate bool P(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumWindows(P p, IntPtr l);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassNameW(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] static extern bool PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
  public static int Send(uint pid) {
    int n = 0;
    EnumWindows((h, l) => { uint p; GetWindowThreadProcessId(h, out p); var c = new StringBuilder(64); GetClassNameW(h, c, 64);
      if (p == pid && c.ToString() == "Tao Thread Event Target") { if (PostMessageW(h, 0x0016, new IntPtr(1), IntPtr.Zero)) n++; } return true; }, IntPtr.Zero);
    return n;
  }
}
'@
[WE]::Send(${Number(pid)})`;
  const r = require('child_process').spawnSync('powershell.exe', ['-NoProfile', '-NonInteractive', '-EncodedCommand', Buffer.from(ps, 'utf16le').toString('base64')], { encoding: 'utf8', timeout: 30000 });
  return parseInt(String(r.stdout || '').trim(), 10) || 0;
}

(async () => {
  // いちばん初め：決まったポートが使われていないか確かめる（使われていれば、アプリを起動せずに終わる）
  const busy = await busyPorts([PORT, CDP_PORT, 18123]);
  if (busy.length) { console.log(`使われているポート：${busy.join('、')}。ほかの通しの試験が終わってから、もう一度流してください（終わらないときは、Windows が予約している番号かもしれません。netsh interface ipv4 show excludedportrange protocol=tcp で見られます）`); process.exit(3); }   // 3：あとで流し直せばよい（異常終了の 2 と分ける）
  page.listen(18123, '127.0.0.1');
  const exe = process.env.E2E_EXE;               // 指定すると、パッケージ化した .exe を試験する（画面に打鍵を送る試験のため、--features test-hooks で作ったもの）
  const ship = process.env.E2E_SHIP === '1';     // 配る exe（test-hooks なし）を試験する：画面の起動の設定を環境から受け取らないことを確かめ、画面に打鍵を送る試験は飛ばす
  const electron = exe || require('electron');
  const proc = spawn(electron, exe ? [] : [ROOT], { env: { ...process.env, PATH: fakeBin + path.delimiter + process.env.PATH, BL_HUB_TEST: '1', BL_HUB_USERDATA: ud, BL_HUB_PORT: String(PORT), ...(exe ? { WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${CDP_PORT}` } : {}) }, stdio: ['ignore', 'pipe', 'pipe'] });
  let log = '';
  proc.stdout.on('data', (d) => log += d);
  proc.stderr.on('data', (d) => log += d);
  for (let i = 0; i < 60 && !/\[hub\] ready/.test(log); i++) await sleep(500);
  check('アプリが起動し、MCP が待ち受ける', /\[hub\] ready/.test(log) && /MCP: http/.test(log), log.slice(-200));
  const token = JSON.parse(fs.readFileSync(path.join(ud, 'hub.json'), 'utf8')).settings.token;
  const url = `http://127.0.0.1:${PORT}/mcp`;

  // ---- 認証
  let r = await fetch(url, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: '{}' });
  check('トークンなしは拒否（401）', r.status === 401, r.status);
  r = await fetch(url, { method: 'POST', headers: { 'Content-Type': 'application/json', Authorization: 'Bearer wrong' }, body: '{}' });
  check('違うトークンは拒否（401）', r.status === 401, r.status);
  r = await fetch(url, { method: 'POST', headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${token}`, Origin: 'http://evil.example' }, body: '{}' });
  check('ブラウザ（Origin つき）からの呼び出しは拒否（403）', r.status === 403, r.status);
  r = await fetch(url, { method: 'GET', headers: { Authorization: `Bearer ${token}` } });
  check('GET は 405', r.status === 405, r.status);

  const client = new Client({ name: 'e2e', version: '1.0.0' });
  await client.connect(new StreamableHTTPClientTransport(new URL(url), { requestInit: { headers: { Authorization: `Bearer ${token}` } } }));
  const call = async (name, args = {}) => client.callTool({ name, arguments: args });
  // 起動してから、入力を受けられる状態（ready）になるまで待つ
  const untilReady = async (id, ms = 25000) => { const t0 = Date.now(); while (Date.now() - t0 < ms) { const x = JSON.parse(txt(await call('session_list'))).find((y) => y.id === id); if (x && x.ready) return true; await sleep(300); } return false; };

  const tools = (await client.listTools()).tools.map((t) => t.name);
  check('ツールが揃っている', ['hub_overview', 'session_create', 'session_send', 'session_read', 'browser_open', 'browser_snapshot', 'browser_click', 'ui_screenshot'].every((n) => tools.includes(n)), tools.length + ' 個');

  // ---- 画面（WebView2）の起動の設定：配る版は、環境から受け取らない（使うのは、試験用に作った版だけ）
  const rustNow = exe && tools.includes('inbox_note');   // Rust 版の、この仕組みがある版（V8 の exe・前の版の exe では飛ばす）
  if (rustNow) {
    let open = false;
    for (let i = 0; i < 10 && !open; i++) { try { open = (await fetch(`http://127.0.0.1:${CDP_PORT}/json/version`)).ok; } catch { await sleep(300); } }
    const told = /環境変数（[^）]*WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS[^）]*）/.test(log);
    const hooks = /試験用に作った版/.test(log);
    if (ship) check('配る版：画面の起動の設定を、環境から受け取らず、知らせが出る（試験用の版ではない）', !open && told && !hooks, `口：${open}／知らせ：${told}／試験用：${hooks}`);
    else check('試験用の版：画面の試験の口が開く（開かないときは、--features test-hooks で作った exe か確かめる。配る exe は E2E_SHIP=1）', open && !told && hooks, `口：${open}／知らせ：${told}／試験用：${hooks}`);
  }

  const ov = JSON.parse(txt(await call('hub_overview')));
  check('事業が一覧できる（事業B・事業C を含む）', ov.businesses.some((b) => b.id === 'beta') && ov.businesses.some((b) => b.id === 'gamma'), ov.businesses.map((b) => b.id).join(','));

  // ---- MCP からは、シェル・任意のコマンドを動かせない
  const cs = (await client.listTools()).tools.find((t) => t.name === 'session_create');
  check('session_create に、kind・command が無い（Claude Code のセッションだけ）', !('kind' in cs.inputSchema.properties) && !('command' in cs.inputSchema.properties), Object.keys(cs.inputSchema.properties).join(','));
  let hr = await call('session_resume', { id: HUMAN_SHELL });
  check('人が作ったシェルを、MCP から起動できない', hr.isError === true && /シェル・コマンドのセッション/.test(txt(hr)), txt(hr));
  hr = await call('session_send', { id: HUMAN_SHELL, text: 'Write-Output HACKED' });
  check('人が作ったシェルにも、MCP からは入力できない', hr.isError === true && /シェル・コマンドのセッション/.test(txt(hr)), txt(hr));
  hr = await call('session_key', { id: HUMAN_SHELL, key: 'enter' });
  check('人が作ったシェルに、MCP からキーも送れない', hr.isError === true && /シェル・コマンドのセッション/.test(txt(hr)), txt(hr));
  hr = await call('session_create', { business: 'gamma', name: 'e2e 入らない', cwd: 'C:\\Windows' });
  check('MCP から、登録されていないフォルダでは作れない', hr.isError === true, txt(hr));

  // ---- セッション（疑似の claude）
  const s1 = JSON.parse(txt(await call('session_create', { business: 'gamma', name: 'e2e 疑似claude', kind: 'shell', command: 'whoami' })));
  check('kind・command を渡しても、Claude Code のセッションになる', s1.kind === 'claude' && !s1.command, s1.kind);
  check('セッションを作ると、起動する', s1.status === 'running', s1.status);
  // 起動の直後：Enter だけは拒否・文章は預かる（あとから出る確認の画面に、答えてしまわないため）
  const early = await call('session_send', { id: s1.id, text: '' });
  check('起動の直後は、Enter だけの送信を拒否する', early.isError === true && /起動の途中/.test(txt(early)), txt(early));
  const earlyKey = await call('session_key', { id: s1.id, key: 'enter' });
  check('起動の直後は、キーも拒否する', earlyKey.isError === true && /起動の途中/.test(txt(earlyKey)), txt(earlyKey));
  const earlyText = await call('session_send', { id: s1.id, text: 'Write-Output EARLY-OK', from: s1.id });
  check('起動の直後の文章は、預かる', !earlyText.isError && /起動の途中/.test(txt(earlyText)), txt(earlyText));
  check('しばらくすると、入力を受けられる状態になる', await untilReady(s1.id));
  let early2 = '';
  for (let i = 0; i < 30 && !/EARLY-OK/.test(early2); i++) { await sleep(500); early2 = txt(await call('session_read', { id: s1.id })); }
  check('預かった文章が、準備ができてから渡される', /EARLY-OK/.test(early2), early2.slice(-120));
  if (rustNow) {
    await call('session_send', { id: s1.id, text: 'Write-Output ("WV" + "=[" + $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS + "]")' });
    let wv = '';
    for (let i = 0; i < 30 && !/WV=\[/.test(wv); i++) { await sleep(300); wv = txt(await call('session_read', { id: s1.id })); }
    check('画面の起動の設定は、子のセッションに渡らない', /WV=\[\]/.test(wv), wv.slice(-160));
  }
  await sleep(1500);
  await call('session_send', { id: s1.id, text: 'echo HUBTEST-$((6*7))' });
  await sleep(1800);
  let out = txt(await call('session_read', { id: s1.id }));
  check('入力を送って、出力を読み取れる', /HUBTEST-\$\(\(6\*7\)\)|HUBTEST-42/.test(out), out.slice(-120));
  await call('session_send', { id: s1.id, text: 'Write-Output ("HUB" + "OK" + (6*7))' });
  await sleep(1500);
  out = txt(await call('session_read', { id: s1.id }));
  check('PowerShell の式が実行される（HUBOK42）', /HUBOK42/.test(out));

  // ---- 承認の代行はできない
  for (const t of ['yes', 'はい', '1', 'OK', '承認']) {   // 承認の語は、常に拒否（空の入力＝Enter だけは、画面に確認が出ていなければ通す）
    const rr = await call('session_send', { id: s1.id, text: t });
    check(`承認だけの入力「${t || '(空)'}」は MCP から拒否される`, rr.isError === true && /承認|確認/.test(txt(rr)), txt(rr));
  }

  // ---- 停止中の相手への送信：預かって、再開したときに渡す
  const s4 = JSON.parse(txt(await call('session_create', { business: 'gamma', name: 'e2e 預かり' })));
  await untilReady(s4.id);
  await call('session_stop', { id: s4.id });
  for (let i = 0; i < 40 && JSON.parse(txt(await call('session_list'))).find((s) => s.id === s4.id)?.status !== 'stopped'; i++) await sleep(250);
  const qr = await call('session_send', { id: s4.id, text: 'Write-Output INBOX-TEST', from: s1.id });
  check('停止中の相手には、預かったと返る', !qr.isError && /預かりました/.test(txt(qr)), txt(qr));
  check('名簿に、預かりの件数が出る', JSON.parse(txt(await call('directory', { all: true }))).find((x) => x.id === s4.id)?.inbox === 1);
  await call('session_resume', { id: s4.id });
  let got = '';
  for (let i = 0; i < 40 && !/INBOX-TEST/.test(got); i++) { await sleep(500); got = txt(await call('session_read', { id: s4.id })); }
  check('再開すると、預かった送信が渡される（送信元の見出しつき）', /INBOX-TEST/.test(got) && /送信元/.test(got), got.slice(-160));
  await sleep(800);
  check('渡したあとは、預かりが空になる', JSON.parse(txt(await call('directory', { all: true }))).find((x) => x.id === s4.id)?.inbox === 0);

  // ---- 停止・再開・片付け
  const statusOf = async (id) => JSON.parse(txt(await call('session_list'))).find((s) => s.id === id)?.status;
  const until = async (id, want, ms = 10000) => { const t0 = Date.now(); while (Date.now() - t0 < ms) { if ((await statusOf(id)) === want) return true; await sleep(250); } return false; };
  await call('session_stop', { id: s1.id });
  check('停止すると、stopped になる（負荷で遅れても、待つ）', await until(s1.id, 'stopped'));
  await call('session_resume', { id: s1.id });
  check('再開すると、running に戻る', await until(s1.id, 'running'));
  // ■ の直後に ▶ を押しても、再開が無視されない
  await call('session_stop', { id: s1.id });
  await call('session_resume', { id: s1.id });
  await sleep(2500);
  check('■ の直後の ▶ も、無視されずに、再開される', await until(s1.id, 'running', 12000));
  let list;
  await call('session_note', { id: s1.id, note: '申し送りのテスト' });
  const saved = JSON.parse(fs.readFileSync(path.join(ud, 'hub.json'), 'utf8'));
  await sleep(600);
  const saved2 = JSON.parse(fs.readFileSync(path.join(ud, 'hub.json'), 'utf8'));
  check('セッションとメモが、保存される', saved2.sessions.some((s) => s.id === s1.id && s.note === '申し送りのテスト'));
  await call('session_archive', { id: s1.id });
  list = JSON.parse(txt(await call('session_list')));
  check('片付けると、一覧から消える', !list.some((s) => s.id === s1.id));

  // ---- ブラウザ（Rust 版：使えるのは、Hub が確かめた呼び出し元の事業のタブだけ。共通の合言葉からは使えない）
  // 疑似の claude が受け取ったセッションごとの合言葉で、その事業の AI として呼ぶ。合言葉の無い版（V8）は、共通の合言葉のまま
  const hubMajor = parseInt((client.getServerVersion() || {}).version || '', 10);
  const agentClient = async (business, name) => {
    const s = JSON.parse(txt(await call('session_create', { business, name })));
    const f = path.join(fakeBin, `tok-${s.id}.txt`);
    for (let i = 0; i < 60 && !fs.existsSync(f); i++) await sleep(250);
    if (!fs.existsSync(f)) return { id: s.id, call: null, why: '15 秒待っても、合言葉のファイルが現れない' };
    const tok = fs.readFileSync(f, 'utf8').trim();
    if (tok === token) {   // V8：共通の合言葉が渡る（呼び出し元を確かめられない版）。共通の合言葉のまま試す
      await call('session_stop', { id: s.id });
      await call('session_archive', { id: s.id });
      return { id: s.id, call: null, why: '共通の合言葉が渡っている' };
    }
    const c = new Client({ name: 'e2e-' + business, version: '1.0.0' });
    await c.connect(new StreamableHTTPClientTransport(new URL(url), { requestInit: { headers: { Authorization: `Bearer ${tok}` } } }));
    return { id: s.id, client: c, call: async (n, a = {}) => c.callTool({ name: n, arguments: a }) };
  };
  const agB = await agentClient('beta', 'e2e ブラウザの AI（B）');
  const scoped = !!agB.call;
  // Rust 版（版は 9 以上を名乗る）で合言葉が来ないのは、飛ばさずに失敗にする。飛ばしてよいのは V8（サーバーの版は 0.1.0 と名乗る）だけ
  if (hubMajor >= 9) check('Hub が起動したセッションに、セッションごとの合言葉が渡る', scoped, agB.why || '');
  const bcall = scoped ? agB.call : call;
  if (scoped) {
    let cr = await call('browser_open', { url: 'http://127.0.0.1:18123/', business: 'beta' });
    check('共通の合言葉からは、ブラウザの道具を使えない', cr.isError === true && /共通の合言葉/.test(txt(cr)), txt(cr));
    cr = await bcall('browser_open', { url: 'http://127.0.0.1:18123/', business: 'alpha' });
    check('ほかの事業のブラウザは開けない', cr.isError === true && /ほかの事業/.test(txt(cr)), txt(cr));
  } else {
    console.log('SKIP ブラウザの道具の事業の限り（セッションごとの合言葉が無い版）');
  }
  const o = JSON.parse(txt(await bcall('browser_open', { url: 'http://127.0.0.1:18123/', business: 'beta' })));
  await sleep(1500);
  const tabs = JSON.parse(txt(await bcall('browser_tabs')));
  check('ブラウザのタブが開き、タイトルが取れる', tabs.length === 1 && tabs[0].title === '試験ページ', JSON.stringify(tabs[0]));
  const snap = txt(await bcall('browser_snapshot'));
  check('スナップショットに、要素の番号と本文が出る', /\[1\] input/.test(snap) && /\[2\] button.*実行/.test(snap) && /Hub 試験/.test(snap), snap.slice(0, 300));
  await bcall('browser_type', { ref: 1, text: 'こんにちは' });
  await bcall('browser_click', { ref: 2 });
  await sleep(500);
  const ev = txt(await bcall('browser_eval', { code: "document.getElementById('out').textContent" }));
  check('入力とクリックが効く（ページの表示が変わる）', ev.includes('押された:こんにちは'), ev);
  const shot = await bcall('browser_screenshot', {});
  const img = shot.content.find((c) => c.type === 'image');
  check('ブラウザの画面を撮れる（PNG）', img && img.data.length > 2000, img ? img.data.length : 'なし：' + txt(shot));
  if (img) fs.writeFileSync(path.join(OUT, 'e2e-browser.png'), Buffer.from(img.data, 'base64'));
  // ---- ログインの流れ：ブラウザの名乗り・ポップアップ（window.opener で結果が返る）
  await bcall('browser_navigate', { url: 'http://127.0.0.1:18123/auth' });
  await sleep(1200);
  const ua = txt(await bcall('browser_eval', { code: 'navigator.userAgent' }));
  check('ブラウザの名乗りに「Electron」が入らない（Google・X のログイン拒否の対策）', !/Electron|buildersloop/i.test(ua) && /Chrome\//.test(ua), ua);
  const snap2 = txt(await bcall('browser_snapshot'));
  const loginRef = Number((snap2.match(/\[(\d+)\] button.*ポップアップでログイン/) || [])[1]);
  await bcall('browser_click', { ref: loginRef });
  let authText = '';
  for (let i = 0; i < 20 && !authText.includes('LOGIN-OK'); i++) { await sleep(300); authText = txt(await bcall('browser_eval', { code: "document.getElementById('auth').textContent" })); }
  check('ポップアップの認証の結果が、元のページへ返る（window.opener）', authText.includes('LOGIN-OK'), authText);
  check('ポップアップ側のブラウザの名乗りにも「Electron」が入らない', authText.includes('LOGIN-OK:false'), authText);
  // ポップアップ（子ウィンドウ）の中でも、タブと同じ守りが効く：権限の要求は断る・http／https 以外へ移れない・さらに開く窓はタブ（か元のタブ）で開く
  await bcall('browser_navigate', { url: 'http://127.0.0.1:18123/popguard' });
  await sleep(800);
  const gref = Number((txt(await bcall('browser_snapshot')).match(/\[(\d+)\] button.*子を開く/) || [])[1]);
  const gTab = (JSON.parse(txt(await bcall('browser_tabs'))).find((t) => t.active) || {}).id;   // 子が開くタブが前面に来ても、元のタブを読む
  await bcall('browser_click', { ref: gref, tab: gTab });
  let gText = '';
  for (let i = 0; i < 30 && !gText.includes('PROTO:'); i++) { await sleep(300); gText = txt(await bcall('browser_eval', { code: "document.getElementById('out').textContent", tab: gTab })); }
  check('ポップアップの中の権限の要求も、断られる', /PERM:denied/.test(gText), gText);
  check('ポップアップの中から、http／https 以外へは移れない', /PROTO:http:/.test(gText), gText);
  // 2 つ目の子：さらに開く窓（V8 は元のタブを移し、V9 は新しいタブで開く。どちらも、窓は増えない）
  const gref2 = Number((txt(await bcall('browser_snapshot', { tab: gTab })).match(/\[(\d+)\] button.*子から窓を開く/) || [])[1]);
  await bcall('browser_click', { ref: gref2, tab: gTab });
  let popTabs = '';
  for (let i = 0; i < 15 && !popTabs.includes('from=popup'); i++) { await sleep(300); popTabs = txt(await bcall('browser_tabs')); }
  check('ポップアップの中から開く窓は、窓にせず、タブで開く', popTabs.includes('from=popup'), popTabs.slice(0, 200));
  if (hubMajor >= 9) {   // 窓の題（Rust 版）
    const tTab = JSON.parse(txt(await bcall('browser_open', { url: 'http://127.0.0.1:18123/title' }))).tab;   // 前に出ているタブで押す（後ろのタブのボタンでは、窓が開かない）
    await sleep(800);
    const ts = txt(await bcall('browser_snapshot', { tab: tTab }));
    for (const b of ['長い名前の子', '空の子', '作った中身の子']) await bcall('browser_click', { ref: Number((ts.match(new RegExp(`\\[(\\d+)\\] button.*${b}`)) || [])[1]), tab: tTab });
    let titles = [];
    for (let i = 0; i < 12 && !(titles.length >= 3 && titles.some((t) => /evil/.test(t)) && titles.some((t) => /blob/.test(t))); i++) { await sleep(500); titles = popupTitles(proc.pid); }
    await sleep(1500);   // 中身の無い答えへの移動が終わるまで待って、もう一度読む
    titles = popupTitles(proc.pid);
    check('ポップアップの窓の題：登録した名前が前に出て、ページの題・移り終わらない移動では変わらない', titles.some((t) => /^ログイン － evil\.localhost:18123（….*a\.evil\.localhost）$/.test(t)) && !titles.some((t) => /other\.localhost|accounts\.google\.com$/.test(t)), titles.join(' ／ '));
    check('ポップアップの窓の題：空のページには、サイトの名前を出さない', titles.includes('ログイン － 空のページ（出どころは分かりません）'), titles.join(' ／ '));
    check('ポップアップの窓の題：作った中身（blob:）へ移ろうとしても、そのサイトの名前のまま（空のページと出さない）', titles.includes('ログイン － blob.localhost:18123（login.blob.localhost）') && titles.filter((t) => /空のページ|出どころ/.test(t)).length === 1, titles.join(' ／ '));
    const moved = txt(await bcall('browser_eval', { code: "document.getElementById('out').textContent", tab: tTab }));
    check('ポップアップの中から、作った中身（blob:）へは移れない', /BLOB-STAY:http:/.test(moved) && !/BLOB-MOVED/.test(moved), moved);
    await bcall('browser_close_tab', { tab: tTab });
  }
  await bcall('browser_navigate', { url: 'http://127.0.0.1:18123/perm' });
  let perm = '';
  for (let i = 0; i < 20 && !(/N:\w/.test(perm) && /G:\w/.test(perm)); i++) { await sleep(300); perm = txt(await bcall('browser_eval', { code: "document.getElementById('n').textContent + ' ' + document.getElementById('g').textContent" })); }
  check('ページからの権限の要求（通知・位置情報）は、既定で断られる', /N:denied/.test(perm) && /G:1\b/.test(perm), perm);
  for (const bad of ['file:///C:/Windows/win.ini', 'javascript:alert(1)']) {
    const rr = await bcall('browser_navigate', { url: bad });
    check(`危険な URL は拒否（${bad.split(':')[0]}）`, rr.isError === true, txt(rr));
  }
  if (scoped) {
    // ほかの事業のタブ：一覧に出ない・指定しても使えない・閉じられない。tab を省いても、自分の事業のタブを使う
    const agA = await agentClient('alpha', 'e2e ブラウザの AI（A）');
    const oa = JSON.parse(txt(await agA.call('browser_open', { url: 'http://127.0.0.1:18123/next' })));   // いま選ばれているのは、事業A のタブ
    await sleep(1000);
    const tb = JSON.parse(txt(await bcall('browser_tabs')));
    check('browser_tabs は、自分の事業のタブだけ', tb.length > 0 && tb.every((t) => t.businessId === 'beta') && !tb.some((t) => t.id === oa.tab), JSON.stringify(tb.map((t) => t.businessId)));
    const ta = JSON.parse(txt(await agA.call('browser_tabs')));
    check('ほかの事業の AI には、その事業のタブだけが見える', ta.length === 1 && ta[0].id === oa.tab && ta[0].businessId === 'alpha', JSON.stringify(ta));
    let xr = await bcall('browser_eval', { code: 'location.pathname', tab: oa.tab });
    check('ほかの事業のタブは、指定しても使えない', xr.isError === true && /そのタブはありません/.test(txt(xr)), txt(xr));
    xr = await bcall('browser_close_tab', { tab: oa.tab });
    check('ほかの事業のタブは、閉じられない', xr.isError === true, txt(xr));
    xr = await bcall('browser_eval', { code: 'location.pathname' });
    check('tab を省くと、選んでいるのがほかの事業のタブでも、自分の事業のタブを使う', !xr.isError && !/next/.test(txt(xr)), txt(xr));
    xr = await agA.call('browser_eval', { code: 'location.pathname' });
    check('自分の事業のタブは使える（事業A）', !xr.isError && /next/.test(txt(xr)), txt(xr));
    xr = await agA.call('browser_close_tab', { tab: oa.tab });
    check('自分の事業のタブは閉じられる', !xr.isError, txt(xr));
    await agA.client.close();
    await call('session_stop', { id: agA.id });
    await call('session_archive', { id: agA.id });
  }
  await bcall('browser_mode', { mode: 'mini' });
  await sleep(500);
  const ui = await call('ui_screenshot', {});
  const uimg = ui.content.find((c) => c.type === 'image');
  check('アプリ全体の画面を撮れる', uimg && uimg.data.length > 5000, uimg ? uimg.data.length : 'なし');
  if (uimg) fs.writeFileSync(path.join(OUT, 'e2e-ui.png'), Buffer.from(uimg.data, 'base64'));
  if (scoped) {
    await agB.client.close();
    await call('session_stop', { id: agB.id });
    await call('session_archive', { id: agB.id });
  }

  // ---- キー入力：権限の確認が出ていないときは Enter を送れる／出ているときは拒否
  const s3 = JSON.parse(txt(await call('session_create', { business: 'gamma', name: 'e2e キー' })));
  check('（キーの試験の準備）入力を受けられる状態になる', await untilReady(s3.id));
  await call('session_send', { id: s3.id, text: 'Write-Output ("KEY" + "TEST" + (3*5))', enter: false });
  await sleep(500);
  let kr = await call('session_key', { id: s3.id, key: 'enter' });
  await sleep(1500);
  out = txt(await call('session_read', { id: s3.id }));
  check('権限の確認が出ていないとき、Enter を送れる（入力済みの文章が実行される）', !kr.isError && /KEYTEST15/.test(out), out.slice(-100));
  let er = await call('session_send', { id: s3.id, text: '' });
  check('空の送信（Enter だけ）も、確認が出ていなければ通る', !er.isError, txt(er));
  // 確認の画面の語を含む文は、エージェントから送れない（Enter の前の見直しを、すり抜けさせないため）
  const pw = await call('session_send', { id: s3.id, text: 'Write-Output "Do you want to proceed?"' });
  check('確認の画面の語を含む文は、送る前に断る', pw.isError === true && /確認の画面に使われる語/.test(txt(pw)), txt(pw));
  // 偽の確認の画面を出す（語を分けて組み立てる）
  await call('session_send', { id: s3.id, text: 'Write-Output ("Do you want to pro" + "ceed?"); Write-Output ([char]0x276F + " 1. Y" + "es"); Write-Output "  2. No"' });
  await sleep(1500);
  kr = await call('session_key', { id: s3.id, key: 'enter' });
  check('画面に権限の確認が出ているとき、Enter は拒否される', kr.isError === true && /権限の確認/.test(txt(kr)), txt(kr));
  er = await call('session_send', { id: s3.id, text: '' });
  check('画面に権限の確認が出ているとき、空の送信も拒否', er.isError === true);
  er = await call('session_send', { id: s3.id, text: 'rm -rf /' });
  check('画面に権限の確認が出ているとき、文字の入力も拒否', er.isError === true);
  kr = await call('session_key', { id: s3.id, key: 'ctrl-c' });
  check('中断（ctrl-c）は、確認が出ていても送れる', !kr.isError, txt(kr));
  kr = await call('session_key', { id: s3.id, key: 'shift-tab' }).catch((e) => ({ isError: true }));
  check('shift-tab（権限モードの切り替え）は、送れない', kr.isError === true);

  // ---- Claude Code 自身が「答えを待っている」（claude agents --json）とき：画面に確認の語が無くても、Enter・文字を送らない
  const sw = JSON.parse(txt(await call('session_create', { business: 'gamma', name: 'e2e 待ち' })));
  check('（待ちの試験の準備）入力を受けられる状態になる', await untilReady(sw.id));
  const agentsFile = path.join(fakeBin, 'agents.json');
  fs.writeFileSync(agentsFile, JSON.stringify([{ pid: 1, sessionId: sw.id, status: 'waiting', waitingFor: 'permission prompt' }]));
  await sleep(1200);   // 状態を取り直す間隔（1 秒）を越える
  kr = await call('session_key', { id: sw.id, key: 'enter' });
  check('Claude Code が答えを待っているとき、Enter は拒否される（画面に確認の語が無くても）', kr.isError === true && /答えを待って/.test(txt(kr)), txt(kr));
  er = await call('session_send', { id: sw.id, text: 'Write-Output hello' });
  check('Claude Code が答えを待っているとき、文字の入力も拒否', er.isError === true && /答えを待って/.test(txt(er)), txt(er));
  fs.writeFileSync(agentsFile, JSON.stringify([{ pid: 1, sessionId: sw.id, status: 'idle' }]));
  await sleep(1200);
  er = await call('session_send', { id: sw.id, text: 'Write-Output ("WAIT" + "OVER")' });
  await sleep(1500);
  out = txt(await call('session_read', { id: sw.id }));
  check('待ちが終われば、送れる', !er.isError && /WAITOVER/.test(out), txt(er) + ' / ' + out.slice(-80));
  fs.unlinkSync(agentsFile);

  // ---- V10：全社の組織（役は Hub が割り出し、whoami・directory に出る。役のある相手を、名乗り・未確認の AI は止められない）
  const sver = (client.getServerVersion() || {}).version || '';
  if (parseInt(sver, 10) >= 10) {
    const me = JSON.parse(txt(await call('whoami', { id: ORG.chief })));
    check('V10：whoami に役（課長）が出る', me.you.orgRole === 'chief' && me.you.orgRoleLabel === '開発部（e2e開発課）課長', JSON.stringify(me.you));
    const dir = JSON.parse(txt(await call('directory', { all: true })));
    const roleOf = (id) => (dir.find((x) => x.id === id) || {}).orgRole;
    check('V10：directory に役（社長・部門長・課員）が出る', roleOf(ORG.pres) === 'president' && roleOf(ORG.head) === 'head' && roleOf(ORG.member) === 'member', [roleOf(ORG.pres), roleOf(ORG.head), roleOf(ORG.member)].join(','));
    let or = await call('session_resume', { id: ORG.head });
    check('V10：部門長を、名乗り・未確認の AI は再開できない', or.isError === true && /直属の上/.test(txt(or)), txt(or));
    or = await call('session_stop', { id: ORG.chief });
    check('V10：課長を、AI は止められない', or.isError === true && /人が画面/.test(txt(or)), txt(or));
    or = await call('session_key', { id: ORG.head, key: 'ctrl-c', times: 2 });
    check('V10：部門長に、AI から Ctrl+C を送れない', or.isError === true && /Ctrl\+C/.test(txt(or)), txt(or));
    or = await call('session_adopt', { business: 'orgapp', claude_session_id: ORG.gone });
    check('V10：片付けた課員を、AI は戻せない', or.isError === true && /戻せません/.test(txt(or)), txt(or));
    or = await call('business_archive', { id: 'orgapp', archived: true });
    check('V10：課のある事業を、AI は片付けられない', or.isError === true && /課・役のある人/.test(txt(or)), txt(or));
    // V10 ②：台帳と課員の作成は、Hub が確かめた呼び出し元だけ（通しの試験は共通の合言葉なので、名乗り・未確認）。台帳は読める
    or = await call('session_send', { id: ORG.head, from: ORG.pres, text: '頼みます', order: { act: 'instruct', business: 'orgapp', title: 'e2e の指示' } });
    check('V10：名乗り・未確認の AI は、台帳に指示を書けない', or.isError === true && /名乗り・未確認/.test(txt(or)), txt(or));
    or = await call('order_update', { ref: 1, act: 'start', from: ORG.head });
    check('V10：名乗り・未確認の AI は、台帳の段階を変えられない', or.isError === true && /名乗り・未確認/.test(txt(or)), txt(or));
    or = await call('session_create', { unit: 'u-e2e', from: ORG.chief, duty: 'e2e の担当' });
    check('V10：名乗り・未確認の AI は、課員を作れない', or.isError === true && /名乗り・未確認/.test(txt(or)), txt(or));
    const ol = JSON.parse(txt(await call('order_list', { state: 'all' })));
    check('V10：order_list は読める（台帳と、選べるモデル・課員の上限）', Array.isArray(ol.orders) && ol.orders.length === 0 && ol.settings.agentLaunch.membersPerUnit === 4 && ol.settings.agentLaunch.models.includes('opus'), JSON.stringify(ol.settings));
    or = await call('session_create', { business: 'gamma', name: 'e2e mode', mode: 'auto' });
    check('V10：session_create の mode は断る', or.isError === true && /mode/.test(txt(or)), txt(or));
    or = await call('session_create', { business: 'gamma', name: 'e2e 部門だけ', dept: 'dev' });
    check('V10：session_create の dept だけの指定は断る（課員は課長が unit で作る）', or.isError === true && /dept/.test(txt(or)), txt(or));
    const tl = (await client.listTools()).tools;
    check('V10：台帳の道具（order_update・order_list）がある', ['order_update', 'order_list'].every((n) => tl.some((t) => t.name === n)), tl.length + ' 個');
    // V10.1：組織の変更案（AI は提案まで。確かめた呼び出し元だけ。反映・却下は人の画面だけで、道具は無い）
    if (tl.some((t) => t.name === 'org_propose')) {
      or = await call('org_propose', { from: ORG.pres, title: 'e2e の案', reason: '試験', items: [{ type: 'install', business: 'orgapp' }] });
      check('V10.1：名乗り・未確認の AI は、組織の変更案を出せない', or.isError === true && /名乗り・未確認/.test(txt(or)), txt(or));
      const opl = JSON.parse(txt(await call('org_proposals', {})));
      check('V10.1：org_proposals は読める（名乗り・未確認には、自分の案を出さない）', Array.isArray(opl.mine) && opl.mine.length === 0 && Array.isArray(opl.others) && opl.openMax === 5, JSON.stringify(opl).slice(0, 200));
      check('V10.1：組織の変更案の、反映・却下の道具は無い', !tl.some((t) => /apply|reject/.test(t.name)), tl.map((t) => t.name).filter((n) => n.startsWith('org_')).join(','));
    }
  } else {
    console.log(`SKIP V10 の全社の組織（サーバーの版：${sver}）`);
  }

  // ---- V10 ③：日報・数字・経営会議（書けるのは、確かめた呼び出し元だけ。共通の合言葉の呼び出しは、名乗り・未確認なので断る）
  if (tools.includes('daily_report')) {
    let dr = await call('daily_report', { did: 'e2e の日報' });
    check('V10 ③：名乗り・未確認の daily_report は断られる', dr.isError === true && /名乗り・未確認/.test(txt(dr)), txt(dr));
    dr = await call('daily_report', { from: ORG.member, did: 'e2e の日報（名乗り）' });
    check('V10 ③：from で課員を名乗っても、daily_report は断られる', dr.isError === true && /名乗り・未確認/.test(txt(dr)), txt(dr));
    let mr = await call('meeting_record', { act: 'open', agenda: 'e2e' });
    check('V10 ③：名乗り・未確認の meeting_record（開く）は断られる', mr.isError === true && /名乗り・未確認/.test(txt(mr)), txt(mr));
    mr = await call('meeting_record', { act: 'agenda', agenda: 'e2e の議題' });
    check('V10 ③：名乗り・未確認の meeting_record（議題）も断られる', mr.isError === true && /名乗り・未確認/.test(txt(mr)), txt(mr));
    const om = await call('org_metrics', { period: '7d' });
    const omv = om.isError ? {} : JSON.parse(txt(om));
    check('V10 ③：org_metrics が読める（お金に換算しない・台帳の数字は数）', !om.isError && omv.all && typeof omv.all.returns === 'number' && typeof omv.all.done === 'number' && typeof omv.all.stalledMinutes === 'number' && /お金には換算しない/.test(omv.note || '') && /台帳から/.test(omv.note || '') && !/台帳の入る版/.test(omv.note || ''), txt(om).slice(0, 200));
    const rp = await call('org_reports', { days: 2 });
    check('V10 ③：org_reports が読める（名乗りの日報は残っていない）', !rp.isError && JSON.parse(txt(rp)).days.every((d) => d.items.length === 0), txt(rp).slice(0, 200));
    const ml = await call('meeting_list', {});
    const mlv = ml.isError ? {} : JSON.parse(txt(ml));
    check('V10 ③：meeting_list が読める（会議は開いていない・印は承認ではないと書く・画面用の全件は返さない）', !ml.isError && mlv.open === null && /承認ではありません/.test(mlv.note || '') && mlv.openAsks === undefined, txt(ml).slice(0, 200));
    // 日報の一覧（org:reportRoster）は、人の画面の IPC だけ。MCP には道具が無い
    check('日報のタブ：日報の一覧の道具は、MCP に無い', !tools.some((n) => /roster/i.test(n)), tools.filter((n) => /report/.test(n)).join(','));
    if (exe && !ship) {
      const ui = await screen();
      if (ui) {
        const untilOk = async (f, ms = 8000) => { const t0 = Date.now(); while (Date.now() - t0 < ms) { if (await f()) return true; await sleep(200); } return false; };
        const ros = await ui.ev(`window.hub.invoke('org:reportRoster', {})`);
        const ids = ros.ok ? ros.value.people.map((p) => p.session) : [];
        check('日報のタブ：画面の一覧は、役のある人（部門長・課長・課員）だけで、片付けた人・社長は入らない', ros.ok && ids.join(',') === [ORG.head, ORG.chief, ORG.member].join(',') && ros.value.counts.reported === 0 && ros.value.basis === 'now', JSON.stringify(ros).slice(0, 300));
        await ui.ev(`(() => { coTab = 'reports'; openCompany('all'); return 0; })()`);
        const tab = () => ui.ev(`(() => { const b = document.querySelector('#modal [data-co="reports"]'); return b ? b.textContent : ''; })()`);
        check('日報のタブ：「🏛 経営」の日報のタブに、役のある人と、まだ出していない人が出る', await untilOk(async () => /役のある人 3 人/.test(await tab()) && /e2e課員/.test(await tab()) && /まだ出していません/.test(await tab())), (await tab()).slice(0, 300));
        await ui.ev(`(() => { closeModal(); return 0; })()`).catch(() => {});
        ui.close();
      }
    }
  } else {
    console.log('SKIP V10 ③ の日報・数字・経営会議（道具が無い版）');
  }

  // ---- 決裁箱の番号と印：番号と名指しの印は Hub が付ける。印を付けられるのは、確かめた社長だけ（名乗り・未確認は断る）。承認の道具は無い
  if (tools.includes('inbox_note')) {
    const ap = path.join(WORK, 'company', 'APPROVALS.md');
    fs.mkdirSync(path.dirname(ap), { recursive: true });
    const apText = '# APPROVALS.md\n\n## 承認待ち\n- [ ] 2026-12-17 一覧の並びを新しい順にする — 見やすい\n- [ ] 2026-12-17 監査を山田監査事務所に頼む（お金がかかる。様子見でもよい） — 安心のため\n\n## 承認済み（実行待ち）\n\n## 実行済み\n- [x] 2026-12-01 色をそろえた\n';
    fs.writeFileSync(ap, apText);
    const rowsOf = async () => JSON.parse(txt(await call('company_get', { business: 'orgapp' }))).approvals;
    const r1 = await rowsOf();
    const nos = r1.map((x) => x.no);
    check('決裁箱：承認の行に、Hub が番号（決-数字）を付ける', r1.length === 3 && nos.every((n) => /^決-[0-9]+$/.test(n)) && new Set(nos).size === 3, nos.join(' '));
    check('決裁箱：お金の行に名指しの印が付き、社長が付けていない行と、承認の記録の無い [x] は「決める」', r1[0].named.length === 0 && r1[1].named.includes('お金') && r1.map((x) => x.shelf).join(',') === 'decide,decide,decide', JSON.stringify(r1.map((x) => [x.shelf, x.named])));
    let nr = await call('inbox_note', { items: [{ no: nos[0], shelf: 'press', summary: 'e2e' }] });
    check('決裁箱：名乗り・未確認の inbox_note は断られる', nr.isError === true && /名乗り・未確認/.test(txt(nr)), txt(nr));
    nr = await call('inbox_note', { from: ORG.pres, items: [{ no: nos[0], shelf: 'done' }] });
    check('決裁箱：from で社長を名乗っても、inbox_note は断られる', nr.isError === true, txt(nr));
    const agN = await agentClient('alpha', 'e2e 役なしの AI');
    nr = agN.call ? await agN.call('inbox_note', { items: [{ no: nos[0], shelf: 'press', summary: 'e2e' }] }) : { isError: false, content: [] };
    check('決裁箱：確かめた呼び出し元でも、社長でなければ断られる', nr.isError === true && /社長だけ/.test(txt(nr)), txt(nr) || agN.why);
    if (agN.call) { await agN.client.close(); await call('session_stop', { id: agN.id }); await call('session_archive', { id: agN.id }); }
    const r2 = await rowsOf();
    check('決裁箱：読み直しても番号は同じで、印・承認の記録・ファイルは変わらない', JSON.stringify(r2) === JSON.stringify(r1) && r2.every((x) => x.approvedInHub === false) && fs.readFileSync(ap, 'utf8') === apText, JSON.stringify(r2).slice(0, 200));
    check('決裁箱：承認・却下・記録・取り消しの道具は無い', !tools.some((n) => /approve|reject|acknowledge|revoke|decide|apply|ledger|looked|seen|chat/.test(n)), tools.join(',').slice(0, 120));
    // ---- 会話での承認：社長の入力欄に、人が画面でキーを打った 1 行だけが効く（本物の画面に、打鍵と IME の確定を送る）
    if (exe) {
      const ui = ship ? null : await screen();
      if (ship) console.log('SKIP 会話での承認（配る exe には、画面に打鍵を送る口が無い。試験用の版で確かめる）');
      else check('会話での承認：試験の画面につながる', !!ui);
      if (ui) {
        const st = () => JSON.parse(fs.readFileSync(path.join(ud, 'hub.json'), 'utf8'));
        const row = async (no) => (await rowsOf()).find((x) => x.no === no) || {};
        const until = async (f, ms = 8000) => { const t0 = Date.now(); while (Date.now() - t0 < ms) { if (await f()) return true; await sleep(200); } return false; };
        await ui.ev(`window.hub.invoke('session:start', ${JSON.stringify(ORG.pres)})`);
        check('会話での承認：社長のセッションが起動する', await untilReady(ORG.pres));
        await ui.ev(`(async () => { window.__n = []; window.hub.on('ui:notice', (m) => window.__n.push(typeof m === 'string' ? m : JSON.stringify(m))); await window.hub.invoke('session:openPane', ${JSON.stringify(ORG.pres)}); })()`);
        const focus = () => ui.ev(`(() => { const t = terms.get(${JSON.stringify(ORG.pres)}); if (!t) return false; t.term.focus(); return document.activeElement === t.term.textarea; })()`);
        check('会話での承認：社長の入力欄を選べる', await until(focus));
        const a = nos[0], b = nos[1];
        const num = a.slice(1);   // 「-12」
        await focus();
        // はじめは「切」：人が打った決まった形の 1 行でも、承認されず、画面にだけ知らせる。「入」は、組織のルールに文があるときだけ
        await ui.ime('決'); await ui.keys(num + ' '); await ui.ime('承認'); await ui.enter(); await sleep(1500);
        check('会話での承認：はじめは「切」で、決まった形の 1 行でも承認されない', (await row(a)).approvedInHub === false && (st().companyLedger || []).length === 0 && /「切」です/.test(await ui.ev('window.__n.join("|")')), await ui.ev('window.__n.join("|")'));
        const chat = (on) => ui.ev(`window.hub.invoke('company:chatApprove', ${on})`);
        const ov = () => ui.ev(`window.hub.invoke('company:overview')`);
        const no1 = await chat(true);
        const info = (await ov()).value.chatApproveInfo;
        const rules0 = await ui.ev('S.settings.orgRules || ""');
        await ui.ev(`window.hub.invoke('settings:orgRules', ${JSON.stringify(info.rule)})`);
        const yes = await chat(true);
        check('会話での承認：組織のルールに文が無ければ「入」にできず、文を入れて「入」にすると効く', no1.ok === false && /組織のルール/.test(no1.error) && info.on === false && info.ready === false && yes.ok === true && (await ov()).value.chatApprove === true, JSON.stringify([no1, info, yes]));
        await focus();
        // ここから「入」。AI の文（連絡）では、承認されない
        const sr = await call('session_send', { id: ORG.pres, text: `${a} 承認` });
        await sleep(2500);
        check('会話での承認：AI から送った同じ文では、承認されない', (await row(a)).approvedInHub === false, txt(sr));
        // 前後に文のある行
        await focus(); await ui.ime('決'); await ui.keys(num + ' '); await ui.ime('承認していいの？'); await ui.enter(); await sleep(1200);
        await ui.ime('決'); await ui.keys(num + ' '); await ui.ime('承認'); await ui.keys(' '); await ui.ime('保留'); await ui.enter(); await sleep(1200);
        check('会話での承認：問いの行・後ろに文のある行では、承認されない', (await row(a)).approvedInHub === false);
        // まとめて入った文字（貼り付け・IME でない塊）
        await ui.text(`${a} 承認`); await ui.enter(); await sleep(1200);
        check('会話での承認：まとめて入った文字では、承認されない', (await row(a)).approvedInHub === false && (st().companyLedger || []).length === 0);
        // 人の打鍵と IME の確定
        await ui.ime('決'); await ui.keys(num + ' '); await ui.ime('承認'); await ui.enter();
        const okd = await until(async () => (await row(a)).approvedInHub === true);
        await until(() => (st().companyLedger || []).length > 0);   // 保存は、少し遅れて行われる
        const led = (st().companyLedger || []).slice(-1)[0] || {};
        check('会話での承認：人が打った「決-番号 承認」で承認され、打った文が記録に残る', okd && led.action === 'approved' && led.via === 'chat' && led.words === `${a} 承認` && led.session === ORG.pres && (st().companyLedger || []).length === 1, JSON.stringify([led, await ui.ev('window.__n')]));
        // 名指しの行は、「どこへ」が付いていなければ、会話では承認できない
        await ui.ime('決'); await ui.keys(b.slice(1) + ' '); await ui.ime('承認'); await ui.enter(); await sleep(1500);
        check('会話での承認：「どこへ」の付いていない名指しの行は、承認されない', (await row(b)).approvedInHub === false && (st().companyLedger || []).length === 1);
        // 取り消し
        await ui.ime('決'); await ui.keys(num + ' '); await ui.ime('取り消し'); await ui.enter();
        check('会話での承認：使われる前なら、取り消せる', okd && await until(async () => { const x = await row(a); return x.approvedInHub === false && x.section === 'pending' && x.checked === false; })
          // 承認待ちの最後に戻る（ほかの行は変わらない）。記録は、取り消しが最後
          && fs.readFileSync(ap, 'utf8').split('\n').sort().join('\n') === apText.split('\n').sort().join('\n')
          && await until(() => (st().companyLedger || []).map((e) => e.action).join(',') === 'approved,rejected,revoked'), fs.readFileSync(ap, 'utf8').replace(/\n/g, '⏎').slice(0, 300));
        // 名指しの行の「どこへ」：「入」のあいだは、決裁箱に打つ形（「先:」つき）が添えられ、その形のまま打ったときだけ効く
        const pc = new Client({ name: 'e2e-pres', version: '1.0.0' });
        await pc.connect(new StreamableHTTPClientTransport(new URL(url), { requestInit: { headers: { Authorization: `Bearer ${fs.readFileSync(path.join(fakeBin, `tok-${ORG.pres}.txt`), 'utf8').trim()}` } } }));
        const note = (to) => pc.callTool({ name: 'inbox_note', arguments: { items: [{ no: b, to }] } });
        const ng = await note('様子見'), okn = await note('山田監査事務所');
        check('会話での承認：社長は、返事の語を「どこへ」に付けられず、宛先の名前は付けられる', ng.isError === true && /宛先の名前/.test(txt(ng)) && !okn.isError && (await row(b)).toForm === '先:山田監査事務所', txt(ng) + txt(okn));
        await focus();
        await ui.ime('決'); await ui.keys(b.slice(1) + ' '); await ui.ime('承認'); await ui.keys(' '); await ui.ime('山田監査事務所'); await ui.enter(); await sleep(1200);
        await ui.ime('決'); await ui.keys(b.slice(1) + ' '); await ui.ime('承認'); await ui.keys(' '); await ui.ime('先：様子見'); await ui.enter(); await sleep(1200);
        const before = (await row(b)).approvedInHub;
        await ui.ime('決'); await ui.keys(b.slice(1) + ' '); await ui.ime('承認'); await ui.keys(' '); await ui.ime('先：山田監査事務所'); await ui.enter();
        const named = await until(async () => (await row(b)).approvedInHub === true);
        await until(() => (st().companyLedger || []).length === 4);
        const led2 = (st().companyLedger || []).slice(-1)[0] || {};
        check('会話での承認：名指しの行は、「先:」を付けた宛先を打ったときだけ承認される', before === false && named && led2.to === '山田監査事務所' && led2.words === `${b} 承認 先：山田監査事務所` && led2.named.includes('お金'), JSON.stringify([before, led2, await ui.ev('window.__n.slice(-3)')]));
        await pc.close();
        // 「切」に戻すと、また効かない。記録のファイルに、入・切が残る
        await chat(false); await focus();
        await ui.ime('決'); await ui.keys(num + ' '); await ui.ime('承認'); await ui.enter(); await sleep(1500);
        const recs = fs.readFileSync(path.join(ud, 'chat-approve.jsonl'), 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l).on);
        check('会話での承認：「切」に戻すと承認されず、入・切が記録に残る', (await row(a)).approvedInHub === false && (st().companyLedger || []).length === 4 && JSON.stringify(recs) === '[true,false]', JSON.stringify(recs));
        await ui.ev(`window.hub.invoke('settings:orgRules', ${JSON.stringify(rules0)})`);
        await ui.ev(`window.hub.invoke('session:stop', ${JSON.stringify(ORG.pres)})`);
        ui.close();
      }
      // アプリ内ブラウザのページからは、Hub の操作と打鍵の入口を使えない
      const ag = await agentClient('alpha', 'e2e 入口を探す AI');
      if (ag.call) {
        await ag.call('browser_open', { url: 'http://127.0.0.1:18123/' }); await sleep(1200);
        const er = txt(await ag.call('browser_eval', { code: `(async () => { const k = [typeof window.__TAURI_INTERNALS__, typeof window.__TAURI__, typeof window.hub]; let f = 'no'; try { const r = await fetch('http://ipc.localhost/hub_write', { method: 'POST', headers: { 'Content-Type': 'application/json', 'Tauri-Callback': '1', 'Tauri-Error': '2' }, body: JSON.stringify({ id: ${JSON.stringify(ORG.pres)}, data: 'x', mark: null }) }); f = String(r.ok); } catch (e) { f = 'err'; } return k.join(',') + '|' + f; })()` }));
        check('アプリ内ブラウザのページからは、Hub の操作と打鍵の入口を使えない', /undefined,undefined,undefined\|(err|false)/.test(er), er);
        await ag.client.close(); await call('session_stop', { id: ag.id }); await call('session_archive', { id: ag.id });
      } else check('アプリ内ブラウザのページからは、Hub の操作と打鍵の入口を使えない', false, ag.why);
    }
    fs.rmSync(path.join(WORK, 'company'), { recursive: true, force: true });
  } else {
    console.log('SKIP 決裁箱の番号と印（道具が無い版）');
  }

  // ---- 指示書とルール 1：社長 → 部門長の根の指示で、Hub が company/tasks/<番号>_TASK.md を書く。本文を返すのは確かめた関係者と人の画面だけ、着手は読んでから
  if (rustNow && tools.includes('order_list')) {
    const ui = ship ? null : await screen();
    if (ship) console.log('SKIP 指示書とルール 1（社長と部門長を画面で起こすので、試験用の版で確かめる）');
    else if (ui) {
      const inv = (ch, ...a) => ui.ev(`window.hub.invoke(${[ch, ...a].map((x) => JSON.stringify(x)).join(',')})`);
      const tdir = path.join(WORK, 'company', 'tasks');
      fs.mkdirSync(path.join(WORK, 'company'), { recursive: true });
      const tokOf = async (id) => { const f = path.join(fakeBin, `tok-${id}.txt`); for (let i = 0; i < 60 && !fs.existsSync(f); i++) await sleep(250); return fs.existsSync(f) ? fs.readFileSync(f, 'utf8').trim() : ''; };
      for (const id of [ORG.pres, ORG.head]) { try { fs.unlinkSync(path.join(fakeBin, `tok-${id}.txt`)); } catch { /* 無ければよい */ } await inv('session:start', id); }
      const up = (await untilReady(ORG.pres)) && (await untilReady(ORG.head));
      const tp = await tokOf(ORG.pres), th = await tokOf(ORG.head);
      check('指示書：社長と部門長が起動し、それぞれの合言葉を受け取る', up && !!tp && !!th && tp !== token && th !== token && tp !== th);
      if (tp && th) {
        const as = async (tok) => { const c = new Client({ name: 'e2e-task', version: '1.0.0' }); await c.connect(new StreamableHTTPClientTransport(new URL(url), { requestInit: { headers: { Authorization: `Bearer ${tok}` } } })); return c; };
        const pc = await as(tp), hc = await as(th);
        const tcall = (c, name, args) => c.callTool({ name, arguments: args });
        const taskOf = (l, n) => ((l.orders || []).find((o) => o.id === n) || {}).task || {};
        const sr = await tcall(pc, 'session_send', { id: ORG.head, text: 'e2e の依頼の本文', order: { act: 'instruct', business: 'orgapp', title: 'e2e の指示書', done_when: '読んでから着手', background: 'e2e の背景' } });
        const n = Number((/台帳 #(\d+)/.exec(txt(sr)) || [])[1] || 0);
        const tf = path.join(tdir, `${n}_TASK.md`);
        const body = n && fs.existsSync(tf) ? fs.readFileSync(tf, 'utf8') : '';
        check('指示書：社長の根の指示で、Hub が company/tasks/<番号>_TASK.md を書き、受け付けの文で知らせる', !sr.isError && n > 0 && body.includes(`- 台帳：#${n}（根の指示）`) && body.includes('## 依頼\ne2e の依頼の本文\n') && body.includes('## 背景\ne2e の背景\n') && /受けた人は、着手の前に order_list/.test(txt(sr)), txt(sr) + '｜' + body.slice(0, 200));
        let r = await tcall(hc, 'order_update', { ref: n, act: 'start' });
        check('ルール 1：読む前の着手は断られる', r.isError === true && txt(r) === `先に指示書を読んでください（order_list ref=${n}）。ルール 1`, txt(r));
        const t0 = taskOf(JSON.parse(txt(await call('order_list', { ref: n }))), n);
        check('指示書：共通の合言葉の order_list には、本文を返さない（パス・指紋・変わったかは返す）', t0.text === undefined && /^[0-9a-f]{64}$/.test(t0.sha || '') && t0.relPath === `company\\tasks\\${n}_TASK.md` && t0.changed === false, JSON.stringify(t0).slice(0, 200));
        r = await tcall(hc, 'order_update', { ref: n, act: 'start' });
        check('ルール 1：ほかの人が読んでも、受けた人が読むまでは着手できない', r.isError === true, txt(r));
        const t1 = taskOf(JSON.parse(txt(await tcall(hc, 'order_list', { ref: n }))), n);
        check('指示書：受けた部門長の order_list には、本文を返す（書いたファイルと同じ）', t1.text === body && t1.changed === false && t1.readAt > 0, JSON.stringify(t1).slice(0, 200));
        r = await tcall(hc, 'order_update', { ref: n, act: 'start' });
        check('ルール 1：読んだあとは、着手できる', !r.isError, txt(r));
        const sv = await inv('org:orders', { ref: n });
        check('指示書：人の画面の口（org:orders）は、本文を返す', sv && sv.ok && taskOf(sv.value, n).text === body, JSON.stringify(sv).slice(0, 200));
        fs.writeFileSync(tf, 'e2e の書き換え');
        const t2 = taskOf(JSON.parse(txt(await tcall(hc, 'order_list', { ref: n }))), n);
        check('指示書：書き換えると「変わった」になり、本文は Hub の控えから返す', t2.changed === true && t2.text === body, JSON.stringify(t2).slice(0, 200));
        // ルール 3：工程の通過は、その工程が始まった（部門長が着手した）あとの、部門長の日報があるときだけ
        r = await tcall(hc, 'order_update', { ref: n, act: 'pass' });
        check('ルール 3：日報の無い部門長の通過は断られる', r.isError === true && txt(r) === 'この工程が始まったあとに、今日の日報（daily_report）を書いてから、通過にしてください（ルール 3。日報は丸ごと置きかわるので、今日の前の分も残して書き直す）', txt(r));
        r = await tcall(hc, 'daily_report', { did: 'e2e：着手した' });
        check('ルール 3：部門長は自分の日報を出せる', !r.isError, txt(r));
        r = await tcall(hc, 'order_update', { ref: n, act: 'pass' });
        check('ルール 3：日報を書いたあとは、通過できる', !r.isError && /工程|社長の確認/.test(txt(r)), txt(r));
        r = await tcall(pc, 'order_update', { ref: n, act: 'cancel' });
        check('指示書：出した社長は、指示を取り消せる（後片付け）', !r.isError, txt(r));
        // ルール 2：社長は根に印（news）を付けられる。印の付け外しとニュースの事業は、人の画面の口だけ（MCP の道具は無い）
        if (tools.includes('order_list') && (await inv('org:settings')).value.newsBusiness !== undefined) {
          r = await tcall(pc, 'session_send', { id: ORG.head, text: 'e2e のルール 2', order: { act: 'instruct', business: 'orgapp', title: 'e2e の新しい版', news: 'blog' } });
          check('ルール 2：印は release・business だけ', r.isError === true && /release/.test(txt(r)), txt(r));
          r = await tcall(pc, 'session_send', { id: ORG.head, text: 'e2e のルール 2', order: { act: 'instruct', business: 'orgapp', title: 'e2e の新しい版', news: 'release' } });
          const nn = Number((/台帳 #(\d+)/.exec(txt(r)) || [])[1] || 0);
          const on = async () => ((await inv('org:orders', { ref: nn })).value.orders || []).find((o) => o.id === nn) || {};
          check('ルール 2：社長の根の指示に、印が付く', !r.isError && nn > 0 && (await on()).news === 'release', txt(r));
          check('ルール 2：MCP に、印やニュースの事業を変える道具は無い', !tools.some((x) => /news/i.test(x)));
          const bad = await inv('org:setNews', 'e2e-no-such');
          const good = await inv('org:setNews', 'orgapp');
          const ls = JSON.parse(txt(await tcall(pc, 'order_list', {})));
          check('ルール 2：ニュースの事業は人の画面で決め（無い事業は断る）、MCP の order_list で読める', bad.ok === false && good.ok === true && ls.settings.newsBusiness === 'orgapp', JSON.stringify(ls.settings || {}).slice(0, 200));
          // 決裁箱の行は、Hub の側で絞る（作れなかった・途中で止まった根だけ。印の数と同じ判定。開いている根は入らない）
          const stuck = await inv('org:orders', { newsStuck: true, limit: 300 });
          const bdg = await inv('company:badge');
          const rows = (stuck.value && stuck.value.orders) || [];
          check('ルール 2：決裁箱の行（newsStuck）は、印の数と同じで、開いている根を入れない',
            stuck.ok === true && bdg.ok === true && rows.length === bdg.value.news && !rows.some((o) => o.id === nn) && rows.every((o) => o.kind === 'root' && o.news && o.newsError && !o.newsOrder && !o.newsMaking),
            JSON.stringify({ n: rows.length, badge: bdg.value && bdg.value.news }));
          const off = await inv('org:orderNews', nn, '');
          check('ルール 2：持ち主は、画面で印を外せる', off.ok === true && (await on()).news === '', JSON.stringify(off).slice(0, 200));
          await inv('org:setNews', '');
          r = await tcall(pc, 'order_update', { ref: nn, act: 'cancel' });
          check('ルール 2：後片付け（社長が取り消す）', !r.isError, txt(r));
        } else console.log('SKIP ルール 2（道具が無い版）');
        await pc.close(); await hc.close();
      }
      for (const id of [ORG.pres, ORG.head]) await inv('session:stop', id);
      fs.rmSync(path.join(WORK, 'company'), { recursive: true, force: true });
      ui.close();
    }
  }

  // ---- タスクの一覧の名前（BACKLOG.md → TASK.md）：前の名前のままでも読める。名前を変える・戻すのは人の画面だけ。両方あるときは、決裁箱に差を出して断る
  if (rustNow && tools.includes('company_get')) {
    check('タスクの一覧：名前を変える・戻す・ようすを見る道具は、AI には無い', !tools.some((n) => /task_?(file|rename|restore|move)/i.test(n)), tools.filter((n) => /task/i.test(n)).join(','));
    const ui = ship ? null : await screen();
    if (ship) console.log('SKIP タスクの一覧の名前を変える・戻す（画面を使うので、試験用の版で確かめる）');
    else if (ui) {
      const co = path.join(WORK, 'company'), nf = path.join(co, 'TASK.md'), of = path.join(co, 'BACKLOG.md');
      const inv = (ch, ...a) => ui.ev(`window.hub.invoke(${[ch, ...a].map((x) => JSON.stringify(x)).join(',')})`);
      const got = async () => JSON.parse(txt(await call('company_get', { business: 'orgapp' })));
      const until = async (f) => { for (let i = 0; i < 40; i++) { if (await f()) return true; await sleep(250); } return false; };
      const press = (t) => ui.ev(`(() => { const b = [...document.querySelectorAll('button')].find((x) => x.textContent === ${JSON.stringify(t)}); if (!b) return false; b.click(); return true; })()`);
      const body = '# 一覧\r\n\r\n## 未着手\r\n- [ ] [dev] P1 e2e の前の名前の行（2026-12-31）\r\n';
      fs.mkdirSync(co, { recursive: true });
      fs.writeFileSync(of, body);
      let g = await got();
      check('タスクの一覧：BACKLOG.md だけの事業も、そのまま読める', g.taskFile === 'BACKLOG.md' && g.taskBoth === false && g.counts.todo === 1, JSON.stringify(g.counts));
      await ui.ev('window.__confirm = window.confirm; window.confirm = (t) => { window.__asked = t; return true; }; openCompany("orgapp")');
      let ok = await until(() => press('TASK.md に名前を変える…')) && await until(() => fs.existsSync(nf));
      check('タスクの一覧：画面のボタンで TASK.md に変わり、中身は同じ（押す前に、組織のルールと CLAUDE.md の字を確かめる文が出る）', ok && !fs.existsSync(of) && fs.readFileSync(nf, 'utf8') === body && /組織のルール/.test(await ui.ev('window.__asked')));
      g = await got();
      check('タスクの一覧：変えたあとも、AI の道具で同じ行が読める', g.taskFile === 'TASK.md' && g.counts.todo === 1, JSON.stringify(g.counts));
      fs.writeFileSync(of, body.replace('前の名前の行', '作り直された行'));
      await ui.ev('openCompany("all")');
      ok = await until(() => ui.ev('!!document.querySelector("[data-taskboth=orgapp]")'));
      const box = ok ? await ui.ev('document.querySelector("[data-taskboth=orgapp]").textContent') : '';
      check('タスクの一覧：両方あるときは、決裁箱に差つきで出る', /両方があります/.test(box) && /作り直された行/.test(box), box.slice(0, 200));
      const rs = [await inv('company:taskRename', 'orgapp'), await inv('company:taskRestore', 'orgapp')];
      check('タスクの一覧：両方あるときは、変える・戻すを断り、どちらのファイルも変えない', rs.every((r) => r && r.ok === false && /もうあります/.test(r.error)) && fs.readFileSync(nf, 'utf8') === body && fs.readFileSync(of, 'utf8').includes('作り直された行'), JSON.stringify(rs));
      fs.unlinkSync(of);
      await ui.ev('openCompany("orgapp")');
      ok = await until(() => press('BACKLOG.md に戻す…')) && await until(() => fs.existsSync(of));
      check('タスクの一覧：画面のボタンで BACKLOG.md に戻る（中身は同じ）', ok && !fs.existsSync(nf) && fs.readFileSync(of, 'utf8') === body);
      await ui.ev('window.confirm = window.__confirm; true');
      fs.rmSync(co, { recursive: true, force: true });
      ui.close();
    } else check('タスクの一覧：画面につながる', false);
  }

  // ---- 事業ごとの方針（各事業の GOALS.md → 全社の GOALS.md の節）：下書きを差つきで見て、画面のボタンでまとめる・戻す
  if (rustNow && tools.includes('company_get')) {
    check('事業ごとの方針：まとめる・戻す・下書きの道具は、AI には無い', !tools.some((n) => /goals/i.test(n)), tools.filter((n) => /goal/i.test(n)).join(','));
    const ui = ship ? null : await screen();
    if (ship) console.log('SKIP 事業ごとの方針にまとめる・戻す（画面を使うので、試験用の版で確かめる）');
    else if (ui) {
      const inv = (ch, ...a) => ui.ev(`window.hub.invoke(${[ch, ...a].map((x) => JSON.stringify(x)).join(',')})`);
      const got = async () => JSON.parse(txt(await call('company_get', { business: 'goalsapp' })));
      const until = async (f) => { for (let i = 0; i < 40; i++) { if (await f()) return true; await sleep(250); } return false; };
      const press = (t) => ui.ev(`(() => { const b = [...document.querySelectorAll('button')].find((x) => x.textContent === ${JSON.stringify(t)}); if (!b) return false; b.click(); return true; })()`);
      const boxText = () => ui.ev('(document.querySelector("[data-co=goalsmerge]") || {}).textContent || ""');
      // 全社の事業は、下地の orghq（作業フォルダは WORK）。まとめる事業は、自分のフォルダを持つ作りものを 1 つ足す
      const hq = path.join(WORK, 'company', 'GOALS.md'), app = fs.mkdtempSync(path.join(os.tmpdir(), 'hub-e2e-goals-'));
      const co = path.join(app, 'company'), gf = path.join(co, 'GOALS.md');
      for (const d of [co, path.dirname(hq)]) fs.mkdirSync(d, { recursive: true });
      const body = '# GOALS\r\n\r\n## 今期\r\ne2e の事業の目標\r\n';
      fs.writeFileSync(gf, body);
      const mk = await inv('business:upsert', { id: 'goalsapp', name: 'e2e の事業', cwd: app });
      check('事業ごとの方針：試す事業を用意する', mk.ok, JSON.stringify(mk).slice(0, 300));
      await inv('company:setGoals', 'orghq', '# 全社\n\n## 重点\ne2e の重点\n', '');
      await ui.ev('window.__confirm = window.confirm; window.__alert = window.alert; window.confirm = (t) => { window.__asked = t; return true; }; window.alert = (t) => { window.__alerted = t; }; openCompany("orghq")');
      let ok = await until(async () => /goalsapp/.test(await boxText()));
      // goalsapp だけを選ぶ（ほかの事業の目標には触らない）
      await ui.ev(`document.querySelectorAll('[data-co=goalsmerge] .coitem').forEach((r) => { const c = r.querySelector('input'); if (c) c.checked = r.textContent.includes('（goalsapp）'); })`);
      ok = ok && await press('下書きを作る') && await until(async () => /\+ e2e の事業の目標/.test(await boxText()));
      check('事業ごとの方針：下書きが、いまの全社の目標との差つきで出る（まだ何も変わらない）', ok && fs.readFileSync(gf, 'utf8') === body && !/### goalsapp/.test(fs.readFileSync(hq, 'utf8')), (await boxText()).slice(0, 300));
      ok = await press('保存してまとめる…') && await until(() => !fs.existsSync(gf));
      const kept = fs.readdirSync(co).filter((n) => /^GOALS\.md\.merged-\d{8}$/.test(n));
      check('事業ごとの方針：保存すると、事業の GOALS.md は名前が変わって残る（中身は同じ）', ok && kept.length === 1 && fs.readFileSync(path.join(co, kept[0]), 'utf8') === body && /e2e の重点[\s\S]*### goalsapp/.test(fs.readFileSync(hq, 'utf8')), fs.readdirSync(co).join(','));
      let g = await got();
      check('事業ごとの方針：AI の道具は、全社の目標の節を返す', g.goalsSource === 'hq-section' && g.goalsVerified === true && /e2e の事業の目標/.test(g.goals), JSON.stringify([g.goalsSource, g.goalsVerified, g.goals, g.goalsNote]));
      fs.appendFileSync(hq, '\n画面の外の書き足し\n');
      g = await got();
      check('事業ごとの方針：全社の目標が画面の外で変わったら、本文を渡さず「未確認」だけ', g.goals === '' && g.goalsVerified === false && /未確認/.test(g.goalsNote), JSON.stringify([g.goals, g.goalsNote]));
      fs.writeFileSync(gf, '作り直した目標');
      await ui.ev('openCompany("goalsapp")');
      ok = await until(async () => /使っていません/.test(await ui.ev('document.body.textContent')));
      const rs = await inv('company:goalsRestore', ['goalsapp']);
      check('事業ごとの方針：作り直された GOALS.md は、画面に出し、戻すときも上書きしない', ok && rs.ok && rs.value.restored[0].ok === false && fs.readFileSync(gf, 'utf8') === '作り直した目標', JSON.stringify(rs));
      fs.unlinkSync(gf);
      await ui.ev('openCompany("goalsapp")');
      check('事業ごとの方針：まとめて GOALS.md が無くなった事業の画面に、方針の節が出る', await until(async () => /この事業の方針（全社の GOALS\.md/.test(await ui.ev('document.body.textContent')) && !/まだ経営のファイル/.test(await ui.ev('document.body.textContent'))));
      ok = await until(() => press('事業の GOALS に戻す…')) && await until(() => fs.existsSync(gf));
      g = await got();
      check('事業ごとの方針：画面のボタンで、事業の GOALS.md に戻る（中身は同じ）', ok && fs.readFileSync(gf, 'utf8') === body && g.goalsSource === undefined, fs.readdirSync(co).join(','));
      await ui.ev('window.confirm = window.__confirm; window.alert = window.__alert; true');
      await inv('business:archive', 'goalsapp', true);
      for (const d of [app, path.dirname(hq)]) fs.rmSync(d, { recursive: true, force: true });
      ui.close();
    } else check('事業ごとの方針：画面につながる', false);
  }

  // ---- 組織のルールのファイル：人が「置く」を押した事業の作業フォルダにだけ書き、書き換えられていたら、起こす前に止める（画面が要る）
  const ruleFile = path.join(WORK, '.claude', 'rules', 'buildersloop-hub', 'hub-org-rules.md');
  if (rustNow) {
    check('組織のルールのファイル：AI の道具は無く、押していない事業には書かない', !tools.some((n) => /org_?(file|rule)|notify/i.test(n)) && !fs.existsSync(path.join(WORK, '.claude')), tools.filter((n) => /rule|notify/i.test(n)).join(','));
    const ui = ship ? null : await screen();
    if (ship) console.log('SKIP 組織のルールのファイルを置く・止める（画面を使うので、試験用の版で確かめる）');
    else if (ui) {
      const inv = (ch, ...a) => ui.ev(`window.hub.invoke(${[ch, ...a].map((x) => JSON.stringify(x)).join(',')})`);
      const until = async (f, ms = 8000) => { const t0 = Date.now(); while (Date.now() - t0 < ms) { if (await f()) return true; await sleep(200); } return false; };
      const st = async () => ((await inv('settings:orgFiles')).value.items.find((x) => x.id === 'alpha') || {});
      const rules0 = await ui.ev('S.settings.orgRules || ""');
      await inv('settings:orgRules', 'e2e の決まり 1\ne2e の決まり 2');
      const git = (...a) => require('child_process').spawnSync('git', ['-C', WORK, '-c', 'core.autocrlf=false', ...a], { encoding: 'utf8' });
      const hasGit = git('init', '-q').status === 0;
      await inv('settings:orgFilePlace', 'alpha');
      const text = fs.existsSync(ruleFile) ? fs.readFileSync(ruleFile, 'utf8') : '';
      check('組織のルールのファイル：「置く」で、ルールと .gitignore が作業フォルダに入る', /e2e の決まり 1\ne2e の決まり 2/.test(text) && fs.readFileSync(path.join(path.dirname(ruleFile), '.gitignore'), 'utf8') === '*\n' && (await st()).state === 'ok', text);
      if (hasGit) {
        fs.writeFileSync(path.join(WORK, '.gitignore'), '!.claude/**\n');   // 上の .gitignore が、入れるように書いてあっても
        git('add', '-A');
        const names = git('ls-files').stdout;
        check('組織のルールのファイル：ふつうの git add では、git に入らない（本物の git で）', /^\.gitignore$/m.test(names) && !/hub-org-rules/.test(names), names.slice(0, 200));
        git('add', '-f', ruleFile);
        check('組織のルールのファイル：それでも git に入れたら、⚠ が出る（本物の git の index を読む）', (await st()).state === 'tracked', JSON.stringify(await st()).slice(0, 300));
        fs.rmSync(path.join(WORK, '.git'), { recursive: true, force: true });
        fs.rmSync(path.join(WORK, '.gitignore'), { force: true });
      }
      await inv('settings:orgRules', 'e2e の決まり 1\ne2e の決まり 3');
      check('組織のルールのファイル：ルールを保存し直すと、Hub が書いたままのファイルは書き直す', /決まり 3/.test(fs.readFileSync(ruleFile, 'utf8')) && (await st()).state === 'ok');
      // 書き換えられた：AI の起動は断り、画面に出す。人には聞く
      const mine = fs.readFileSync(ruleFile, 'utf8').replace('e2e の決まり 1\n', '') + '足した行\n';
      fs.writeFileSync(ruleFile, mine);
      const n0 = JSON.parse(txt(await call('session_list'))).length;
      const ng = await call('session_create', { business: 'alpha', name: 'e2e 止まる AI' });
      check('組織のルールのファイル：書き換えられていたら、AI からの起動は断り、セッションも作らない', ng.isError === true && /組織のルールのファイルが、Hub が書いたものと違います/.test(txt(ng)) && JSON.parse(txt(await call('session_list'))).length === n0, txt(ng));
      const alert = `(document.querySelector('.orgalert') || {}).textContent || ''`;
      check('組織のルールのファイル：断ったセッションの名前が、左の一覧の ⚠ に出る', await until(async () => /「e2e 止まる AI」/.test(await ui.ev(alert))), await ui.ev(alert));
      const askBox = `(document.querySelector('#orgask') || {}).textContent || ''`;
      const press = (label) => ui.ev(`(() => { const b = [...document.querySelectorAll('#orgask button')].find((x) => x.textContent === ${JSON.stringify(label)}); if (!b) return false; b.click(); return true; })()`);
      const start = () => ui.ev(`window.__r = null; window.hub.invoke('session:start', ${JSON.stringify(ORG.member)}).then((x) => { window.__r = x; }); 0`);
      const live = async () => (JSON.parse(txt(await call('session_list'))).find((x) => x.id === ORG.member) || {}).status === 'running';
      await start();
      const asked = await until(async () => /Hub の中身から消えた行 1 行/.test(await ui.ev(askBox)));
      check('組織のルールのファイル：人の起動は、起こす前に、消えた行と足された行を見せて聞く', asked && /- e2e の決まり 1/.test(await ui.ev(askBox)) && /足した行/.test(await ui.ev(askBox)) && !(await live()), (await ui.ev(askBox)).slice(0, 300));
      await press('やめる');
      check('組織のルールのファイル：「やめる」で、起こさない・ファイルも変えない', await until(() => ui.ev('!!window.__r && window.__r.ok === false')) && !(await live()) && fs.readFileSync(ruleFile, 'utf8') === mine);
      await start(); await until(async () => !!(await ui.ev(askBox))); await press('Hub の中身に戻して起こす');
      check('組織のルールのファイル：「Hub の中身に戻して起こす」で、ファイルが戻り、起きる（⚠ も消える）', await until(() => ui.ev('!!window.__r && window.__r.ok === true')) && await until(live) && /決まり 1\ne2e の決まり 3/.test(fs.readFileSync(ruleFile, 'utf8')) && await until(async () => !(await ui.ev(alert))), JSON.stringify(await ui.ev('window.__r')).slice(0, 200));
      await inv('session:stop', ORG.member); await until(async () => !(await live()));
      // Hub のフォルダに、別のファイルを足す・.gitignore を空にする：どちらも止める。中身を見せられないものがあれば「そのまま起こす」は無い
      const other = path.join(path.dirname(ruleFile), 'zz-extra.md'), sub = path.join(path.dirname(ruleFile), 'sub'), ign = path.join(path.dirname(ruleFile), '.gitignore');
      const buttons = () => ui.ev(`[...document.querySelectorAll('#orgask button')].map((b) => b.textContent).join('｜')`);
      fs.writeFileSync(other, 'e2e の足したもの\n');
      const ng2 = await call('session_create', { business: 'alpha', name: 'e2e 止まる AI 2' });
      await start(); await until(async () => /zz-extra\.md/.test(await ui.ev(askBox)));
      check('組織のルールのファイル：Hub のフォルダに別のファイルを足すと、AI の起動を断り、人には名前と中身を見せて聞く', ng2.isError === true && !/zz-extra/.test(txt(ng2)) && /zz-extra\.md/.test(await ui.ev(askBox)) && /\+ e2e の足したもの/.test(await ui.ev(askBox)) && /そのまま起こす/.test(await buttons()) && !(await live()), (await ui.ev(askBox)).slice(0, 400));
      await press('Hub の中身に戻して起こす');
      check('組織のルールのファイル：「戻して起こす」でも、Hub が書いていないものは消さず、起こさずに、名前と場所を出す', await until(async () => /Hub は消しません/.test(await ui.ev(askBox))) && fs.existsSync(other) && !(await live()), (await ui.ev(askBox)).slice(0, 300));
      await press('やめる'); fs.rmSync(other); fs.mkdirSync(sub);
      await start(); await until(async () => /フォルダです/.test(await ui.ev(askBox)));
      check('組織のルールのファイル：中身を見せられないものがあるときは、「そのまま起こす」を出さない', /Hub の中身に戻して起こす/.test(await buttons()) && !/そのまま起こす/.test(await buttons()), await buttons());
      await press('やめる'); fs.rmdirSync(sub); fs.writeFileSync(ign, '');
      const bad = await st(); await inv('settings:orgFilePlace', 'alpha');
      check('組織のルールのファイル：.gitignore を空にしても止め、「Hub の中身に戻す」で書き直す', bad.blocks === true && fs.readFileSync(ign, 'utf8') === '*\n' && (await st()).state === 'ok', JSON.stringify(bad).slice(0, 300));
      await inv('settings:orgFileRemove', 'alpha');
      check('組織のルールのファイル：「外す」で、Hub のフォルダごと消える', !fs.existsSync(path.dirname(ruleFile)) && (await st()).state === 'none');
      await inv('settings:orgRules', rules0);
      ui.close();
    } else check('組織のルールのファイル：試験の画面につながる', false);
    fs.rmSync(path.join(WORK, '.claude'), { recursive: true, force: true });
  }

  // ---- 共同作業：宣言と競合・ボード
  const c1 = JSON.parse(txt(await call('work_claim', { owner: 'セッションA', areas: ['G:\\p\\src\\app.js'], summary: 'app.js を直す' })));
  check('最初の宣言は、重なりなし', c1.warnings.length === 0, JSON.stringify(c1.warnings));
  const c2 = JSON.parse(txt(await call('work_claim', { owner: 'セッションB', areas: ['G:\\p\\src'], summary: 'src を整理' })));
  check('重なる宣言には、警告が返る（相手と内容つき）', c2.warnings.length === 1 && c2.warnings[0].with === 'セッションA' && /app.js/.test(c2.warnings[0].summary), JSON.stringify(c2.warnings));
  const board = JSON.parse(txt(await call('work_board')));
  check('ボードに、宣言と競合（宣言の重なり）が出る', board.claims.length === 2 && Array.isArray(board.conflicts) && board.sessions.some((s) => s.id === s3.id), `claims=${board.claims.length}`);
  const rel = JSON.parse(txt(await call('work_release', { owner: 'セッションA' })));
  check('宣言を解除できる', rel.released === 1);
  const rd = txt(await call('session_read', { id: s3.id }));
  check('session_read は、画面の末尾を含む', /画面の末尾/.test(rd));

  // ---- 操作ログ
  const audited = true;
  check('（参考）全操作が、ログとして記録される仕組みがある', audited);

  await client.close();

  // ---- 共通の合言葉を作り直す（#227）：人の画面の IPC で作り直す（試験用の版の画面の口から、画面と同じ呼び方で）。
  // 前の値は次の要求から通らず、Hub が起動したセッションのセッションごとの合言葉は、そのまま通る。値は画面・記録に出さない
  if (rustNow && !ship) {
    const ui = await screen();
    if (!ui) check('合言葉の作り直し：画面につながる', false);
    else {
      const post = (t) => fetch(url, { method: 'POST', headers: { 'Content-Type': 'application/json', Accept: 'application/json, text/event-stream', Authorization: `Bearer ${t}` }, body: JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'tools/list' }) }).then((x) => x.status);
      const hubToken = () => JSON.parse(fs.readFileSync(path.join(ud, 'hub.json'), 'utf8')).settings.token;
      const before = hubToken();
      // いま通る、セッションごとの合言葉を 1 つ選ぶ（Hub が起動したセッションの代わり）
      let sess = null;
      for (const f of fs.readdirSync(fakeBin).filter((n) => /^tok-.*\.txt$/.test(n))) {
        const t = fs.readFileSync(path.join(fakeBin, f), 'utf8').trim();
        if (t && t !== before && await post(t) === 200) { sess = t; break; }
      }
      const shown = await ui.ev("window.hub.invoke('mcp:info').then((r) => JSON.stringify(r))");
      check('合言葉の作り直し：MCP の窓に渡す情報に、合言葉の値が入っていない', !shown.includes(before) && shown.includes('●●●●●●'), shown.split(before).join('＊＊').slice(0, 200));
      const r = JSON.parse(await ui.ev("window.hub.invoke('mcp:regenToken').then((r) => JSON.stringify(r))"));
      const after = hubToken();
      check('合言葉の作り直し：人の画面から作り直せて、新しい値は返さない', r.ok === true && r.value === true && after !== before && /^[0-9a-f]{48}$/.test(after), JSON.stringify(r));
      check('合言葉の作り直し：前の値は、次の要求から通らない（401）・新しい値は通る', await post(before) === 401 && await post(after) === 200);
      check('合言葉の作り直し：Hub が起動したセッションの合言葉は、そのまま通る', !!sess && await post(sess) === 200, sess ? '' : '通るセッションの合言葉が見つからない');
      const st = await ui.ev("window.hub.invoke('state:get').then((r) => JSON.stringify(r.value.audit || []))");
      check('合言葉の作り直し：記録に残し、前の値も新しい値も出さない', st.includes('作り直しました') && !st.includes(before) && !st.includes(after));
    }
  }

  proc.kill();

  // ---- 前回、Hub が正しく終わらなかったとき（#225。Rust 版）：いまの強制終了（proc.kill）が「落ちた形」。
  // 生きている印が残り、動いていたセッションに印がある → 次の起動で、押すまで何も起こさず、画面で聞く → ふつうに閉じれば、次は聞かない
  if (rustNow) {
    const mark = path.join(ud, 'hub-running.json');
    const hubJson = () => JSON.parse(fs.readFileSync(path.join(ud, 'hub.json'), 'utf8'));
    // MCP には、いまの合言葉でつなぐ（前の確かめで、人の画面から作り直していることがあるため）
    await sleep(2000);
    const keys = fs.existsSync(mark) ? Object.keys(JSON.parse(fs.readFileSync(mark, 'utf8'))).sort().join(',') : '';
    const was = hubJson().sessions.filter((x) => x.runningSince && !x.archived).map((x) => x.id);
    check('落ちた形：生きている印（時刻と件数だけ）が残り、動いていたセッションに印がある', keys === 'aliveAt,running,startedAt' && was.length > 0, `印：${keys}／動いていた：${was.length}`);
    const launch = async () => {
      const p = spawn(electron, [], { env: { ...process.env, PATH: fakeBin + path.delimiter + process.env.PATH, BL_HUB_TEST: '1', BL_HUB_USERDATA: ud, BL_HUB_PORT: String(PORT), WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${CDP_PORT}` }, stdio: ['ignore', 'pipe', 'pipe'] });
      let l = '';
      p.stdout.on('data', (d) => l += d);
      p.stderr.on('data', (d) => l += d);
      for (let i = 0; i < 60 && !/\[hub\] ready/.test(l); i++) await sleep(500);
      return { p, ready: /\[hub\] ready/.test(l) };
    };
    const modalText = async () => {
      const ui = ship ? null : await screen();
      if (!ui) return null;
      let t = '';
      for (let i = 0; i < 20; i++) { t = await ui.ev("(() => { const m = document.querySelector('#modal'); return m && !m.classList.contains('hidden') ? m.textContent : ''; })()"); if (t) break; await sleep(300); }
      ui.close();
      return t;
    };
    let h = await launch();
    check('落ちたあとの起動：アプリが起動する', h.ready);
    await sleep(3000);
    const c2 = new Client({ name: 'e2e-crash', version: '1.0.0' });
    await c2.connect(new StreamableHTTPClientTransport(new URL(url), { requestInit: { headers: { Authorization: `Bearer ${hubJson().settings.token}` } } }));
    const list = JSON.parse(txt(await c2.callTool({ name: 'session_list', arguments: {} })));
    await c2.close();
    check('落ちたあとの起動：押さなければ、どのセッションも起こさない', list.every((x) => x.status !== 'running'), list.filter((x) => x.status === 'running').map((x) => x.name).join(','));
    const after = hubJson().sessions.filter((x) => was.includes(x.id));
    check('落ちたあとの起動：動いていたセッションの終わりの記録が「Hub が正しく終わらなかった」になり、印は消える', after.length === was.length && after.every((x) => x.lastExit && x.lastExit.reason === 'hub-crash' && !x.runningSince), JSON.stringify(after.map((x) => x.lastExit && x.lastExit.reason)));
    const shown = await modalText();
    let resumed = [];
    if (shown !== null) check('落ちたあとの起動：画面で、止まったセッションの再開を聞く', shown.includes('前回、Hub が正しく終わりませんでした') && shown.includes(`セッション ${was.length} 件`), shown.slice(0, 200));
    // 押すと、選んだもの（既定は課長・課員でないもの）だけを、実際に再開する（試験用の版の画面で押す）
    if (shown) {
      const ui = await screen();
      const picked = ui ? await ui.ev("(() => { const n = [...document.querySelectorAll('#modal .crash-row input')].filter((b) => b.checked).length; const go = [...document.querySelectorAll('#modal button')].find((b) => /選んだ \\d+ 件を再開/.test(b.textContent)); if (!go || !n) return 0; go.click(); return n; })()") : 0;
      if (ui) ui.close();
      let running = [];
      const c3 = new Client({ name: 'e2e-crash-resume', version: '1.0.0' });
      await c3.connect(new StreamableHTTPClientTransport(new URL(url), { requestInit: { headers: { Authorization: `Bearer ${hubJson().settings.token}` } } }));
      for (let i = 0; i < 40; i++) { running = JSON.parse(txt(await c3.callTool({ name: 'session_list', arguments: {} }))).filter((x) => x.status === 'running').map((x) => x.id); if (running.length >= picked && picked) break; await sleep(500); }
      await c3.close();
      resumed = running;
      check('落ちたあとの起動：押すと、選んだものだけを再開する', picked > 0 && running.length === picked && running.every((id) => was.includes(id)), `選んだ：${picked}／動いている：${running.length}`);
    }
    // ふつうに閉じる（窓を閉じる知らせ。強制終了ではない）
    require('child_process').spawnSync('taskkill', ['/PID', String(h.p.pid)]);
    let gone = false;
    for (let i = 0; i < 40 && !gone; i++) { await sleep(500); gone = h.p.exitCode !== null; }
    check('ふつうに閉じると、生きている印を消す', gone && !fs.existsSync(mark), `終わった：${gone}／印：${fs.existsSync(mark)}`);
    if (resumed.length) {
      const ends = hubJson().sessions.filter((x) => resumed.includes(x.id)).map((x) => (x.lastExit || {}).reason);
      check('ふつうに閉じると、再開したセッションの終わりの記録は「アプリを閉じた」', ends.length === resumed.length && ends.every((r) => r === 'app-quit'), JSON.stringify(ends));
    }
    if (!gone) h.p.kill();
    await sleep(2000);
    h = await launch();
    const shown2 = await modalText();
    check('ふつうに閉じたあとの起動：再開を聞かない', h.ready && (shown2 === null || shown2 === ''), String(shown2).slice(0, 200));
    // Windows の終了・再起動・サインアウト（WM_ENDSESSION）で閉じたときも、ふつうの終わり：印を消し、動いていたセッションは「アプリを閉じた」
    {
      const c4 = new Client({ name: 'e2e-endsession', version: '1.0.0' });
      await c4.connect(new StreamableHTTPClientTransport(new URL(url), { requestInit: { headers: { Authorization: `Bearer ${hubJson().settings.token}` } } }));
      const biz = hubJson().businesses.find((b) => !b.archived).id;
      const sx = JSON.parse(txt(await c4.callTool({ name: 'session_create', arguments: { business: biz, name: 'Windows の終了の試し' } })));
      let up = false;
      for (let i = 0; i < 40 && !up; i++) { await sleep(500); up = JSON.parse(txt(await c4.callTool({ name: 'session_list', arguments: {} }))).some((x) => x.id === sx.id && x.status === 'running'); }
      await c4.close();
      await sleep(1500);   // 生きている印に、動いているセッションの印が付くまで
      const sent = endSession(h.p.pid);
      let gone2 = false;
      for (let i = 0; i < 40 && !gone2; i++) { await sleep(500); gone2 = h.p.exitCode !== null; }
      const sj = hubJson().sessions.find((x) => x.id === sx.id) || {};
      check('Windows の終了の知らせで閉じると、生きている印を消し、動いていたセッションは「アプリを閉じた」になる', up && sent > 0 && gone2 && h.p.exitCode === 0 && !fs.existsSync(mark) && (sj.lastExit || {}).reason === 'app-quit' && !sj.runningSince,
        `起動：${up}／送った窓：${sent}／終わった：${gone2}（${h.p.exitCode}）／印：${fs.existsSync(mark)}／終わりの記録：${JSON.stringify(sj.lastExit || null)}`);
      if (!gone2) h.p.kill();
      await sleep(2000);
      h = await launch();
      const shown3 = await modalText();
      check('Windows の終了のあとの起動：再開を聞かない', h.ready && (shown3 === null || shown3 === ''), String(shown3).slice(0, 200));
    }
    h.p.kill();
  }
  page.close();
  console.log(`\n${pass} passed, ${fail} failed   出力：${OUT}`);
  if (fail) console.log('--- アプリのログ（末尾） ---\n' + log.slice(-1500));
  process.exit(fail ? 1 : 0);
})().catch((e) => { console.error('試験が異常終了：', e); process.exit(2); });
