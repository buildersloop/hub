// BuildersLoop Hub — オフィス表示（上から見たドット絵の事務所）
// 見るだけの画面。表示が office かつウィンドウが見えている間だけ、約 8fps で描く。
(() => {
  const SCALE = 2;             // ドット絵の拡大倍率（1 ドット = 2 CSS px）
  const FRAME_MS = 125;        // 約 8 コマ／秒
  const OFFICE_POLL_MS = 2000; // ui:office の間隔（2 秒）
  const WALK_MS = 1000;        // 部屋ごとの移動時間（約 1 秒）
  const TALK_SHOW_MS = 4000;   // 連絡の吹き出しを出す時間（約 4 秒）
  const MAX_ACTIVE_TALKS = 3;  // 同時に動かす連絡は 3 組まで
  const MAX_TALK_QUEUE = 12;   // 順番待ちの上限（超えたら古いものを捨てる）
  const MAX_FEED = 30;         // 活動の流れの最大件数
  const IDLE_COFFEE_MS = 10 * 60 * 1000; // 10 分以上指示待ちで給湯室へ
  const COFFEE_DRINK_MS = 4500;          // 給湯室でコーヒーを飲む時間

  // ---- 色とハッシュの補助
  function parseHex(hex) {
    const m = /^#([0-9a-f]{3}|[0-9a-f]{6})$/i.exec(String(hex || '').trim());
    if (!m) return [86, 156, 214];
    const h = m[1];
    if (h.length === 3) return [parseInt(h[0] + h[0], 16), parseInt(h[1] + h[1], 16), parseInt(h[2] + h[2], 16)];
    return [parseInt(h.slice(0, 2), 16), parseInt(h.slice(2, 4), 16), parseInt(h.slice(4, 6), 16)];
  }
  const toHex = (r, g, b) => '#' + [r, g, b].map((v) => Math.max(0, Math.min(255, Math.round(v))).toString(16).padStart(2, '0')).join('');
  function mixHex(a, b, t) {
    const A = parseHex(a), B = parseHex(b);
    return toHex(A[0] + (B[0] - A[0]) * t, A[1] + (B[1] - A[1]) * t, A[2] + (B[2] - A[2]) * t);
  }
  function shadeHex(hex, k) {
    const [r, g, b] = parseHex(hex);
    return toHex(r * k, g * k, b * k);
  }
  function hashId(s) {
    let h = 2166136261;
    const t = String(s || '');
    for (let i = 0; i < t.length; i++) { h ^= t.charCodeAt(i); h = Math.imul(h, 16777619); }
    return h >>> 0;
  }

  // ---- 内装（パレット）
  const SKINS = {
    standard: {
      bg: '#181a20', grid: '#1d2028', corridor: '#1c1f27', corridorLine: '#272c38',
      floorBase: '#20232b', floorAlt: '#252933',
      execFloor: '#25211d', execCarpet: '#3d2428', execTrim: '#6b4d2b',
      meetFloor: '#1f252d', breakFloor: '#1d2524', troubleFloor: '#271e1f',
      wallOuter: '#13151a', wallTop: '#292d38', wallRim: '#383e4d',
      glassEdge: '#47657a', glassFill: '#243440', partBase: '#2c3240', partHi: '#424b5e',
      deskOut: '#14161c', deskTop: '#52463a', deskHi: '#615345', deskFront: '#3a3128',
      execDeskTop: '#664a35', execDeskHi: '#78583f', execDeskFront: '#453123',
      chairOut: '#15171d', chairBase: '#2d323e', chairHi: '#3c4352',
      sofaOut: '#14171c', sofaBack: '#2d474e', sofaBackHi: '#3c5e66', sofaSeat: '#34525a', sofaSeatHi: '#426670', sofaArm: '#273d44',
      tableOut: '#16181e', tableTop: '#574636', tableHi: '#6a5643',
      coffeeBody: '#383e4a', coffeeDark: '#232730', coffeeAcc: '#c97b4b',
      rackBody: '#242934', rackRim: '#3b4354', matBg: '#332426', matRim: '#5c332e',
      plant: { o: '#16181e', g: '#2d5a42', G: '#4b8a62', t: '#8c533c', T: '#6e3f2d' },
      islandBg: 'rgba(0, 0, 0, 0.16)', accent: '#4ec9b0',
      titleText: '#e0e4ec', roleText: '#9aa3b5', nameText: '#d6dbe6', stoppedText: '#7d8594',
      woodGrain: false, deskLamp: false, futureGlow: false,
    },
    wood: {
      bg: '#1d1712', grid: '#241c15', corridor: '#261d15', corridorLine: '#35281c',
      floorBase: '#2d2219', floorAlt: '#33271d',
      execFloor: '#2a1d17', execCarpet: '#4a2422', execTrim: '#9c7442',
      meetFloor: '#292018', breakFloor: '#26231a', troubleFloor: '#2a1e1a',
      wallOuter: '#14100c', wallTop: '#3e2d20', wallRim: '#5e4532',
      glassEdge: '#7a6148', glassFill: '#3b2e23', partBase: '#453224', partHi: '#634935',
      deskOut: '#18110c', deskTop: '#755136', deskHi: '#8a6142', deskFront: '#533723',
      execDeskTop: '#603b25', execDeskHi: '#784b30', execDeskFront: '#422718',
      chairOut: '#17120e', chairBase: '#3f3229', chairHi: '#564538',
      sofaOut: '#17130f', sofaBack: '#394a36', sofaBackHi: '#4b6147', sofaSeat: '#43573f', sofaSeatHi: '#536c4e', sofaArm: '#2f3d2c',
      tableOut: '#18120d', tableTop: '#6e4c32', tableHi: '#825b3d',
      coffeeBody: '#4a3d34', coffeeDark: '#2e251f', coffeeAcc: '#d98a4e',
      rackBody: '#302722', rackRim: '#4a3c34', matBg: '#36231f', matRim: '#6b3b2d',
      plant: { o: '#16120e', g: '#35663e', G: '#59965c', t: '#a65d3b', T: '#7d442a' },
      islandBg: 'rgba(18, 10, 4, 0.22)', accent: '#e0a960',
      titleText: '#f0e2ce', roleText: '#baa68d', nameText: '#e6d8c5', stoppedText: '#8c7c68',
      woodGrain: true, deskLamp: false, futureGlow: false,
    },
    night: {
      bg: '#10131a', grid: '#141822', corridor: '#131722', corridorLine: '#1d2436',
      floorBase: '#161b26', floorAlt: '#1a202d',
      execFloor: '#181722', execCarpet: '#2e1d29', execTrim: '#574636',
      meetFloor: '#151b26', breakFloor: '#141d21', troubleFloor: '#1f161b',
      wallOuter: '#0a0c12', wallTop: '#1f2536', wallRim: '#2e374e',
      glassEdge: '#36506b', glassFill: '#1a2738', partBase: '#202738', partHi: '#323d56',
      deskOut: '#0c0e14', deskTop: '#363c4b', deskHi: '#444c5e', deskFront: '#252935',
      execDeskTop: '#453936', execDeskHi: '#564742', execDeskFront: '#2f2624',
      chairOut: '#0c0e14', chairBase: '#222836', chairHi: '#2f374a',
      sofaOut: '#0c0e14', sofaBack: '#213444', sofaBackHi: '#2c4559', sofaSeat: '#263c4e', sofaSeatHi: '#314d63', sofaArm: '#1a2a38',
      tableOut: '#0c0e14', tableTop: '#3c3633', tableHi: '#4c4541',
      coffeeBody: '#28303e', coffeeDark: '#181d26', coffeeAcc: '#e09d55',
      rackBody: '#1a202c', rackRim: '#2c364a', matBg: '#291a1f', matRim: '#5c2d34',
      plant: { o: '#0d0f14', g: '#1e4236', G: '#326652', t: '#5c3c33', T: '#422a24' },
      islandBg: 'rgba(6, 9, 16, 0.28)', accent: '#f0c674',
      titleText: '#d6deee', roleText: '#8592ad', nameText: '#c8d2e6', stoppedText: '#626c82',
      woodGrain: false, deskLamp: true, lampGlow: 'rgba(255, 214, 130, 0.14)', lampBulb: '#ffe49e', futureGlow: false,
    },
    future: {
      bg: '#0f151c', grid: '#14202b', corridor: '#111a24', corridorLine: '#1b3a4a',
      floorBase: '#131d28', floorAlt: '#172432',
      execFloor: '#141e2c', execCarpet: '#152e3a', execTrim: '#28c4c8',
      meetFloor: '#12202d', breakFloor: '#122328', troubleFloor: '#221720',
      wallOuter: '#090e14', wallTop: '#1b2c3c', wallRim: '#29b8be',
      glassEdge: '#2cd6d6', glassFill: '#163542', partBase: '#1b2d3e', partHi: '#27b4ba',
      deskOut: '#0a1017', deskTop: '#243546', deskHi: '#34586e', deskFront: '#182430',
      execDeskTop: '#223b4e', execDeskHi: '#356a82', execDeskFront: '#162735',
      chairOut: '#0a1017', chairBase: '#1c2b3a', chairHi: '#2c465c',
      sofaOut: '#0a1017', sofaBack: '#1c3a48', sofaBackHi: '#275264', sofaSeat: '#214454', sofaSeatHi: '#2c5c70', sofaArm: '#162e3a',
      tableOut: '#0a1017', tableTop: '#233b4a', tableHi: '#325a70',
      coffeeBody: '#243848', coffeeDark: '#162430', coffeeAcc: '#3ae3dc',
      rackBody: '#162534', rackRim: '#29a8b4', matBg: '#2b1a24', matRim: '#8a3548',
      plant: { o: '#0a1017', g: '#1e665c', G: '#38b59c', t: '#36586e', T: '#243c4d' },
      islandBg: 'rgba(12, 32, 46, 0.28)', accent: '#3ae3dc',
      titleText: '#d6f5f5', roleText: '#7ab3be', nameText: '#c8ecf0', stoppedText: '#5e7d8a',
      woodGrain: false, deskLamp: false, futureGlow: true, glowLine: '#2ce0d8', glowSoft: 'rgba(44, 224, 216, 0.16)',
    },
  };

  // 髪の色（セッション ID から決まる落ち着いた色）
  const HAIR_COLORS = ['#3b2d26', '#5a3d2e', '#2d3544', '#6e4e38', '#876b47', '#493a54', '#784238', '#4c5c6a'];

  // ---- ドットの表（16×16 の人物・小物）
  // 文字の意味：o=輪郭 h=髪 H=髪の光 s=肌 S=肌の影 e=目 c=服 C=服の影 w=襟 p=ズボン f=靴 b=汗
  const CHAR_DESK_IDLE = [
    '.....oooooo.....',
    '....ohHHHHho....',
    '...ohhhHHhhho...',
    '...ohhhhhhhho...',
    '...ohsssshsho...',
    '...ossessesso...',
    '...osssssssso...',
    '....osSssSso....',
    '.....oooooo.....',
    '....oocwwcoo....',
    '...occwwwwcco...',
    '...occcccccco...',
    '...osCCCCCCso...',
    '....oooooooo....',
    '................',
    '................',
  ];
  const CHAR_THINK = [
    '.....oooooo.....',
    '....ohHHHHho....',
    '...ohhhHHhhho...',
    '...ohhhhhhhho...',
    '...ohsssshsho...',
    '...ossessesso...',
    '...osssssssso...',
    '....osSssSso....',
    '.....oooooo.....',
    '....oocwwcoo....',
    '...occwwwscco...',
    '...occcccscco...',
    '...oCCCCCCCCo...',
    '....oooooooo....',
    '................',
    '................',
  ];
  const CHAR_TYPE_0 = [
    '.....oooooo.....',
    '....ohHHHHho....',
    '...ohhhHHhhho...',
    '...ohhhhhhhho...',
    '...ohsssshsho...',
    '...ossessesso...',
    '...osssssssso...',
    '....osSssSso....',
    '.....oooooo.....',
    '....oocwwcoo....',
    '...occwwwwcco...',
    '...osccccccco...',
    '...oCCCCCCCCso..',
    '....oosooosoo...',
    '................',
    '................',
  ];
  const CHAR_TYPE_1 = [
    '.....oooooo.....',
    '....ohHHHHho....',
    '...ohhhHHhhho...',
    '...ohhhhhhhho...',
    '...ohsssshsho...',
    '...ossessesso...',
    '...osssssssso...',
    '....osSssSso....',
    '.....oooooo.....',
    '....oocwwcoo....',
    '...occwwwwcco...',
    '...occcccccso...',
    '..osCCCCCCCCo...',
    '...oosooosoo....',
    '................',
    '................',
  ];
  const CHAR_WALK_0 = [
    '.....oooooo.....',
    '....ohHHHHho....',
    '...ohhhHHhhho...',
    '...ohhhhhhhho...',
    '...ohsssshsho...',
    '...ossessesso...',
    '...osssssssso...',
    '....osSssSso....',
    '.....oooooo.....',
    '....oocwwcoo....',
    '...occwwwwcco...',
    '...osccccccso...',
    '....oCCCCCCo....',
    '...ooppooppo....',
    '...oofo..oopo...',
    '....oo....ofo...',
  ];
  const CHAR_WALK_1 = [
    '.....oooooo.....',
    '....ohHHHHho....',
    '...ohhhHHhhho...',
    '...ohhhhhhhho...',
    '...ohsssshsho...',
    '...ossessesso...',
    '...osssssssso...',
    '....osSssSso....',
    '.....oooooo.....',
    '....oocwwcoo....',
    '...occwwwwcco...',
    '...osccccccso...',
    '....oCCCCCCo....',
    '....oppooppo....',
    '...opoo..ofoo...',
    '...ofo....oo....',
  ];
  const CHAR_SLEEP = [
    '................',
    '.....oooooo.....',
    '....ohHHHHho....',
    '...ohhhHHhhho...',
    '...ohhhhhhhho...',
    '...ohsssshsho...',
    '...osSSssSSso...',
    '...osssssssso...',
    '....osSssSso....',
    '.....oooooo.....',
    '....oocwwcoo....',
    '...occwwwwcco...',
    '...osCCCCCCso...',
    '....ooppppoo....',
    '....oof..foo....',
    '................',
  ];
  const CHAR_CRASH = [
    '................',
    '.....oooooo.....',
    '....ohHHHHho....',
    '...ohhhHHhhho...',
    '...ohhhhhhhho...',
    '...ohsssshsho...',
    '...ossessesbo...',
    '...osssSSssso...',
    '....osssssso....',
    '.....oooooo.....',
    '....oocwwcoo....',
    '...osccccccso...',
    '...oCCCCCCCCo...',
    '....ooppppoo....',
    '...oof....foo...',
    '................',
  ];

  // 観葉植物（12×14）
  const SPR_PLANT = [
    '....gggg....',
    '..ggGGGGgg..',
    '.gGGgGGgGGg.',
    '.gGgGGGGgGg.',
    '..ggGggGgg..',
    '...gGGGGg...',
    '....gggg....',
    '...oooooo...',
    '...otttto...',
    '...otTTto...',
    '....otto....',
    '....oTTo....',
    '....oooo....',
    '............',
  ];

  // 手紙（9×7：連絡が届いている／飛ぶ手紙）
  const SPR_LETTER = [
    'ooooooooo',
    'oyyyyyyyo',
    'oydyyydyo',
    'oyydrdyyo',
    'oyyyyyyyo',
    'oyddddyyo',
    'ooooooooo',
  ];
  const LETTER_PAL = { o: '#181a20', y: '#f0e2b6', d: '#cbb77e', r: '#e0674d' };

  // 確認待ちの赤い「！」吹き出し（10×11）
  const SPR_BUBBLE = [
    '.oooooooo.',
    'orrrrrrrro',
    'orrrwwrrro',
    'orrrwwrrro',
    'orrrwwrrro',
    'orrrrrrrro',
    'orrrwwrrro',
    'orrrrrrrro',
    '.oooorooo.',
    '....oro...',
    '.....o....',
  ];
  const BUBBLE_PAL = { o: '#181a20', r: '#e05344', w: '#fff5f2' };

  // 社長の考えている雲（18×12）
  const SPR_CLOUD = [
    '....oooo.oooo.....',
    '..oowwwwowwwwoo...',
    '.owwwwwwwwwwwwwo..',
    'owwwswwwwwwswwwwo.',
    'owwwwwwwwwwwwwwwo.',
    '.owwwwwwwwwwwwwo..',
    '..ooooooooooooo...',
    '..................',
    '......oo..........',
    '.....owwo.........',
    '......oo..........',
    '....oo............',
  ];
  const CLOUD_PAL = { o: '#252a36', w: '#eef2f8', s: '#cfd8e8' };

  // 困りごとの三角コーン（10×10）
  const SPR_CONE = [
    '....oo....',
    '...orro...',
    '...owwo...',
    '..orrrro..',
    '..owwwwo..',
    '.orrrrrro.',
    '.orrrrrro.',
    'oooooooooo',
    'oRRRRRRRRo',
    'oooooooooo',
  ];
  const CONE_PAL = { o: '#181a20', r: '#d96b43', R: '#a64a2b', w: '#e6dfd5' };

  // コーヒーの機械（14×14）
  const SPR_COFFEE = [
    '.oooooooooooo.',
    'obbbbbbbbbbbbo',
    'obBbbbbbbbaBbo',
    'obbbbbbbbbbbbo',
    'obddooooooobbo',
    'obddodddddobbo',
    'obddoddddwobbo',
    'obddodddwwobbo',
    'obddoddcwwobbo',
    'obddoocccwobbo',
    'obddooooooobbo',
    'obddddddddddbo',
    'obBBBBBBBBBBbo',
    '.oooooooooooo.',
  ];

  // コーヒーの湯気（7×7・2 コマ）
  const SPR_STEAM_0 = [
    '..s....',
    '.s...s.',
    '..s.s..',
    '...s...',
    '..s..s.',
    '.s..s..',
    '.......',
  ];
  const SPR_STEAM_1 = [
    '...s...',
    '..s..s.',
    '.s..s..',
    '..s....',
    '...s.s.',
    '..s....',
    '.......',
  ];

  // サーバーラック（12×18）
  const SPR_RACK = [
    'oooooooooooo',
    'orRRRRRRRRro',
    'orbbbbbbbbro',
    'orbggbbgbbro',
    'orrrrrrrrrro',
    'orbbbbbbbbro',
    'orbbgbbgbbro',
    'orrrrrrrrrro',
    'orbbbbbbbbro',
    'orbggbbabbro',
    'orrrrrrrrrro',
    'orbbbbbbbbro',
    'orbbgbbgbbro',
    'orrrrrrrrrro',
    'orbbbbbbbbro',
    'orbbbbbbbbro',
    'orRRRRRRRRro',
    'oooooooooooo',
  ];

  function drawSprite(ctx, grid, x, y, pal) {
    const ix = Math.round(x), iy = Math.round(y);
    for (let r = 0; r < grid.length; r++) {
      const row = grid[r];
      for (let c = 0; c < row.length; c++) {
        const ch = row[c];
        if (ch === '.') continue;
        const col = pal[ch];
        if (!col) continue;
        ctx.fillStyle = col;
        ctx.fillRect(ix + c, iy + r, 1, 1);
      }
    }
  }

  function charPalette(sess) {
    const b = bizOf(sess.businessId);
    const shirt = mixHex(b.color || '#569cd6', '#3a404c', 0.16);
    const hair = HAIR_COLORS[hashId(sess.id) % HAIR_COLORS.length];
    return {
      o: '#14161c',
      h: hair,
      H: mixHex(hair, '#ffffff', 0.22),
      s: '#e5c19e',
      S: '#c99c76',
      e: '#181b22',
      c: shirt,
      C: shadeHex(shirt, 0.72),
      w: '#d8dde8',
      p: '#2f3542',
      f: '#1c2029',
      b: '#7cc7f2',
    };
  }

  // ---- 状態とデータ
  let root = null, barEl = null, stageEl = null, scrollBox = null, canvas = null, ctx = null, off = null, octx = null, panelEl = null, tip = null;
  let barBtns = {};
  let ro = null;
  let active = false;
  let rafId = 0, lastFrame = 0, tick = 0;
  let officeTimer = 0;
  let officeBusy = false;
  let officeReady = false;       // 初回 ui:office の応答が済んだか
  let officeSeq = 0;             // 停止や再開をまたぐ古い応答を捨てる番号
  let officeMap = new Map();     // id -> { asking }
  let unitById = new Map();      // id -> { id, name, shared }（課。ui:office から。止めても消さず、開き直したときすぐ島を分ける）
  let orgSum = null;             // ui:officeOrg（V10 ④：部門ごとの課・開いている指示と止まっている指示の数・持ち主が決めること・開いている会議）
  let layout = null, lastLayoutKey = '';
  let actors = new Map();        // id -> { x, y, path, t0, dur, zone }
  let hoverId = null, hoverX = 0, hoverY = 0;

  // 連絡アニメーション（D-1）・給湯室の散歩（D-4）・活動の流れ（C）
  let activeTalks = [];
  let talkQueue = [];
  let coffeeTrips = new Map();   // id -> { phase, t0, dur, goPath, backPath, x, y }
  let coffeeCooldown = new Map();// id -> nextEligibleMs
  let idleSince = new Map();     // id -> fallback timestamp
  let prevStates = null;         // id -> { st, name }
  let feed = [];                 // { at, text, kind }（新しいものが先頭、最大 30 件）
  let lastPanelKey = '';

  const isActive = () => S.ui.view === 'office' && !document.hidden;
  // 間取り：dept＝部門ごと・rooms＝事業ごとの部屋・floor＝大きなフロア。
  // 選んでいないときの既定：全社の事業（全体・戦略）が決まっていれば部門ごと（V10）、決まっていなければ大きなフロア
  const getLayoutMode = () => {
    const v = S.ui.officeLayout;
    if (v === 'rooms' || v === 'floor' || v === 'dept') return v;
    return orgSum && orgSum.hq ? 'dept' : 'floor';
  };
  const getSkinName = () => (Object.hasOwn(SKINS, S.ui.officeSkin) ? S.ui.officeSkin : 'standard');
  const getSkin = () => SKINS[getSkinName()];
  const getPanelOpen = () => S.ui.officePanel !== false;
  const isAtDeskState = (st) => st === 'working' || st === 'idle' || st === 'asking';

  function claudeSessions() {
    return (S.sessions || []).filter((s) => !s.archived && s.kind === 'claude');
  }
  function liveBusinesses() {
    return (S.businesses || []).filter((b) => !b.archived);
  }
  // 経営の部門（Hub が付けたもの）。部門があれば、名前・役割の文字より、部門で席を決める
  const OFFICE_DEPT_LABEL = { hq: '全体・戦略', secretary: '秘書', lead: '社長', dev: '開発部', qa: '品質保証部', security: 'セキュリティ部', marketing: 'マーケティング部' };
  // いま効いている部門：全体・戦略部門・秘書は、全体・戦略の事業の中だけ。社長は、それ以外の事業の中だけ（Hub と同じ決まり）
  const deptOf = (s) => {
    const d = typeof s.dept === 'string' && Object.prototype.hasOwnProperty.call(OFFICE_DEPT_LABEL, s.dept) ? s.dept : '';
    if (!d) return '';
    const hq = (typeof S !== 'undefined' && S.company && typeof S.company.hq === 'string') ? S.company.hq : null;
    if (hq === null) return d; // 経営の状態が、まだ届いていない
    if (d === 'hq' || d === 'secretary') return hq && s.businessId === hq ? d : '';
    if (d === 'lead') return hq && s.businessId === hq ? '' : d;
    return d;
  };
  function isSecretary(s) {
    const d = deptOf(s);
    if (d) return d === 'secretary';
    return String(s.name || '').includes('秘書') || String(s.role || '').includes('秘書');
  }
  function isPresident(s) {
    if (isSecretary(s)) return false;
    // 全体・戦略部門は社長室へ。各事業の社長（lead）は、自分の事業の部屋の「社長」の島に座る
    const d = deptOf(s);
    if (d) return d === 'hq';
    return String(s.name || '').includes('社長') || String(s.role || '').includes('社長');
  }
  function roleOf(s) {
    const d = deptOf(s);
    if (d) return OFFICE_DEPT_LABEL[d];
    const r = String(s.role || '').trim();
    return r || s.name || '担当';
  }
  // 課（部門の下の組織。#61）：人が「🏛 経営」で決めたもの。Hub が効いているものだけを返す（ui:office の unit）
  const unitOf = (s) => unitById.get(s.id) || null;
  // 課の島の名札。全社で共有の課は「全社」と分かるように、頭に付ける（名前が「全社」で始まるときは、そのまま。名札の色も変える）
  const unitLabel = (u) => (u.shared && !u.name.startsWith('全社') ? `全社・${u.name}` : u.name);
  // V10 ④：役・いま受けている指示・会議中（ui:office の org・order・meeting。Hub が付けた値。題は AI の文なので、canvas の文字・textContent でだけ出す）
  const OFFICE_ORG_DEPTS = [
    { key: 'dev', label: '開発部', color: '#569cd6' },
    { key: 'qa', label: '品質保証部', color: '#4ec9b0' },
    { key: 'security', label: 'セキュリティ部', color: '#d7ba7d' },
    { key: 'marketing', label: 'マーケティング部', color: '#c586c0' },
  ];
  const orgOf = (s) => { const m = officeMap.get(s.id); return (m && m.org) || null; };
  const orderOf = (s) => { const m = officeMap.get(s.id); return (m && m.order) || null; };
  // 部門の部屋に座る人（部門長・課長・課員）。社長・秘書は社長室、役の無い人は、いまどおり事業ごとの部屋
  const isOrgRoomPerson = (s) => {
    const o = orgOf(s);
    return !!(o && ['head', 'chief', 'member'].includes(o.role) && OFFICE_ORG_DEPTS.some((d) => d.key === o.dept));
  };
  // 経営会議に出ている人（開いている会議があるあいだの、社長・秘書・部門長。Hub が付ける）
  const inMeeting = (s) => { const m = officeMap.get(s.id); return !!(m && m.meeting); };
  // 島の分け方：課に入っていれば課ごと、課が無ければ、いまどおり部門・役割ごと
  function islandOf(s) {
    const u = unitOf(s);
    if (u) return { key: 'u:' + u.id, label: unitLabel(u), unit: u };
    const r = roleOf(s);
    return { key: 'r:' + r, label: r, unit: null };
  }
  // 経営の承認待ち（画面で人が決めるもの）。決裁箱と社長室の札に出す
  function companyDecisions() {
    const c = (typeof S !== 'undefined' && S.company) || null;
    if (!c) return { pending: 0, plans: 0, unverified: 0, globalStop: false, limitTotal: 0 };
    // limitTotal：人が「🏛 経営」で決めた、AI の全体の枠（0 は枠なし。#62）
    return { pending: Number(c.pending) || 0, plans: Number(c.plans) || 0, unverified: Number(c.unverified) || 0, globalStop: !!c.globalStop, limitTotal: Number(c.limitTotal) || 0 };
  }
  function officeFlags(s) {
    const m = officeMap.get(s.id);
    const running = s.status === 'running';
    const le = s.lastExit;
    return {
      asking: !!(m && m.asking),
      slept: !running && !!(le && le.reason === 'slept'),
      crashed: !running && !!(le && le.reason === 'exited' && le.code !== 0 && le.code != null),
    };
  }
  function sessionState(s) {
    const f = officeFlags(s);
    if (s.status === 'running') {
      if (f.asking) return 'asking';
      if (s.working) return 'working';
      return 'idle';
    }
    if (f.slept) return 'slept';
    if (f.crashed) return 'crashed';
    return 'stopped';
  }
  function stateLabelJa(s, st) {
    if (st === 'asking') return '確認待ち（画面での承認を待っています）';
    if (st === 'working') return isPresident(s) ? '作業中（方針を考え中）' : '作業中';
    if (st === 'idle') return '指示待ち';
    if (st === 'slept') return '休止中（休憩室）';
    if (st === 'crashed') {
      const code = s.lastExit && s.lastExit.code != null ? `・終了コード ${s.lastExit.code}` : '';
      return `異常終了（困りごと${code}）`;
    }
    return '停止中';
  }

  function fmtTime(ms) {
    const d = new Date(ms || Date.now());
    const p2 = (n) => String(n).padStart(2, '0');
    return `${p2(d.getHours())}:${p2(d.getMinutes())}:${p2(d.getSeconds())}`;
  }

  function pushFeed(text, kind, at) {
    feed.unshift({ at: at || Date.now(), text, kind: kind || '' });
    if (feed.length > MAX_FEED) feed.length = MAX_FEED;
    lastPanelKey = '';
  }

  // ---- 画面の骨組み（初回だけ作る。すべて DOM・textContent）
  function setOfficePrefs(patch) {
    const next = {
      officeSkin: patch.officeSkin !== undefined ? patch.officeSkin : getSkinName(),
      officePanel: patch.officePanel !== undefined ? patch.officePanel : getPanelOpen(),
    };
    // 間取りは、選んだときだけ保存する（内装などを変えただけで、いまの既定を保存しない。既定は全社の事業の有無で変わる）
    if (patch.officeLayout !== undefined) next.officeLayout = patch.officeLayout;
    Object.assign(S.ui, next);
    if (patch.officeLayout !== undefined) resetDynamicMoves();
    syncToolbarAndPanelVis();
    ensureLayout();
    renderPanel(true);
    draw(performance.now());
    api('ui:set', next).catch(() => {});
  }

  function ensureDom() {
    if (root) return;
    root = $('#office');

    // 上の小さな帯（模様替え：間取り・内装・情報パネル）
    const mkBtn = (group, key, label, onClick) => {
      const b = el('button', { textContent: label, onclick: onClick });
      barBtns[`${group}:${key}`] = b;
      return b;
    };
    barEl = el('div', { className: 'off-bar' },
      el('div', { className: 'off-grp' },
        el('span', { className: 'lbl', textContent: '間取り' }),
        mkBtn('layout', 'dept', '部門ごと', () => setOfficePrefs({ officeLayout: 'dept' })),
        mkBtn('layout', 'rooms', '事業ごと', () => setOfficePrefs({ officeLayout: 'rooms' })),
        mkBtn('layout', 'floor', '大きなフロア', () => setOfficePrefs({ officeLayout: 'floor' }))),
      el('div', { className: 'off-grp' },
        el('span', { className: 'lbl', textContent: '内装' }),
        mkBtn('skin', 'standard', '標準', () => setOfficePrefs({ officeSkin: 'standard' })),
        mkBtn('skin', 'wood', '木目', () => setOfficePrefs({ officeSkin: 'wood' })),
        mkBtn('skin', 'night', '夜', () => setOfficePrefs({ officeSkin: 'night' })),
        mkBtn('skin', 'future', '未来', () => setOfficePrefs({ officeSkin: 'future' }))),
      el('div', { className: 'off-grp' },
        el('span', { className: 'lbl', textContent: '情報パネル' }),
        mkBtn('panel', 'true', '出す', () => setOfficePrefs({ officePanel: true })),
        mkBtn('panel', 'false', '隠す', () => setOfficePrefs({ officePanel: false }))));

    canvas = el('canvas', { className: 'off-canvas' });
    ctx = canvas.getContext('2d');
    off = document.createElement('canvas');
    octx = off.getContext('2d');
    scrollBox = el('div', { className: 'off-scroll' }, canvas);
    const legend = el('div', { className: 'off-legend' },
      el('div', { className: 'off-lt', textContent: '凡例' }),
      legendRow('●', '#4ec9b0', '作業中（打鍵／方針考え中）'),
      legendRow('●', '#569cd6', '指示待ち（机／給湯室）'),
      legendRow('!', '#e05344', '確認待ち（赤い「！」）'),
      legendRow('✉', '#f0e2b6', '連絡あり（会話／手紙）'),
      legendRow('z', '#7fb5a8', '休止中（休憩室）'),
      legendRow('▲', '#d96b43', '異常終了（困りごと）'),
      legendRow('□', '#6f7787', '停止中（空の机）'));
    stageEl = el('div', { className: 'off-stage' }, scrollBox, legend);
    panelEl = el('aside', { className: 'off-panel' });
    const mainRow = el('div', { className: 'off-main' }, stageEl, panelEl);
    tip = el('div', { className: 'off-tip hidden' });
    root.replaceChildren(barEl, mainRow, tip);

    canvas.addEventListener('mousemove', onMouseMove);
    canvas.addEventListener('mouseleave', () => { hoverId = null; canvas.classList.remove('hit'); tip.classList.add('hidden'); });
    canvas.addEventListener('click', onClick);
    scrollBox.addEventListener('scroll', () => { if (hoverId) positionTip(hoverX, hoverY); });
    ro = new ResizeObserver(() => { if (isActive()) { ensureLayout(); draw(performance.now()); } });
    ro.observe(scrollBox);
    syncToolbarAndPanelVis();
  }

  function legendRow(sym, color, text) {
    return el('div', { className: 'off-lr' },
      el('span', { className: 'off-sw', textContent: sym, style: `color:${color}` }),
      el('span', { textContent: text }));
  }

  function syncToolbarAndPanelVis() {
    if (!root) return;
    const lm = getLayoutMode();
    const sk = getSkinName();
    const po = getPanelOpen();
    for (const [k, btn] of Object.entries(barBtns)) {
      const [grp, val] = k.split(':');
      const on = (grp === 'layout' && val === lm) || (grp === 'skin' && val === sk) || (grp === 'panel' && val === String(po));
      btn.classList.toggle('on', on);
    }
    root.classList.remove('off-skin-standard', 'off-skin-wood', 'off-skin-night', 'off-skin-future');
    root.classList.add('off-skin-' + sk);
    if (panelEl) panelEl.classList.toggle('hidden', !po);
  }

  // ---- 間取りの組み立て（データ・大きさ・間取りが変わったときだけ作り直す）
  const PAD = 12;
  const ROOM_GAP = 10;
  const WALL_T = 14;
  const WALL_S = 5;
  const ROOM_IN = 8;
  const DESK_W = 46;
  const DESK_H = 44;
  const DESK_GX = 4;
  const DESK_GY = 4;
  const ISL_HEAD = 11;
  const ISL_PAD = 4;
  const ISL_GAP = 8;
  const CORRIDOR_H = 18;
  const CORRIDOR_V = 14;
  const SPINE_W = 14;

  function computeLayoutKey() {
    const w = scrollBox ? Math.floor(scrollBox.clientWidth) : 0;
    const h = scrollBox ? Math.floor(scrollBox.clientHeight) : 0;
    const bs = liveBusinesses().map((b) => `${b.id}:${b.name}:${b.color}`).join('|');
    const ss = claudeSessions().map((s) => {
      const st = sessionState(s);
      const loc = st === 'slept' ? 'S' : st === 'crashed' ? 'C' : 'D';
      const u = unitOf(s);   // 課が変わったら（入れる・外す・名前・共有）、島を組み直す
      const o = orgOf(s);   // 役（部門の部屋・課の島）が変わったら、組み直す
      return `${s.id}:${s.businessId}:${s.name}:${s.role || ''}:${deptOf(s)}:${u ? `${u.id}/${u.name}/${u.shared ? 1 : 0}` : ''}:${o ? `${o.role}/${o.dept}` : ''}:${loc}`;
    }).join('|');
    // 課（課員のいない課の空の島・島の名札）
    const us = orgSum && Array.isArray(orgSum.units) ? orgSum.units.map((u) => `${u.id}/${u.name}/${u.dept}/${u.business}/${u.chief || ''}`).join(',') : '';
    return `${getLayoutMode()}#${getPanelOpen() ? 1 : 0}#${w}x${h}#${bs}#${ss}#${us}`;
  }

  // 島の名札の文字の幅（ドット）。描くときと同じ字体で測る（長い名前は、描くときに「…」で切る）
  const ISL_FONT = '600 11px "Yu Gothic UI","Segoe UI",sans-serif';
  const UNIT_LABEL_MAX = 150;
  function islandLabelDots(text) {
    if (!ctx) return 0;
    ctx.save();
    ctx.font = ISL_FONT;
    const px = ctx.measureText(String(text || '')).width;
    ctx.restore();
    return Math.min(UNIT_LABEL_MAX, Math.ceil((px + 10) / SCALE));
  }

  function buildIslandRoom(id, title, color, kind, sessions, maxInnerW, opts = {}) {
    const wallS = opts.wallS != null ? opts.wallS : WALL_S;
    const wallT = opts.wallT != null ? opts.wallT : WALL_T;
    const roomIn = opts.roomIn != null ? opts.roomIn : ROOM_IN;
    // 課ごと・役割ごとに島を作る（出てきた順を保つ）。課に入っている人は課の島（名札は課の名前）、ほかは、いまどおり役割ごと
    const groups = [];
    const byKey = new Map();
    for (const s of sessions) {
      let k;
      if (opts.groupFn) { const r = opts.groupFn(s); k = { key: 'r:' + r, label: r, unit: null }; } else k = islandOf(s);
      let g = byKey.get(k.key);
      if (!g) { g = { role: k.label, unit: k.unit, sessions: [] }; byKey.set(k.key, g); groups.push(g); }
      g.sessions.push(s);
    }
    const maxDeskCols = Math.max(1, Math.floor((maxInnerW - ISL_PAD * 2 + DESK_GX) / (DESK_W + DESK_GX)));
    const islands = groups.map((g) => {
      const n = g.sessions.length;
      const pref = n <= 1 ? 1 : n <= 4 ? 2 : n <= 6 ? 3 : 4;
      const cols = Math.max(1, Math.min(pref, maxDeskCols, n));
      const rows = Math.ceil(n / cols);
      const deskW = ISL_PAD * 2 + cols * DESK_W + (cols - 1) * DESK_GX;
      // 課の島は、名札（課の名前）が読める幅まで広げる（部屋の幅まで。机は真ん中に寄せる）
      const w = g.unit ? Math.max(deskW, Math.min(islandLabelDots(g.role), maxInnerW)) : deskW;
      const h = ISL_HEAD + ISL_PAD * 2 + rows * DESK_H + (rows - 1) * DESK_GY;
      return { role: g.role, unit: g.unit, sessions: g.sessions, cols, rows, w, h, offX: Math.floor((w - deskW) / 2), rx: 0, ry: 0 };
    });

    let cx = 0, cy = 0, rowH = 0, contentW = 0, contentH = 0;
    for (const isl of islands) {
      if (cx > 0 && cx + isl.w > maxInnerW) {
        cx = 0; cy += rowH + ISL_GAP; rowH = 0;
      }
      isl.rx = cx; isl.ry = cy;
      cx += isl.w + ISL_GAP;
      rowH = Math.max(rowH, isl.h);
      contentW = Math.max(contentW, isl.rx + isl.w);
      contentH = Math.max(contentH, isl.ry + isl.h);
    }
    if (!islands.length) {
      contentW = 86;
      contentH = 44;
    }
    const minW = Math.min(maxInnerW + (wallS + roomIn) * 2, Math.max(108, contentW + (wallS + roomIn) * 2));
    const rw = Math.max(minW, contentW + (wallS + roomIn) * 2);
    const rh = wallT + wallS + roomIn * 2 + contentH;
    return {
      id, title, color, kind, w: rw, h: rh, x: 0, y: 0,
      wallS, wallT, roomIn, glass: !!opts.glass,
      islands, desks: [], decorDesks: [],
    };
  }

  function buildBreakRoom(sleptList, maxInnerW, isFloor) {
    const sofaSlotW = 54, sofaSlotH = 38, gap = 8;
    const sofas = Math.max(2, Math.ceil(sleptList.length / 2));
    const pantryW = isFloor ? 48 : 0;
    const sofaAvail = Math.max(sofaSlotW, maxInnerW - pantryW - (isFloor ? 8 : 0));
    const maxCols = Math.max(1, Math.min(3, Math.floor((sofaAvail + gap) / (sofaSlotW + gap))));
    const cols = Math.min(sofas, maxCols);
    const rows = Math.ceil(sofas / cols);
    const sofaW = cols * sofaSlotW + (cols - 1) * gap;
    const contentW = sofaW + (isFloor ? 8 + pantryW : 0);
    const contentH = Math.max(isFloor ? 48 : 0, rows * sofaSlotH + (rows - 1) * gap + 6);
    const rw = Math.max(isFloor ? 176 : 120, contentW + (WALL_S + ROOM_IN) * 2);
    const rh = WALL_T + WALL_S + ROOM_IN * 2 + contentH;
    return {
      id: '__break', title: isFloor ? '給湯室・休憩室' : '休憩室', color: '#4ec9b0', kind: 'break',
      w: rw, h: rh, x: 0, y: 0, wallS: WALL_S, wallT: WALL_T, roomIn: ROOM_IN,
      sofas, cols, sofaSlotW, sofaSlotH, gap, pantryW, seats: [],
    };
  }

  function buildTroubleRoom(crashedList, maxInnerW, isFloor) {
    const spotW = 42, spotH = 38, gap = 6;
    const spots = Math.max(2, crashedList.length);
    const rackAreaW = isFloor ? 34 : 0;
    const spotAvail = Math.max(spotW, maxInnerW - rackAreaW);
    const maxCols = Math.max(1, Math.min(4, Math.floor((spotAvail + gap) / (spotW + gap))));
    const cols = Math.min(spots, maxCols);
    const rows = Math.ceil(spots / cols);
    const contentW = cols * spotW + (cols - 1) * gap + rackAreaW;
    const contentH = Math.max(isFloor ? 48 : 0, rows * spotH + (rows - 1) * gap + 6);
    const rw = Math.max(isFloor ? 132 : 110, contentW + (WALL_S + ROOM_IN) * 2);
    const rh = WALL_T + WALL_S + ROOM_IN * 2 + contentH;
    return {
      id: '__trouble', title: '困りごと', color: '#e0674d', kind: 'trouble',
      w: rw, h: rh, x: 0, y: 0, wallS: WALL_S, wallT: WALL_T, roomIn: ROOM_IN,
      spots, cols, spotW, spotH, gap, rackAreaW, seats: [],
    };
  }

  // ---- 部屋ごとの間取り（従来の表示＋秘書も社長室へ）
  function buildRoomsLayout() {
    const availW = Math.max(240, Math.floor(((scrollBox ? scrollBox.clientWidth : 800) - 16) / SCALE));
    const maxInnerW = Math.max(96, availW - PAD * 2 - (WALL_S + ROOM_IN) * 2);
    const businesses = liveBusinesses();
    const bizIds = new Set(businesses.map((b) => b.id));
    const allClaude = claudeSessions();

    const presList = allClaude.filter((s) => isPresident(s));
    const secList = allClaude.filter((s) => isSecretary(s));
    const execList = [...presList, ...secList];
    const execIds = new Set(execList.map((s) => s.id));
    const sleptList = allClaude.filter((s) => sessionState(s) === 'slept');
    const crashedList = allClaude.filter((s) => sessionState(s) === 'crashed');

    const rooms = [];
    let curY = PAD;
    let maxRight = availW;

    // 社長室（社長または秘書がいるとき、いちばん上に置く）
    if (execList.length) {
      const exec = buildIslandRoom('__exec', '社長室', '#c8a258', 'exec', execList, maxInnerW, {
        groupFn: (s) => (isSecretary(s) ? '秘書の席' : isPresident(s) ? '社長' : roleOf(s)),
      });
      exec.x = PAD; exec.y = curY;
      rooms.push(exec);
      curY += exec.h + ROOM_GAP;
      maxRight = Math.max(maxRight, exec.x + exec.w + PAD);
    }

    const flowRooms = businesses.map((b) => {
      const list = allClaude.filter((s) => s.businessId === b.id && !execIds.has(s.id));
      return buildIslandRoom(b.id, b.name, b.color || '#569cd6', 'biz', list, maxInnerW);
    });
    const stray = allClaude.filter((s) => !execIds.has(s.id) && !bizIds.has(s.businessId));
    if (stray.length) flowRooms.push(buildIslandRoom('__other', 'その他', '#8a8a8a', 'biz', stray, maxInnerW));

    const breakRoom = buildBreakRoom(sleptList, maxInnerW, false);
    const troubleRoom = buildTroubleRoom(crashedList, maxInnerW, false);
    flowRooms.push(breakRoom, troubleRoom);

    let curX = PAD, rowH = 0;
    for (const r of flowRooms) {
      if (curX > PAD && curX + r.w > availW - PAD) {
        curX = PAD; curY += rowH + ROOM_GAP; rowH = 0;
      }
      r.x = curX; r.y = curY;
      rooms.push(r);
      curX += r.w + ROOM_GAP;
      rowH = Math.max(rowH, r.h);
      maxRight = Math.max(maxRight, r.x + r.w + PAD);
    }
    const minH = Math.floor(((scrollBox ? scrollBox.clientHeight : 400) || 400) / SCALE);
    const totalW = Math.max(availW, maxRight);
    const totalH = Math.max(minH, curY + rowH + PAD);

    const { deskById, breakSeatById, troubleSeatById } = finalizeSeats(rooms, breakRoom, troubleRoom, sleptList, crashedList);
    return {
      mode: 'rooms', w: totalW, h: totalH, rooms,
      deskById, breakSeatById, troubleSeatById,
      breakRoom, troubleRoom, coffeeSpot: null,
    };
  }

  // ---- 部門ごとの間取り（V10 ④。大きなフロアの組み立てを使う）：中段に、部門ごとの部屋（開発・品質保証・セキュリティ・マーケティング）。
  // 入口（下の壁の真ん中）に部門長の机、中に課の島（名札は「課の名前｜担当の事業」、事業の色の帯。島の頭に課長の机、課員の机を人数ぶん）。
  // 部門長・課長のいない所は、空の机（「部門長の席」「課長の席」）。役の無い人は、いまどおり事業ごとの部屋（だれもいない事業の部屋は出さない）
  function islandFromSlots(label, unit, slots, maxInnerW, color) {
    const n = Math.max(1, slots.length);
    const maxDeskCols = Math.max(1, Math.floor((maxInnerW - ISL_PAD * 2 + DESK_GX) / (DESK_W + DESK_GX)));
    const pref = n <= 1 ? 1 : n <= 4 ? 2 : n <= 6 ? 3 : 4;
    const cols = Math.max(1, Math.min(pref, maxDeskCols, n));
    const rows = Math.ceil(n / cols);
    const deskW = ISL_PAD * 2 + cols * DESK_W + (cols - 1) * DESK_GX;
    const w = Math.max(deskW, Math.min(islandLabelDots(label), maxInnerW));
    const h = ISL_HEAD + ISL_PAD * 2 + rows * DESK_H + (rows - 1) * DESK_GY;
    return { role: label, unit, color: color || null, slots, sessions: slots.map((x) => x.s).filter(Boolean), cols, rows, w, h, offX: Math.floor((w - deskW) / 2), rx: 0, ry: 0 };
  }
  function buildDeptRoom(d, heads, islands, maxInnerW, opts) {
    const wallS = opts.wallS, wallT = opts.wallT, roomIn = opts.roomIn;
    let cx = 0, cy = 0, rowH = 0, contentW = 0, contentH = 0;
    for (const isl of islands) {
      if (cx > 0 && cx + isl.w > maxInnerW) { cx = 0; cy += rowH + ISL_GAP; rowH = 0; }
      isl.rx = cx; isl.ry = cy;
      cx += isl.w + ISL_GAP;
      rowH = Math.max(rowH, isl.h);
      contentW = Math.max(contentW, isl.rx + isl.w);
      contentH = Math.max(contentH, isl.ry + isl.h);
    }
    // 部門長の机：入口のそば（いちばん下の行の真ん中。部屋の高さをそろえたあとで、下に寄せる）
    const slots = heads.length ? heads.map((s) => ({ s, exec: true })) : [{ s: null, label: '部門長の席', exec: true }];
    const head = islandFromSlots(`${d.label}長`, null, slots, maxInnerW, null);
    head.ry = islands.length ? contentH + ISL_GAP : 0;
    contentW = Math.max(contentW, head.w);
    contentH = head.ry + head.h;
    const rw = Math.max(Math.min(maxInnerW, 108) + (wallS + roomIn) * 2, contentW + (wallS + roomIn) * 2);
    head.rx = Math.max(0, Math.floor((rw - (wallS + roomIn) * 2 - head.w) / 2));
    return {
      id: '__dept_' + d.key, title: d.label, color: d.color, kind: 'dept', deptKey: d.key,
      w: rw, h: wallT + wallS + roomIn * 2 + contentH, x: 0, y: 0, wallS, wallT, roomIn, glass: true,
      islands: [...islands, head], headIsl: head, desks: [], decorDesks: [],
    };
  }
  function buildOrgRooms(allClaude, execIds, businesses, bizIds, floorSpan, maxFullW) {
    const opt = { wallS: 4, wallT: WALL_T, roomIn: ROOM_IN, glass: true };
    const people = allClaude.filter((s) => !execIds.has(s.id) && isOrgRoomPerson(s));
    const peopleIds = new Set(people.map((s) => s.id));
    // 課（ui:officeOrg。課員のいない課も、空の島として出す）。まだ届いていなければ、人の課から作る
    const units = new Map();
    for (const u of (orgSum && Array.isArray(orgSum.units) ? orgSum.units : [])) {
      if (u && typeof u.id === 'string' && u.id) units.set(u.id, { id: u.id, name: String(u.name || ''), dept: String(u.dept || ''), business: String(u.business || '') });
    }
    for (const s of people) {
      const u = unitOf(s), o = orgOf(s);
      if (u && o.role !== 'head' && !units.has(u.id)) units.set(u.id, { id: u.id, name: u.name, dept: o.dept, business: s.businessId });
    }
    const each = Math.max(150, Math.floor((floorSpan - CORRIDOR_V * 3) / 4) - (opt.wallS + ROOM_IN) * 2);
    const placed = new Set();
    const rooms = OFFICE_ORG_DEPTS.map((d) => {
      const heads = people.filter((s) => orgOf(s).role === 'head' && orgOf(s).dept === d.key);
      heads.forEach((s) => placed.add(s.id));
      const isl = [...units.values()].filter((u) => u.dept === d.key).map((u) => {
        const inU = people.filter((s) => orgOf(s).role !== 'head' && unitOf(s) && unitOf(s).id === u.id);
        const chief = inU.find((s) => orgOf(s).role === 'chief');
        const members = inU.filter((s) => s !== chief);
        inU.forEach((s) => placed.add(s.id));
        const b = liveBusinesses().find((x) => x.id === u.business);
        const slots = [chief ? { s: chief } : { s: null, label: '課長の席' }, ...members.map((s) => ({ s }))];
        return islandFromSlots(`${u.name || '名前なし'}｜${b ? b.name : '?'}`, { id: u.id, name: u.name, shared: false }, slots, each, b ? (b.color || '#569cd6') : '#8a8a8a');
      });
      // 課の分からない課長・課員（届く途中など）も、机が無くならないように、部門の部屋に置く
      const lost = people.filter((s) => !placed.has(s.id) && orgOf(s).dept === d.key);
      if (lost.length) {
        lost.forEach((s) => placed.add(s.id));
        isl.push(islandFromSlots('課（読み込み中）', null, lost.map((s) => ({ s })), each, null));
      }
      return buildDeptRoom(d, heads, isl, each, opt);
    });
    for (const b of businesses) {
      const list = allClaude.filter((s) => s.businessId === b.id && !execIds.has(s.id) && !peopleIds.has(s.id));
      if (list.length) rooms.push(buildIslandRoom(b.id, b.name, b.color || '#569cd6', 'biz', list, maxFullW, opt));
    }
    const stray = allClaude.filter((s) => !execIds.has(s.id) && !peopleIds.has(s.id) && !bizIds.has(s.businessId));
    if (stray.length) rooms.push(buildIslandRoom('__other', 'その他', '#8a8a8a', 'biz', stray, maxFullW, opt));
    return rooms;
  }
  // 会議室の椅子の位置（drawMeetingFurniture と同じ計算。上の列 → 下の列の順。人の絵の左上）
  function meetingSeats(r) {
    const wallS = r.wallS != null ? r.wallS : WALL_S;
    const wallT = r.wallT != null ? r.wallT : WALL_T;
    const fx = r.x + wallS, fy = r.y + wallT, fw = r.w - wallS * 2, fh = r.h - wallT - wallS;
    const tw = Math.min(82, Math.max(48, fw - 40));
    const th = Math.min(28, Math.max(20, fh - 38));
    const tx = fx + Math.floor((fw - tw) / 2);
    const ty = fy + Math.floor((fh - th) / 2) + 2;
    const chairN = Math.max(3, Math.floor((tw - 6) / 16));   // 少なくとも 6 席（社長・秘書・部門長 4 人）
    const step = Math.floor(tw / chairN);
    const seats = [];
    for (let i = 0; i < chairN; i++) seats.push({ x: tx + 1 + i * step, y: ty - 17, room: r });
    for (let i = 0; i < chairN; i++) seats.push({ x: tx + 1 + i * step, y: ty + th - 5, room: r });
    return seats;
  }

  // ---- 大きなフロアの間取り（上段：社長室・会議室／中段：部署／下段：給湯室・困りごと＋通路）。deptMode：中段を部門ごとの部屋にする（V10 ④）
  function buildFloorLayout(deptMode) {
    const availW = Math.max(320, Math.floor(((scrollBox ? scrollBox.clientWidth : 860) - 16) / SCALE));
    const outerM = 8;
    const outerWall = 4;
    const contentLeft = outerM + outerWall + SPINE_W;
    const innerSpan = Math.max(260, availW - (outerM + outerWall + SPINE_W) * 2);

    const businesses = liveBusinesses();
    const bizIds = new Set(businesses.map((b) => b.id));
    const allClaude = claudeSessions();

    const presList = allClaude.filter((s) => isPresident(s));
    const secList = allClaude.filter((s) => isSecretary(s));
    const execIds = new Set([...presList, ...secList].map((s) => s.id));
    const sleptList = allClaude.filter((s) => sessionState(s) === 'slept');
    const crashedList = allClaude.filter((s) => sessionState(s) === 'crashed');

    const rooms = [];
    const corridors = []; // 描画用の通路の帯

    // 1. 上段：社長室（社長の机・秘書の席・応接の椅子）＋ 会議室（大きな机と椅子）
    const presSlots = Math.max(1, presList.length);
    const secSlots = Math.max(1, secList.length);
    const presCols = Math.min(2, presSlots);
    const presRows = Math.ceil(presSlots / presCols);
    const secCols = Math.min(2, secSlots);
    const secRows = Math.ceil(secSlots / secCols);
    const presW = ISL_PAD * 2 + presCols * DESK_W + (presCols - 1) * DESK_GX;
    const presH = ISL_HEAD + ISL_PAD * 2 + presRows * DESK_H + (presRows - 1) * DESK_GY;
    const secW = ISL_PAD * 2 + secCols * DESK_W + (secCols - 1) * DESK_GX;
    const secH = ISL_HEAD + ISL_PAD * 2 + secRows * DESK_H + (secRows - 1) * DESK_GY;
    const recepW = 62, recepH = 48;

    const execInnerW = presW + 8 + secW + 8 + recepW;
    const execInnerH = Math.max(presH, secH, recepH + 8);
    const execRoom = {
      id: '__exec', title: '社長室', color: '#c8a258', kind: 'exec',
      wallS: WALL_S, wallT: WALL_T, roomIn: ROOM_IN, glass: true,
      w: execInnerW + (WALL_S + ROOM_IN) * 2,
      h: WALL_T + WALL_S + ROOM_IN * 2 + execInnerH,
      x: contentLeft, y: outerM + outerWall + 6,
      presList, secList, presCols, presRows, secCols, secRows,
      presW, presH, secW, secH, recepW, recepH,
      islands: [], desks: [], decorDesks: [],
    };

    const meetMinW = 138;
    const meetW = Math.max(meetMinW, innerSpan - execRoom.w - CORRIDOR_V);
    const topH = Math.max(execRoom.h, 88);
    execRoom.h = topH;
    const meetRoom = {
      id: '__meeting', title: '会議室', color: '#6b9ac4', kind: 'meeting',
      wallS: WALL_S, wallT: WALL_T, roomIn: ROOM_IN, glass: true,
      w: meetW, h: topH,
      x: execRoom.x + execRoom.w + CORRIDOR_V, y: execRoom.y,
      islands: [], desks: [], decorDesks: [],
    };
    rooms.push(execRoom, meetRoom);

    const topRight = meetRoom.x + meetRoom.w;
    const corridor1Y = execRoom.y + topH + Math.floor(CORRIDOR_H / 2);
    corridors.push({ y: execRoom.y + topH, h: CORRIDOR_H });

    // 上段の入口（下壁から corridor1Y へ）
    execRoom.doorSide = 'bottom';
    execRoom.doorX = execRoom.x + Math.floor(execRoom.w * 0.5);
    execRoom.doorY = execRoom.y + execRoom.h;
    execRoom.doorInY = execRoom.y + execRoom.h - WALL_S - 10;
    execRoom.aisleY = corridor1Y;

    meetRoom.doorSide = 'bottom';
    meetRoom.doorX = meetRoom.x + Math.floor(meetRoom.w * 0.5);
    meetRoom.doorY = meetRoom.y + meetRoom.h;
    meetRoom.doorInY = meetRoom.y + meetRoom.h - WALL_S - 10;
    meetRoom.aisleY = corridor1Y;

    // 2. 中段：事業ごとの部署（低い仕切り・ガラス壁・入口・看板）
    const floorSpan = Math.max(innerSpan, topRight - contentLeft);
    const maxDeptInnerW = Math.max(104, floorSpan - (4 + ROOM_IN) * 2);
    let deptRooms;
    if (deptMode) deptRooms = buildOrgRooms(allClaude, execIds, businesses, bizIds, floorSpan, maxDeptInnerW);
    else {
      deptRooms = businesses.map((b) => {
        const list = allClaude.filter((s) => s.businessId === b.id && !execIds.has(s.id));
        return buildIslandRoom(b.id, b.name, b.color || '#569cd6', 'biz', list, maxDeptInnerW, { wallS: 4, wallT: WALL_T, roomIn: ROOM_IN, glass: true });
      });
      const stray = allClaude.filter((s) => !execIds.has(s.id) && !bizIds.has(s.businessId));
      if (stray.length) {
        deptRooms.push(buildIslandRoom('__other', 'その他', '#8a8a8a', 'biz', stray, maxDeptInnerW, { wallS: 4, wallT: WALL_T, roomIn: ROOM_IN, glass: true }));
      }
    }

    // 部署を行に並べる（行ごとに高さをそろえ、行の下に横通路を置く）
    const midRows = [];
    let curRow = [], curW = 0;
    for (const r of deptRooms) {
      if (curRow.length && curW + CORRIDOR_V + r.w > floorSpan) {
        midRows.push(curRow);
        curRow = []; curW = 0;
      }
      curRow.push(r);
      curW += (curRow.length > 1 ? CORRIDOR_V : 0) + r.w;
    }
    if (curRow.length) midRows.push(curRow);

    let curY = execRoom.y + topH + CORRIDOR_H;
    let maxRight = topRight;
    let lastAisleY = corridor1Y;
    for (const row of midRows) {
      const rh = Math.max(...row.map((r) => r.h));
      let cx = contentLeft;
      const aisleY = curY + rh + Math.floor(CORRIDOR_H / 2);
      corridors.push({ y: curY + rh, h: CORRIDOR_H });
      for (const r of row) {
        r.x = cx; r.y = curY; r.h = rh;
        // 部門長の机は、高さをそろえたあとで、入口（下）のそばに寄せる
        if (r.headIsl) r.headIsl.ry = Math.max(r.headIsl.ry, rh - (r.wallT + r.wallS + r.roomIn * 2) - r.headIsl.h);
        r.doorSide = 'bottom';
        r.doorX = r.x + Math.floor(r.w / 2);
        r.doorY = r.y + r.h;
        r.doorInY = r.y + r.h - r.wallS - 10;
        r.aisleY = aisleY;
        rooms.push(r);
        cx += r.w + CORRIDOR_V;
        maxRight = Math.max(maxRight, r.x + r.w);
      }
      curY += rh + CORRIDOR_H;
      lastAisleY = aisleY;
    }

    // 3. 下段：給湯室・休憩室（ソファ・コーヒーの機械）＋ 困りごと（サーバー室・赤い警告灯）
    if (maxRight > topRight) {
      meetRoom.w += maxRight - topRight;
      meetRoom.doorX = meetRoom.x + Math.floor(meetRoom.w * 0.5);
    }
    meetRoom.seats = meetingSeats(meetRoom);   // 経営会議のあいだ、社長・秘書・部門長が座る椅子
    const halfMax = Math.max(130, Math.floor((floorSpan - CORRIDOR_V) / 2) - (WALL_S + ROOM_IN) * 2);
    const breakRoom = buildBreakRoom(sleptList, halfMax, true);
    const troubleRoom = buildTroubleRoom(crashedList, halfMax, true);
    const botH = Math.max(breakRoom.h, troubleRoom.h, 80);
    breakRoom.x = contentLeft; breakRoom.y = curY; breakRoom.h = botH;
    troubleRoom.x = breakRoom.x + breakRoom.w + CORRIDOR_V; troubleRoom.y = curY; troubleRoom.h = botH;
    // 右端まで余裕があれば少し広げて揃える
    const botGap = maxRight - (troubleRoom.x + troubleRoom.w);
    if (botGap > 0) troubleRoom.w += botGap;
    maxRight = Math.max(maxRight, troubleRoom.x + troubleRoom.w);

    // 下段の入口（上壁の右寄り。左側の部屋名と重ならない位置）
    for (const br of [breakRoom, troubleRoom]) {
      br.doorSide = 'top';
      br.doorX = Math.min(br.x + br.w - 22, Math.max(br.x + 84, br.x + Math.floor(br.w * 0.72)));
      br.doorY = br.y;
      br.doorInY = br.y + WALL_T + 10;
      br.aisleY = lastAisleY;
    }
    rooms.push(breakRoom, troubleRoom);

    const floorRect = {
      x: outerM,
      y: outerM,
      w: (maxRight + SPINE_W + outerWall) - outerM,
      h: (curY + botH + 6 + outerWall) - outerM,
      wall: outerWall,
    };
    const spineLeftX = floorRect.x + outerWall + Math.floor(SPINE_W / 2);
    const spineRightX = floorRect.x + floorRect.w - outerWall - Math.floor(SPINE_W / 2);

    const minH = Math.floor(((scrollBox ? scrollBox.clientHeight : 420) || 420) / SCALE);
    const totalW = Math.max(availW, floorRect.x + floorRect.w + outerM);
    const totalH = Math.max(minH, floorRect.y + floorRect.h + outerM);

    // 社長室の机（社長・秘書）と応接セットの座標を確定する
    const deskById = new Map();
    {
      const fx = execRoom.x + WALL_S + ROOM_IN;
      const fy = execRoom.y + WALL_T + ROOM_IN;
      // 社長の島
      const pIsl = { role: '社長', x: fx, y: fy, w: execRoom.presW, h: execRoom.presH };
      execRoom.islands.push(pIsl);
      for (let i = 0; i < presSlots; i++) {
        const col = i % execRoom.presCols, row = Math.floor(i / execRoom.presCols);
        const dx = pIsl.x + ISL_PAD + col * (DESK_W + DESK_GX);
        const dy = pIsl.y + ISL_HEAD + ISL_PAD + row * (DESK_H + DESK_GY);
        const s = presList[i];
        if (s) {
          const desk = { id: s.id, x: dx, y: dy, w: DESK_W, h: DESK_H, seatX: dx + 15, seatY: dy + 8, room: execRoom, isExecDesk: true };
          execRoom.desks.push(desk);
          deskById.set(s.id, desk);
        } else {
          execRoom.decorDesks.push({ x: dx, y: dy, w: DESK_W, h: DESK_H, isExecDesk: true, label: '社長席' });
        }
      }
      // 秘書の島
      const sIsl = { role: '秘書', x: fx + execRoom.presW + 8, y: fy, w: execRoom.secW, h: execRoom.secH };
      execRoom.islands.push(sIsl);
      for (let i = 0; i < secSlots; i++) {
        const col = i % execRoom.secCols, row = Math.floor(i / execRoom.secCols);
        const dx = sIsl.x + ISL_PAD + col * (DESK_W + DESK_GX);
        const dy = sIsl.y + ISL_HEAD + ISL_PAD + row * (DESK_H + DESK_GY);
        const s = secList[i];
        if (s) {
          const desk = { id: s.id, x: dx, y: dy, w: DESK_W, h: DESK_H, seatX: dx + 15, seatY: dy + 8, room: execRoom, isExecDesk: false };
          execRoom.desks.push(desk);
          deskById.set(s.id, desk);
        } else {
          execRoom.decorDesks.push({ x: dx, y: dy, w: DESK_W, h: DESK_H, isExecDesk: false, label: '秘書席' });
        }
      }
      // 応接エリア
      execRoom.reception = { x: sIsl.x + sIsl.w + 8, y: fy + 4, w: execRoom.recepW, h: execRoom.recepH };
    }

    const seats = finalizeSeats(rooms, breakRoom, troubleRoom, sleptList, crashedList, deskById);

    // 給湯室のコーヒー機械と立ち位置
    const pantryX = breakRoom.x + breakRoom.w - WALL_S - ROOM_IN - breakRoom.pantryW + 4;
    const pantryY = breakRoom.y + WALL_T + ROOM_IN + 2;
    breakRoom.pantry = { x: pantryX, y: pantryY, w: breakRoom.pantryW - 6, h: 36 };
    const coffeeSpot = { x: pantryX + 12, y: pantryY + 20, room: breakRoom };

    return {
      mode: 'floor', variant: deptMode ? 'dept' : 'floor', w: totalW, h: totalH, rooms, floorRect, corridors, meetRoom,
      spineLeftX, spineRightX,
      deskById: seats.deskById, breakSeatById: seats.breakSeatById, troubleSeatById: seats.troubleSeatById,
      breakRoom, troubleRoom, coffeeSpot,
    };
  }

  function finalizeSeats(rooms, breakRoom, troubleRoom, sleptList, crashedList, existingDeskById) {
    const deskById = existingDeskById || new Map();
    for (const r of rooms) {
      if (!r.islands || r.id === '__exec' && existingDeskById) continue;
      const fx = r.x + (r.wallS || WALL_S) + (r.roomIn || ROOM_IN);
      const fy = r.y + (r.wallT || WALL_T) + (r.roomIn || ROOM_IN);
      for (const isl of r.islands) {
        if (!isl.sessions && !isl.slots) continue;
        isl.x = fx + isl.rx;
        isl.y = fy + isl.ry;
        // slots：部門の部屋の島（課長の席・部門長の席は、空でも机を置く）。ほかは、いまどおり人の数だけ
        (isl.slots || isl.sessions.map((s) => ({ s }))).forEach((slot, idx) => {
          const col = idx % isl.cols;
          const row = Math.floor(idx / isl.cols);
          const dx = isl.x + ISL_PAD + (isl.offX || 0) + col * (DESK_W + DESK_GX);
          const dy = isl.y + ISL_HEAD + ISL_PAD + row * (DESK_H + DESK_GY);
          const s = slot.s;
          if (!s) {
            r.decorDesks.push({ x: dx, y: dy, w: DESK_W, h: DESK_H, isExecDesk: !!slot.exec, label: slot.label || '' });
            return;
          }
          const desk = {
            id: s.id, x: dx, y: dy, w: DESK_W, h: DESK_H,
            seatX: dx + 15, seatY: dy + 8,
            room: r, isExecDesk: (r.kind === 'exec' && !isSecretary(s)) || !!slot.exec,
          };
          r.desks.push(desk);
          deskById.set(s.id, desk);
        });
      }
    }

    const breakSeatById = new Map();
    {
      const fx = breakRoom.x + WALL_S + ROOM_IN;
      const fy = breakRoom.y + WALL_T + ROOM_IN;
      for (let i = 0; i < breakRoom.sofas; i++) {
        const col = i % breakRoom.cols;
        const row = Math.floor(i / breakRoom.cols);
        const sx = fx + col * (breakRoom.sofaSlotW + breakRoom.gap);
        const sy = fy + row * (breakRoom.sofaSlotH + breakRoom.gap);
        breakRoom.seats.push({ x: sx, y: sy, w: breakRoom.sofaSlotW, h: breakRoom.sofaSlotH });
      }
      sleptList.forEach((s, idx) => {
        const sofa = breakRoom.seats[Math.floor(idx / 2)];
        const side = idx % 2;
        breakSeatById.set(s.id, { x: sofa.x + (side === 0 ? 7 : 27), y: sofa.y + 6, room: breakRoom });
      });
    }

    const troubleSeatById = new Map();
    {
      const fx = troubleRoom.x + WALL_S + ROOM_IN;
      const fy = troubleRoom.y + WALL_T + ROOM_IN;
      for (let i = 0; i < troubleRoom.spots; i++) {
        const col = i % troubleRoom.cols;
        const row = Math.floor(i / troubleRoom.cols);
        const tx = fx + col * (troubleRoom.spotW + troubleRoom.gap);
        const ty = fy + row * (troubleRoom.spotH + troubleRoom.gap);
        troubleRoom.seats.push({ x: tx, y: ty, w: troubleRoom.spotW, h: troubleRoom.spotH });
      }
      crashedList.forEach((s, idx) => {
        const sp = troubleRoom.seats[idx];
        troubleSeatById.set(s.id, { x: sp.x + 13, y: sp.y + 6, room: troubleRoom });
      });
    }
    return { deskById, breakSeatById, troubleSeatById };
  }

  function buildLayout() {
    const m = getLayoutMode();
    layout = m === 'rooms' ? buildRoomsLayout() : buildFloorLayout(m === 'dept');
    resizeCanvases();
  }

  function resizeCanvases() {
    if (!layout || !canvas) return;
    const dpr = Math.max(1, window.devicePixelRatio || 1);
    const cssW = layout.w * SCALE;
    const cssH = layout.h * SCALE;
    off.width = layout.w;
    off.height = layout.h;
    canvas.style.width = cssW + 'px';
    canvas.style.height = cssH + 'px';
    canvas.width = Math.round(cssW * dpr);
    canvas.height = Math.round(cssH * dpr);
  }

  function relocateActiveTalks(now) {
    if (!layout || !activeTalks.length) return;
    const keep = [];
    for (const t of activeTalks) {
      const toDesk = layout.deskById.get(t.toId);
      if (!toDesk) continue;
      if (t.kind === 'walk') {
        const fromDesk = layout.deskById.get(t.fromId);
        if (!fromDesk) continue;
        const homePt = { x: fromDesk.seatX, y: fromDesk.seatY };
        const toSpot = standSpotNear(toDesk);
        const goPath = buildCorridorPath(homePt, fromDesk.room, toSpot, toDesk.room);
        const backPath = buildCorridorPath(toSpot, toDesk.room, homePt, fromDesk.room);
        t.toSpot = toSpot;
        t.goPath = goPath;
        t.backPath = backPath;
        if (t.phase === 'talk') {
          t.x = toSpot.x; t.y = toSpot.y;
        } else if (t.phase === 'go') {
          const p = Math.min(1, Math.max(0, (now - t.t0) / Math.max(1, t.dur)));
          t.dur = walkDuration(goPath);
          t.t0 = now - p * t.dur;
          const pt = samplePath(goPath, p);
          t.x = pt.x; t.y = pt.y;
        } else if (t.phase === 'back') {
          const p = Math.min(1, Math.max(0, (now - t.t0) / Math.max(1, t.dur)));
          t.dur = walkDuration(backPath);
          t.t0 = now - p * t.dur;
          const pt = samplePath(backPath, p);
          t.x = pt.x; t.y = pt.y;
        }
        keep.push(t);
      } else {
        const fromDesk = t.fromId ? layout.deskById.get(t.fromId) : null;
        t.fromPt = fromDesk
          ? { x: fromDesk.x + 20, y: fromDesk.y + 18 }
          : { x: Math.max(10, layout.w / 2), y: Math.max(10, layout.h - 14) };
        t.toPt = { x: toDesk.x + 28, y: toDesk.y + 18 };
        if (t.phase === 'show') {
          t.x = t.toPt.x; t.y = t.toPt.y;
        } else if (t.phase === 'fly') {
          const p = Math.min(1, Math.max(0, (now - t.t0) / Math.max(1, t.dur)));
          const e = p < 0.5 ? 2 * p * p : 1 - Math.pow(-2 * p + 2, 2) / 2;
          t.x = t.fromPt.x + (t.toPt.x - t.fromPt.x) * e;
          t.y = t.fromPt.y + (t.toPt.y - t.fromPt.y) * e - Math.sin(p * Math.PI) * 18;
        }
        keep.push(t);
      }
    }
    activeTalks = keep;
  }

  function ensureLayout() {
    const now = performance.now();
    const k = computeLayoutKey();
    if (!layout || k !== lastLayoutKey) {
      lastLayoutKey = k;
      buildLayout();
      // 机が残っている連絡アニメは座標を合わせ直して続ける
      relocateActiveTalks(now);
      coffeeTrips.clear();
    }
    syncActors(now);
  }

  // ---- 通路を通る折れ線経路（大きなフロアでは壁を斜めに横切らない）
  function simplifyPath(pts) {
    const out = [];
    for (const p of pts) {
      const last = out[out.length - 1];
      if (last && Math.abs(last.x - p.x) < 0.5 && Math.abs(last.y - p.y) < 0.5) continue;
      if (out.length >= 2) {
        const a = out[out.length - 2];
        const sameX = Math.abs(a.x - last.x) < 0.5 && Math.abs(last.x - p.x) < 0.5;
        const sameY = Math.abs(a.y - last.y) < 0.5 && Math.abs(last.y - p.y) < 0.5;
        if (sameX || sameY) { out[out.length - 1] = p; continue; }
      }
      out.push({ x: p.x, y: p.y });
    }
    return out.length >= 2 ? out : [pts[0], pts[pts.length - 1]];
  }

  function pathLength(pts) {
    let total = 0;
    for (let i = 1; i < pts.length; i++) {
      total += Math.hypot(pts[i].x - pts[i - 1].x, pts[i].y - pts[i - 1].y);
    }
    return total;
  }

  function samplePath(pts, t) {
    if (!pts || !pts.length) return { x: 0, y: 0 };
    if (pts.length === 1 || t <= 0) return { x: pts[0].x, y: pts[0].y };
    if (t >= 1) return { x: pts[pts.length - 1].x, y: pts[pts.length - 1].y };
    const e = t < 0.5 ? 2 * t * t : 1 - Math.pow(-2 * t + 2, 2) / 2;
    const total = pathLength(pts);
    if (total < 0.5) return { x: pts[pts.length - 1].x, y: pts[pts.length - 1].y };
    let target = total * e;
    for (let i = 1; i < pts.length; i++) {
      const seg = Math.hypot(pts[i].x - pts[i - 1].x, pts[i].y - pts[i - 1].y);
      if (target <= seg || i === pts.length - 1) {
        const u = seg > 0 ? Math.min(1, target / seg) : 1;
        return {
          x: pts[i - 1].x + (pts[i].x - pts[i - 1].x) * u,
          y: pts[i - 1].y + (pts[i].y - pts[i - 1].y) * u,
        };
      }
      target -= seg;
    }
    return { x: pts[pts.length - 1].x, y: pts[pts.length - 1].y };
  }

  function buildCorridorPath(fromPt, fromRoom, toPt, toRoom) {
    if (!layout || layout.mode !== 'floor' || !fromRoom || !toRoom) {
      return simplifyPath([fromPt, toPt]);
    }
    if (fromRoom.id === toRoom.id) {
      // 同じ部屋の中（例：社長室の中で秘書と社長が話す）
      return simplifyPath([fromPt, { x: toPt.x, y: fromPt.y }, toPt]);
    }
    const p1 = { x: fromPt.x, y: fromRoom.doorInY };
    const p2 = { x: fromRoom.doorX, y: fromRoom.doorInY };
    const p3 = { x: fromRoom.doorX, y: fromRoom.aisleY };
    const q3 = { x: toRoom.doorX, y: toRoom.aisleY };
    const q2 = { x: toRoom.doorX, y: toRoom.doorInY };
    const q1 = { x: toPt.x, y: toRoom.doorInY };

    if (Math.abs(p3.y - q3.y) < 1) {
      return simplifyPath([fromPt, p1, p2, p3, q3, q2, q1, toPt]);
    }
    // 違う段へ移動するときは、近い側の縦通路を通る
    const dL = Math.abs(p3.x - layout.spineLeftX) + Math.abs(q3.x - layout.spineLeftX);
    const dR = Math.abs(p3.x - layout.spineRightX) + Math.abs(q3.x - layout.spineRightX);
    const sx = dL <= dR ? layout.spineLeftX : layout.spineRightX;
    return simplifyPath([fromPt, p1, p2, p3, { x: sx, y: p3.y }, { x: sx, y: q3.y }, q3, q2, q1, toPt]);
  }

  function walkDuration(pts) {
    if (!layout || layout.mode !== 'floor') return WALK_MS;
    const len = pathLength(pts);
    return Math.max(700, Math.min(2400, Math.round(len * 7.5)));
  }

  // ---- 人の座標と歩行の補間
  function targetOf(s) {
    const st = sessionState(s);
    if (st === 'stopped') return { zone: 'none', x: 0, y: 0, room: null };
    if (st === 'slept') {
      const p = layout.breakSeatById.get(s.id);
      return p ? { zone: 'break', x: p.x, y: p.y, room: p.room } : { zone: 'none', x: 0, y: 0, room: null };
    }
    if (st === 'crashed') {
      const p = layout.troubleSeatById.get(s.id);
      return p ? { zone: 'trouble', x: p.x, y: p.y, room: p.room } : { zone: 'none', x: 0, y: 0, room: null };
    }
    // 経営会議のあいだは、会議室の椅子へ（起きている人だけ。閉じたら、机へ歩いて戻る）
    const ms = meetingSeatOf(s);
    if (ms && isAtDeskState(st)) return { zone: 'meeting', x: ms.x, y: ms.y, room: ms.room };
    const d = layout.deskById.get(s.id);
    return d ? { zone: 'desk', x: d.seatX, y: d.seatY, room: d.room } : { zone: 'none', x: 0, y: 0, room: null };
  }
  const MEET_SHORT = { dev: '開発', qa: '品証', security: 'セキュ', marketing: 'マーケ' };
  function meetShort(s) {
    const o = orgOf(s);
    if (!o) return s.name;
    return o.role === 'president' ? '社長' : o.role === 'secretary' ? '秘書' : (MEET_SHORT[o.dept] || s.name);
  }
  // 会議に出ている人の椅子：社長 → 秘書 → 部門長（部門の順）の順に座る（会議室のある間取りだけ）
  function meetingSeatOf(s) {
    if (!layout || !layout.meetRoom || !Array.isArray(layout.meetRoom.seats) || !inMeeting(s)) return null;
    const rank = (x) => { const o = orgOf(x); const r = o ? o.role : ''; return r === 'president' ? 0 : r === 'secretary' ? 1 : 2 + Math.max(0, OFFICE_ORG_DEPTS.findIndex((d) => o && d.key === o.dept)); };
    const list = claudeSessions().filter((x) => inMeeting(x) && isAtDeskState(sessionState(x))).sort((a, b) => rank(a) - rank(b) || String(a.id).localeCompare(String(b.id)));
    const i = list.findIndex((x) => x.id === s.id);
    return i >= 0 ? layout.meetRoom.seats[i % layout.meetRoom.seats.length] : null;
  }

  function syncActors(now) {
    if (!layout) return;
    const live = claudeSessions();
    const liveIds = new Set(live.map((s) => s.id));
    for (const id of actors.keys()) if (!liveIds.has(id)) actors.delete(id);

    for (const s of live) {
      const dst = targetOf(s);
      const prev = actors.get(s.id);
      if (!prev) {
        actors.set(s.id, { x: dst.x, y: dst.y, path: null, t0: 0, dur: WALK_MS, zone: dst.zone, room: dst.room });
        continue;
      }
      if (dst.zone === 'none') {
        prev.zone = 'none'; prev.t0 = 0; prev.path = null; prev.room = null;
        continue;
      }
      if (prev.zone === 'none') {
        prev.x = dst.x; prev.y = dst.y; prev.path = null; prev.t0 = 0; prev.zone = dst.zone; prev.room = dst.room;
      } else if (prev.zone !== dst.zone) {
        const path = buildCorridorPath({ x: prev.x, y: prev.y }, prev.room, { x: dst.x, y: dst.y }, dst.room);
        prev.path = path;
        prev.dur = walkDuration(path);
        prev.zone = dst.zone; prev.room = dst.room; prev.t0 = now;
      } else if (prev.t0 && now - prev.t0 < prev.dur) {
        // 歩行中はそのまま進める
      } else {
        prev.x = dst.x; prev.y = dst.y; prev.path = null; prev.t0 = 0; prev.room = dst.room;
      }
    }
  }

  function stepActors(now) {
    for (const a of actors.values()) {
      if (a.zone === 'none' || !a.t0 || !a.path) continue;
      const p = Math.min(1, (now - a.t0) / a.dur);
      const pt = samplePath(a.path, p);
      a.x = pt.x; a.y = pt.y;
      if (p >= 1) { a.t0 = 0; a.path = null; }
    }
  }

  // ---- D-1 / D-3：連絡の様子（歩いて話す／手紙が飛ぶ）
  function resetDynamicMoves() {
    activeTalks = [];
    talkQueue = [];
    coffeeTrips.clear();
  }

  function isSessionBusyTalking(id) {
    return activeTalks.some((t) => t.kind === 'walk' && t.fromId === id);
  }

  function standSpotNear(desk) {
    if (!desk) return { x: 0, y: 0 };
    const r = desk.room;
    const minX = r ? r.x + (r.wallS || WALL_S) + 4 : desk.x - 16;
    const maxX = r ? r.x + r.w - (r.wallS || WALL_S) - 20 : desk.x + desk.w + 4;
    const prefX = desk.seatX + 18 <= maxX ? desk.seatX + 18 : Math.max(minX, desk.seatX - 18);
    return { x: prefX, y: desk.seatY + 3 };
  }

  function startOneTalk(ev, now) {
    if (!layout) return false;
    const toS = sessOf(ev.to);
    const toDesk = layout.deskById.get(ev.to);
    if (!toS || !toDesk) return false;

    const fromS = ev.from ? sessOf(ev.from) : null;
    const fromDesk = fromS ? layout.deskById.get(fromS.id) : null;
    const fromSt = fromS ? sessionState(fromS) : 'stopped';
    // 台帳の【指示】【報告】：吹き出しの色と札は、Hub が渡す ev.order.kind からだけ作る（文の中身では決めない。ふつうの連絡の「#12 …」と見分ける）
    const orderKind = ev.order && (ev.order.kind === 'instruct' || ev.order.kind === 'report') ? ev.order.kind : '';
    const toSt = sessionState(toS);
    // 会議に出ている人は、席を立たない（手紙にする）
    const away = (id) => { const a = actors.get(id); return !!(a && a.zone === 'meeting'); };
    const canWalk = !!(fromS && fromDesk && fromS.id !== toS.id && isAtDeskState(fromSt) && isAtDeskState(toSt) && !away(fromS.id) && !away(toS.id));

    if (canWalk) {
      if (isSessionBusyTalking(fromS.id)) return false; // 同じ送り主が歩き中なら待つ
      // コーヒー散歩中なら切り上げて会話へ向かう
      coffeeTrips.delete(fromS.id);
      const a = actors.get(fromS.id);
      const startPt = a && a.zone !== 'none' ? { x: a.x, y: a.y } : { x: fromDesk.seatX, y: fromDesk.seatY };
      const homePt = { x: fromDesk.seatX, y: fromDesk.seatY };
      const toSpot = standSpotNear(toDesk);
      const goPath = buildCorridorPath(startPt, fromDesk.room, toSpot, toDesk.room);
      const backPath = buildCorridorPath(toSpot, toDesk.room, homePt, fromDesk.room);
      // 台帳の【指示】【報告】は、吹き出しを「#番号 題の頭」のまま出す（Hub が作った文）
      const consult = !orderKind && ((isSecretary(fromS) && isPresident(toS)) || (isPresident(fromS) && isSecretary(toS)));
      activeTalks.push({
        kind: 'walk',
        fromId: fromS.id,
        toId: toS.id,
        preview: consult ? '相談中' : (ev.preview || '連絡'),
        consult,
        orderKind,
        phase: 'go',
        t0: now,
        dur: walkDuration(goPath),
        goPath,
        backPath,
        x: startPt.x,
        y: startPt.y,
        toSpot,
      });
      return true;
    }

    // 送り主が分からない・止まっているとき：手紙が宛先の机まで飛ぶ
    const fromPt = fromDesk
      ? { x: fromDesk.x + 20, y: fromDesk.y + 18 }
      : { x: Math.max(10, layout.w / 2), y: Math.max(10, layout.h - 14) };
    const toPt = { x: toDesk.x + 28, y: toDesk.y + 18 };
    activeTalks.push({
      kind: 'letter',
      fromId: ev.from || '',
      toId: toS.id,
      preview: ev.preview || '連絡',
      orderKind,
      phase: 'fly',
      t0: now,
      dur: 1100,
      fromPt,
      toPt,
      x: fromPt.x,
      y: fromPt.y,
    });
    return true;
  }

  function enqueueTalk(ev) {
    // E. 軽さ：オフィスが見えていない間に届いた知らせは捨てる（溜めない）
    if (!isActive() || !ev || !ev.to) return;
    const fromS = ev.from ? sessOf(ev.from) : null;
    const toS = sessOf(ev.to);
    const fromName = fromS ? fromS.name : 'だれか';
    const toName = toS ? toS.name : ev.to;
    const suffix = ev.preview ? `「${ev.preview}」` : '';
    const what = ev.order && ev.order.kind === 'instruct' ? '【指示】' : ev.order && ev.order.kind === 'report' ? '【報告】' : '連絡';
    pushFeed(`${fromName} → ${toName}に${what}${suffix}`, 'talk', ev.at || Date.now());
    renderPanel();

    // 宛先の机が無い連絡（片付け済み等）は待ち行列に積まない
    if (layout && (!toS || !layout.deskById.has(ev.to))) return;
    const now = performance.now();
    if (activeTalks.length < MAX_ACTIVE_TALKS && startOneTalk(ev, now)) return;
    talkQueue.push(ev);
    if (talkQueue.length > MAX_TALK_QUEUE) talkQueue.shift(); // 古いものを捨てる
  }

  function stepTalks(now) {
    const keep = [];
    for (const t of activeTalks) {
      if (t.kind === 'walk') {
        const s = sessOf(t.fromId);
        const st = s ? sessionState(s) : 'stopped';
        if (!s || st === 'stopped' || st === 'slept' || st === 'crashed') continue;
        if (t.phase === 'go') {
          const p = Math.min(1, (now - t.t0) / t.dur);
          const pt = samplePath(t.goPath, p);
          t.x = pt.x; t.y = pt.y;
          if (p >= 1) { t.phase = 'talk'; t.t0 = now; t.dur = TALK_SHOW_MS; }
        } else if (t.phase === 'talk') {
          t.x = t.toSpot.x; t.y = t.toSpot.y;
          if (now - t.t0 >= t.dur) {
            t.phase = 'back'; t.t0 = now; t.dur = walkDuration(t.backPath);
          }
        } else if (t.phase === 'back') {
          const p = Math.min(1, (now - t.t0) / t.dur);
          const pt = samplePath(t.backPath, p);
          t.x = pt.x; t.y = pt.y;
          if (p >= 1) continue; // 完了
        }
        keep.push(t);
      } else {
        if (t.phase === 'fly') {
          const p = Math.min(1, (now - t.t0) / t.dur);
          const e = p < 0.5 ? 2 * p * p : 1 - Math.pow(-2 * p + 2, 2) / 2;
          t.x = t.fromPt.x + (t.toPt.x - t.fromPt.x) * e;
          t.y = t.fromPt.y + (t.toPt.y - t.fromPt.y) * e - Math.sin(p * Math.PI) * 18;
          if (p >= 1) { t.phase = 'show'; t.t0 = now; t.dur = 3200; }
        } else if (now - t.t0 >= t.dur) {
          continue;
        }
        keep.push(t);
      }
    }
    activeTalks = keep;

    // 空きがあれば順番待ちから開始（宛先が消えた待ち項目は破棄する）
    if (talkQueue.length) {
      const rest = [];
      for (const ev of talkQueue) {
        if (layout && (!sessOf(ev.to) || !layout.deskById.has(ev.to))) continue;
        if (activeTalks.length < MAX_ACTIVE_TALKS && startOneTalk(ev, now)) continue;
        rest.push(ev);
      }
      talkQueue = rest;
    }
  }

  // ---- D-4：指示待ちが 10 分を超えた人が、大きなフロアのときだけ給湯室へ行って戻る
  function stepCoffeeTrips(now) {
    if (!layout || layout.mode !== 'floor' || !layout.coffeeSpot) {
      coffeeTrips.clear();
      return;
    }
    const wallNow = Date.now();
    // 進行中の散歩を進める
    for (const [id, trip] of coffeeTrips) {
      const s = sessOf(id);
      if (!s || sessionState(s) !== 'idle' || isSessionBusyTalking(id)) {
        coffeeTrips.delete(id);
        continue;
      }
      if (trip.phase === 'go') {
        const p = Math.min(1, (now - trip.t0) / trip.dur);
        const pt = samplePath(trip.goPath, p);
        trip.x = pt.x; trip.y = pt.y;
        if (p >= 1) { trip.phase = 'drink'; trip.t0 = now; trip.dur = COFFEE_DRINK_MS; }
      } else if (trip.phase === 'drink') {
        if (now - trip.t0 >= trip.dur) {
          trip.phase = 'back'; trip.t0 = now; trip.dur = walkDuration(trip.backPath);
        }
      } else if (trip.phase === 'back') {
        const p = Math.min(1, (now - trip.t0) / trip.dur);
        const pt = samplePath(trip.backPath, p);
        trip.x = pt.x; trip.y = pt.y;
        if (p >= 1) {
          coffeeTrips.delete(id);
          // 次の散歩まで 35〜55 秒空ける
          coffeeCooldown.set(id, wallNow + 35000 + (hashId(id + wallNow) % 20000));
        }
      }
    }

    // 新たに給湯室へ行く人を選ぶ（同時 2 人まで）
    if (coffeeTrips.size >= 2) return;
    for (const s of claudeSessions()) {
      if (coffeeTrips.size >= 2) break;
      const st = sessionState(s);
      if (st !== 'idle' || s.ready === false) { idleSince.delete(s.id); continue; }
      if (!idleSince.has(s.id)) idleSince.set(s.id, wallNow);
      const since = s.lastOutputAt > 0 ? s.lastOutputAt : idleSince.get(s.id);
      if (wallNow - since < IDLE_COFFEE_MS) continue;
      if (coffeeTrips.has(s.id) || isSessionBusyTalking(s.id)) continue;
      const cd = coffeeCooldown.get(s.id) || 0;
      if (wallNow < cd) continue;
      const desk = layout.deskById.get(s.id);
      const a = actors.get(s.id);
      if (!desk || !a || a.zone !== 'desk' || a.t0) continue;
      // 少しだけタイミングをばらけさせる
      if (((tick + hashId(s.id)) % 24) !== 0) continue;
      const spot = {
        x: layout.coffeeSpot.x + (coffeeTrips.size === 1 ? -14 : 0),
        y: layout.coffeeSpot.y,
      };
      const homePt = { x: desk.seatX, y: desk.seatY };
      const goPath = buildCorridorPath(homePt, desk.room, spot, layout.coffeeSpot.room);
      const backPath = buildCorridorPath(spot, layout.coffeeSpot.room, homePt, desk.room);
      coffeeTrips.set(s.id, {
        phase: 'go', t0: now, dur: walkDuration(goPath),
        goPath, backPath, x: homePt.x, y: homePt.y,
      });
    }
  }

  // いまの画面上の人物の位置と歩行中かどうか（連絡・給湯室を優先）
  function liveActorPos(id, now) {
    for (const t of activeTalks) {
      if (t.kind === 'walk' && t.fromId === id) {
        return { x: t.x, y: t.y, walking: t.phase === 'go' || t.phase === 'back', mode: 'talk', talk: t };
      }
    }
    const trip = coffeeTrips.get(id);
    if (trip) {
      return { x: trip.x, y: trip.y, walking: trip.phase === 'go' || trip.phase === 'back', mode: 'coffee', trip };
    }
    const a = actors.get(id);
    if (!a || a.zone === 'none') return null;
    return { x: a.x, y: a.y, walking: !!(a.t0 && now - a.t0 < a.dur), mode: 'normal', zone: a.zone };
  }

  // ---- C. 情報パネルと状態変化の検出
  function diffSessionsToFeed() {
    const live = claudeSessions();
    const cur = new Map();
    for (const s of live) cur.set(s.id, { st: sessionState(s), name: s.name });
    if (!prevStates) {
      prevStates = cur;
      return;
    }
    const now = Date.now();
    for (const [id, info] of cur) {
      const p = prevStates.get(id);
      if (!p) {
        if (info.st === 'working') pushFeed(`${info.name}が作業を始めた`, 'work', now);
        else if (info.st === 'asking') pushFeed(`${info.name}が確認を待っている`, 'ask', now);
        else if (info.st === 'idle') pushFeed(`${info.name}が起動した`, '', now);
        continue;
      }
      if (p.st === info.st) continue;
      const nm = info.name;
      if (info.st === 'asking') pushFeed(`${nm}が確認を待っている`, 'ask', now);
      else if (info.st === 'working') pushFeed(p.st === 'asking' ? `${nm}が作業を再開した` : `${nm}が作業を始めた`, 'work', now);
      else if (info.st === 'idle') pushFeed(p.st === 'working' ? `${nm}が指示待ちになった` : p.st === 'asking' ? `${nm}の確認が終わった` : `${nm}が起動した`, '', now);
      else if (info.st === 'slept') pushFeed(`${nm}を休ませた`, '', now);
      else if (info.st === 'crashed') pushFeed(`${nm}が異常終了した`, 'ask', now);
      else if (info.st === 'stopped') pushFeed(`${nm}が止まった`, '', now);
    }
    prevStates = cur;
  }

  function renderPanel(force) {
    if (!panelEl || !getPanelOpen()) return;
    const live = claudeSessions();
    const businesses = liveBusinesses();
    const counts = { running: 0, working: 0, idle: 0, asking: 0, slept: 0, stopped: 0, crashed: 0 };
    const askingList = [];
    const byBiz = new Map();
    for (const b of businesses) byBiz.set(b.id, { b, working: 0, idle: 0, asking: 0, slept: 0, stopped: 0, crashed: 0, total: 0 });
    const otherBiz = { b: { id: '__other', name: 'その他', color: '#8a8a8a' }, working: 0, idle: 0, asking: 0, slept: 0, stopped: 0, crashed: 0, total: 0 };

    for (const s of live) {
      const st = sessionState(s);
      if (s.status === 'running') counts.running++;
      counts[st] = (counts[st] || 0) + 1;
      if (st === 'asking') askingList.push(s);
      const row = byBiz.get(s.businessId) || otherBiz;
      row.total++;
      row[st] = (row[st] || 0) + 1;
    }

    const panelKey = [
      counts.running, counts.working, counts.idle, counts.asking, counts.slept, counts.stopped, counts.crashed,
      askingList.map((s) => s.id + ':' + s.name).join(','),
      feed.length + ':' + (feed[0] ? feed[0].at + feed[0].text : ''),
      [...byBiz.values(), otherBiz].map((x) => `${x.b.id}:${x.b.name}:${x.total}:${x.working}:${x.idle}:${x.asking}:${x.slept}:${x.stopped}:${x.crashed}`).join('|'),
    ].join('#');
    const cd = companyDecisions();
    // 組織（V10 ④）：部門長・課長・課員の数と、台帳・会議の数（ui:officeOrg）
    const oc = { head: 0, chief: 0, member: 0 };
    for (const s of live) { const o = orgOf(s); if (o && Object.hasOwn(oc, o.role)) oc[o.role]++; }
    const os = orgSum || {};
    const orgKey = `${oc.head}:${oc.chief}:${oc.member}:${os.openOrders || 0}:${os.stalledOrders || 0}:${os.asks || 0}:${os.meeting ? os.meeting.no : 0}`;
    const fullKey = panelKey + `#co:${cd.pending}:${cd.plans}:${cd.unverified}:${cd.globalStop ? 1 : 0}:${cd.limitTotal}#org:${orgKey}`;
    if (!force && fullKey === lastPanelKey) return;
    lastPanelKey = fullKey;

    // sub：数のあとに小さく添える文（例：AI の全体の枠「/枠 6」）
    const statBox = (label, num, color, sub) => el('div', { className: 'off-stat' },
      el('div', { className: 'n', style: `color:${color}` }, String(num), ...(sub ? [el('span', { className: 'sub', textContent: sub })] : [])),
      el('div', { className: 'k', textContent: label }));

    const statCards = [
      // 全体の枠があるときだけ、小さく添える（超えていれば赤。#62）
      statBox('動いている', counts.running, cd.limitTotal && counts.running > cd.limitTotal ? '#e0674d' : '#dce2ec', cd.limitTotal ? ` /枠 ${cd.limitTotal}` : ''),
      statBox('作業中', counts.working, '#4ec9b0'),
      statBox('指示待ち', counts.idle, '#569cd6'),
      statBox('確認待ち', counts.asking, counts.asking ? '#e05344' : '#8d96a8'),
      statBox('休止', counts.slept, '#7fb5a8'),
      statBox('停止', counts.stopped + counts.crashed, counts.crashed ? '#d96b43' : '#8d96a8'),
    ];
    const secAll = el('section', { className: 'off-sec' },
      el('div', { className: 'off-st' },
        el('span', { textContent: '全体' }),
        el('span', { textContent: counts.crashed ? `異常 ${counts.crashed}` : `計 ${live.length}`, style: counts.crashed ? 'color:#d96b43' : 'color:#7a8293' })),
      el('div', { className: 'off-stats' }, ...statCards));

    // 確認待ち（決裁箱）
    const askKids = askingList.length
      ? askingList.map((s) => {
          const b = bizOf(s.businessId);
          return el('button', { className: 'off-ask-btn', title: `${s.name}（${b.name}）を開く`, onclick: () => openFromOffice(s.id) },
            el('span', { className: 'dot', style: `background:${toHex(...parseHex(b.color))}` }),
            el('span', { className: 'nm', textContent: s.name }),
            el('span', { textContent: '開く', style: 'font-size:10px;color:#f0a397;flex:none' }));
        })
      : [el('div', { className: 'off-empty', textContent: '確認待ちはありません' })];
    const secAsk = el('section', { className: 'off-sec' },
      el('div', { className: 'off-st' },
        el('span', { textContent: '確認待ち（決裁箱）' }),
        el('span', { textContent: `${askingList.length} 件`, style: askingList.length ? 'color:#e0674d' : 'color:#7a8293' })),
      el('div', { className: 'off-ask-list' }, ...askKids));

    // 活動の流れ
    const feedKids = feed.length
      ? feed.map((item) => el('div', { className: 'off-fi' },
          el('span', { className: 'off-ft', textContent: fmtTime(item.at) }),
          el('span', { className: 'off-fm' + (item.kind ? ' ' + item.kind : ''), textContent: item.text })))
      : [el('div', { className: 'off-empty', textContent: 'まだ動きはありません' })];
    const secFeed = el('section', { className: 'off-sec' },
      el('div', { className: 'off-st' },
        el('span', { textContent: '活動の流れ' }),
        el('span', { textContent: `最新 ${feed.length} 件`, style: 'color:#7a8293' })),
      el('div', { className: 'off-feed' }, ...feedKids));

    // 事業ごと
    const bizRows = [...byBiz.values(), ...(otherBiz.total ? [otherBiz] : [])].map((row) => {
      const parts = [];
      if (row.working) parts.push(`作業 ${row.working}`);
      if (row.idle) parts.push(`待機 ${row.idle}`);
      if (row.asking) parts.push(`確認 ${row.asking}`);
      if (row.slept) parts.push(`休止 ${row.slept}`);
      if (row.crashed) parts.push(`異常 ${row.crashed}`);
      if (row.stopped) parts.push(`停止 ${row.stopped}`);
      return el('div', { className: 'off-biz-row' },
        el('div', { className: 'off-biz-bar', style: `background:${toHex(...parseHex(row.b.color))}` }),
        el('div', { className: 'off-biz-body' },
          el('div', { className: 'off-biz-name', textContent: `${row.b.name}（${row.total}）` }),
          el('div', { className: 'off-biz-cnt', textContent: parts.length ? parts.join(' ／ ') : 'セッションなし' })));
    });
    const secBiz = el('section', { className: 'off-sec' },
      el('div', { className: 'off-st' }, el('span', { textContent: '事業ごと' })),
      el('div', { className: 'off-biz-list' }, ...(bizRows.length ? bizRows : [el('div', { className: 'off-empty', textContent: '事業なし' })])));

    // 経営の決裁（承認待ち・計画・記録の無い [x]）。承認は、人が「🏛 経営」の画面で行う（オフィスからは開くだけ）
    const coTotal = cd.pending + cd.plans;   // ⚠（承認の記録の無い [x]）は、決めるものと分けて出す
    const coLines = [];
    if (cd.globalStop) coLines.push(el('div', { className: 'off-empty', style: 'color:#e0674d', textContent: '⏸ 全体の停止中' }));
    if (cd.pending) coLines.push(el('div', { className: 'off-empty', style: 'color:#e7d6a0', textContent: `承認待ち ${cd.pending} 件` }));
    if (cd.plans) coLines.push(el('div', { className: 'off-empty', style: 'color:#e7d6a0', textContent: `計画の承認待ち ${cd.plans} 件` }));
    if (cd.unverified) coLines.push(el('div', { className: 'off-empty', style: 'color:#e0674d', textContent: `⚠ 画面の承認の記録が無い [x] ${cd.unverified} 件` }));
    if (!coLines.length) coLines.push(el('div', { className: 'off-empty', textContent: '経営の決裁はありません' }));
    const secCo = el('section', { className: 'off-sec' },
      el('div', { className: 'off-st' },
        el('span', { textContent: '経営の決裁' }),
        el('span', { textContent: `${coTotal} 件`, style: coTotal ? 'color:#e7c86a' : 'color:#7a8293' })),
      ...coLines,
      typeof openCompany === 'function' ? el('button', { className: 'off-ask-btn', style: 'margin-top:4px', textContent: '🏛 経営を開く', onclick: () => openCompany() }) : '');
    const secOrg = el('section', { className: 'off-sec' },
      el('div', { className: 'off-st' },
        el('span', { textContent: '組織' }),
        el('span', { textContent: os.meeting ? `● 経営会議 #${os.meeting.no} 中` : '会議なし', style: os.meeting ? 'color:#dcdcaa' : 'color:#7a8293' })),
      el('div', { className: 'off-stats' },
        statBox('部門長', oc.head, '#dce2ec'),
        statBox('課長', oc.chief, '#dce2ec'),
        statBox('課員', oc.member, '#dce2ec'),
        statBox('開いた指示', os.openOrders || 0, '#4ec9b0'),
        statBox('止まり', os.stalledOrders || 0, os.stalledOrders ? '#e0674d' : '#8d96a8'),
        statBox('持ち主が決める', os.asks || 0, os.asks ? '#e7c86a' : '#8d96a8')));
    panelEl.replaceChildren(secAll, secOrg, secCo, secAsk, secFeed, secBiz);
  }

  // ---- ドット絵の描画（小さい画面に描いてから拡大）
  function drawFloorBackdrop(g, w, h, sk) {
    g.fillStyle = sk.bg;
    g.fillRect(0, 0, w, h);
    g.fillStyle = sk.grid;
    for (let x = 0; x < w; x += 16) g.fillRect(x, 0, 1, h);
    for (let y = 0; y < h; y += 16) g.fillRect(0, y, w, 1);

    if (layout.mode !== 'floor' || !layout.floorRect) return;
    const fr = layout.floorRect;
    // 1 枚の広いフロアの外壁と通路の床
    g.fillStyle = sk.wallOuter;
    g.fillRect(fr.x - 1, fr.y - 1, fr.w + 2, fr.h + 2);
    g.fillStyle = sk.wallTop;
    g.fillRect(fr.x, fr.y, fr.w, fr.h);
    g.fillStyle = sk.futureGlow ? sk.glowLine : sk.wallRim;
    g.fillRect(fr.x, fr.y, fr.w, 1);
    g.fillRect(fr.x, fr.y + fr.h - 1, fr.w, 1);

    const ix = fr.x + fr.wall, iy = fr.y + fr.wall, iw = fr.w - fr.wall * 2, ih = fr.h - fr.wall * 2;
    g.fillStyle = sk.corridor;
    g.fillRect(ix, iy, iw, ih);

    // 通路のガイド線（横通路・左右の縦通路）
    g.fillStyle = sk.corridorLine;
    for (const c of layout.corridors || []) {
      const cy = c.y + Math.floor(c.h / 2);
      for (let x = ix + 4; x < ix + iw - 4; x += 8) g.fillRect(x, cy, 4, 1);
    }
    for (const sx of [layout.spineLeftX, layout.spineRightX]) {
      for (let y = iy + 6; y < iy + ih - 6; y += 8) g.fillRect(sx, y, 1, 4);
    }
    if (sk.futureGlow) {
      g.fillStyle = sk.glowSoft;
      for (const c of layout.corridors || []) {
        g.fillRect(ix + 2, c.y, iw - 4, 1);
        g.fillRect(ix + 2, c.y + c.h - 1, iw - 4, 1);
      }
    }
  }

  function drawRoomShell(g, r, sk) {
    const tint = r.color || '#569cd6';
    const wallS = r.wallS != null ? r.wallS : WALL_S;
    const wallT = r.wallT != null ? r.wallT : WALL_T;
    const floorA = r.kind === 'exec' ? sk.execFloor
      : r.kind === 'meeting' ? sk.meetFloor
      : r.kind === 'break' ? sk.breakFloor
      : r.kind === 'trouble' ? sk.troubleFloor
      : mixHex(sk.floorBase, tint, 0.08);
    const floorB = mixHex(floorA, '#ffffff', 0.03);
    const wallTop = r.kind === 'exec' ? mixHex(sk.wallTop, '#80643c', 0.25) : mixHex(sk.wallTop, tint, 0.14);
    const wallRim = sk.futureGlow ? sk.glowLine : mixHex(sk.wallRim, tint, 0.25);

    if (r.glass && layout.mode === 'floor') {
      // 低い仕切り・ガラスの壁（大きなフロアの部署・社長室・会議室）
      g.fillStyle = sk.wallOuter;
      g.fillRect(r.x - 1, r.y - 1, r.w + 2, r.h + 2);
      g.fillStyle = sk.partBase;
      g.fillRect(r.x, r.y, r.w, r.h);
      // 上の看板（事業の名前と事業の色）
      g.fillStyle = wallTop;
      g.fillRect(r.x, r.y, r.w, wallT);
      g.fillStyle = wallRim;
      g.fillRect(r.x, r.y, r.w, 1);
      g.fillRect(r.x, r.y + wallT - 1, r.w, 1);
      // ガラスの仕切り線（左右・下）
      g.fillStyle = sk.glassFill;
      g.fillRect(r.x + 1, r.y + wallT, wallS - 2, r.h - wallT - 1);
      g.fillRect(r.x + r.w - wallS + 1, r.y + wallT, wallS - 2, r.h - wallT - 1);
      g.fillRect(r.x + 1, r.y + r.h - wallS + 1, r.w - 2, wallS - 2);
      g.fillStyle = sk.glassEdge;
      g.fillRect(r.x + 1, r.y + wallT, 1, r.h - wallT - 1);
      g.fillRect(r.x + r.w - 2, r.y + wallT, 1, r.h - wallT - 1);
      g.fillRect(r.x + 1, r.y + r.h - 2, r.w - 2, 1);
      // ガラスの光のすじ
      g.fillStyle = sk.futureGlow ? sk.glowLine : mixHex(sk.glassEdge, '#ffffff', 0.22);
      for (let gx = r.x + 10; gx < r.x + r.w - 10; gx += 22) {
        g.fillRect(gx, r.y + r.h - wallS + 1, 6, 1);
      }
    } else {
      g.fillStyle = sk.wallOuter;
      g.fillRect(r.x - 1, r.y - 1, r.w + 2, r.h + 2);
      g.fillStyle = wallTop;
      g.fillRect(r.x, r.y, r.w, r.h);
      g.fillStyle = wallRim;
      g.fillRect(r.x, r.y, r.w, 1);
      g.fillRect(r.x, r.y + wallT - 1, r.w, 1);
    }

    // 看板の色帯（左端）
    g.fillStyle = tint;
    g.fillRect(r.x + 2, r.y + 3, 3, wallT - 6);

    // 床（標準／木目／夜／未来）
    const fx = r.x + wallS, fy = r.y + wallT;
    const fw = r.w - wallS * 2, fh = r.h - wallT - wallS;
    g.fillStyle = floorA;
    g.fillRect(fx, fy, fw, fh);
    if (sk.woodGrain) {
      // 木目のフローリングの筋
      g.fillStyle = floorB;
      for (let py = 0; py < fh; py += 6) g.fillRect(fx, fy + py, fw, 3);
      g.fillStyle = shadeHex(floorA, 0.85);
      for (let py = 5; py < fh; py += 6) g.fillRect(fx, fy + py, fw, 1);
    } else {
      g.fillStyle = floorB;
      for (let py = 0; py < fh; py += 8) {
        for (let px = (py % 16 === 0 ? 0 : 8); px < fw; px += 16) {
          g.fillRect(fx + px, fy + py, Math.min(8, fw - px), Math.min(8, fh - py));
        }
      }
    }

    // 大きなフロアの入口（ドアの開口部）
    if (layout.mode === 'floor' && r.doorX != null) {
      const dw = 18;
      const dx = Math.round(r.doorX - dw / 2);
      if (r.doorSide === 'bottom') {
        g.fillStyle = sk.corridor;
        g.fillRect(dx, r.y + r.h - wallS - 1, dw, wallS + 3);
        g.fillStyle = sk.futureGlow ? sk.glowLine : sk.partHi;
        g.fillRect(dx - 1, r.y + r.h - wallS, 1, wallS);
        g.fillRect(dx + dw, r.y + r.h - wallS, 1, wallS);
      } else if (r.doorSide === 'top') {
        g.fillStyle = sk.corridor;
        g.fillRect(dx, r.y - 1, dw, wallT + 2);
        g.fillStyle = sk.futureGlow ? sk.glowLine : sk.partHi;
        g.fillRect(dx - 1, r.y, 1, wallT);
        g.fillRect(dx + dw, r.y, 1, wallT);
      }
    }

    // 部屋ごとの小物・内装
    if (r.kind === 'exec') {
      g.fillStyle = sk.execCarpet;
      g.fillRect(fx + 3, fy + 3, fw - 6, fh - 6);
      g.fillStyle = sk.execTrim;
      g.fillRect(fx + 3, fy + 3, fw - 6, 1);
      g.fillRect(fx + 3, fy + fh - 4, fw - 6, 1);
      drawSprite(g, SPR_PLANT, fx + fw - 14, fy + 2, sk.plant);
      if (r.reception) drawReceptionSet(g, r.reception.x, r.reception.y, sk);
    } else if (r.kind === 'meeting') {
      drawMeetingFurniture(g, fx, fy, fw, fh, sk);
    } else if (r.kind === 'biz' && !r.desks.length) {
      drawSprite(g, SPR_PLANT, fx + 6, fy + 6, sk.plant);
    } else if (r.kind === 'break') {
      drawSprite(g, SPR_PLANT, fx + 2, fy + fh - 15, sk.plant);
      if (r.pantry) drawPantry(g, r.pantry.x, r.pantry.y, sk);
    } else if (r.kind === 'trouble') {
      drawTroubleDecor(g, fx, fy, fw, fh, sk);
    }
  }

  function drawReceptionSet(g, x, y, sk) {
    // 応接のソファ（上）＋ ローテーブル ＋ 肘掛け椅子 2 脚（下）
    g.fillStyle = sk.sofaOut;
    g.fillRect(x + 8, y + 2, 42, 13);
    g.fillStyle = sk.sofaBack;
    g.fillRect(x + 9, y + 3, 40, 4);
    g.fillStyle = sk.sofaSeat;
    g.fillRect(x + 11, y + 7, 17, 7);
    g.fillRect(x + 30, y + 7, 17, 7);
    g.fillStyle = sk.sofaSeatHi;
    g.fillRect(x + 12, y + 8, 15, 5);
    g.fillRect(x + 31, y + 8, 15, 5);
    // 応接テーブル
    g.fillStyle = sk.tableOut;
    g.fillRect(x + 15, y + 18, 28, 10);
    g.fillStyle = sk.tableTop;
    g.fillRect(x + 16, y + 19, 26, 8);
    g.fillStyle = sk.tableHi;
    g.fillRect(x + 16, y + 19, 26, 2);
    // 湯呑み 2 つ
    g.fillStyle = '#d8d0c4';
    g.fillRect(x + 21, y + 22, 2, 2);
    g.fillRect(x + 34, y + 22, 2, 2);
    // 応接の椅子（2 脚）
    for (const cx of [x + 11, x + 33]) {
      g.fillStyle = sk.sofaOut;
      g.fillRect(cx, y + 31, 14, 11);
      g.fillStyle = sk.sofaSeat;
      g.fillRect(cx + 1, y + 32, 12, 6);
      g.fillStyle = sk.sofaBack;
      g.fillRect(cx + 1, y + 38, 12, 3);
    }
  }

  function drawMeetingFurniture(g, fx, fy, fw, fh, sk) {
    // 壁のホワイトボード／画面
    const bw = Math.min(54, fw - 24);
    const bx = fx + Math.floor((fw - bw) / 2);
    g.fillStyle = sk.wallOuter;
    g.fillRect(bx, fy + 2, bw, 6);
    g.fillStyle = sk.futureGlow ? '#1c4f5c' : '#ced6e0';
    g.fillRect(bx + 1, fy + 3, bw - 2, 4);
    if (sk.futureGlow) {
      g.fillStyle = sk.glowLine;
      g.fillRect(bx + 3, fy + 4, bw - 10, 1);
    }
    // 大きな会議机
    const tw = Math.min(82, Math.max(48, fw - 40));
    const th = Math.min(28, Math.max(20, fh - 38));
    const tx = fx + Math.floor((fw - tw) / 2);
    const ty = fy + Math.floor((fh - th) / 2) + 2;
    // 上下の椅子
    const chairN = Math.max(3, Math.floor((tw - 6) / 16));   // 少なくとも 6 席（社長・秘書・部門長 4 人）
    const step = Math.floor(tw / chairN);
    for (let i = 0; i < chairN; i++) {
      const cx = tx + 4 + i * step;
      for (const cy of [ty - 8, ty + th + 1]) {
        g.fillStyle = sk.chairOut;
        g.fillRect(cx, cy, 10, 7);
        g.fillStyle = sk.chairBase;
        g.fillRect(cx + 1, cy + 1, 8, 5);
        g.fillStyle = sk.chairHi;
        g.fillRect(cx + 2, cy + 1, 6, 2);
      }
    }
    // 左右の椅子
    for (const cx of [tx - 8, tx + tw + 1]) {
      const cy = ty + Math.floor(th / 2) - 4;
      g.fillStyle = sk.chairOut;
      g.fillRect(cx, cy, 7, 9);
      g.fillStyle = sk.chairBase;
      g.fillRect(cx + 1, cy + 1, 5, 7);
    }
    // テーブル本体
    g.fillStyle = sk.deskOut;
    g.fillRect(tx, ty, tw, th);
    g.fillStyle = sk.tableTop;
    g.fillRect(tx + 1, ty + 1, tw - 2, th - 4);
    g.fillStyle = sk.tableHi;
    g.fillRect(tx + 1, ty + 1, tw - 2, 2);
    g.fillStyle = shadeHex(sk.tableTop, 0.72);
    g.fillRect(tx + 1, ty + th - 3, tw - 2, 2);
    if (sk.futureGlow) {
      g.fillStyle = sk.glowLine;
      g.fillRect(tx + 8, ty + Math.floor(th / 2) - 1, tw - 16, 1);
    } else if (sk.deskLamp) {
      g.fillStyle = sk.lampGlow;
      g.fillRect(tx + 4, ty + 2, tw - 8, th - 4);
    }
    drawSprite(g, SPR_PLANT, fx + fw - 14, fy + fh - 15, sk.plant);
  }

  function drawPantry(g, x, y, sk) {
    // 給湯カウンター
    g.fillStyle = sk.deskOut;
    g.fillRect(x, y, 40, 17);
    g.fillStyle = sk.tableTop;
    g.fillRect(x + 1, y + 1, 38, 12);
    g.fillStyle = sk.tableHi;
    g.fillRect(x + 1, y + 1, 38, 2);
    g.fillStyle = shadeHex(sk.tableTop, 0.72);
    g.fillRect(x + 1, y + 13, 38, 3);
    // コーヒーの機械
    const cpal = {
      o: sk.deskOut, b: sk.coffeeBody, B: sk.coffeeDark,
      d: '#1a1e26', a: (tick % 8 < 6 ? sk.coffeeAcc : '#4ec9b0'), w: '#e6dfd4', c: '#6e4229',
    };
    drawSprite(g, SPR_COFFEE, x + 4, y - 2, cpal);
    // カウンターの上のマグカップ 2 つ
    g.fillStyle = '#d8d0c4';
    g.fillRect(x + 23, y + 5, 4, 4);
    g.fillRect(x + 30, y + 6, 4, 4);
    g.fillStyle = '#6e4229';
    g.fillRect(x + 24, y + 6, 2, 1);
    // コーヒーの湯気（機械の上。給湯室に誰かいるときは濃いめ）
    const someoneHere = coffeeTrips.size > 0;
    if (someoneHere || tick % 6 < 4) {
      const spr = tick % 4 < 2 ? SPR_STEAM_0 : SPR_STEAM_1;
      drawSprite(g, spr, x + 9, y - 9, { s: someoneHere ? '#e2e8f2' : '#7a8494' });
    }
  }

  function drawTroubleDecor(g, fx, fy, fw, fh, sk) {
    drawSprite(g, SPR_CONE, fx + fw - 13, fy + fh - 12, CONE_PAL);
    if (layout.mode !== 'floor') return;
    // サーバーラックを右奥に並べる
    const hasCrash = claudeSessions().some((s) => sessionState(s) === 'crashed');
    const rx = fx + fw - 28;
    const rackPal = {
      o: sk.wallOuter, r: sk.rackRim, R: sk.rackBody, b: '#131822',
      g: tick % 4 < 2 ? '#4ec9b0' : '#2c6b5d',
      a: hasCrash ? (tick % 2 === 0 ? '#ff5544' : '#70201c') : '#d99a43',
    };
    drawSprite(g, SPR_RACK, rx, fy + 4, rackPal);
    if (fh > 46) drawSprite(g, SPR_RACK, rx + 13, fy + 4, rackPal);

    // 赤い警告灯（困りごとがあるときは強く点滅）
    const lx = fx + fw - 10, ly = fy + 24;
    const lit = hasCrash ? (tick % 4 < 2) : (tick % 16 < 2);
    if (lit) {
      g.fillStyle = 'rgba(240, 72, 58, 0.24)';
      g.fillRect(lx - 5, ly - 5, 16, 16);
    }
    g.fillStyle = '#14161c';
    g.fillRect(lx, ly, 6, 6);
    g.fillStyle = lit ? '#ff4f40' : '#6e2824';
    g.fillRect(lx + 1, ly + 1, 4, 4);
    if (lit) {
      g.fillStyle = '#ffd5cf';
      g.fillRect(lx + 2, ly + 2, 2, 1);
    }
  }

  function drawSofa(g, x, y, sk) {
    g.fillStyle = sk.sofaOut;
    g.fillRect(x + 2, y + 6, 44, 17);
    g.fillStyle = sk.sofaBack;
    g.fillRect(x + 3, y + 7, 42, 6);
    g.fillStyle = sk.sofaBackHi;
    g.fillRect(x + 4, y + 8, 40, 4);
    g.fillStyle = sk.sofaSeat;
    g.fillRect(x + 6, y + 13, 17, 8);
    g.fillRect(x + 25, y + 13, 17, 8);
    g.fillStyle = sk.sofaSeatHi;
    g.fillRect(x + 7, y + 14, 15, 6);
    g.fillRect(x + 26, y + 14, 15, 6);
    g.fillStyle = sk.sofaArm;
    g.fillRect(x + 3, y + 12, 3, 10);
    g.fillRect(x + 42, y + 12, 3, 10);
    // コーヒーテーブル
    g.fillStyle = sk.tableOut;
    g.fillRect(x + 15, y + 25, 18, 7);
    g.fillStyle = sk.tableTop;
    g.fillRect(x + 16, y + 26, 16, 5);
    g.fillStyle = '#d8d0c4';
    g.fillRect(x + 20, y + 27, 2, 2);
    g.fillRect(x + 26, y + 28, 2, 2);
  }

  function drawTroubleMat(g, x, y, sk) {
    g.fillStyle = sk.matBg;
    g.fillRect(x + 4, y + 6, 34, 22);
    g.fillStyle = sk.matRim;
    g.fillRect(x + 4, y + 6, 34, 1);
    g.fillRect(x + 4, y + 27, 34, 1);
    g.fillRect(x + 4, y + 6, 1, 22);
    g.fillRect(x + 37, y + 6, 1, 22);
  }

  function drawDesk(g, desk, sess, st, hovered, sk) {
    const x = desk.x, y = desk.y;
    if (hovered) {
      g.fillStyle = 'rgba(78, 201, 176, 0.14)';
      g.fillRect(x, y + 2, desk.w, desk.h - 2);
      g.fillStyle = sk.accent;
      g.fillRect(x, y + 2, desk.w, 1);
      g.fillRect(x, y + desk.h - 1, desk.w, 1);
      g.fillRect(x, y + 2, 1, desk.h - 2);
      g.fillRect(x + desk.w - 1, y + 2, 1, desk.h - 2);
    }

    // 夜の内装：動いている机に温かいデスクライトの光
    const activeDesk = st === 'working' || st === 'idle' || st === 'asking';
    if (sk.deskLamp && activeDesk) {
      g.fillStyle = sk.lampGlow;
      g.fillRect(x + 2, y + 10, desk.w - 4, 24);
    }

    // 椅子（机の奥）
    g.fillStyle = sk.chairOut;
    g.fillRect(x + 17, y + 10, 12, 10);
    g.fillStyle = sk.chairBase;
    g.fillRect(x + 18, y + 11, 10, 8);
    g.fillStyle = sk.chairHi;
    g.fillRect(x + 19, y + 11, 8, 3);

    // 机本体
    g.fillStyle = sk.deskOut;
    g.fillRect(x + 4, y + 20, 38, 14);
    const isExec = !!desk.isExecDesk;
    g.fillStyle = isExec ? sk.execDeskTop : sk.deskTop;
    g.fillRect(x + 5, y + 21, 36, 9);
    g.fillStyle = isExec ? sk.execDeskHi : sk.deskHi;
    g.fillRect(x + 5, y + 21, 36, 2);
    g.fillStyle = isExec ? sk.execDeskFront : sk.deskFront;
    g.fillRect(x + 5, y + 30, 36, 3);
    if (sk.futureGlow) {
      g.fillStyle = sk.glowLine;
      g.fillRect(x + 5, y + 30, 36, 1);
    }

    // モニター
    g.fillStyle = '#16181f';
    g.fillRect(x + 7, y + 22, 10, 7);
    const scr = st === 'working' ? (tick % 2 === 0 ? '#4ec9b0' : '#3ea38e')
      : st === 'asking' ? '#e0674d'
      : st === 'idle' ? '#4f86b8'
      : '#242833';
    g.fillStyle = scr;
    g.fillRect(x + 8, y + 23, 8, 5);
    if (st === 'working') {
      g.fillStyle = '#1d3a34';
      g.fillRect(x + 9, y + 24, 5, 1);
      g.fillRect(x + 9, y + 26, tick % 2 === 0 ? 4 : 6, 1);
    }

    // キーボード
    g.fillStyle = '#2b2f3a';
    g.fillRect(x + 19, y + 25, 10, 3);
    g.fillStyle = '#424857';
    g.fillRect(x + 20, y + 26, 8, 1);

    // 夜の内装：右上に小さなデスクライト
    if (sk.deskLamp) {
      g.fillStyle = '#181c26';
      g.fillRect(x + 34, y + 21, 5, 4);
      g.fillStyle = activeDesk ? sk.lampBulb : '#434b5e';
      g.fillRect(x + 35, y + 22, 3, 2);
    }
  }

  function presidentThinkingNow(s, pos, st) {
    if (!isPresident(s) || st !== 'working' || !pos || pos.walking || pos.mode !== 'normal' || pos.zone === 'meeting') return false;
    const phase = (Math.floor((tick + (hashId(s.id) % 30)) / 16)) % 3;
    return phase < 2; // ときどき出す（約 4 秒表示・2 秒休み）
  }

  function drawCharacter(g, s, pos, st) {
    const pal = charPalette(s);
    let spr = CHAR_DESK_IDLE;
    let dy = 0;

    if (pos.walking) {
      spr = (tick % 2 === 0) ? CHAR_WALK_0 : CHAR_WALK_1;
      dy = (tick % 2 === 0) ? 0 : -1;
    } else if (pos.mode === 'talk') {
      spr = CHAR_DESK_IDLE;
      dy = (tick % 4 < 2) ? 0 : -1;
    } else if (pos.mode === 'coffee' || pos.zone === 'meeting') {
      spr = CHAR_DESK_IDLE;   // 給湯室・会議室の椅子では、打鍵しない
    } else if (st === 'working') {
      // D-2：社長は作業中、打鍵のかわりに考えている姿
      spr = isPresident(s) ? CHAR_THINK : (tick % 2 === 0 ? CHAR_TYPE_0 : CHAR_TYPE_1);
    } else if (st === 'asking') {
      spr = CHAR_DESK_IDLE;
    } else if (st === 'idle') {
      spr = CHAR_DESK_IDLE;
      dy = Math.floor(tick / 4) % 2;
    } else if (st === 'slept') {
      spr = CHAR_SLEEP;
    } else if (st === 'crashed') {
      spr = CHAR_CRASH;
    }

    drawSprite(g, spr, pos.x, pos.y + dy, pal);

    // D-4：給湯室でコーヒーを飲んでいるときの湯気
    if (pos.mode === 'coffee' && !pos.walking) {
      const sSpr = tick % 4 < 2 ? SPR_STEAM_0 : SPR_STEAM_1;
      drawSprite(g, sSpr, pos.x + 12, pos.y - 3, { s: '#e6edf7' });
    }

    // D-2：社長が方針を考え中（頭の上にドットの雲）
    if (presidentThinkingNow(s, pos, st)) {
      drawSprite(g, SPR_CLOUD, pos.x - 1, pos.y - 13, CLOUD_PAL);
    }

    // 確認待ち：頭の上に赤い「！」の吹き出し（点滅）
    if (!pos.walking && st === 'asking' && (tick % 4 < 3)) {
      drawSprite(g, SPR_BUBBLE, pos.x + 2, pos.y - 9, BUBBLE_PAL);
    }
    // 休止中：小さな z の点滅
    if (!pos.walking && st === 'slept' && (tick % 6 < 4)) {
      const zx = Math.round(pos.x + 13), zy = Math.round(pos.y - (tick % 6 < 2 ? 1 : 3));
      g.fillStyle = '#8cc5b8';
      g.fillRect(zx, zy, 3, 1);
      g.fillRect(zx + 1, zy + 1, 1, 1);
      g.fillRect(zx, zy + 2, 3, 1);
    }
  }

  // 机の小さな札（canvas の文字だけ。長ければ「…」で切る）
  function drawDeskTag(c, desk, text, kind, yDots) {
    c.save();
    c.font = '600 9px "Yu Gothic UI","Segoe UI",sans-serif';
    const maxW = desk.w * SCALE - 6;
    const shown = trimLabel(c, text, maxW - 6);
    const tw = Math.min(maxW, Math.ceil(c.measureText(shown).width) + 6);
    const x = Math.round((desk.x + desk.w / 2) * SCALE - tw / 2);
    const y = Math.round(yDots * SCALE);
    const pal = kind === 'stall' ? ['rgba(92, 30, 26, 0.94)', '#e0674d', '#ffd9d2']
      : kind === 'meet' ? ['rgba(36, 50, 74, 0.94)', '#6b9ac4', '#dce8f6']
        : ['rgba(20, 40, 36, 0.92)', '#3f8f7d', '#cdeee6'];
    c.fillStyle = pal[0];
    c.strokeStyle = pal[1];
    c.lineWidth = 1;
    roundRectPath(c, x + 0.5, y + 0.5, tw, 12, 3);
    c.fill();
    c.stroke();
    c.fillStyle = pal[2];
    c.textAlign = 'center';
    c.textBaseline = 'middle';
    c.fillText(shown, x + 0.5 + tw / 2, y + 7);
    c.restore();
  }

  function trimLabel(c, text, maxPx) {
    const s = String(text || '');
    if (c.measureText(s).width <= maxPx) return s;
    // 1 文字（コードポイント）ずつ減らす（絵文字の途中で切らない）
    const cps = Array.from(s);
    while (cps.length > 1 && c.measureText(cps.join('') + '…').width > maxPx) cps.pop();
    return cps.join('') + '…';
  }

  function roundRectPath(c, x, y, w, h, r) {
    const rr = Math.min(r, w / 2, h / 2);
    c.beginPath();
    c.moveTo(x + rr, y);
    c.lineTo(x + w - rr, y);
    c.quadraticCurveTo(x + w, y, x + w, y + rr);
    c.lineTo(x + w, y + h - rr);
    c.quadraticCurveTo(x + w, y + h, x + w - rr, y + h);
    c.lineTo(x + rr, y + h);
    c.quadraticCurveTo(x, y + h, x, y + h - rr);
    c.lineTo(x, y + rr);
    c.quadraticCurveTo(x, y, x + rr, y);
    c.closePath();
  }

  // 既に描いた吹き出しと重ならない Y 座標を決める（まず上、入らなければ下へずらす）
  function placeBubbleY(bx, by0, bw, h, placed, maxH) {
    const gapX = 4, gapY = 6;
    const minY = 4;
    const maxY = Math.max(minY, maxH - h - 4);
    const hit = (y) => placed.filter((r) =>
      bx < r.x + r.w + gapX && bx + bw + gapX > r.x &&
      y < r.y + r.h + gapY && y + h + gapY > r.y
    );
    const startY = Math.max(minY, Math.min(maxY, by0));
    if (!hit(startY).length) return startY;

    let upY = startY;
    for (let i = 0; i < placed.length + 1; i++) {
      const ov = hit(upY);
      if (!ov.length) return upY;
      upY = Math.min(...ov.map((r) => r.y)) - h - gapY;
      if (upY < minY) break;
    }

    let dnY = startY;
    for (let i = 0; i < placed.length + 1; i++) {
      const ov = hit(dnY);
      if (!ov.length) return dnY;
      dnY = Math.max(...ov.map((r) => r.y + r.h)) + gapY;
      if (dnY > maxY) break;
    }

    return startY;
  }

  // 高解像度キャンバスに読みやすい吹き出しを描く
  // 台帳の【指示】【報告】の吹き出し（V10 ④）：ふつうの連絡（金色の枠）と違う色と、札（Hub が渡す種類だけから作る）
  const ORDER_BUBBLE = {
    instruct: { bg: 'rgba(22, 34, 56, 0.97)', border: '#6b9ac4', fg: '#e2ecf8', tag: '指示', tagBg: '#3d6fa8', tagFg: '#ffffff' },
    report: { bg: 'rgba(42, 26, 48, 0.97)', border: '#c586c0', fg: '#f6e8f4', tag: '報告', tagBg: '#8a4f86', tagFg: '#ffffff' },
  };
  const BUBBLE_TAG_FONT = '700 10px "Yu Gothic UI","Segoe UI",sans-serif';

  function drawSpeechBubble(c, lx, ly, text, opts = {}, placed = null) {
    const label = String(text || '').trim();
    if (!label) return;
    c.save();
    // 札（台帳の吹き出しだけ）の幅
    const tag = opts.tag ? String(opts.tag) : '';
    let tagW = 0;
    if (tag) {
      c.font = BUBBLE_TAG_FONT;
      tagW = Math.ceil(c.measureText(tag).width) + 8;
    }
    const tagGap = tag ? tagW + 4 : 0;
    c.font = (opts.bold ? '700 ' : '600 ') + '11px "Yu Gothic UI","Segoe UI",sans-serif';
    const shown = trimLabel(c, label, (opts.maxW || 170) - tagGap);
    const tw = c.measureText(shown).width;
    const padX = 7, h = 20;
    const bw = Math.max(24, Math.ceil(tw + padX * 2 + tagGap));
    const maxCanvasW = layout.w * SCALE;
    const maxCanvasH = layout.h * SCALE;
    const anchorY = Math.round(ly * SCALE);
    let bx = Math.round(lx * SCALE - bw / 2);
    bx = Math.max(4, Math.min(maxCanvasW - bw - 4, bx));
    const by0 = anchorY - h - 6;
    const by = placed
      ? placeBubbleY(bx, by0, bw, h, placed, maxCanvasH)
      : Math.max(4, Math.min(maxCanvasH - h - 4, by0));
    if (placed) placed.push({ x: bx, y: by, w: bw, h });

    c.fillStyle = opts.bg || 'rgba(28, 30, 38, 0.95)';
    c.strokeStyle = opts.border || '#d8b468';
    c.lineWidth = 1.5;
    roundRectPath(c, bx, by, bw, h, 5);
    c.fill();
    c.stroke();

    // 話し手の向きを指す小さな三角（下へずれたときは上向き）
    const tipX = Math.max(bx + 6, Math.min(bx + bw - 6, Math.round(lx * SCALE)));
    c.beginPath();
    if (by + h <= anchorY + 6) {
      c.moveTo(tipX - 4, by + h - 0.5);
      c.lineTo(tipX, by + h + 4.5);
      c.lineTo(tipX + 4, by + h - 0.5);
    } else {
      c.moveTo(tipX - 4, by + 0.5);
      c.lineTo(tipX, by - 4.5);
      c.lineTo(tipX + 4, by + 0.5);
    }
    c.closePath();
    c.fill();

    c.textAlign = 'center';
    c.textBaseline = 'middle';
    if (tag) {
      const tx = bx + padX - 3;
      c.fillStyle = opts.tagBg || '#3d6fa8';
      roundRectPath(c, tx, by + 4, tagW, h - 8, 3);
      c.fill();
      c.fillStyle = opts.tagFg || '#ffffff';
      c.font = BUBBLE_TAG_FONT;
      c.fillText(tag, tx + tagW / 2, by + h / 2 + 0.5);
      c.font = (opts.bold ? '700 ' : '600 ') + '11px "Yu Gothic UI","Segoe UI",sans-serif';
    }
    c.fillStyle = opts.fg || '#f6ecd0';
    const textLeft = bx + padX + tagGap - (tag ? 3 : 0);
    c.fillText(shown, textLeft + (bx + bw - padX - textLeft) / 2, by + h / 2 + 0.5);
    c.restore();
  }

  function draw(now) {
    if (!layout || !octx || !ctx) return;
    stepActors(now);
    stepTalks(now);
    stepCoffeeTrips(now);

    const g = octx;
    const sk = getSkin();
    const w = layout.w, h = layout.h;

    drawFloorBackdrop(g, w, h, sk);

    // 1. 部屋・島の床・家具
    for (const r of layout.rooms) {
      drawRoomShell(g, r, sk);
      if (r.islands) {
        for (const isl of r.islands) {
          g.fillStyle = sk.islandBg;
          g.fillRect(isl.x, isl.y + ISL_HEAD - 1, isl.w, isl.h - ISL_HEAD + 1);
          // 課の島（部門ごとの間取り）：担当の事業の色の帯
          if (isl.color) {
            g.fillStyle = isl.color;
            g.fillRect(isl.x, isl.y, isl.w, 2);
            g.fillRect(isl.x, isl.y + 2, 1, isl.h - 2);
          }
        }
        for (const desk of r.desks) {
          const s = sessOf(desk.id);
          if (!s) continue;
          drawDesk(g, desk, s, sessionState(s), hoverId === s.id, sk);
        }
        for (const dd of r.decorDesks || []) {
          drawDesk(g, dd, null, 'stopped', false, sk);
        }
      }
      if (r.kind === 'break') {
        for (const seat of r.seats) drawSofa(g, seat.x, seat.y, sk);
      } else if (r.kind === 'trouble') {
        for (const seat of r.seats) drawTroubleMat(g, seat.x, seat.y, sk);
      }
    }

    // 2. 人（歩いている最中の人も、部屋をまたいで上に描く）
    const live = claudeSessions();
    const posMap = new Map();
    for (const s of live) {
      const pos = liveActorPos(s.id, now);
      if (!pos) continue;
      posMap.set(s.id, pos);
      const st = sessionState(s);
      if (hoverId === s.id && (pos.mode !== 'normal' || pos.zone !== 'desk')) {
        g.fillStyle = 'rgba(78, 201, 176, 0.25)';
        g.fillRect(Math.round(pos.x - 2), Math.round(pos.y - 2), 20, 20);
      }
      drawCharacter(g, s, pos, st);
    }

    // 3. 机の上の手紙（預かり連絡あり）＋ 飛んでいる手紙（D-1）
    for (const s of live) {
      if (!(s.inbox > 0)) continue;
      const desk = layout.deskById.get(s.id);
      if (!desk) continue;
      drawSprite(g, SPR_LETTER, desk.x + 31, desk.y + 22, LETTER_PAL);
    }
    for (const t of activeTalks) {
      if (t.kind === 'letter') {
        drawSprite(g, SPR_LETTER, t.x - 4, t.y - 3, LETTER_PAL);
      }
    }

    // 4. 小さい画面をくっきり拡大して本キャンバスへ写す
    const dpr = Math.max(1, window.devicePixelRatio || 1);
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.imageSmoothingEnabled = false;
    ctx.clearRect(0, 0, canvas.width, canvas.height);
    ctx.drawImage(off, 0, 0, off.width, off.height, 0, 0, canvas.width, canvas.height);

    // 5. 文字（看板・役割名・名札・吹き出し）
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.textBaseline = 'middle';

    for (const r of layout.rooms) {
      const rx = r.x * SCALE, ry = r.y * SCALE, rw = r.w * SCALE;
      const titleMaxW = (layout.mode === 'floor' && r.doorSide === 'top')
        ? Math.max(40, (r.doorX - r.x - 14) * SCALE)
        : rw - 24;
      ctx.font = '700 12px "Yu Gothic UI","Segoe UI",sans-serif';
      ctx.fillStyle = sk.titleText;
      ctx.textAlign = 'left';
      let roomTitle = r.title;
      if (r.kind === 'exec') {
        const cd = companyDecisions();
        const n = [...(cd.pending + cd.plans ? [`決裁 ${cd.pending + cd.plans}`] : []), ...(cd.unverified ? [`⚠${cd.unverified}`] : [])];
        if (n.length) roomTitle = `${r.title}（${n.join('・')}）`;
      } else if (r.kind === 'meeting' && orgSum && orgSum.meeting) {
        roomTitle = `${r.title}（経営会議 #${orgSum.meeting.no} 中）`;
      }
      ctx.fillText(trimLabel(ctx, roomTitle, titleMaxW), rx + 14, ry + (WALL_T * SCALE) / 2);

      if (r.kind === 'biz' && !r.desks.length) {
        ctx.font = '11px "Yu Gothic UI","Segoe UI",sans-serif';
        ctx.fillStyle = sk.stoppedText;
        ctx.textAlign = 'center';
        ctx.fillText('セッションなし', rx + rw / 2 + 10, (r.y + WALL_T + ROOM_IN + 22) * SCALE);
      }

      if (r.islands) {
        for (const isl of r.islands) {
          ctx.font = ISL_FONT;
          ctx.fillStyle = isl.unit && isl.unit.shared ? sk.accent : sk.roleText;   // 全社で共有の課は、名札の色も変える
          ctx.textAlign = 'left';
          ctx.fillText(trimLabel(ctx, isl.role, isl.w * SCALE - 8), isl.x * SCALE + 4, (isl.y + 5) * SCALE);
        }
        for (const desk of r.desks) {
          const s = sessOf(desk.id);
          if (!s) continue;
          const st = sessionState(s);
          const cx = (desk.x + desk.w / 2) * SCALE;
          const ny = (desk.y + 39) * SCALE;
          ctx.font = (hoverId === s.id ? '700 ' : '') + '11px "Yu Gothic UI","Segoe UI",sans-serif';
          ctx.fillStyle = hoverId === s.id ? sk.accent : st === 'stopped' ? sk.stoppedText : sk.nameText;
          ctx.textAlign = 'center';
          ctx.fillText(trimLabel(ctx, s.name, desk.w * SCALE - 6), cx, ny);
          // 机の札（V10 ④）：いま受けている指示「#番号 題」（止まっていれば赤）。会議に出ているあいだは、空いた椅子に「会議中」
          const pos = posMap.get(s.id);
          const o = orderOf(s);
          if (o && st !== 'asking') drawDeskTag(ctx, desk, `#${o.no} ${o.title}`, o.stall ? 'stall' : 'order', desk.y + 1);
          if (pos && pos.zone === 'meeting') drawDeskTag(ctx, desk, '会議中', 'meet', desk.y + 11);
        }
        for (const dd of r.decorDesks || []) {
          ctx.font = '10px "Yu Gothic UI","Segoe UI",sans-serif';
          ctx.fillStyle = sk.stoppedText;
          ctx.textAlign = 'center';
          ctx.fillText(dd.label || '', (dd.x + dd.w / 2) * SCALE, (dd.y + 39) * SCALE);
        }
      }
    }

    // 机から離れている人の名札（休憩室・困りごと・歩行中・給湯室）
    for (const s of live) {
      const pos = posMap.get(s.id);
      if (!pos) continue;
      if (pos.mode === 'normal' && pos.zone === 'desk') continue;
      const cx = (pos.x + 8) * SCALE;
      const ny = (pos.y + 20) * SCALE;
      ctx.font = (hoverId === s.id ? '700 ' : '') + '10px "Yu Gothic UI","Segoe UI",sans-serif';
      ctx.fillStyle = hoverId === s.id ? sk.accent : sk.nameText;
      ctx.textAlign = 'center';
      // 会議室の椅子は狭いので、短い役の名前（社長・秘書・開発…）。名前はツールチップで分かる
      if (pos.zone === 'meeting') ctx.fillText(trimLabel(ctx, meetShort(s), 38), cx, ny);
      else ctx.fillText(trimLabel(ctx, s.name, 74), cx, ny);
    }

    // 吹き出しの重なりを避けるための配置済み矩形一覧
    const placedBubbles = [];

    // D-1：宛先が席にいるときだけ「…」（低い位置の「…」を先に置き、本文の吹き出しが上に重ならないよう積む）
    const repliedTo = new Set();
    for (const t of activeTalks) {
      if (t.kind !== 'walk' || t.phase !== 'talk' || repliedTo.has(t.toId)) continue;
      const toS = sessOf(t.toId);
      const toPos = posMap.get(t.toId);
      if (!toS || !isAtDeskState(sessionState(toS))) continue;
      if (!toPos || toPos.mode !== 'normal' || toPos.zone !== 'desk' || toPos.walking) continue;
      repliedTo.add(t.toId);
      drawSpeechBubble(ctx, toPos.x + 8, toPos.y - 2, '…', {
        bg: 'rgba(28, 32, 42, 0.94)', border: '#7a879e', fg: '#d6deec', maxW: 40,
      }, placedBubbles);
    }

    // D-2：社長の「方針を考え中」テキスト
    for (const s of live) {
      const pos = posMap.get(s.id);
      if (!pos || !presidentThinkingNow(s, pos, sessionState(s))) continue;
      drawSpeechBubble(ctx, pos.x + 8, pos.y - 12, '方針を考え中', {
        bg: 'rgba(34, 38, 50, 0.94)', border: '#9eb4d6', fg: '#e8effa', maxW: 110,
      }, placedBubbles);
    }

    // D-1 / D-3：連絡の吹き出し（送り主：preview または 相談中、手紙：preview）。台帳の【指示】【報告】は、色を変えて「指示」「報告」の札を付ける
    for (const t of activeTalks) {
      const ord = ORDER_BUBBLE[t.orderKind];
      if (t.kind === 'walk' && t.phase === 'talk') {
        drawSpeechBubble(ctx, t.x + 8, t.y - 14, t.preview, ord ? { ...ord, maxW: 190 } : {
          bg: t.consult ? 'rgba(28, 44, 46, 0.96)' : 'rgba(38, 34, 24, 0.96)',
          border: t.consult ? '#4ec9b0' : '#d8b468',
          fg: t.consult ? '#d4f7ef' : '#faf0d2',
          bold: t.consult,
          maxW: 175,
        }, placedBubbles);
      } else if (t.kind === 'letter' && t.phase === 'show') {
        drawSpeechBubble(ctx, t.toPt.x, t.toPt.y - 8, t.preview, ord ? { ...ord, maxW: 190 } : {
          bg: 'rgba(38, 34, 24, 0.96)', border: '#d8b468', fg: '#faf0d2', maxW: 175,
        }, placedBubbles);
      }
    }
  }

  // ---- 当たり判定・ホバー・クリック
  function hitTest(lx, ly) {
    if (!layout) return null;
    const now = performance.now();
    for (const s of claudeSessions()) {
      const pos = liveActorPos(s.id, now);
      if (!pos) continue;
      if (lx >= pos.x - 3 && lx <= pos.x + 19 && ly >= pos.y - 4 && ly <= pos.y + 22) return s.id;
    }
    for (const [id, d] of layout.deskById) {
      if (lx >= d.x && lx <= d.x + d.w && ly >= d.y && ly <= d.y + d.h) return id;
    }
    return null;
  }

  const INVISIBLE_RE = /[\u00ad\u034f\u061c\u180e\u200b-\u200f\u202a-\u202e\u2060-\u206f\ufeff\u{e0000}-\u{e007f}]/gu;
  const CTRL_RE = /[\u0000-\u001f\u007f-\u009f\u2028\u2029]/g;

  function doingOf(id) {
    if (typeof lastBoard === 'undefined' || !lastBoard || !Array.isArray(lastBoard.sessions)) return null;
    const x = lastBoard.sessions.find((row) => row.id === id);
    if (!x) return '';
    const t = String(x.doing || '')
      .replace(INVISIBLE_RE, '')
      .replace(CTRL_RE, ' ')
      .replace(/\s+/g, ' ')
      .trim();
    return Array.from(t).slice(0, 90).join(''); // 絵文字の途中で切らない
  }

  function renderTip(id) {
    const s = sessOf(id);
    if (!s) { tip.classList.add('hidden'); return; }
    const b = bizOf(s.businessId);
    const st = sessionState(s);
    const doing = doingOf(s.id);
    const inbox = s.inbox || 0;
    const u = unitOf(s);
    const og = orgOf(s);
    const ord = orderOf(s);
    tip.replaceChildren(
      el('div', { className: 'off-tn' },
        el('span', { className: 'dot', style: `background:${toHex(...parseHex(b.color))}` }),
        el('span', { textContent: s.name })),
      el('div', { className: 'off-tm', textContent: `役割：${roleOf(s)}` }),
      ...(og && og.label ? [el('div', { className: 'off-tm', textContent: `役：${og.label}` })] : []),
      ...(u ? [el('div', { className: 'off-tm', textContent: `課：${u.name}${u.shared ? '（全社で共有）' : ''}` })] : []),
      ...(ord ? [el('div', { className: 'off-tm', style: ord.stall ? 'color:#f0a397' : '', textContent: `いまの指示：#${ord.no} ${ord.title}（${ord.stall ? `⚠ ${ord.stall}` : ord.stateLabel}）${ord.open > 1 ? `　ほかに ${ord.open - 1} 件` : ''}` })] : []),
      ...(inMeeting(s) ? [el('div', { className: 'off-tm', style: 'color:#dcdcaa', textContent: `経営会議に出ています${orgSum && orgSum.meeting ? `（#${orgSum.meeting.no}）` : ''}` })] : []),
      el('div', { className: 'off-tm', textContent: `事業：${b.name}` }),
      el('div', { className: 'off-tm', textContent: `状態：${stateLabelJa(s, st)}` }),
      el('div', { className: 'off-tm', style: inbox ? 'color:#f0e2b6' : '', textContent: `預かっている連絡：${inbox} 件` }),
      ...(doing !== null ? [el('div', { className: 'off-td', textContent: `いまの作業：${doing || '（なし）'}` })] : []),
      el('div', { className: 'off-th', textContent: 'クリックで開く' }));
    tip.classList.remove('hidden');
  }

  function positionTip(clientX, clientY) {
    if (!root || tip.classList.contains('hidden')) return;
    const rr = root.getBoundingClientRect();
    const tw = tip.offsetWidth || 270;
    const th = tip.offsetHeight || 130;
    let x = clientX - rr.left + 14;
    let y = clientY - rr.top + 14;
    if (x + tw > rr.width - 8) x = Math.max(8, clientX - rr.left - tw - 12);
    if (y + th > rr.height - 8) y = Math.max(8, clientY - rr.top - th - 12);
    tip.style.left = x + 'px';
    tip.style.top = y + 'px';
  }

  function onMouseMove(e) {
    if (!layout || !canvas) return;
    const r = canvas.getBoundingClientRect();
    const lx = (e.clientX - r.left) / SCALE;
    const ly = (e.clientY - r.top) / SCALE;
    const hit = hitTest(lx, ly);
    hoverX = e.clientX; hoverY = e.clientY;
    if (hit !== hoverId) {
      hoverId = hit;
      canvas.classList.toggle('hit', !!hit);
      if (hit) renderTip(hit);
      else tip.classList.add('hidden');
      draw(performance.now());
    }
    if (hit) positionTip(e.clientX, e.clientY);
  }

  function onClick(e) {
    if (!layout || !canvas) return;
    const r = canvas.getBoundingClientRect();
    const hit = hitTest((e.clientX - r.left) / SCALE, (e.clientY - r.top) / SCALE);
    if (hit) openFromOffice(hit);
  }

  // ---- 通信（オフィスが見えている間だけ）
  async function fetchOffice(force) {
    if (!isActive()) return;
    if (officeBusy && !force) return;
    const mySeq = ++officeSeq;
    officeBusy = true;
    try {
      // ui:officeOrg は読むだけ（失敗しても、オフィスは止めない。前の値のまま）
      const [list, orgR] = await Promise.all([api('ui:office'), window.hub.invoke('ui:officeOrg').catch(() => null)]);
      if (!isActive() || mySeq !== officeSeq || !Array.isArray(list)) return;
      if (orgR && orgR.ok && orgR.value && typeof orgR.value === 'object') {
        const hadHq = !!(orgSum && orgSum.hq);
        orgSum = orgR.value;
        // 間取りを選んでいないとき、既定は全社の事業の有無で変わる（部門ごと／大きなフロア）。変わったら、上の帯の選択の印も描き直す
        if (hadHq !== !!orgSum.hq) syncToolbarAndPanelVis();
      }
      const next = new Map();
      const units = new Map();
      for (const x of list) {
        const og = x.org && typeof x.org === 'object' ? { role: String(x.org.role || ''), dept: String(x.org.dept || ''), label: String(x.org.label || '') } : null;
        const od = x.order && typeof x.order === 'object' && Number(x.order.no) > 0
          ? { no: Number(x.order.no), title: String(x.order.title || ''), stateLabel: String(x.order.stateLabel || ''), stall: x.order.stall ? String(x.order.stall) : '', open: Number(x.order.open) || 1 }
          : null;
        next.set(x.id, { asking: !!x.asking, org: og, order: od, meeting: !!x.meeting });
        const u = x.unit;
        if (u && typeof u.id === 'string' && u.id) units.set(x.id, { id: u.id, name: String(u.name || ''), shared: !!u.shared });
      }
      officeMap = next;
      unitById = units;
      if (!officeReady) {
        // 初回の応答で基準状態を作り、戻るたびに余計な差分を積まない
        officeReady = true;
        prevStates = null;
      }
      diffSessionsToFeed();
      ensureLayout();
      renderPanel();
      if (hoverId) renderTip(hoverId);
      draw(performance.now());
    } catch { /* 次回また取る */ }
    finally { if (mySeq === officeSeq) officeBusy = false; }
  }

  // ---- 描画ループと開始／停止
  function loop(now) {
    if (!active) { rafId = 0; return; }
    rafId = requestAnimationFrame(loop);
    if (now - lastFrame < FRAME_MS) return;
    lastFrame = now;
    tick = (tick + 1) % 10000;
    draw(now);
  }

  function start() {
    if (active) return;
    active = true;
    ensureDom();
    syncToolbarAndPanelVis();
    officeSeq++;
    officeBusy = false;
    officeReady = false;
    officeMap.clear();
    prevStates = null;
    ensureLayout();
    renderPanel(true);
    lastFrame = 0;
    rafId = requestAnimationFrame(loop);
    fetchOffice(true);
    officeTimer = setInterval(fetchOffice, OFFICE_POLL_MS);
  }

  function stop() {
    if (!active) return;
    active = false;
    if (rafId) { cancelAnimationFrame(rafId); rafId = 0; }
    if (officeTimer) { clearInterval(officeTimer); officeTimer = 0; }
    resetDynamicMoves();
    officeSeq++;
    officeBusy = false;
    officeReady = false;
    officeMap.clear();
    prevStates = null;
    hoverId = null;
    if (tip) tip.classList.add('hidden');
    if (canvas) canvas.classList.remove('hit');
  }

  function sync() {
    if (isActive()) {
      if (!active) start();
      else {
        syncToolbarAndPanelVis();
        if (officeReady) diffSessionsToFeed();
        ensureLayout();
        renderPanel();
        if (hoverId) renderTip(hoverId);
        draw(performance.now());
      }
    } else {
      stop();
    }
  }

  // D-1：AI 同士の連絡を受け取る（見えていない間は enqueueTalk 内で捨てる）
  if (window.hub && typeof window.hub.on === 'function') {
    window.hub.on('ui:officeTalk', enqueueTalk);
  }
  document.addEventListener('visibilitychange', sync);
  window.officeSync = sync;
  sync();
})();
