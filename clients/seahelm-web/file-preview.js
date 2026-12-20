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

  // Small text fits in one response. Chunk larger files so base64 encoding
  // stays below the gateway's per-message limit.
  const INLINE_TEXT = 2 << 20;
  const MAX_BYTES = 100 << 20;
  const BINARY_CHUNK = 8 << 20;

  let sheet = null;
  let objectUrl = null;
  let openGeneration = 0;

  function close() {
    if (!sheet) return;
    openGeneration++;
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

  /** Open the sheet on `ref` (`{path, line}`) for a pane in `worktree`.
   *  `request(method, params, cb)` sends one call; `cb({ok, result, error})`.
   *  `opts.markdown(src)` renders markdown; `opts.copy(text)` copies. */
  function open(ref, worktree, request, opts = {}) {
    const doc = document;
    sheet = sheet || build(doc);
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
    const say = (msg) => { body.innerHTML = `<div class="fp-msg">${esc(msg)}</div>`; };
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
        body.innerHTML = `<iframe class="fp-pdf" title="${esc(name)}" src="${objectUrl}"></iframe>`;
      }
    };
    const readChunks = () => {
      const parts = [];
      const decoder = isBinary ? null : new TextDecoder('utf-8', { fatal: true });
      const readPart = (offset, total) => {
        if (!current()) return;
        if (total != null) say(`Loading… ${size(offset)} / ${size(total)}`);
        request('fs.preview.read', {
          path: abs, max_bytes: MAX_BYTES, base64: true,
          offset, chunk_bytes: BINARY_CHUNK,
        }, (r) => {
          if (!current()) return;
          if (!r || !r.ok) { say((r && r.error && r.error.message) || 'Could not read the file.'); return; }
          const f = r.result || {};
          if (f.kind === 'missing') { say('No such file.'); return; }
          if (f.kind === 'too_large') { say(`Too large to preview (${size(f.size)}).`); return; }
          if (f.kind !== 'binary' || typeof f.b64 !== 'string') { say('Could not read the file.'); return; }
          if (total != null && f.size !== total) { say('File changed while previewing.'); return; }
          if (f.size > MAX_BYTES) { say(`Too large to preview (${size(f.size)}).`); return; }
          if (offset > f.size) { say('File changed while previewing.'); return; }
          const chunk = bytesOf(f.b64);
          const expected = Math.min(BINARY_CHUNK, f.size - offset);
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
    request('fs.preview.read', { path: abs, max_bytes: INLINE_TEXT, base64: false }, (r) => {
      // Closed, or opened on another file since: this answer is stale.
      if (!current()) return;
      if (!r || !r.ok) { say((r && r.error && r.error.message) || 'Could not read the file.'); return; }
      const f = r.result || {};
      if (f.kind === 'missing') { say('No such file.'); return; }
      if (f.kind === 'too_large' && f.size <= MAX_BYTES) return readChunks();
      if (f.kind === 'too_large') { say(`Too large to preview (${size(f.size)}).`); return; }
      if (f.kind === 'binary') { say(`Binary file (${size(f.size)}): no preview.`); return; }
      renderText(f.text || '');
    });
  }

  return { parse, resolve, kindOf, tablePage, numbered, htmlSrcdoc, HTML_CSP, open, close, isOpen: () => !!sheet && !sheet.hidden };
});
