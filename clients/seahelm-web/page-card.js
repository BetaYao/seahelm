// Page cards: an HTML page the pane's agent drew (`seahelm card show`), shown
// above the pane's composer in a sandboxed frame. What the user does on it
// (`seahelm.act(name, data)` in the page) goes back to that agent as
// `cards.answer {id, action, data}`.
//
// The frame: `sandbox="allow-scripts"` and never `allow-same-origin`, so the
// page runs in an opaque origin with no cookies, storage, forms, popups or
// way to the page around it; its document is `srcdoc`, opened by a CSP that
// allows no network at all (default-src 'none'): what it shows cannot leave.
// A srcdoc frame also inherits the embedding page's CSP; seahelm-web sets
// none, and any it ever sets must still allow inline scripts in the frame.
//
// An action counts only when the user just acted in the frame: the frame has
// focus, and the page around it holds transient user activation (a click in
// a frame activates its ancestors too). A page that calls `seahelm.act` on a
// timer gets nothing through. At most a few per second.
//
// docs/superpowers/specs/2026-11-29-page-cards-design.md
(function (root, factory) {
  const api = factory();
  if (typeof module === 'object' && module.exports) module.exports = api;
  else root.SeahelmPageCard = api;
})(typeof self !== 'undefined' ? self : this, function () {
  'use strict';

  const CSP = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; "
    + "img-src data: blob:; font-src data:; media-src data: blob:; form-action 'none'; base-uri 'none'";
  // seahelm's look, under the agent's own CSS: plain elements come out on the
  // dark surface around them, and `--sh-*` are there to use. A cascade layer,
  // so anything the page styles itself wins whatever its specificity. The
  // island's copy is `PageDocument.baseCSS` (IslandPageView.swift).
  const THEME = {
    bg: 'transparent', panel: '#2c2c2e', panel2: '#3a3a3c', border: '#48484a',
    fg: '#f2f2f7', muted: '#98989f', accent: '#3fd3e3', accentInk: '#00262b',
    // The reply bar's card pads the frame already; a little room keeps
    // focus rings and borders off the frame's edge.
    pad: '2px',
  };
  const RULES = `html,body{margin:0;background:var(--sh-bg);color:var(--sh-fg);font:13px/1.45 var(--sh-font);-webkit-font-smoothing:antialiased}
body{padding:var(--sh-pad)}
h1,h2,h3,h4{margin:0 0 .5em;font-weight:600;line-height:1.25}h1{font-size:18px}h2{font-size:16px}h3{font-size:14px}h4{font-size:13px}
p{margin:0 0 .6em}small,.muted{color:var(--sh-muted)}a{color:var(--sh-accent)}
button{font:inherit;color:var(--sh-fg);background:var(--sh-panel-2);border:1px solid var(--sh-border);border-radius:8px;padding:6px 12px;cursor:pointer}
button:hover{border-color:var(--sh-accent)}
button.primary,button[type=submit]{background:var(--sh-accent);color:var(--sh-accent-ink);border-color:transparent;font-weight:600}
input,textarea,select{font:inherit;color:var(--sh-fg);background:var(--sh-panel);border:1px solid var(--sh-border);border-radius:8px;padding:6px 8px;box-sizing:border-box}
input:focus,textarea:focus,select:focus{outline:none;border-color:var(--sh-accent)}
input[type=checkbox],input[type=radio]{accent-color:var(--sh-accent)}
table{border-collapse:collapse;width:100%}th,td{border-bottom:1px solid var(--sh-border);padding:6px 8px;text-align:left}th{color:var(--sh-muted);font-weight:500}
code,pre{font-family:var(--sh-mono);font-size:12px}pre{background:var(--sh-panel);padding:8px;border-radius:8px;overflow:auto}
hr{border:0;border-top:1px solid var(--sh-border)}
.card{background:var(--sh-panel);border:1px solid var(--sh-border);border-radius:var(--sh-radius);padding:12px}
.card.selected,.card:hover{border-color:var(--sh-accent)}
::-webkit-scrollbar{width:6px;height:6px}
::-webkit-scrollbar-track,::-webkit-scrollbar-corner{background:transparent}
::-webkit-scrollbar-button{display:none;width:0;height:0}
::-webkit-scrollbar-thumb{background:rgba(255,255,255,.20);border-radius:999px;border:1px solid transparent;background-clip:content-box}
::-webkit-scrollbar-thumb:hover{background:rgba(255,255,255,.35);background-clip:content-box}
@supports not selector(::-webkit-scrollbar){*{scrollbar-width:thin;scrollbar-color:rgba(255,255,255,.22) transparent}}`;

  /** The default stylesheet for a theme (missing keys from seahelm-web's). */
  function baseCss(theme) {
    const t = Object.assign({}, THEME, theme || {});
    return `@layer seahelm{:root{color-scheme:dark;--sh-bg:${t.bg};--sh-panel:${t.panel};--sh-panel-2:${t.panel2};`
      + `--sh-border:${t.border};--sh-fg:${t.fg};--sh-muted:${t.muted};--sh-accent:${t.accent};--sh-accent-ink:${t.accentInk};`
      + `--sh-danger:#ff6961;--sh-radius:10px;--sh-pad:${t.pad};--sh-font:-apple-system,BlinkMacSystemFont,"Segoe UI",system-ui,sans-serif;`
      + `--sh-mono:ui-monospace,SFMono-Regular,Menlo,monospace}\n${RULES}}`;
  }

  const MAX_NAME = 64;
  const MAX_DATA = 64 * 1024;
  const ACTS_PER_SECOND = 5;

  // Runs first in the page. `__STATE__` is replaced by the state as JSON.
  const RUNTIME = `(function(){
  var state = __STATE__; var subs = [];
  function post(m){ m.__seahelmPage = 1; parent.postMessage(m, '*'); }
  window.seahelm = {
    get state(){ return state; },
    onState: function(fn){ if (typeof fn !== 'function') return; subs.push(fn); try { fn(state); } catch (e) {} },
    act: function(name, data){ post({ type: 'act', name: String(name), data: data === undefined ? null : data }); },
    resize: function(h){ post({ type: 'resize', height: Number(h) || 0 }); }
  };
  window.addEventListener('message', function(e){
    if (e.source !== parent) return;
    var m = e.data || {};
    if (m.__seahelmHost && m.type === 'state') {
      state = m.state;
      for (var i = 0; i < subs.length; i++) { try { subs[i](state); } catch (err) {} }
    }
  });
  // The body's own height: the document's is never less than the frame, so
  // a page that shrinks would keep its old height.
  function measure(){
    var b = document.body, st = b && getComputedStyle(b);
    var h = b ? b.scrollHeight + parseFloat(st.marginTop) + parseFloat(st.marginBottom) : document.documentElement.scrollHeight;
    post({ type: 'resize', height: Math.ceil(h) });
  }
  window.addEventListener('load', measure);
  if (window.ResizeObserver) {
    var ro = new ResizeObserver(measure);
    ro.observe(document.documentElement);
    document.addEventListener('DOMContentLoaded', function(){ if (document.body) ro.observe(document.body); });
  }
})();`;

  /** JSON safe to put inside a <script>: no `</script`, no line separators. */
  function scriptJson(value) {
    return JSON.stringify(value === undefined ? null : value)
      .replace(/</g, '\\u003c')
      .replace(/\u2028/g, '\\u2028')
      .replace(/\u2029/g, '\\u2029');
  }

  /** The frame's whole document: the CSP and the runtime ahead of the
   *  agent's HTML, which may be a fragment or a full document. */
  function buildSrcdoc(html, state, theme) {
    return '<!doctype html>'
      + `<meta http-equiv="Content-Security-Policy" content="${CSP}">`
      + '<meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">'
      + `<style>${baseCss(theme).replace(/<\//g, '<\\/')}</style>`
      + `<script>${RUNTIME.replace('__STATE__', () => scriptJson(state))}</script>`
      + String(html || '');
  }

  /** `{name, data}` when a message from the frame is an action to send, else
   *  null. `ctx`: `activeIsFrame` (the frame has focus), `activation` (the
   *  page's transient activation; null where the browser cannot say),
   *  `recent` (times of the last sent actions), `now`. */
  function acceptAct(m, ctx) {
    if (!m || m.type !== 'act') return null;
    const name = typeof m.name === 'string' ? m.name.trim() : '';
    if (!name || name.length > MAX_NAME || /[\u0000-\u001f\u007f]/.test(name)) return null;
    let size;
    try { size = JSON.stringify(m.data === undefined ? null : m.data).length; } catch (e) { return null; }
    if (size > MAX_DATA) return null;
    if (!ctx || !ctx.activeIsFrame || ctx.activation === false) return null;
    const now = ctx.now || 0;
    const recent = (ctx.recent || []).filter(t => now - t < 1000);
    if (recent.length >= ACTS_PER_SECOND) return null;
    return { name, data: m.data === undefined ? null : m.data };
  }

  /** The frame's height: what the page measured, within a share of the
   *  screen; the whole screen less the header when full. */
  function frameHeight(reported, viewport, full) {
    const vh = Math.max(240, Number(viewport) || 0);
    if (full) return Math.max(200, vh - 64);
    const want = Number(reported) > 0 ? Number(reported) : 180;
    return Math.round(Math.min(Math.max(want, 80), Math.max(200, vh * 0.6)));
  }

  /** A live frame for one page card. `opts`: `card`, `fetchPage(id, cb)`
   *  (cb gets `cards.page`'s result or null), `act(id, name, data)`,
   *  `onRefused()`, and `window` / `document` for tests. The frame keeps
   *  its page across updates: new state is posted in, new HTML reloads it. */
  function mountPage(opts) {
    const win = opts.window || window;
    const doc = opts.document || document;
    const cardId = String(opts.card.id);
    const wrap = doc.createElement('div');
    wrap.className = 'pc-wrap';
    const frame = doc.createElement('iframe');
    frame.className = 'pc-frame';
    frame.setAttribute('sandbox', 'allow-scripts');
    frame.setAttribute('referrerpolicy', 'no-referrer');
    frame.setAttribute('csp', CSP);   // Chromium enforces it as well
    frame.setAttribute('title', String((opts.card.page && opts.card.page.title) || opts.card.message || 'Page'));
    wrap.appendChild(frame);
    let rev = null, stateRev = null, reported = 0, full = false, gone = false;
    // The page's colours from the page around it, so it sits on seahelm's own.
    const css = (name) => {
      try { return win.getComputedStyle(doc.documentElement).getPropertyValue(name).trim(); } catch (e) { return ''; }
    };
    const theme = {};
    for (const [key, name] of [['fg', '--text'], ['muted', '--muted'], ['accent', '--accent'], ['accentInk', '--accent-ink'], ['panel', '--panel2']]) {
      const v = css(name);
      if (v) theme[key] = v;
    }
    const sent = [];

    const size = () => { frame.style.height = frameHeight(reported, win.innerHeight, full) + 'px'; };
    const show = (page) => {
      rev = page.rev; stateRev = page.state_rev;
      frame.srcdoc = buildSrcdoc(page.html, page.state, theme);
    };
    const refresh = () => opts.fetchPage(cardId, (page) => {
      if (gone || !page) return;
      if (rev === null || page.rev !== rev) { show(page); return; }
      if (page.state_rev !== stateRev) {
        stateRev = page.state_rev;
        if (frame.contentWindow) frame.contentWindow.postMessage({ __seahelmHost: 1, type: 'state', state: page.state }, '*');
      }
    });
    const onMessage = (e) => {
      if (gone || e.source !== frame.contentWindow) return;
      const m = e.data;
      if (!m || !m.__seahelmPage) return;
      if (m.type === 'resize') { reported = Number(m.height) || 0; size(); return; }
      const ua = win.navigator && win.navigator.userActivation;
      const now = Date.now();
      const ok = acceptAct(m, {
        activeIsFrame: doc.activeElement === frame,
        activation: ua ? !!ua.isActive : null,
        recent: sent, now,
      });
      if (!ok) { if (m.type === 'act' && opts.onRefused) opts.onRefused(); return; }
      sent.push(now);
      while (sent.length > ACTS_PER_SECOND) sent.shift();
      opts.act(cardId, ok.name, ok.data);
    };
    const onResize = () => size();
    win.addEventListener('message', onMessage);
    win.addEventListener('resize', onResize);
    size();
    refresh();

    return {
      el: wrap,
      frame,
      cardId,
      /** The card changed in the list: reload what moved. */
      update(card) {
        const p = (card && card.page) || {};
        if (p.rev !== rev || p.state_rev !== stateRev) refresh();
      },
      setFull(on) { full = !!on; wrap.classList.toggle('full', full); size(); },
      get full() { return full; },
      destroy() {
        gone = true;
        win.removeEventListener('message', onMessage);
        win.removeEventListener('resize', onResize);
        if (wrap.parentNode) wrap.parentNode.removeChild(wrap);
      },
    };
  }

  return { CSP, RUNTIME, THEME, baseCss, buildSrcdoc, acceptAct, frameHeight, mountPage, scriptJson };
});
