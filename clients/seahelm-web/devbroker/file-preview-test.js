// file-preview-test.js — what a file reference in the timeline says, where it
// points and how it is shown.
//
// Run:  node devbroker/file-preview-test.js
'use strict';

const path = require('path');
const { pathToFileURL } = require('url');
const {
  parse, resolve, kindOf, tablePage, numbered, htmlSrcdoc, HTML_CSP,
  INLINE_TEXT, BINARY_CHUNK, requestWithRetry, pdfView,
} = require('../file-preview.js');

let pass = 0, fail = 0;
const check = (name, got, want) => {
  const g = JSON.stringify(got), w = JSON.stringify(want);
  if (g === w) { pass++; console.log(`  ok   ${name}`); }
  else { fail++; console.log(`  FAIL ${name}\n       got:  ${g}\n       want: ${w}`); }
};

console.log('parse');
check('path with a line', parse('src/a.rs:12'), { path: 'src/a.rs', line: 12 });
check('line and column', parse('src/a.rs:12:5'), { path: 'src/a.rs', line: 12 });
check('GitHub-style line', parse('docs/x.md#L40-L52'), { path: 'docs/x.md', line: 40 });
check('absolute path', parse('/Users/me/r/a.png'), { path: '/Users/me/r/a.png', line: 0 });
check('dot-folder path', parse('.github/workflows/macos.yml'), { path: '.github/workflows/macos.yml', line: 0 });
check('lone known name', parse('CLAUDE.md'), { path: 'CLAUDE.md', line: 0 });
check('lone unknown name', parse('gw.seahelm.dev'), null);
check('version', parse('v1.2.3'), null);
check('branch', parse('fix/a-b'), null);
check('numeric extension', parse('1/2.5'), null);
check('url', parse('https://a.com/x.md'), null);
check('spaces', parse('a b/c.md'), { path: 'a b/c.md', line: 0 });
check('Chinese file URL', parse('file:///tmp/线路%20表.csv#L12'), { path: '/tmp/线路 表.csv', line: 12 });
check('encoded name', parse('docs/%E5%9B%BE%201.png'), { path: 'docs/图 1.png', line: 0 });
check('encoded control', parse('/tmp/a%00b.csv'), null);
check('directory', parse('src/ui/'), null);
check('link target: no extension needed', parse('docs/README', false), { path: 'docs/README', line: 0 });
check('link target: still no scheme', parse('javascript:alert(1)', false), null);

console.log('resolve');
check('relative against the worktree', resolve('src/a.rs', '/w/repo'), '/w/repo/src/a.rs');
check('dot segments', resolve('./a/../b.md', '/w/repo/'), '/w/repo/b.md');
check('absolute kept', resolve('/etc/hosts', '/w/repo'), '/etc/hosts');
check('home from the worktree', resolve('~/notes/a.txt', '/Users/me/w/repo'), '/Users/me/notes/a.txt');
check('home unknown', resolve('~/a.txt', '/w/repo'), null);
check('no worktree', resolve('a.txt', ''), null);
check('climbing past the root', resolve('/../../a', '/w'), null);

console.log('kind');
check('image', kindOf('/a/b.PNG'), { kind: 'image', mime: 'image/png' });
check('svg is an image', kindOf('x.svg'), { kind: 'image', mime: 'image/svg+xml' });
check('markdown', kindOf('README.md'), { kind: 'markdown' });
check('pdf', kindOf('a.pdf'), { kind: 'pdf', mime: 'application/pdf' });
check('html', kindOf('/r/14567-统一线路数据模型.html'), { kind: 'html' });
check('htm', kindOf('a.HTM'), { kind: 'html' });

console.log('tables');
check('CSV', kindOf('路径/表.CSV'), { kind: 'table', delimiter: ',' });
check('TSV', kindOf('a.tsv'), { kind: 'table', delimiter: '\t' });
const csv = '\uFEFF组号,说明,备注\r\n1,"a,b","第""一""行\n第二行"\r\n2,,';
const header = tablePage(csv, ',', 0, 1);
check('BOM and CRLF', header.rows, [['组号', '说明', '备注']]);
const first = tablePage(csv, ',', header.next, 1);
check('escaped quotes and newline', first.rows, [['1', 'a,b', '第"一"行\n第二行']]);
check('resume and trailing blanks', tablePage(csv, ',', first.next), { rows: [['2', '', '']], next: csv.length });
check('tab separated', tablePage('a\tb,c\n', '\t').rows, [['a', 'b,c']]);
check('empty file', tablePage('', ',').rows, []);
let malformed = false;
try { tablePage('a,"b', ','); } catch { malformed = true; }
check('unclosed quote', malformed, true);

