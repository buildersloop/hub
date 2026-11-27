// Rust 版（Tauri）の画面の入口。JS 版の preload.js と同じ形（window.hub.invoke・window.hub.on）を、Tauri の仕組みで作る。
// 使えるチャンネルは、JS 版と同じ許可リストだけ。
(() => {
  const OK = /^(state|session|pty|browser|business|ui|mcp|audit|settings)[:.]/;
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
      return T.core.invoke('hub_invoke', { ch, args: a });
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
