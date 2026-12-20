// file-preview-test.js — what a file reference in the timeline says, where it
// points and how it is shown.
//
// Run:  node devbroker/file-preview-test.js
'use strict';

const { parse, resolve, kindOf, tablePage, numbered, htmlSrcdoc, HTML_CSP } = require('../file-preview.js');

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

console.log(`\n${pass} passed, ${fail} failed`);
process.exit(fail ? 1 : 0);
