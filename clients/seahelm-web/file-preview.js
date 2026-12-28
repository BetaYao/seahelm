// File preview for the timeline: a path an agent names — `src/a.rs:12`,
// [notes](docs/plan.md), /Users/me/repo/shot.png — opens in place, read
// through seahelm-core's user-facing, read-only `fs.preview.read`, instead of
// being text to copy into a terminal.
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
  const VIDEO = { mp4: 'video/mp4' };
  const MARKDOWN = new Set(['md', 'markdown', 'mdx']);
  const HTML = new Set(['html', 'htm']);
  // What a path in a code span (or a lone file name) needs to end in to count
  // as a file: `Cargo.toml` is one, `self.view` and `v1.2` are not.
  const KNOWN = new Set([
    ...Object.keys(IMAGE), ...Object.keys(VIDEO), ...MARKDOWN, 'pdf', 'txt', 'log', 'csv', 'tsv', 'json', 'jsonl', 'yml', 'yaml', 'toml',
    'ini', 'conf', 'cfg', 'env', 'lock', 'xml', 'plist', 'html', 'htm', 'css', 'scss', 'js', 'mjs', 'cjs', 'ts',
    'tsx', 'jsx', 'vue', 'svelte', 'rs', 'swift', 'go', 'py', 'rb', 'php', 'java', 'kt', 'kts', 'scala', 'c', 'h',
    'cc', 'cpp', 'hpp', 'm', 'mm', 'cs', 'sh', 'bash', 'zsh', 'fish', 'ps1', 'sql', 'proto', 'graphql', 'lua',
    'dart', 'zig', 'ex', 'exs', 'erl', 'hs', 'ml', 'r', 'patch', 'diff', 'excalidraw', 'gradle', 'tf', 'nix',
  ]);

  const SEGMENT = String.raw`[\p{L}\p{M}\p{N}_.@+()（）\-][\p{L}\p{M}\p{N}_.@+()（） \-]*`;
  const LINE = String.raw`(?::\d+(?::\d+)?|#L\d+(?:-L?\d+)?)?`;
  const WHOLE = new RegExp(String.raw`^(?:~\/|\.{1,2}\/|\/)?${SEGMENT}(?:\/${SEGMENT})*${LINE}$`, 'u');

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
    let s = String(text || '').trim();
    // Accept local file URLs from agent Markdown without navigating to them.
    if (/^file:\/\//i.test(s)) {
      const local = /^file:\/\/(?:localhost)?(\/(?!\/)[^?#\\]+)(#L\d+(?:-L?\d+)?)?$/i.exec(s);
      if (!local) return null;
      s = local[1] + (local[2] || '');
    }
    if (s.includes('%')) {
      try {
        s = decodeURIComponent(s);
      } catch {
        return null;
      }
    }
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

  /** How a file is shown: `table`, `image`, `video`, `markdown`, `html`, `pdf` or `text`. */
  function kindOf(path) {
    const ext = extOf(path);
    if (ext === 'csv' || ext === 'tsv') return { kind: 'table', delimiter: ext === 'csv' ? ',' : '\t' };
    if (IMAGE[ext]) return { kind: 'image', mime: IMAGE[ext] };
    if (VIDEO[ext]) return { kind: 'video', mime: VIDEO[ext] };
    if (MARKDOWN.has(ext)) return { kind: 'markdown' };
    if (HTML.has(ext)) return { kind: 'html' };
    if (ext === 'pdf') return { kind: 'pdf', mime: 'application/pdf' };
    return { kind: 'text' };
  }

  const ESC = { '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' };
  const esc = (s) => String(s).replace(/[&<>"']/g, c => ESC[c]);

  // Read one page at a time. Offsets always land outside quoted fields.
  function tablePage(text, delimiter, start = 0, limit = 100) {
    const rows = [];
    let i = start || (text.startsWith('\uFEFF') ? 1 : 0);
    let cells = 0;
    while (i < text.length && rows.length < limit && cells < 10000) {
      const row = [];
      while (true) {
        if (row.length >= 1000) throw new Error('More than 1,000 columns. Use Source to view this file.');
        const quoted = text[i] === '"';
        if (quoted) i++;
        const begin = i;
        if (quoted) {
          while (true) {
            i = text.indexOf('"', i);
            if (i < 0) throw new Error('Unclosed quoted field. Use Source to inspect the file.');
            if (text[i + 1] !== '"') break;
            i += 2;
          }
          row.push(text.slice(begin, i).replace(/""/g, '"'));
          i++;
          while (text[i] === ' ') i++;
        } else {
          while (i < text.length && text[i] !== delimiter && text[i] !== '\r' && text[i] !== '\n') i++;
          row.push(text.slice(begin, i));
        }
        if (text[i] !== delimiter) break;
        i++;
      }
      if (text[i] === '\r') {
        i++;
        if (text[i] === '\n') i++;
      } else if (text[i] === '\n') i++;
      else if (i < text.length) throw new Error('Unexpected text after a quoted field. Check Source.');
      rows.push(row);
      cells += row.length;
    }
    return { rows, next: i };
  }

  function tableView(body, text, delimiter) {
    const header = tablePage(text, delimiter, 0, 1);
    const pages = [{ offset: header.next, first: 1 }];
    return function draw() {
      const { offset, first } = pages[pages.length - 1];
      const { rows, next } = tablePage(text, delimiter, offset);
      const headings = header.rows[0] || [];
      const width = Math.max(headings.length, ...rows.map(row => row.length));
      const last = first + rows.length - 1;
      const more = next < text.length;
      const range = rows.length ? (first === 1 && !more ? last : first + '–' + last) : 0;
      const cells = (row, tag) => Array.from({ length: width }, (_, i) =>
        '<' + tag + '>' + esc(row[i] ?? '') + '</' + tag + '>').join('');
      body.innerHTML = '<div class="fp-grid"><div class="fp-tools">'
        + '<span>Rows ' + range + ' · Columns ' + width + '</span>'
        + (pages.length > 1 || more
          ? '<button ' + (pages.length === 1 ? 'disabled' : '') + '>Previous</button>'
            + '<button ' + (more ? '' : 'disabled') + '>Next</button>' : '')
        + '</div><div class="fp-scroll"><table><thead><tr><th>#</th>' + cells(headings, 'th')
        + '</tr></thead><tbody>' + rows.map((row, n) =>
          '<tr><th scope="row">' + (first + n) + '</th>' + cells(row, 'td') + '</tr>').join('')
        + '</tbody></table></div></div>';
      const [prev, forward] = body.querySelectorAll('.fp-tools button');
      if (prev) prev.onclick = () => { pages.pop(); draw(); };
      if (forward) forward.onclick = () => {
        pages.push({ offset: next, first: last + 1 });
        try { draw(); } catch (error) { pages.pop(); body.querySelector('.fp-tools span').textContent = error.message; }
      };
    };
  }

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

  // Small text fits in one response. Stream larger text and all binary media
  // in 256 KiB pieces (~350 KB base64 JSON per frame) so frames stay well
  // below 1 MiB tunnel/proxy caps, progress updates continuously, and
  // WebSocket heartbeats never starve behind multi-megabyte frames.
  const INLINE_TEXT = 256 << 10;
  const MAX_BYTES = 100 << 20;
  const BINARY_CHUNK = 256 << 10;
  const RETRY_DELAYS_MS = [400, 900, 1800, 3200];

  function isLinkLostError(r) {
    if (!r || r.ok) return false;
    const e = r.error || {};
    return e.code === 'link-lost' || /connection lost|not connected/i.test(String(e.message || ''));
  }

  /** Call `request(method, params, cb)` and retry transient link drops while
   *  the reconnector restores the socket. Returns a cancel function. */
  function requestWithRetry(request, method, params, hooks, cb) {
    const delays = (hooks && hooks.retryDelays) || RETRY_DELAYS_MS;
    const isAlive = (hooks && hooks.current) || (() => true);
    let attempt = 0;
    let timer = 0;
    let cancelled = false;
    const send = () => {
      if (cancelled || !isAlive()) return;
      request(method, params, (r) => {
        if (cancelled || !isAlive()) return;
        if (isLinkLostError(r) && attempt < delays.length) {
          const wait = delays[attempt++];
          if (hooks && hooks.onRetry) hooks.onRetry(attempt);
          timer = setTimeout(send, wait);
          return;
        }
        cb(r);
      });
    };
    send();
    return () => { cancelled = true; clearTimeout(timer); };
  }

  let sheet = null;
  let objectUrl = null;
  let cleanupView = null;
  let openGeneration = 0;

  function teardownView() {
    if (!cleanupView) return;
    const fn = cleanupView;
    cleanupView = null;
    try { fn(); } catch {}
  }

  function close() {
    if (!sheet) return;
    openGeneration++;
    teardownView();
    sheet.hidden = true;
    sheet.querySelector('.fp-src').onclick = null;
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

  function concatBytes(parts) {
    if (parts.length === 1) return parts[0].slice();
    let total = 0;
    for (const p of parts) total += p.byteLength;
    const out = new Uint8Array(total);
    let off = 0;
    for (const p of parts) { out.set(p, off); off += p.byteLength; }
    return out;
  }

  // WebKit (iOS/iPadOS, WKWebView, and blob frames in Safari) renders only the
  // first page of a PDF inside an <iframe>, and Android WebViews render none.
  // PDF.js draws every page onto canvases in the scroll view instead, loaded
  // only when a PDF is first opened and keeping a bounded window of canvases
  // alive so long documents stay within mobile WebKit's canvas memory ceiling.
  const PDF_ZOOM_STEPS = [0.5, 0.75, 1, 1.25, 1.5, 2, 2.5, 3];
  const PDF_MAX_WIDTH = 860;
  const PDF_MAX_CANVAS_PIXELS = 12_500_000;
  const PDF_MAX_LIVE_CANVASES = 12;
  const PDF_RENDER_CONCURRENCY = 2;

  let pdfjsReady = null;
  function loadPdfjs(doc, opts = {}) {
    if (opts.pdfjs) return Promise.resolve(opts.pdfjs);
    if (pdfjsReady) return pdfjsReady;
    const base = (doc && doc.baseURI) || (typeof location !== 'undefined' ? location.href : 'http://localhost/');
    const modUrl = new URL(opts.pdfjsUrl || './vendor/pdfjs/pdf.min.mjs', base).href;
    const workerUrl = new URL(opts.pdfjsWorkerUrl || './vendor/pdfjs/pdf.worker.min.mjs', base).href;
    pdfjsReady = import(modUrl).then((mod) => {
      if (mod.GlobalWorkerOptions) mod.GlobalWorkerOptions.workerSrc = workerUrl;
      return mod;
    }).catch((err) => {
      pdfjsReady = null;
      throw err;
    });
    return pdfjsReady;
  }

  function pdfView(doc, body, parts, info = {}, opts = {}) {
    const isCurrent = info.current || (() => true);
    const fileName = info.fileName || info.name || 'document.pdf';
    const dlHref = info.objectUrl || '';
    let disposed = false;
    let loadingTask = null;
    let pdf = null;
    let io = null;
    let ro = null;
    let zoomTimer = 0;
    const tasks = new Map();
    const rendered = new Map();

    const releaseCanvas = (c) => {
      if (!c) return;
      c.width = 0;
      c.height = 0;
      if (c.parentNode) c.parentNode.removeChild(c);
    };

    function destroy() {
      if (disposed) return;
      disposed = true;
      clearTimeout(zoomTimer);
      if (io) { io.disconnect(); io = null; }
      if (ro) { ro.disconnect(); ro = null; }
      for (const entry of tasks.values()) {
        try { entry.task.cancel(); } catch {}
        releaseCanvas(entry.canvas);
      }
      tasks.clear();
      for (const entry of rendered.values()) releaseCanvas(entry.canvas);
      rendered.clear();
      if (pdf) { const p = pdf; pdf = null; loadingTask = null; try { p.destroy(); } catch {} }
      else if (loadingTask) { const t = loadingTask; loadingTask = null; try { t.destroy(); } catch {} }
    }

    const promise = (async () => {
      let pdfjs;
      try {
        pdfjs = await loadPdfjs(doc, opts);
      } catch {
        if (disposed || !isCurrent()) return;
        if (dlHref) body.innerHTML = `<iframe class="fp-pdf" title="${esc(info.name || fileName)}" src="${dlHref}"></iframe>`;
        else body.innerHTML = `<div class="fp-msg">Could not load PDF viewer.</div>`;
        return;
      }
      if (disposed || !isCurrent()) return;

      const base = (doc && doc.baseURI) || (typeof location !== 'undefined' ? location.href : 'http://localhost/');
      const cMapUrl = opts.cMapUrl || new URL('./vendor/pdfjs/cmaps/', base).href;
      const standardFontDataUrl = opts.standardFontDataUrl || new URL('./vendor/pdfjs/standard_fonts/', base).href;
      try {
        loadingTask = pdfjs.getDocument({
          data: concatBytes(parts),
          cMapUrl,
          cMapPacked: true,
          standardFontDataUrl,
          isEvalSupported: false,
        });
        pdf = await loadingTask.promise;
      } catch (err) {
        if (disposed || !isCurrent()) return;
        const msg = err && err.name === 'PasswordException'
          ? 'This PDF is password-protected.'
          : 'Could not render this PDF.';
        const dl = dlHref ? ` <a class="fp-dl" href="${dlHref}" download="${esc(fileName)}">Download</a>` : '';
        body.innerHTML = `<div class="fp-msg">${esc(msg)}${dl}</div>`;
        return;
      }
      if (disposed || !isCurrent()) { destroy(); return; }

      const numPages = pdf.numPages || 0;
      if (numPages < 1) {
        body.innerHTML = `<div class="fp-msg">Empty PDF.</div>`;
        return;
      }

      let firstPage;
      try {
        firstPage = await pdf.getPage(1);
      } catch {
        if (!disposed && isCurrent()) body.innerHTML = `<div class="fp-msg">Could not read PDF pages.</div>`;
        return;
      }
      if (disposed || !isCurrent()) { destroy(); return; }

      const vp1 = firstPage.getViewport({ scale: 1 });
      const defaultSize = { w: Math.max(1, vp1.width), h: Math.max(1, vp1.height) };
      const pageSizes = Array.from({ length: numPages + 1 }, () => ({ w: defaultSize.w, h: defaultSize.h }));

      const dlBtn = dlHref ? `<a class="fp-dl" href="${dlHref}" download="${esc(fileName)}">Download</a>` : '';
      body.innerHTML = `<div class="fp-pdf-view">`
        + `<div class="fp-tools">`
        + `<span class="fp-pdf-status"></span>`
        + `<button type="button" data-zoom="out" aria-label="Zoom out">−</button>`
        + `<button type="button" data-zoom="fit" class="fp-pdf-zoom">100%</button>`
        + `<button type="button" data-zoom="in" aria-label="Zoom in">+</button>`
        + dlBtn
        + `</div>`
        + `<div class="fp-scroll fp-pdf-scroll"><div class="fp-pdf-pages"></div></div>`
        + `</div>`;

      const statusEl = body.querySelector('.fp-pdf-status');
      const zoomOutBtn = body.querySelector('[data-zoom="out"]');
      const zoomFitBtn = body.querySelector('[data-zoom="fit"]');
      const zoomInBtn = body.querySelector('[data-zoom="in"]');
      const scrollEl = body.querySelector('.fp-pdf-scroll');
      const pagesEl = body.querySelector('.fp-pdf-pages');

      const pageEls = [null];
      const frag = doc.createDocumentFragment();
      for (let n = 1; n <= numPages; n++) {
        const el = doc.createElement('div');
        el.className = 'fp-pdf-page';
        el.dataset.page = String(n);
        frag.appendChild(el);
        pageEls.push(el);
      }
      pagesEl.appendChild(frag);

      let zoom = 1;
      let currentPage = Math.min(numPages, Math.max(1, Number(info.initialPage) || 1));
      const measureBaseWidth = () => {
        const avail = (scrollEl.clientWidth || 640) - 24;
        return Math.min(PDF_MAX_WIDTH, Math.max(200, avail));
      };
      let baseWidth = measureBaseWidth();
      const targetWidth = () => Math.max(120, Math.round(baseWidth * zoom));

      const sizePageEl = (n) => {
        const sz = pageSizes[n];
        const w = targetWidth();
        const h = Math.max(1, Math.round(w * (sz.h / sz.w)));
        const el = pageEls[n];
        el.style.width = `${w}px`;
        el.style.height = `${h}px`;
        return { w, h };
      };

      const updateToolbar = () => {
        statusEl.textContent = `Page ${currentPage} / ${numPages}`;
        zoomFitBtn.textContent = `${Math.round(zoom * 100)}%`;
        zoomOutBtn.disabled = zoom <= PDF_ZOOM_STEPS[0] + 0.001;
        zoomInBtn.disabled = zoom >= PDF_ZOOM_STEPS[PDF_ZOOM_STEPS.length - 1] - 0.001;
      };

      const visible = new Set();
      const seedVisibleAround = (center) => {
        for (let n = Math.max(1, center - 1); n <= Math.min(numPages, center + 2); n++) visible.add(n);
      };

      const updateCurrentPage = () => {
        const probe = scrollEl.scrollTop + Math.max(40, (scrollEl.clientHeight || 400) * 0.35);
        let best = 1;
        for (let n = 1; n <= numPages; n++) {
          if (pageEls[n].offsetTop <= probe) best = n;
          else break;
        }
        if (best !== currentPage) {
          currentPage = best;
          statusEl.textContent = `Page ${currentPage} / ${numPages}`;
        }
      };

      const syncVisibleWithoutIO = () => {
        if (io) return;
        visible.clear();
        const viewH = scrollEl.clientHeight || 600;
        const top = scrollEl.scrollTop - viewH * 1.5;
        const bottom = scrollEl.scrollTop + viewH * 2.5;
        for (let n = 1; n <= numPages; n++) {
          const el = pageEls[n];
          const y0 = el.offsetTop;
          const y1 = y0 + (el.offsetHeight || parseFloat(el.style.height) || 0);
          if (y1 >= top && y0 <= bottom) visible.add(n);
        }
        if (!visible.size) seedVisibleAround(currentPage);
      };

      const evictFarCanvases = () => {
        const maxLive = opts.maxLiveCanvases || PDF_MAX_LIVE_CANVASES;
        while (rendered.size > maxLive) {
          let victim = 0, bestDist = -1;
          for (const n of rendered.keys()) {
            if (visible.has(n)) continue;
            const dist = Math.abs(n - currentPage);
            if (dist > bestDist) { bestDist = dist; victim = n; }
          }
          if (!victim) break;
          releaseCanvas(rendered.get(victim).canvas);
          rendered.delete(victim);
        }
      };

      const startRender = (n, wantW) => {
        const canvas = doc.createElement('canvas');
        canvas.className = 'fp-pdf-canvas';
        let cancelled = false;
        const holder = {
          cssW: wantW,
          canvas,
          innerTask: null,
          task: { cancel() { cancelled = true; if (holder.innerTask) holder.innerTask.cancel(); } },
        };
        tasks.set(n, holder);
        (n === 1 ? Promise.resolve(firstPage) : pdf.getPage(n)).then((page) => {
          if (disposed || cancelled || tasks.get(n) !== holder || !isCurrent()) {
            releaseCanvas(canvas);
            if (tasks.get(n) === holder) tasks.delete(n);
            return;
          }
          const vp = page.getViewport({ scale: 1 });
          const w0 = Math.max(1, vp.width), h0 = Math.max(1, vp.height);
          if (w0 !== pageSizes[n].w || h0 !== pageSizes[n].h) {
            pageSizes[n] = { w: w0, h: h0 };
            sizePageEl(n);
          }
          const cssH = Math.max(1, Math.round(wantW * (h0 / w0)));
          const view = doc.defaultView || (typeof window !== 'undefined' ? window : null);
          let dpr = Math.min((view && view.devicePixelRatio) || 1, 3);
          const maxDpr = Math.sqrt(PDF_MAX_CANVAS_PIXELS / Math.max(1, wantW * cssH));
          if (dpr > maxDpr) dpr = maxDpr;
          const rvp = page.getViewport({ scale: (wantW / w0) * dpr });
          canvas.width = Math.max(1, Math.floor(rvp.width));
          canvas.height = Math.max(1, Math.floor(rvp.height));
          const ctx = canvas.getContext('2d', { alpha: false });
          if (!ctx) throw new Error('2d context unavailable');
          ctx.fillStyle = '#ffffff';
          ctx.fillRect(0, 0, canvas.width, canvas.height);
          const rt = page.render({ canvasContext: ctx, viewport: rvp });
          holder.innerTask = rt;
          return rt.promise;
        }).then(() => {
          if (disposed || cancelled || tasks.get(n) !== holder || !isCurrent()) {
            releaseCanvas(canvas);
            if (tasks.get(n) === holder) tasks.delete(n);
            return;
          }
          tasks.delete(n);
          const prev = rendered.get(n);
          if (prev) releaseCanvas(prev.canvas);
          pageEls[n].appendChild(canvas);
          rendered.set(n, { canvas, cssW: wantW });
          evictFarCanvases();
          pump();
        }).catch(() => {
          releaseCanvas(canvas);
          if (tasks.get(n) === holder) {
            tasks.delete(n);
            pump();
          }
        });
      };

      function pump() {
        if (disposed || !isCurrent()) return;
        const wantW = targetWidth();
        for (const [n, entry] of tasks) {
          if (!visible.has(n) || entry.cssW !== wantW) {
            try { entry.task.cancel(); } catch {}
            releaseCanvas(entry.canvas);
            tasks.delete(n);
          }
        }
        if (tasks.size >= PDF_RENDER_CONCURRENCY) return;
        const candidates = [];
        for (const n of visible) {
          if (tasks.has(n)) continue;
          const done = rendered.get(n);
          if (done && done.cssW === wantW) continue;
          candidates.push(n);
        }
        candidates.sort((a, b) => Math.abs(a - currentPage) - Math.abs(b - currentPage) || a - b);
        while (tasks.size < PDF_RENDER_CONCURRENCY && candidates.length) {
          startRender(candidates.shift(), wantW);
        }
      }

      const applyLayout = (debounceRender = false) => {
        const oldH = scrollEl.scrollHeight || 1;
        const ratio = scrollEl.scrollTop / oldH;
        for (let n = 1; n <= numPages; n++) sizePageEl(n);
        if (oldH > 1 && scrollEl.scrollTop > 0) {
          scrollEl.scrollTop = Math.round(ratio * scrollEl.scrollHeight);
        }
        updateToolbar();
        clearTimeout(zoomTimer);
        if (debounceRender) {
          zoomTimer = setTimeout(() => { syncVisibleWithoutIO(); pump(); }, 120);
        } else {
          syncVisibleWithoutIO();
          pump();
        }
      };

      for (let n = 1; n <= numPages; n++) sizePageEl(n);
      if (currentPage > 1 && pageEls[currentPage]) {
        if (typeof pageEls[currentPage].scrollIntoView === 'function') {
          pageEls[currentPage].scrollIntoView({ block: 'start' });
        } else {
          scrollEl.scrollTop = pageEls[currentPage].offsetTop;
        }
      }
      updateToolbar();
      seedVisibleAround(currentPage);

      const IO = (doc.defaultView && doc.defaultView.IntersectionObserver)
        || (typeof IntersectionObserver === 'function' ? IntersectionObserver : null);
      if (IO) {
        io = new IO((entries) => {
          if (disposed) return;
          for (const e of entries) {
            const n = Number(e.target.dataset.page);
            if (!n) continue;
            if (e.isIntersecting) visible.add(n);
            else visible.delete(n);
          }
          pump();
        }, { root: scrollEl, rootMargin: '150% 0px' });
        for (let n = 1; n <= numPages; n++) io.observe(pageEls[n]);
      } else {
        syncVisibleWithoutIO();
      }
      pump();

      scrollEl.addEventListener('scroll', () => {
        if (disposed) return;
        updateCurrentPage();
        if (!io) { syncVisibleWithoutIO(); pump(); }
      }, { passive: true });

      const setZoom = (next, debounce = false) => {
        const clamped = Math.min(PDF_ZOOM_STEPS[PDF_ZOOM_STEPS.length - 1], Math.max(PDF_ZOOM_STEPS[0], next));
        if (Math.abs(clamped - zoom) < 0.005) return;
        zoom = clamped;
        applyLayout(debounce);
      };
      zoomOutBtn.onclick = () => {
        for (let i = PDF_ZOOM_STEPS.length - 1; i >= 0; i--) {
          if (PDF_ZOOM_STEPS[i] < zoom - 0.01) return setZoom(PDF_ZOOM_STEPS[i]);
        }
      };
      zoomInBtn.onclick = () => {
        for (const s of PDF_ZOOM_STEPS) {
          if (s > zoom + 0.01) return setZoom(s);
        }
      };
      zoomFitBtn.onclick = () => {
        baseWidth = measureBaseWidth();
        if (Math.abs(zoom - 1) < 0.005) applyLayout(false);
        else setZoom(1);
      };
      scrollEl.addEventListener('wheel', (e) => {
        if (!e.ctrlKey) return;
        e.preventDefault();
        setZoom(zoom * Math.exp(-e.deltaY / 120), true);
      }, { passive: false });

      const RO = (doc.defaultView && doc.defaultView.ResizeObserver)
        || (typeof ResizeObserver === 'function' ? ResizeObserver : null);
      if (RO) {
        ro = new RO(() => {
          if (disposed) return;
          const nextBase = measureBaseWidth();
          if (Math.abs(nextBase - baseWidth) > 2) {
            baseWidth = nextBase;
            applyLayout(true);
          }
        });
        ro.observe(scrollEl);
      }
    })();

    return { promise, destroy };
  }

  /** Open the sheet on `ref` (`{path, line}`) for a pane in `worktree`.
   *  `request(method, params, cb)` sends one call; `cb({ok, result, error})`.
   *  `opts.markdown(src)` renders markdown; `opts.copy(text)` copies. */
  function open(ref, worktree, request, opts = {}) {
    const doc = document;
    sheet = sheet || build(doc);
    teardownView();
    const generation = ++openGeneration;
    const abs = resolve(ref.path, worktree);
    const name = ref.path.slice(ref.path.lastIndexOf('/') + 1) + (ref.line ? `:${ref.line}` : '');
    sheet.querySelector('#fpName').textContent = name;
    // Marks around it keep its slashes in place under the rtl ellipsis
    // (the start of a long path is the part to lose, not the file name).
    const pathEl = sheet.querySelector('.fp-path');
    pathEl.textContent = '\u200e' + (abs || ref.path) + '\u200e';
    pathEl.dataset.path = abs || ref.path;
    const body = sheet.querySelector('.fp-body');
    const say = (msg, retryFn) => {
      if (!retryFn) {
        body.innerHTML = `<div class="fp-msg">${esc(msg)}</div>`;
        return;
      }
      body.innerHTML = `<div class="fp-msg"><span>${esc(msg)}</span> <button type="button" class="fp-retry">Retry</button></div>`;
      const btn = body.querySelector('.fp-retry');
      if (btn) btn.onclick = () => { if (current()) retryFn(); };
    };
    sheet.querySelector('.fp-copy').onclick = () => opts.copy && opts.copy(abs || ref.path);
    const srcBtn = sheet.querySelector('.fp-src');
    srcBtn.onclick = null;
    srcBtn.hidden = true;
    sheet.hidden = false;
    if (!abs) { say('This path is relative and the pane has no worktree to read it from.'); return; }
    say('Loading…');
    const how = kindOf(abs);
    const asked = abs;
    const current = () => generation === openGeneration && !sheet.hidden && pathEl.dataset.path === asked;
    const isBinary = how.kind === 'image' || how.kind === 'pdf' || how.kind === 'video';
    const renderBinary = (parts) => {
      const blob = new Blob(parts, { type: how.mime });
      if (objectUrl) URL.revokeObjectURL(objectUrl);
      objectUrl = URL.createObjectURL(blob);
      if (how.kind === 'image') {
        body.innerHTML = `<div class="fp-image"><div class="fp-zoom"><img alt="${esc(name)}" src="${objectUrl}" draggable="false"></div></div>`;
        zoomable(body.querySelector('.fp-image'), body.querySelector('.fp-zoom'));
      } else if (how.kind === 'video') {
        body.innerHTML = `<video class="fp-video" controls playsinline preload="metadata" src="${objectUrl}"></video>`;
      } else {
        const fileName = abs.slice(abs.lastIndexOf('/') + 1);
        const handle = pdfView(doc, body, parts, {
          name, fileName, objectUrl, initialPage: ref.line, current,
        }, opts);
        cleanupView = handle.destroy;
      }
    };
    let cancelRead = null;
    cleanupView = () => { if (cancelRead) { cancelRead(); cancelRead = null; } };

    const failRead = (r, retryFn) => {
      const msg = (r && r.error && r.error.message) || 'Could not read the file.';
      say(msg, isLinkLostError(r) ? retryFn : null);
    };

    const readChunks = () => {
      const parts = [];
      const decoder = isBinary ? null : new TextDecoder('utf-8', { fatal: true });
      const chunkBytes = opts.chunkBytes || BINARY_CHUNK;
      const readPart = (offset, total) => {
        if (!current()) return;
        if (total != null) say(`Loading… ${size(offset)} / ${size(total)}`);
        else if (offset === 0) say('Loading…');
        cancelRead = requestWithRetry(request, 'fs.preview.read', {
          path: abs, max_bytes: MAX_BYTES, base64: true,
          offset, chunk_bytes: chunkBytes,
        }, {
          current,
          retryDelays: opts.retryDelays,
          onRetry: () => say(total != null ? `Reconnecting… ${size(offset)} / ${size(total)}` : 'Reconnecting…'),
        }, (r) => {
          cancelRead = null;
          if (!current()) return;
          if (!r || !r.ok) { failRead(r, () => readPart(offset, total)); return; }
          const f = r.result || {};
          if (f.kind === 'missing') { say('No such file.'); return; }
          if (f.kind === 'too_large') { say(`Too large to preview (${size(f.size)}).`); return; }
          if (f.kind !== 'binary' || typeof f.b64 !== 'string') { say('Could not read the file.'); return; }
          if (total != null && f.size !== total) { say('File changed while previewing.'); return; }
          if (f.size > MAX_BYTES) { say(`Too large to preview (${size(f.size)}).`); return; }
          if (offset > f.size) { say('File changed while previewing.'); return; }
          const chunk = bytesOf(f.b64);
          const expected = Math.min(chunkBytes, f.size - offset);
          if (chunk.length !== expected) { say('File changed while previewing.'); return; }
          const next = offset + chunk.length;
          if (decoder) {
            try {
              if (chunk.includes(0)) throw new Error('Binary data');
              parts.push(decoder.decode(chunk, { stream: next < f.size }));
            } catch {
              say(`Binary file (${size(f.size)}): no preview.`);
              return;
            }
          } else {
            parts.push(chunk);
          }
          if (next < f.size) readPart(next, f.size);
          else if (decoder) renderText(parts.join(''));
          else renderBinary(parts);
        });
      };
      readPart(0, null);
    };

    const renderText = (text) => {
      if (how.kind === 'markdown' && opts.markdown && !ref.line) {
        body.innerHTML = `<div class="fp-md md">${opts.markdown(text)}</div>`;
        return;
      }
      const showCode = () => {
        body.innerHTML = `<div class="fp-code">${numbered(text, ref.line)}</div>`;
        const on = body.querySelector('.fp-line.on');
        if (on) on.scrollIntoView({ block: 'center' });
      };
      if (how.kind === 'html' || how.kind === 'table') {
        let drawTable;
        const table = how.kind === 'table';
        // Rendered, with the source a tap away; a reference to a line opens
        // on the source.
        const showPage = () => {
          const frame = doc.createElement('iframe');
          frame.className = 'fp-html';
          frame.title = name;
          frame.setAttribute('sandbox', 'allow-scripts');
          frame.setAttribute('csp', HTML_CSP);   // Chromium enforces it as well
          frame.setAttribute('referrerpolicy', 'no-referrer');
          frame.srcdoc = htmlSrcdoc(text);
          body.replaceChildren(frame);
        };
        let source = !!ref.line;
        const show = () => {
          srcBtn.textContent = source ? (table ? 'Table' : 'Page') : 'Source';
          if (source) return showCode();
          if (!table) return showPage();
          try {
            drawTable ||= tableView(body, text, how.delimiter);
            drawTable();
          } catch (error) { say(error.message); }
        };
        srcBtn.onclick = () => { source = !source; show(); };
        srcBtn.hidden = false;
        show();
        return;
      }
      showCode();
    };

    if (isBinary) return readChunks();
    const readInline = () => {
      say('Loading…');
      cancelRead = requestWithRetry(request, 'fs.preview.read', {
        path: abs, max_bytes: INLINE_TEXT, base64: false,
      }, {
        current,
        retryDelays: opts.retryDelays,
        onRetry: () => say('Reconnecting…'),
      }, (r) => {
        cancelRead = null;
        // Closed, or opened on another file since: this answer is stale.
        if (!current()) return;
        if (!r || !r.ok) { failRead(r, readInline); return; }
        const f = r.result || {};
        if (f.kind === 'missing') { say('No such file.'); return; }
        if (f.kind === 'too_large' && f.size <= MAX_BYTES) return readChunks();
        if (f.kind === 'too_large') { say(`Too large to preview (${size(f.size)}).`); return; }
        if (f.kind === 'binary') { say(`Binary file (${size(f.size)}): no preview.`); return; }
        renderText(f.text || '');
      });
    };
    readInline();
  }

  return {
    parse, resolve, kindOf, tablePage, numbered, htmlSrcdoc, HTML_CSP,
    INLINE_TEXT, BINARY_CHUNK, requestWithRetry, pdfView, open, close,
    isOpen: () => !!sheet && !sheet.hidden,
  };
});
