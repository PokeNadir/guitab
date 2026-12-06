'use strict';
// Light or dark, chosen in one click and remembered. Loaded in <head> so the page never
// flashes the wrong theme; the first visit follows the system setting.
const THEME = {
  store: 'guitab.theme',
  listeners: [],
  get current() { return document.documentElement.dataset.theme; },
  set(name) {
    document.documentElement.dataset.theme = name;
    const meta = document.querySelector('meta[name="theme-color"]');
    if (meta) meta.content = name === 'dark' ? '#161616' : '#ffffff';
    try { localStorage.setItem(this.store, name); } catch (e) {}
    this.listeners.forEach(f => f(name));
  },
  toggle() { this.set(this.current === 'dark' ? 'light' : 'dark'); },
  onChange(f) { this.listeners.push(f); },
};
(() => {
  let saved = null;
  try { saved = localStorage.getItem(THEME.store); } catch (e) {}
  const dark = saved ? saved === 'dark' : matchMedia('(prefers-color-scheme: dark)').matches;
  document.documentElement.dataset.theme = dark ? 'dark' : 'light';
})();