console.log('html');
const meta = `<meta http-equiv="Content-Security-Policy" content="${HTML_CSP}">`;
check('csp after the doctype', htmlSrcdoc('<!DOCTYPE html>\n<html><body>x</body></html>'),
  `<!DOCTYPE html>${meta}\n<html><body>x</body></html>`);
check('csp after a BOM and blank lines', htmlSrcdoc('\uFEFF\n<!doctype html><p>x'), `\uFEFF\n<!doctype html>${meta}<p>x`);
check('csp first without a doctype', htmlSrcdoc('<p>x</p>'), `${meta}<p>x</p>`);
check('no network in the csp', /default-src 'none'/.test(HTML_CSP) && !/connect-src|https?:/.test(HTML_CSP), true);
check('code', kindOf('a.rs'), { kind: 'text' });

console.log('numbered');
const html = numbered('a\n<b>\n', 2);
check('one row per line, the trailing newline not one', (html.match(/fp-line/g) || []).length, 2);
check('the asked line is marked', /class="fp-line on" data-n="2"/.test(html), true);
check('text is escaped', html.includes('&lt;b&gt;'), true);

function buildPdf(sizes) {
  const objs = [
    '1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj',
    `2 0 obj << /Type /Pages /Kids [${sizes.map((_, i) => `${i + 3} 0 R`).join(' ')}] /Count ${sizes.length} >> endobj`,
    ...sizes.map(([w, h], i) => `${i + 3} 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 ${w} ${h}] >> endobj`),
  ];
  let out = '%PDF-1.4\n';
  const offs = [0];
  for (const o of objs) { offs.push(out.length); out += o + '\n'; }
  const xref = out.length;
  out += `xref\n0 ${objs.length + 1}\n0000000000 65535 f \n`;
  for (let i = 1; i < offs.length; i++) out += String(offs[i]).padStart(10, '0') + ' 00000 n \n';
  out += `trailer << /Size ${objs.length + 1} /Root 1 0 R >>\nstartxref\n${xref}\n%%EOF`;
  return new Uint8Array(Buffer.from(out, 'ascii'));
}

