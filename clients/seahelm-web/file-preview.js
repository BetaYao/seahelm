// File preview for the timeline: a path an agent names — `src/a.rs:12`,
// [notes](docs/plan.md), /Users/me/repo/shot.png — opens in place, read
// through seahelm-core's `fs.read` (which answers only inside worktrees it
// knows), instead of being text to copy into a terminal.
//
// The pure half (what a reference says, where it points, how to show it) is
// tested by devbroker/file-preview-test.js; `open` is the sheet.
(function (root, factory) {
  const api = factory();
  if (typeof module === 'object' && module.exports) module.exports = api;
  else root.SeahelmFilePreview = api;
})(typeof self !== 'undefined' ? self : this, function () {
  'use strict';

  const IMAGE = { png: 'image/png', jpg: 'image/jpeg', jpeg: 'image/jpeg', gif: 'image/gif', webp: 'image/webp',
    bmp: 'image/bmp', ico: 'image/x-icon', avif: 'image/avif', heic: 'image/heic', svg: 'image/svg+xml' };
  const MARKDOWN = new Set(['md', 'markdown', 'mdx']);
  const HTML = new Set(['html', 'htm']);
  // What a path in a code span (or a lone file name) needs to end in to count
  // as a file: `Cargo.toml` is one, `self.view` and `v1.2` are not.
  const KNOWN = new Set([
    ...Object.keys(IMAGE), ...MARKDOWN, 'pdf', 'txt', 'log', 'csv', 'tsv', 'json', 'jsonl', 'yml', 'yaml', 'toml',
    'ini', 'conf', 'cfg', 'env', 'lock', 'xml', 'plist', 'html', 'htm', 'css', 'scss', 'js', 'mjs', 'cjs', 'ts',
    'tsx', 'jsx', 'vue', 'svelte', 'rs', 'swift', 'go', 'py', 'rb', 'php', 'java', 'kt', 'kts', 'scala', 'c', 'h',
    'cc', 'cpp', 'hpp', 'm', 'mm', 'cs', 'sh', 'bash', 'zsh', 'fish', 'ps1', 'sql', 'proto', 'graphql', 'lua',
    'dart', 'zig', 'ex', 'exs', 'erl', 'hs', 'ml', 'r', 'patch', 'diff', 'excalidraw', 'gradle', 'tf', 'nix',
  ]);

  const SEGMENT = String.raw`[\w.\-@+]+`;
  const LINE = String.raw`(?::\d+(?::\d+)?|#L\d+(?:-L?\d+)?)?`;
  const WHOLE = new RegExp(String.raw`^(?:~\/|\.{1,2}\/|\/)?${SEGMENT}(?:\/${SEGMENT})*${LINE}$`);

  const extOf = (path) => {
    const name = path.slice(path.lastIndexOf('/') + 1);
    const dot = name.lastIndexOf('.');
    return dot > 0 ? name.slice(dot + 1).toLowerCase() : '';
  };

  /** `text` as a file reference — `{path, line}` — or null. `strict`: a
   *  code span or bare word, where a lone name must have a known extension
   *  and anything else a slash and some extension; a markdown link's target
   *  only needs to look like a path. */
  function parse(text, strict = true) {
    const s = String(text || '').trim();
    if (!s || s.length > 400 || /^[a-z][\w+.-]*:\/\//i.test(s) || !WHOLE.test(s)) return null;
    const m = /^(.*?)(?::(\d+)(?::\d+)?|#L(\d+)(?:-L?\d+)?)?$/.exec(s);
    const path = m[1];
    const line = Number(m[2] || m[3]) || 0;
    if (!path || /\/$/.test(path)) return null;
    const ext = extOf(path);
    if (strict) {
      if (!path.includes('/') ? !KNOWN.has(ext) : !ext || /^\d+$/.test(ext)) return null;
    }
    return { path, line };
  }

  /** Where `path` points, made absolute against the pane's worktree (`~`
   *  against the home that worktree is under), `.` and `..` resolved. Null
   *  when there is nothing to resolve it against. */
  function resolve(path, worktree) {
    let abs = path;
    if (path.startsWith('~/')) {
      const home = /^(\/Users\/[^/]+|\/home\/[^/]+)/.exec(worktree || '');
      if (!home) return null;
      abs = home[1] + path.slice(1);
    } else if (!path.startsWith('/')) {
      if (!worktree) return null;
      abs = worktree.replace(/\/+$/, '') + '/' + path;
    }
    const out = [];
    for (const part of abs.split('/')) {
      if (!part || part === '.') continue;
      if (part === '..') { if (!out.length) return null; out.pop(); continue; }
      out.push(part);
    }
    return '/' + out.join('/');
  }

  /** How a file is shown: `image` (with its mime), `markdown`, `html`, `pdf` or `text`. */
  function kindOf(path) {
    const ext = extOf(path);
    if (IMAGE[ext]) return { kind: 'image', mime: IMAGE[ext] };
    if (MARKDOWN.has(ext)) return { kind: 'markdown' };
    if (HTML.has(ext)) return { kind: 'html' };
    if (ext === 'pdf') return { kind: 'pdf', mime: 'application/pdf' };
    return { kind: 'text' };
  }

  const ESC = { '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' };
  const esc = (s) => String(s).replace(/[&<>"']/g, c => ESC[c]);

  /** A text file as numbered lines, `line` marked. */
  function numbered(text, line) {
    const lines = String(text).replace(/\r\n?/g, '\n').replace(/\n$/, '').split('\n');
    return lines.map((l, i) => `<div class="fp-line${i + 1 === line ? ' on' : ''}" data-n="${i + 1}">`
      + `<span>${esc(l) || ' '}</span></div>`).join('');
  }

  // An HTML file is drawn in a frame that can reach nothing: `sandbox=
  // "allow-scripts"` without `allow-same-origin` (an opaque origin — no
  // cookies, storage, popups, navigation of this page, nor a way to its
  // token), and a CSP that allows no network, so what the file holds stays in
  // the frame. A self-contained report renders; one that loads its CSS,
  // scripts or pictures from elsewhere comes out without them. The same
  // confinement as a page card (page-card.js).
  const HTML_CSP = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; "
    + "img-src data: blob:; font-src data:; media-src data: blob:; form-action 'none'; base-uri 'none'";

  /** `text` (an HTML file) as the frame's `srcdoc`: the CSP first, after a
   *  doctype if the file opens with one (before it, the page would lose
   *  standards mode). */
  function htmlSrcdoc(text) {
    const meta = `<meta http-equiv="Content-Security-Policy" content="${HTML_CSP}">`;
    const src = String(text || '');
    const m = /^\uFEFF?\s*<!doctype[^>]*>/i.exec(src);
    return m ? m[0] + meta + src.slice(m[0].length) : meta + src;
  }

  const size = (n) => n < 1024 ? `${n} B` : n < 1 << 20 ? `${(n / 1024).toFixed(1)} KB` : `${(n / 1048576).toFixed(1)} MB`;

  // The most a preview reads: text an editor would open, a photo off a phone.
  const MAX_TEXT = 2 << 20;
  const MAX_BYTES = 12 << 20;

  let sheet = null;
  let objectUrl = null;

  function close() {
    if (!sheet) return;
    sheet.hidden = true;
    sheet.querySelector('.fp-body').innerHTML = '';
    if (objectUrl) { URL.revokeObjectURL(objectUrl); objectUrl = null; }
  }

  function build(doc) {
    const el = doc.createElement('div');
    el.className = 'fp-sheet';
    el.hidden = true;
    el.innerHTML = `<div class="fp-card" role="dialog" aria-modal="true" aria-labelledby="fpName">`
      + `<div class="fp-head"><div class="fp-title"><b id="fpName"></b><span class="fp-path"></span></div>`
      + `<button type="button" class="fp-src" hidden>Source</button>`
      + `<button type="button" class="fp-copy">Copy path</button>`
      + `<button type="button" class="fp-close" aria-label="Close">×</button></div>`
      + `<div class="fp-body"></div></div>`;
    el.addEventListener('click', (ev) => {
      if (ev.target === el || ev.target.closest('.fp-close')) close();
    });
    doc.addEventListener('keydown', (ev) => {
      if (ev.key === 'Escape' && !el.hidden) { ev.preventDefault(); ev.stopPropagation(); close(); }
    }, true);
    doc.body.appendChild(el);
    return el;
  }

  /** Pinch, drag and double-tap zoom for an image, done here rather than by
   *  the browser: its page zoom moves the visual viewport, which the page
   *  follows on every frame (trackViewport), and the two fight — the picture
   *  flickers. The browser's own gestures are off over it (touch-action). */
  function zoomable(box, layer) {
    let s = 1, tx = 0, ty = 0;
    const pts = new Map();
    let start = null;
    // A tap is one finger, down and up within 250 ms without moving; two in
    // 300 ms toggle zoom. A pinch's first finger is no tap.
    let tap = null;
    let lastTap = null;
    const clamp = () => {
      const w = box.clientWidth, h = box.clientHeight;
      s = Math.min(8, Math.max(1, s));
      tx = Math.min(0, Math.max(w - w * s, tx));
      ty = Math.min(0, Math.max(h - h * s, ty));
    };
    const paint = () => { clamp(); layer.style.transform = `translate(${tx}px,${ty}px) scale(${s})`; };
    const local = (e) => { const r = box.getBoundingClientRect(); return { x: e.clientX - r.left, y: e.clientY - r.top }; };
    // Scale to `to` keeping the content under `at` (box coordinates) there.
    const zoomAt = (at, to) => {
      const cx = (at.x - tx) / s, cy = (at.y - ty) / s;
      s = Math.min(8, Math.max(1, to));
      tx = at.x - cx * s; ty = at.y - cy * s;
      paint();
    };
    const begin = () => {
      const [a, b] = [...pts.values()];
      if (b) {
        const mid = { x: (a.x + b.x) / 2, y: (a.y + b.y) / 2 };
        start = { s, d: Math.hypot(a.x - b.x, a.y - b.y) || 1, cx: (mid.x - tx) / s, cy: (mid.y - ty) / s };
      } else if (a) {
        start = { s, p: a, tx, ty };
      } else {
        start = null;
      }
    };
    box.addEventListener('pointerdown', (e) => {
      box.setPointerCapture(e.pointerId);
      pts.set(e.pointerId, local(e));
      begin();
      tap = pts.size === 1 ? { t: Date.now(), p: local(e) } : null;
    });
    box.addEventListener('pointermove', (e) => {
      if (!pts.has(e.pointerId) || !start) return;
      pts.set(e.pointerId, local(e));
      const [a, b] = [...pts.values()];
      if (b && start.d) {
        const mid = { x: (a.x + b.x) / 2, y: (a.y + b.y) / 2 };
        s = Math.min(8, Math.max(1, start.s * Math.hypot(a.x - b.x, a.y - b.y) / start.d));
        tx = mid.x - start.cx * s; ty = mid.y - start.cy * s;
        paint();
      } else if (a && start.p) {
        tx = start.tx + a.x - start.p.x; ty = start.ty + a.y - start.p.y;
        paint();
      }
    });
    const up = (e) => {
      const q = local(e);
      const near = (a) => a && Math.hypot(q.x - a.p.x, q.y - a.p.y) < 12;
      if (e.type === 'pointerup' && pts.size === 1 && near(tap) && Date.now() - tap.t < 250) {
        if (near(lastTap) && Date.now() - lastTap.t < 300) { zoomAt(q, s > 1.05 ? 1 : 2.5); lastTap = null; }
        else lastTap = { t: Date.now(), p: q };
      }
      tap = null;
      pts.delete(e.pointerId);
      begin();
    };
    box.addEventListener('pointerup', up);
    box.addEventListener('pointercancel', up);
    // A trackpad pinch arrives as a ctrl+wheel; a plain wheel pans once zoomed.
    box.addEventListener('wheel', (e) => {
      e.preventDefault();
      if (e.ctrlKey) zoomAt(local(e), s * Math.exp(-e.deltaY / 100));
      else { tx -= e.deltaX; ty -= e.deltaY; paint(); }
    }, { passive: false });
    // Safari's own pinch events, which touch-action alone does not always stop.
    for (const t of ['gesturestart', 'gesturechange']) box.addEventListener(t, (e) => e.preventDefault());
  }

  function bytesOf(b64) {
    const bin = atob(b64);
    const out = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
    return out;
  }

  /** Open the sheet on `ref` (`{path, line}`) for a pane in `worktree`.
   *  `request(method, params, cb)` sends one call; `cb({ok, result, error})`.
   *  `opts.markdown(src)` renders markdown; `opts.copy(text)` copies. */
  function open(ref, worktree, request, opts = {}) {
    const doc = document;
    sheet = sheet || build(doc);
    const abs = resolve(ref.path, worktree);
    const name = ref.path.slice(ref.path.lastIndexOf('/') + 1) + (ref.line ? `:${ref.line}` : '');
    sheet.querySelector('#fpName').textContent = name;
    // Marks around it keep its slashes in place under the rtl ellipsis
    // (the start of a long path is the part to lose, not the file name).
    const pathEl = sheet.querySelector('.fp-path');
    pathEl.textContent = '\u200e' + (abs || ref.path) + '\u200e';
    pathEl.dataset.path = abs || ref.path;
    const body = sheet.querySelector('.fp-body');
    const say = (msg) => { body.innerHTML = `<div class="fp-msg">${esc(msg)}</div>`; };
    sheet.querySelector('.fp-copy').onclick = () => opts.copy && opts.copy(abs || ref.path);
    const srcBtn = sheet.querySelector('.fp-src');
    srcBtn.hidden = true;
    sheet.hidden = false;
    if (!abs) { say('This path is relative and the pane has no worktree to read it from.'); return; }
    say('Loading…');
    const how = kindOf(abs);
    const binary = how.kind === 'image' || how.kind === 'pdf';
    const asked = abs;
    request('fs.read', { path: abs, max_bytes: binary ? MAX_BYTES : MAX_TEXT, base64: binary }, (r) => {
      // Closed, or opened on another file since: this answer is stale.
      if (sheet.hidden || pathEl.dataset.path !== asked) return;
      if (!r || !r.ok) { say((r && r.error && r.error.message) || 'Could not read the file.'); return; }
      const f = r.result || {};
      if (f.kind === 'missing') { say('No such file.'); return; }
      if (f.kind === 'too_large') { say(`Too large to preview (${size(f.size)}).`); return; }
      if (binary && (f.b64 || f.kind === 'text')) {
        const blob = f.b64 ? new Blob([bytesOf(f.b64)], { type: how.mime }) : new Blob([f.text], { type: how.mime });
        if (objectUrl) URL.revokeObjectURL(objectUrl);
        objectUrl = URL.createObjectURL(blob);
        body.innerHTML = how.kind === 'image'
          ? `<div class="fp-image"><div class="fp-zoom"><img alt="${esc(name)}" src="${objectUrl}" draggable="false"></div></div>`
          : `<iframe class="fp-pdf" title="${esc(name)}" src="${objectUrl}"></iframe>`;
        if (how.kind === 'image') zoomable(body.querySelector('.fp-image'), body.querySelector('.fp-zoom'));
        return;
      }
      if (f.kind === 'binary') { say(`Binary file (${size(f.size)}): no preview.`); return; }
      if (how.kind === 'markdown' && opts.markdown && !ref.line) {
        body.innerHTML = `<div class="fp-md md">${opts.markdown(f.text || '')}</div>`;
        return;
      }
      const showCode = () => {
        body.innerHTML = `<div class="fp-code">${numbered(f.text || '', ref.line)}</div>`;
        const on = body.querySelector('.fp-line.on');
        if (on) on.scrollIntoView({ block: 'center' });
      };
      if (how.kind === 'html') {
        // Rendered, with the source a tap away; a reference to a line opens
        // on the source.
        const showPage = () => {
          const frame = doc.createElement('iframe');
          frame.className = 'fp-html';
          frame.title = name;
          frame.setAttribute('sandbox', 'allow-scripts');
          frame.setAttribute('csp', HTML_CSP);   // Chromium enforces it as well
          frame.setAttribute('referrerpolicy', 'no-referrer');
          frame.srcdoc = htmlSrcdoc(f.text);
          body.replaceChildren(frame);
        };
        let source = !!ref.line;
        const show = () => {
          srcBtn.textContent = source ? 'Page' : 'Source';
          if (source) showCode(); else showPage();
        };
        srcBtn.onclick = () => { source = !source; show(); };
        srcBtn.hidden = false;
        show();
        return;
      }
      showCode();
    });
  }

  return { parse, resolve, kindOf, numbered, htmlSrcdoc, HTML_CSP, open, close, isOpen: () => !!sheet && !sheet.hidden };
});
