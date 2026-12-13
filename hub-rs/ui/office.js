// BuildersLoop Hub — オフィス表示（上から見たドット絵の事務所）
// 見るだけの画面。表示が office かつウィンドウが見えている間だけ、8fps ほどで描く。
(() => {
  const SCALE = 2;             // ドット絵の拡大倍率（1 ドット = 2 CSS px）
  const FRAME_MS = 125;        // 約 8 コマ／秒
  const OFFICE_POLL_MS = 2000; // ui:office の間隔（2 秒）
  const BOARD_POLL_MS = 15000; // ui:board の間隔（15 秒）
  const WALK_MS = 1000;        // 居場所が変わるときの移動時間（約 1 秒）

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
  const PLANT_PAL = { o: '#16181e', g: '#2d5a42', G: '#4b8a62', t: '#8c533c', T: '#6e3f2d' };

  // 手紙（9×7：連絡が届いている）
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
  let root = null, scrollBox = null, canvas = null, ctx = null, off = null, octx = null, tip = null;
  let ro = null;
  let active = false;
  let rafId = 0, lastFrame = 0, tick = 0;
  let officeTimer = 0, boardTimer = 0;
  let officeBusy = false, boardBusy = false;
  let officeMap = new Map();  // id -> { asking, slept, crashed }
  let boardDoing = new Map(); // id -> 直近の指示（1 行）
  let layout = null, lastLayoutKey = '';
  let actors = new Map();     // id -> { x, y, fromX, fromY, toX, toY, t0, zone }
  let hoverId = null, hoverX = 0, hoverY = 0;

  const isActive = () => S.ui.view === 'office' && !document.hidden;

  function claudeSessions() {
    return (S.sessions || []).filter((s) => !s.archived && s.kind === 'claude');
  }
  function liveBusinesses() {
    return (S.businesses || []).filter((b) => !b.archived);
  }
  function isPresident(s) {
    return String(s.name || '').includes('社長') || String(s.role || '').includes('社長');
  }
  function roleOf(s) {
    const r = String(s.role || '').trim();
    return r || s.name || '担当';
  }
  function officeFlags(s) {
    const m = officeMap.get(s.id);
    if (m) return m;
    // 最初の ui:office が返る前も、lastExit から仮の状態を出しておく
    const running = s.status === 'running';
    const le = s.lastExit;
    return {
      asking: false,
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
    if (st === 'working') return '作業中';
    if (st === 'idle') return '指示待ち';
    if (st === 'slept') return '休止中（休憩室）';
    if (st === 'crashed') {
      const code = s.lastExit && s.lastExit.code != null ? `・終了コード ${s.lastExit.code}` : '';
      return `異常終了（困りごと${code}）`;
    }
    return '停止中';
  }

  // ---- 画面の骨組み（初回だけ作る）
  function ensureDom() {
    if (root) return;
    root = $('#office');
    canvas = el('canvas', { className: 'off-canvas' });
    ctx = canvas.getContext('2d');
    off = document.createElement('canvas');
    octx = off.getContext('2d');
    scrollBox = el('div', { className: 'off-scroll' }, canvas);
    const legend = el('div', { className: 'off-legend' },
      el('div', { className: 'off-lt', textContent: '凡例' }),
      legendRow('●', '#4ec9b0', '作業中（机で打鍵）'),
      legendRow('●', '#569cd6', '指示待ち（机で待機）'),
      legendRow('!', '#e05344', '確認待ち（赤い「！」）'),
      legendRow('✉', '#f0e2b6', '連絡あり（机に手紙）'),
      legendRow('z', '#7fb5a8', '休止中（休憩室）'),
      legendRow('▲', '#d96b43', '異常終了（困りごと）'),
      legendRow('□', '#6f7787', '停止中（空の机）'));
    tip = el('div', { className: 'off-tip hidden' });
    root.replaceChildren(scrollBox, legend, tip);

    canvas.addEventListener('mousemove', onMouseMove);
    canvas.addEventListener('mouseleave', () => { hoverId = null; canvas.classList.remove('hit'); tip.classList.add('hidden'); });
    canvas.addEventListener('click', onClick);
    scrollBox.addEventListener('scroll', () => { if (hoverId) positionTip(hoverX, hoverY); });
    ro = new ResizeObserver(() => { if (isActive()) { ensureLayout(); draw(performance.now()); } });
    ro.observe(scrollBox);
  }
  function legendRow(sym, color, text) {
    return el('div', { className: 'off-lr' },
      el('span', { className: 'off-sw', textContent: sym, style: `color:${color}` }),
      el('span', { textContent: text }));
  }

  // ---- 間取りの組み立て（データ・幅が変わったときだけ作り直す）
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

  function computeLayoutKey() {
    const w = scrollBox ? Math.floor(scrollBox.clientWidth) : 0;
    const bs = liveBusinesses().map((b) => `${b.id}:${b.name}:${b.color}`).join('|');
    const ss = claudeSessions().map((s) => {
      const st = sessionState(s);
      const loc = st === 'slept' ? 'S' : st === 'crashed' ? 'C' : 'D';
      return `${s.id}:${s.businessId}:${s.name}:${s.role || ''}:${loc}`;
    }).join('|');
    return `${w}#${bs}#${ss}`;
  }

  function buildIslandRoom(id, title, color, kind, sessions, maxInnerW) {
    // 役割ごとに島を作る（出てきた順を保つ）
    const groups = [];
    const byRole = new Map();
    for (const s of sessions) {
      const r = roleOf(s);
      let g = byRole.get(r);
      if (!g) { g = { role: r, sessions: [] }; byRole.set(r, g); groups.push(g); }
      g.sessions.push(s);
    }
    const maxDeskCols = Math.max(1, Math.floor((maxInnerW - ISL_PAD * 2 + DESK_GX) / (DESK_W + DESK_GX)));
    const islands = groups.map((g) => {
      const n = g.sessions.length;
      const pref = n <= 1 ? 1 : n <= 4 ? 2 : n <= 6 ? 3 : 4;
      const cols = Math.max(1, Math.min(pref, maxDeskCols, n));
      const rows = Math.ceil(n / cols);
      const w = ISL_PAD * 2 + cols * DESK_W + (cols - 1) * DESK_GX;
      const h = ISL_HEAD + ISL_PAD * 2 + rows * DESK_H + (rows - 1) * DESK_GY;
      return { role: g.role, sessions: g.sessions, cols, rows, w, h, rx: 0, ry: 0 };
    });

    // 部屋の中で島を左から右へ並べる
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
    const minW = Math.min(maxInnerW + (WALL_S + ROOM_IN) * 2, Math.max(106, contentW + (WALL_S + ROOM_IN) * 2));
    const rw = Math.max(minW, contentW + (WALL_S + ROOM_IN) * 2);
    const rh = WALL_T + WALL_S + ROOM_IN * 2 + contentH;
    return { id, title, color, kind, w: rw, h: rh, x: 0, y: 0, islands, desks: [] };
  }

  function buildBreakRoom(sleptList, maxInnerW) {
    const sofaSlotW = 54, sofaSlotH = 38, gap = 8;
    const sofas = Math.max(2, Math.ceil(sleptList.length / 2));
    const maxCols = Math.max(1, Math.min(3, Math.floor((maxInnerW + gap) / (sofaSlotW + gap))));
    const cols = Math.min(sofas, maxCols);
    const rows = Math.ceil(sofas / cols);
    const contentW = cols * sofaSlotW + (cols - 1) * gap;
    const contentH = rows * sofaSlotH + (rows - 1) * gap + 8;
    const rw = Math.max(120, contentW + (WALL_S + ROOM_IN) * 2);
    const rh = WALL_T + WALL_S + ROOM_IN * 2 + contentH;
    return {
      id: '__break', title: '休憩室', color: '#4ec9b0', kind: 'break',
      w: rw, h: rh, x: 0, y: 0, sofas, cols, sofaSlotW, sofaSlotH, gap, seats: [],
    };
  }

  function buildTroubleRoom(crashedList, maxInnerW) {
    const spotW = 42, spotH = 38, gap = 6;
    const spots = Math.max(2, crashedList.length);
    const maxCols = Math.max(1, Math.min(4, Math.floor((maxInnerW + gap) / (spotW + gap))));
    const cols = Math.min(spots, maxCols);
    const rows = Math.ceil(spots / cols);
    const contentW = cols * spotW + (cols - 1) * gap;
    const contentH = rows * spotH + (rows - 1) * gap + 6;
    const rw = Math.max(110, contentW + (WALL_S + ROOM_IN) * 2);
    const rh = WALL_T + WALL_S + ROOM_IN * 2 + contentH;
    return {
      id: '__trouble', title: '困りごと', color: '#e0674d', kind: 'trouble',
      w: rw, h: rh, x: 0, y: 0, spots, cols, spotW, spotH, gap, seats: [],
    };
  }

  function buildLayout() {
    const availW = Math.max(240, Math.floor(((scrollBox ? scrollBox.clientWidth : 800) - 16) / SCALE));
    const maxInnerW = Math.max(96, availW - PAD * 2 - (WALL_S + ROOM_IN) * 2);
    const businesses = liveBusinesses();
    const bizIds = new Set(businesses.map((b) => b.id));
    const allClaude = claudeSessions();

    const presList = allClaude.filter((s) => isPresident(s));
    const presIds = new Set(presList.map((s) => s.id));
    const sleptList = allClaude.filter((s) => sessionState(s) === 'slept');
    const crashedList = allClaude.filter((s) => sessionState(s) === 'crashed');

    const rooms = [];
    let curY = PAD;
    let maxRight = availW;

    // 社長室（社長を含むセッションがいるときだけ、いちばん上に置く）
    if (presList.length) {
      const exec = buildIslandRoom('__exec', '社長室', '#c8a258', 'exec', presList, maxInnerW);
      exec.x = PAD; exec.y = curY;
      rooms.push(exec);
      curY += exec.h + ROOM_GAP;
      maxRight = Math.max(maxRight, exec.x + exec.w + PAD);
    }

    // 事業部（アーカイブしていない事業ごとに 1 部屋）＋ 共用の部屋
    const flowRooms = businesses.map((b) => {
      const list = allClaude.filter((s) => s.businessId === b.id && !presIds.has(s.id));
      return buildIslandRoom(b.id, b.name, b.color || '#569cd6', 'biz', list, maxInnerW);
    });
    // アーカイブしていない事業に属さない残りのセッションがあれば保険の部屋へ
    const stray = allClaude.filter((s) => !presIds.has(s.id) && !bizIds.has(s.businessId));
    if (stray.length) flowRooms.push(buildIslandRoom('__other', 'その他', '#8a8a8a', 'biz', stray, maxInnerW));

    const breakRoom = buildBreakRoom(sleptList, maxInnerW);
    const troubleRoom = buildTroubleRoom(crashedList, maxInnerW);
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

    // 机・ソファ・困りごとの座標を確定する
    const deskById = new Map();
    for (const r of rooms) {
      if (!r.islands) continue;
      const fx = r.x + WALL_S + ROOM_IN;
      const fy = r.y + WALL_T + ROOM_IN;
      for (const isl of r.islands) {
        isl.x = fx + isl.rx;
        isl.y = fy + isl.ry;
        isl.sessions.forEach((s, idx) => {
          const col = idx % isl.cols;
          const row = Math.floor(idx / isl.cols);
          const dx = isl.x + ISL_PAD + col * (DESK_W + DESK_GX);
          const dy = isl.y + ISL_HEAD + ISL_PAD + row * (DESK_H + DESK_GY);
          const desk = {
            id: s.id, x: dx, y: dy, w: DESK_W, h: DESK_H,
            seatX: dx + 15, seatY: dy + 8,
            room: r,
          };
          r.desks.push(desk);
          deskById.set(s.id, desk);
        });
      }
    }

    // 休憩室のソファの席（1 台に 2 人）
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
        breakSeatById.set(s.id, { x: sofa.x + (side === 0 ? 7 : 27), y: sofa.y + 6 });
      });
    }

    // 困りごとの席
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
        troubleSeatById.set(s.id, { x: sp.x + 13, y: sp.y + 6 });
      });
    }

    layout = { w: totalW, h: totalH, rooms, deskById, breakSeatById, troubleSeatById };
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

  function ensureLayout() {
    const k = computeLayoutKey();
    if (!layout || k !== lastLayoutKey) {
      lastLayoutKey = k;
      buildLayout();
    }
    syncActors(performance.now());
  }

  // ---- 人の座標と歩行の補間（居場所が変わったときだけ 1 秒かけて歩く）
  function targetOf(s) {
    const st = sessionState(s);
    if (st === 'stopped') return { zone: 'none', x: 0, y: 0 };
    if (st === 'slept') {
      const p = layout.breakSeatById.get(s.id);
      return p ? { zone: 'break', x: p.x, y: p.y } : { zone: 'none', x: 0, y: 0 };
    }
    if (st === 'crashed') {
      const p = layout.troubleSeatById.get(s.id);
      return p ? { zone: 'trouble', x: p.x, y: p.y } : { zone: 'none', x: 0, y: 0 };
    }
    const d = layout.deskById.get(s.id);
    return d ? { zone: 'desk', x: d.seatX, y: d.seatY } : { zone: 'none', x: 0, y: 0 };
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
        actors.set(s.id, { x: dst.x, y: dst.y, fromX: dst.x, fromY: dst.y, toX: dst.x, toY: dst.y, t0: 0, zone: dst.zone });
        continue;
      }
      if (dst.zone === 'none') {
        prev.zone = 'none'; prev.t0 = 0;
        continue;
      }
      if (prev.zone === 'none') {
        // 停止から起動：机にすぐ座る
        prev.x = dst.x; prev.y = dst.y;
        prev.fromX = dst.x; prev.fromY = dst.y;
        prev.toX = dst.x; prev.toY = dst.y;
        prev.zone = dst.zone; prev.t0 = 0;
      } else if (prev.zone !== dst.zone) {
        // 居場所が変わった（例：休憩室 → 机）：今の位置から 1 秒かけて歩く
        prev.fromX = prev.x; prev.fromY = prev.y;
        prev.toX = dst.x; prev.toY = dst.y;
        prev.zone = dst.zone; prev.t0 = now;
      } else if (prev.t0 && now - prev.t0 < WALK_MS) {
        // 歩いている途中で画面幅が変わった：目的地だけ更新
        prev.toX = dst.x; prev.toY = dst.y;
      } else {
        // 同じ居場所（幅変更による座標ずれ）：歩かず合わせる
        prev.x = dst.x; prev.y = dst.y;
        prev.fromX = dst.x; prev.fromY = dst.y;
        prev.toX = dst.x; prev.toY = dst.y;
        prev.t0 = 0;
      }
    }
  }

  function stepActors(now) {
    for (const a of actors.values()) {
      if (a.zone === 'none' || !a.t0) continue;
      const p = Math.min(1, (now - a.t0) / WALK_MS);
      const e = p < 0.5 ? 2 * p * p : 1 - Math.pow(-2 * p + 2, 2) / 2;
      a.x = a.fromX + (a.toX - a.fromX) * e;
      a.y = a.fromY + (a.toY - a.fromY) * e;
      if (p >= 1) { a.x = a.toX; a.y = a.toY; a.t0 = 0; }
    }
  }

  // ---- ドット絵の描画（小さい画面に描いてから拡大）
  function drawRoomShell(g, r) {
    const tint = r.color || '#569cd6';
    const floorA = r.kind === 'exec' ? '#25211d'
      : r.kind === 'break' ? '#1d2524'
      : r.kind === 'trouble' ? '#271e1f'
      : mixHex('#20232b', tint, 0.08);
    const floorB = mixHex(floorA, '#ffffff', 0.03);
    const wallOuter = '#13151a';
    const wallTop = r.kind === 'exec' ? '#362f26' : mixHex('#292d38', tint, 0.14);
    const wallRim = mixHex('#383e4d', tint, 0.28);

    // 外枠と壁
    g.fillStyle = wallOuter;
    g.fillRect(r.x - 1, r.y - 1, r.w + 2, r.h + 2);
    g.fillStyle = wallTop;
    g.fillRect(r.x, r.y, r.w, r.h);
    g.fillStyle = wallRim;
    g.fillRect(r.x, r.y, r.w, 1);
    g.fillRect(r.x, r.y + WALL_T - 1, r.w, 1);
    // 事業の色（左端の帯）
    g.fillStyle = tint;
    g.fillRect(r.x + 2, r.y + 3, 2, WALL_T - 6);

    // 床と控えめな市松模様
    const fx = r.x + WALL_S, fy = r.y + WALL_T;
    const fw = r.w - WALL_S * 2, fh = r.h - WALL_T - WALL_S;
    g.fillStyle = floorA;
    g.fillRect(fx, fy, fw, fh);
    g.fillStyle = floorB;
    for (let py = 0; py < fh; py += 8) {
      for (let px = (py % 16 === 0 ? 0 : 8); px < fw; px += 16) {
        g.fillRect(fx + px, fy + py, Math.min(8, fw - px), Math.min(8, fh - py));
      }
    }

    // 部屋ごとの小物
    if (r.kind === 'exec') {
      // 社長室の絨毯と観葉植物
      g.fillStyle = '#3d2428';
      g.fillRect(fx + 4, fy + 4, fw - 8, fh - 8);
      g.fillStyle = '#6b4d2b';
      g.fillRect(fx + 4, fy + 4, fw - 8, 1);
      g.fillRect(fx + 4, fy + fh - 5, fw - 8, 1);
      drawSprite(g, SPR_PLANT, fx + fw - 14, fy + 2, PLANT_PAL);
    } else if (r.kind === 'biz' && !r.desks.length) {
      // 空の事業部（観葉植物だけ置く）
      drawSprite(g, SPR_PLANT, fx + 6, fy + 6, PLANT_PAL);
    } else if (r.kind === 'break') {
      drawSprite(g, SPR_PLANT, fx + fw - 13, fy + 2, PLANT_PAL);
    } else if (r.kind === 'trouble') {
      drawSprite(g, SPR_CONE, fx + fw - 12, fy + 3, CONE_PAL);
    }
  }

  function drawSofa(g, x, y) {
    // 2 人掛けソファ（48×18）
    g.fillStyle = '#14171c';
    g.fillRect(x + 2, y + 6, 44, 17);
    // 背もたれ
    g.fillStyle = '#2d474e';
    g.fillRect(x + 3, y + 7, 42, 6);
    g.fillStyle = '#3c5e66';
    g.fillRect(x + 4, y + 8, 40, 4);
    // 座面（2 クッション）
    g.fillStyle = '#34525a';
    g.fillRect(x + 6, y + 13, 17, 8);
    g.fillRect(x + 25, y + 13, 17, 8);
    g.fillStyle = '#426670';
    g.fillRect(x + 7, y + 14, 15, 6);
    g.fillRect(x + 26, y + 14, 15, 6);
    // 肘掛け
    g.fillStyle = '#273d44';
    g.fillRect(x + 3, y + 12, 3, 10);
    g.fillRect(x + 42, y + 12, 3, 10);
    // 前に小さなコーヒーテーブル
    g.fillStyle = '#16181e';
    g.fillRect(x + 15, y + 25, 18, 7);
    g.fillStyle = '#574636';
    g.fillRect(x + 16, y + 26, 16, 5);
    g.fillStyle = '#d8d0c4';
    g.fillRect(x + 20, y + 27, 2, 2);
    g.fillRect(x + 26, y + 28, 2, 2);
  }

  function drawTroubleMat(g, x, y) {
    // 困りごとのスペース（マットと点滅ランプ）
    g.fillStyle = '#332426';
    g.fillRect(x + 4, y + 6, 34, 22);
    g.fillStyle = '#5c332e';
    g.fillRect(x + 4, y + 6, 34, 1);
    g.fillRect(x + 4, y + 27, 34, 1);
    g.fillRect(x + 4, y + 6, 1, 22);
    g.fillRect(x + 37, y + 6, 1, 22);
  }

  function drawDesk(g, desk, sess, st, hovered) {
    const x = desk.x, y = desk.y;
    // ホバー時の枠
    if (hovered) {
      g.fillStyle = 'rgba(78, 201, 176, 0.14)';
      g.fillRect(x, y + 2, desk.w, desk.h - 2);
      g.fillStyle = '#4ec9b0';
      g.fillRect(x, y + 2, desk.w, 1);
      g.fillRect(x, y + desk.h - 1, desk.w, 1);
      g.fillRect(x, y + 2, 1, desk.h - 2);
      g.fillRect(x + desk.w - 1, y + 2, 1, desk.h - 2);
    }

    // 椅子（机の奥）
    g.fillStyle = '#15171d';
    g.fillRect(x + 17, y + 10, 12, 10);
    g.fillStyle = '#2d323e';
    g.fillRect(x + 18, y + 11, 10, 8);
    g.fillStyle = '#3c4352';
    g.fillRect(x + 19, y + 11, 8, 3);

    // 机本体
    g.fillStyle = '#14161c';
    g.fillRect(x + 4, y + 20, 38, 14);
    // 天板（社長室は濃い木目）
    const isExec = desk.room.kind === 'exec';
    g.fillStyle = isExec ? '#664a35' : '#52463a';
    g.fillRect(x + 5, y + 21, 36, 9);
    g.fillStyle = isExec ? '#78583f' : '#615345';
    g.fillRect(x + 5, y + 21, 36, 2);
    // 幕板（手前の厚み）
    g.fillStyle = isExec ? '#453123' : '#3a3128';
    g.fillRect(x + 5, y + 30, 36, 3);

    // モニター（机の左寄り。人の顔を隠さない位置）
    g.fillStyle = '#16181f';
    g.fillRect(x + 7, y + 22, 10, 7);
    const scr = st === 'working' ? (tick % 2 === 0 ? '#4ec9b0' : '#3ea38e')
      : st === 'asking' ? '#e0674d'
      : st === 'idle' ? '#4f86b8'
      : '#242833';
    g.fillStyle = scr;
    g.fillRect(x + 8, y + 23, 8, 5);
    if (st === 'working') {
      // 作業中：画面の小さな文字の線
      g.fillStyle = '#1d3a34';
      g.fillRect(x + 9, y + 24, 5, 1);
      g.fillRect(x + 9, y + 26, tick % 2 === 0 ? 4 : 6, 1);
    }

    // キーボード（中央）
    g.fillStyle = '#2b2f3a';
    g.fillRect(x + 19, y + 25, 10, 3);
    g.fillStyle = '#424857';
    g.fillRect(x + 20, y + 26, 8, 1);
  }

  function drawCharacter(g, s, a, st, now) {
    const pal = charPalette(s);
    const walking = !!(a.t0 && now - a.t0 < WALK_MS);
    let spr = CHAR_DESK_IDLE;
    let dy = 0;

    if (walking) {
      spr = (tick % 2 === 0) ? CHAR_WALK_0 : CHAR_WALK_1;
      dy = (tick % 2 === 0) ? 0 : -1;
    } else if (st === 'working') {
      spr = (tick % 2 === 0) ? CHAR_TYPE_0 : CHAR_TYPE_1;
    } else if (st === 'asking') {
      spr = CHAR_DESK_IDLE;
    } else if (st === 'idle') {
      spr = CHAR_DESK_IDLE;
      dy = Math.floor(tick / 4) % 2; // ゆっくり上下
    } else if (st === 'slept') {
      spr = CHAR_SLEEP;
    } else if (st === 'crashed') {
      spr = CHAR_CRASH;
    }

    drawSprite(g, spr, a.x, a.y + dy, pal);

    // 確認待ち：頭の上に赤い「！」の吹き出し（点滅）
    if (!walking && st === 'asking' && (tick % 4 < 3)) {
      drawSprite(g, SPR_BUBBLE, a.x + 2, a.y - 9, BUBBLE_PAL);
    }
    // 休止中：小さな z の点滅
    if (!walking && st === 'slept' && (tick % 6 < 4)) {
      const zx = Math.round(a.x + 13), zy = Math.round(a.y - (tick % 6 < 2 ? 1 : 3));
      g.fillStyle = '#8cc5b8';
      g.fillRect(zx, zy, 3, 1);
      g.fillRect(zx + 1, zy + 1, 1, 1);
      g.fillRect(zx, zy + 2, 3, 1);
    }
  }

  function trimLabel(c, text, maxPx) {
    const s = String(text || '');
    if (c.measureText(s).width <= maxPx) return s;
    let out = s;
    while (out.length > 1 && c.measureText(out + '…').width > maxPx) out = out.slice(0, -1);
    return out + '…';
  }

  function draw(now) {
    if (!layout || !octx || !ctx) return;
    stepActors(now);
    const g = octx;
    const w = layout.w, h = layout.h;

    // 廊下（暗い背景＋うっすら格子）
    g.fillStyle = '#181a20';
    g.fillRect(0, 0, w, h);
    g.fillStyle = '#1d2028';
    for (let x = 0; x < w; x += 16) g.fillRect(x, 0, 1, h);
    for (let y = 0; y < h; y += 16) g.fillRect(0, y, w, 1);

    // 1. 部屋・島の床・家具（ソファ・マット・机）
    for (const r of layout.rooms) {
      drawRoomShell(g, r);
      if (r.islands) {
        for (const isl of r.islands) {
          g.fillStyle = 'rgba(0, 0, 0, 0.16)';
          g.fillRect(isl.x, isl.y + ISL_HEAD - 1, isl.w, isl.h - ISL_HEAD + 1);
        }
        for (const desk of r.desks) {
          const s = sessOf(desk.id);
          if (!s) continue;
          const st = sessionState(s);
          drawDesk(g, desk, s, st, hoverId === s.id);
        }
      } else if (r.kind === 'break') {
        for (const seat of r.seats) drawSofa(g, seat.x, seat.y);
      } else if (r.kind === 'trouble') {
        for (const seat of r.seats) drawTroubleMat(g, seat.x, seat.y);
      }
    }

    // 2. 人（歩いている最中の人も、部屋をまたいで上に描く）
    const live = claudeSessions();
    for (const s of live) {
      const a = actors.get(s.id);
      if (!a || a.zone === 'none') continue;
      const st = sessionState(s);
      if (hoverId === s.id && a.zone !== 'desk') {
        g.fillStyle = 'rgba(78, 201, 176, 0.25)';
        g.fillRect(Math.round(a.x - 2), Math.round(a.y - 2), 20, 20);
      }
      drawCharacter(g, s, a, st, now);
    }

    // 3. 机の上の手紙（連絡が届いているセッションは、ほかの状態と重ねて出す）
    for (const s of live) {
      if (!(s.inbox > 0)) continue;
      const desk = layout.deskById.get(s.id);
      if (!desk) continue;
      drawSprite(g, SPR_LETTER, desk.x + 31, desk.y + 22, LETTER_PAL);
    }

    // 4. 小さい画面を、くっきり拡大して本キャンバスへ写す
    const dpr = Math.max(1, window.devicePixelRatio || 1);
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.imageSmoothingEnabled = false;
    ctx.clearRect(0, 0, canvas.width, canvas.height);
    ctx.drawImage(off, 0, 0, off.width, off.height, 0, 0, canvas.width, canvas.height);

    // 5. 文字（部屋の名前・役割の名前・名札は、拡大後の座標で読みやすく描く）
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.textBaseline = 'middle';

    for (const r of layout.rooms) {
      const rx = r.x * SCALE, ry = r.y * SCALE, rw = r.w * SCALE;
      // 部屋の名前
      ctx.font = '700 12px "Yu Gothic UI","Segoe UI",sans-serif';
      ctx.fillStyle = '#e0e4ec';
      ctx.textAlign = 'left';
      ctx.fillText(trimLabel(ctx, r.title, rw - 24), rx + 14, ry + (WALL_T * SCALE) / 2);

      // 空の部屋の薄い案内
      if (r.kind === 'biz' && !r.desks.length) {
        ctx.font = '11px "Yu Gothic UI","Segoe UI",sans-serif';
        ctx.fillStyle = '#6f7787';
        ctx.textAlign = 'center';
        ctx.fillText('セッションなし', rx + rw / 2 + 10, (r.y + WALL_T + ROOM_IN + 22) * SCALE);
      }

      // 島の役割名と机の名札
      if (r.islands) {
        for (const isl of r.islands) {
          ctx.font = '600 11px "Yu Gothic UI","Segoe UI",sans-serif';
          ctx.fillStyle = '#9aa3b5';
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
          ctx.fillStyle = hoverId === s.id ? '#4ec9b0' : st === 'stopped' ? '#7d8594' : '#d6dbe6';
          ctx.textAlign = 'center';
          ctx.fillText(trimLabel(ctx, s.name, desk.w * SCALE - 6), cx, ny);
        }
      }
    }

    // 休憩室・困りごとにいる人の名札
    for (const s of live) {
      const a = actors.get(s.id);
      if (!a || a.zone === 'none' || a.zone === 'desk') continue;
      const cx = (a.x + 8) * SCALE;
      const ny = (a.y + 20) * SCALE;
      ctx.font = (hoverId === s.id ? '700 ' : '') + '10px "Yu Gothic UI","Segoe UI",sans-serif';
      ctx.fillStyle = hoverId === s.id ? '#4ec9b0' : '#cfd6e2';
      ctx.textAlign = 'center';
      ctx.fillText(trimLabel(ctx, s.name, 74), cx, ny);
    }
  }

  // ---- 当たり判定・ホバー・クリック
  function hitTest(lx, ly) {
    if (!layout) return null;
    // 人を先に判定（休憩室・困りごと・歩行中）
    for (const [id, a] of actors) {
      if (a.zone === 'none') continue;
      if (lx >= a.x - 3 && lx <= a.x + 19 && ly >= a.y - 4 && ly <= a.y + 22) return id;
    }
    // 次に机（停止中の空いた机もクリックで開ける）
    for (const [id, d] of layout.deskById) {
      if (lx >= d.x && lx <= d.x + d.w && ly >= d.y && ly <= d.y + d.h) return id;
    }
    return null;
  }

  function renderTip(id) {
    const s = sessOf(id);
    if (!s) { tip.classList.add('hidden'); return; }
    const b = bizOf(s.businessId);
    const st = sessionState(s);
    const doing = boardDoing.get(s.id) || '';
    const inbox = s.inbox || 0;
    tip.replaceChildren(
      el('div', { className: 'off-tn' },
        el('span', { className: 'dot', style: `background:${b.color || '#888'}` }),
        el('span', { textContent: s.name })),
      el('div', { className: 'off-tm', textContent: `役割：${roleOf(s)}` }),
      el('div', { className: 'off-tm', textContent: `事業：${b.name}` }),
      el('div', { className: 'off-tm', textContent: `状態：${stateLabelJa(s, st)}` }),
      el('div', { className: 'off-tm', style: inbox ? 'color:#f0e2b6' : '', textContent: `預かっている連絡：${inbox} 件` }),
      el('div', { className: 'off-td', textContent: `いまの作業：${doing || '（なし）'}` }),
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
  async function fetchOffice() {
    if (!isActive() || officeBusy) return;
    officeBusy = true;
    try {
      const list = await api('ui:office');
      if (!isActive() || !Array.isArray(list)) return;
      const next = new Map();
      for (const x of list) next.set(x.id, { asking: !!x.asking, slept: !!x.slept, crashed: !!x.crashed });
      officeMap = next;
      ensureLayout();
      if (hoverId) renderTip(hoverId);
      draw(performance.now());
    } catch { /* 次回また取る */ }
    finally { officeBusy = false; }
  }

  async function fetchBoard() {
    if (!isActive() || boardBusy) return;
    boardBusy = true;
    try {
      const b = await api('ui:board');
      if (!isActive() || !b || !Array.isArray(b.sessions)) return;
      const next = new Map();
      for (const x of b.sessions) {
        const line = String(x.doing || '').replace(/\s+/g, ' ').trim();
        if (line) next.set(x.id, line.slice(0, 90));
      }
      boardDoing = next;
      if (hoverId) renderTip(hoverId);
    } catch { /* 次回また取る */ }
    finally { boardBusy = false; }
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
    ensureLayout();
    lastFrame = 0;
    rafId = requestAnimationFrame(loop);
    fetchOffice();
    fetchBoard();
    officeTimer = setInterval(fetchOffice, OFFICE_POLL_MS);
    boardTimer = setInterval(fetchBoard, BOARD_POLL_MS);
  }

  function stop() {
    if (!active) return;
    active = false;
    if (rafId) { cancelAnimationFrame(rafId); rafId = 0; }
    if (officeTimer) { clearInterval(officeTimer); officeTimer = 0; }
    if (boardTimer) { clearInterval(boardTimer); boardTimer = 0; }
    hoverId = null;
    if (tip) tip.classList.add('hidden');
    if (canvas) canvas.classList.remove('hit');
  }

  function sync() {
    if (isActive()) {
      if (!active) start();
      else {
        ensureLayout();
        if (hoverId) renderTip(hoverId);
        draw(performance.now());
      }
    } else {
      stop();
    }
  }

  document.addEventListener('visibilitychange', sync);
  window.officeSync = sync;
  sync();
})();