function mockDom() {
  const makeNode = (tag, cls = '', attrs = {}) => {
    const listeners = new Map();
    const node = {
      tagName: tag.toUpperCase(),
      className: cls,
      attrs,
      dataset: {},
      style: {},
      children: [],
      parentNode: null,
      textContent: '',
      disabled: false,
      onclick: null,
      scrollTop: 0,
      clientWidth: 624,
      clientHeight: 500,
      width: 0,
      height: 0,
      get offsetHeight() { return parseFloat(this.style.height) || 0; },
      get offsetTop() {
        if (!this.parentNode) return 0;
        let y = 12;
        for (const sib of this.parentNode.children) {
          if (sib === this) break;
          y += sib.offsetHeight + 12;
        }
        return y;
      },
      get scrollHeight() {
        if (!this.children.length) return 0;
        let h = 0;
        for (const c of this.children) h += c.scrollHeight || c.offsetHeight;
        return h + Math.max(0, this.children.length - 1) * 12 + 24;
      },
      appendChild(child) {
        if (child.tagName === 'FRAGMENT') {
          for (const c of [...child.children]) this.appendChild(c);
          child.children.length = 0;
          return child;
        }
        if (child.parentNode) child.parentNode.removeChild(child);
        child.parentNode = this;
        this.children.push(child);
        return child;
      },
      removeChild(child) {
        const i = this.children.indexOf(child);
        if (i >= 0) { this.children.splice(i, 1); child.parentNode = null; }
        return child;
      },
      addEventListener(type, fn) {
        if (!listeners.has(type)) listeners.set(type, []);
        listeners.get(type).push(fn);
      },
      dispatch(type, ev = {}) {
        for (const fn of (listeners.get(type) || [])) fn(ev);
      },
      getContext() {
        return new Proxy({ canvas: this }, {
          get(t, k) {
            if (k in t) return t[k];
            return (...args) => {
              if (k === 'getTransform') return { a: 1, b: 0, c: 0, d: 1, e: 0, f: 0 };
              if (k === 'createImageData') return { data: new Uint8ClampedArray((args[0] || 1) * (args[1] || 1) * 4) };
            };
          },
          set(t, k, v) { t[k] = v; return true; },
        });
      },
      querySelectorAll(sel) {
        const out = [];
        const match = (el) => {
          if (sel.startsWith('.')) return el.className.split(/\s+/).includes(sel.slice(1));
          const m = /^\[data-([\w-]+)="([^"]+)"\]$/.exec(sel);
          if (m) return el.attrs[`data-${m[1]}`] === m[2] || el.dataset[m[1]] === m[2];
          return el.tagName.toLowerCase() === sel.toLowerCase();
        };
        const walk = (el) => {
          for (const c of el.children) {
            if (match(c)) out.push(c);
            walk(c);
          }
        };
        walk(this);
        return out;
      },
      querySelector(sel) { return this.querySelectorAll(sel)[0] || null; },
    };
    return node;
  };

  let rawHtml = '';
  const body = makeNode('div', 'fp-body');
  Object.defineProperty(body, 'innerHTML', {
    get() { return rawHtml; },
    set(v) {
      rawHtml = String(v);
      body.children = [];
      if (rawHtml.includes('fp-pdf-view')) {
        const view = makeNode('div', 'fp-pdf-view');
        const tools = makeNode('div', 'fp-tools');
        tools.appendChild(makeNode('span', 'fp-pdf-status'));
        tools.appendChild(makeNode('button', '', { 'data-zoom': 'out' }));
        tools.appendChild(makeNode('button', 'fp-pdf-zoom', { 'data-zoom': 'fit' }));
        tools.appendChild(makeNode('button', '', { 'data-zoom': 'in' }));
        if (rawHtml.includes('fp-dl')) tools.appendChild(makeNode('a', 'fp-dl'));
        const scroll = makeNode('div', 'fp-scroll fp-pdf-scroll');
        scroll.appendChild(makeNode('div', 'fp-pdf-pages'));
        view.appendChild(tools);
        view.appendChild(scroll);
        body.appendChild(view);
      } else if (rawHtml.includes('fp-msg')) {
        const msg = makeNode('div', 'fp-msg');
        msg.textContent = rawHtml.replace(/<[^>]+>/g, '');
        body.appendChild(msg);
      } else if (rawHtml.includes('fp-pdf')) {
        body.appendChild(makeNode('iframe', 'fp-pdf'));
      }
    },
  });

  const doc = {
    baseURI: pathToFileURL(path.resolve(__dirname, '../index.html')).href,
    defaultView: { devicePixelRatio: 2 },
    createElement: (tag) => makeNode(tag),
    createDocumentFragment: () => makeNode('fragment'),
  };
  return { doc, body };
}

const settle = async (rounds = 12) => {
  for (let i = 0; i < rounds; i++) await new Promise((r) => setTimeout(r, 5));
};

