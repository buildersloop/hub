// Rust 版（Tauri）の画面の入口。JS 版の preload.js と同じ形（window.hub.invoke・window.hub.on）を、Tauri の仕組みで作る。
// 使えるチャンネルは、JS 版と同じ許可リストだけ。
(() => {
  const OK = /^(state|session|pty|browser|business|ui|mcp|audit|settings|chatlog|company|org)[:.]/;
  const T = window.__TAURI__;
  const listeners = new Map();   // ch -> Set(fn)
  T.event.listen('hub', (e) => {
    const { ch, args } = e.payload || {};
    const set = listeners.get(ch);
    if (set) for (const fn of set) { try { fn(...(args || [])); } catch (err) { console.error(err); } }
  });
  const hub = Object.freeze({
    invoke: (ch, ...a) => {
      if (!OK.test(ch)) throw new Error('不許可のチャンネル：' + ch);
      // 打鍵は、届いた順に書く専用の入口へ（並行に処理されて、順番が入れ替わらないように）
      // mark：打鍵の印（貼り付け・IME の確定など。会話での承認に使う）
      if (ch === 'pty:write') return T.core.invoke('hub_write', { id: String(a[0]), data: String(a[1] == null ? '' : a[1]), mark: a[2] == null ? null : String(a[2]) }).then((v) => ({ ok: true, value: v }));
      // 組織のルールのファイルが、Hub が書いたものと違うので起こさなかったとき：人に聞いて、よければ、もう一度送る（orgfile.js）
      return T.core.invoke('hub_invoke', { ch, args: a }).then(async (r) => {
        if (!r || r.ok || !r.orgFile || typeof window.orgFileAsk !== 'function') return r;
        return (await window.orgFileAsk(r.orgFile)) ? hub.invoke(ch, ...a) : { ok: false, error: '起こすのを、やめました' };
      });
    },
    on: (ch, fn) => {
      if (!OK.test(ch)) throw new Error('不許可のチャンネル：' + ch);
      if (!listeners.has(ch)) listeners.set(ch, new Set());
      listeners.get(ch).add(fn);
      return () => listeners.get(ch).delete(fn);
    },
  });
  Object.defineProperty(window, 'hub', { value: hub, writable: false, configurable: false });
})();