(async () => {
  console.log('pdf');
  const pdfBytes = buildPdf([[600, 800], [600, 800], [800, 400]]);
  const { doc, body } = mockDom();
  // Split into two chunks to verify chunk concatenation before PDF.js reads it.
  const chunks = [pdfBytes.slice(0, 120), pdfBytes.slice(120)];
  const handle = pdfView(doc, body, chunks, {
    name: 'spec.pdf', fileName: 'spec.pdf', objectUrl: 'blob:test/spec',
  });
  await handle.promise;
  await settle();

  const pages = body.querySelectorAll('.fp-pdf-page');
  check('all pages created, not just page 1', pages.map((p) => p.dataset.page), ['1', '2', '3']);
  check('status shows page 1 of 3', body.querySelector('.fp-pdf-status').textContent, 'Page 1 / 3');
  check('download link included', !!body.querySelector('.fp-dl'), true);
  check('visible window pre-renders pages 1 and 2 while page 3 waits off-screen', body.querySelectorAll('canvas').length, 2);
  check('portrait page 1 aspect ratio', [pages[0].style.width, pages[0].style.height], ['600px', '800px']);

  const scroll = body.querySelector('.fp-pdf-scroll');
  scroll.scrollTop = pages[2].offsetTop;
  scroll.dispatch('scroll');
  await settle();
  check('scrolling to page 3 renders page 3 and updates indicator',
    [body.querySelector('.fp-pdf-status').textContent, body.querySelectorAll('canvas').length], ['Page 3 / 3', 3]);
  check('landscape page 3 aspect ratio updated on render', [pages[2].style.width, pages[2].style.height], ['600px', '300px']);

  body.querySelector('[data-zoom="in"]').onclick();
  await settle();
  check('zoom in updates toolbar and page width', [body.querySelector('.fp-pdf-zoom').textContent, pages[0].style.width], ['125%', '750px']);
  body.querySelector('[data-zoom="fit"]').onclick();
  await settle();
  check('zoom fit resets to 100%', [body.querySelector('.fp-pdf-zoom').textContent, pages[0].style.width], ['100%', '600px']);

  const canvasesBeforeDestroy = body.querySelectorAll('canvas');
  handle.destroy();
  check('destroy releases every canvas backing buffer',
    canvasesBeforeDestroy.every((c) => c.width === 0 && c.height === 0) && body.querySelectorAll('canvas').length === 0, true);

  // Jump to requested page (`report.pdf:8`) and bound live canvases on long PDFs.
  const tenPageBytes = buildPdf(Array.from({ length: 10 }, () => [600, 800]));
  const m2 = mockDom();
  const h2 = pdfView(m2.doc, m2.body, [tenPageBytes], {
    name: 'long.pdf:8', fileName: 'long.pdf', initialPage: 8,
  }, { maxLiveCanvases: 3 });
  await h2.promise;
  await settle(20);
  check('initialPage jumps to requested page', m2.body.querySelector('.fp-pdf-status').textContent, 'Page 8 / 10');
  const scroll2 = m2.body.querySelector('.fp-pdf-scroll');
  scroll2.scrollTop = 0;
  scroll2.dispatch('scroll');
  await settle(20);
  check('all 10 page slots stay in flow while off-screen canvases evict',
    [m2.body.querySelectorAll('.fp-pdf-page').length, m2.body.querySelectorAll('canvas').length <= 5], [10, true]);
  h2.destroy();

  // Corrupt PDF shows a clear message rather than throwing unhandled rejections.
  const m3 = mockDom();
  const h3 = pdfView(m3.doc, m3.body, [new Uint8Array([1, 2, 3, 4])], {
    name: 'bad.pdf', fileName: 'bad.pdf', objectUrl: 'blob:test/bad',
  });
  await h3.promise;
  check('corrupt pdf reports an error message', /Could not render this PDF/.test(m3.body.querySelector('.fp-msg').textContent), true);
  h3.destroy();

  console.log('chunking and reconnect retry');
  check('preview chunks fit well under 1 MiB tunnel frame caps',
    [INLINE_TEXT, BINARY_CHUNK], [256 << 10, 256 << 10]);

  let calls = 0, retries = 0;
  const recovered = await new Promise((done) => {
    requestWithRetry((_m, _p, cb) => {
      calls++;
      if (calls === 1) cb({ ok: false, error: { code: 'link-lost', message: 'Connection lost' } });
      else if (calls === 2) cb({ ok: false, error: { message: 'Not connected' } });
      else cb({ ok: true, result: { kind: 'text', text: 'ok' } });
    }, 'fs.preview.read', { path: '/a' }, {
      retryDelays: [5, 5, 5],
      onRetry: (n) => { retries = n; },
    }, done);
  });
  check('transient link-lost and not-connected errors retry and recover',
    [calls, retries, recovered.ok && recovered.result.text], [3, 2, 'ok']);

  let permCalls = 0;
  const perm = await new Promise((done) => {
    requestWithRetry((_m, _p, cb) => {
      permCalls++;
      cb({ ok: false, error: { code: -32602, message: 'not inside a worktree' } });
    }, 'fs.preview.read', { path: '/b' }, { retryDelays: [5, 5] }, done);
  });
  check('non-link errors fail immediately without retry', [permCalls, perm.ok], [1, false]);

  let cancelledCalls = 0, cancelledDone = false;
  const cancel = requestWithRetry((_m, _p, cb) => {
    cancelledCalls++;
    cb({ ok: false, error: { code: 'link-lost', message: 'Connection lost' } });
  }, 'fs.preview.read', { path: '/c' }, { retryDelays: [30, 30] }, () => { cancelledDone = true; });
  cancel();
  await settle(10);
  check('cancelling stops pending reconnect retries', [cancelledCalls, cancelledDone], [1, false]);

  console.log(`\n${pass} passed, ${fail} failed`);
  process.exit(fail ? 1 : 0);
})();
