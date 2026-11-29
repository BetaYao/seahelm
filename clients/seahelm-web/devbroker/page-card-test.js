// page-card-test.js — the page card frame's document and its action gate.
//
// Run:  node devbroker/page-card-test.js
'use strict';

const { buildSrcdoc, acceptAct, frameHeight, scriptJson, CSP } = require('../page-card.js');
const { buildDecisions } = require('../card-model.js');

let pass = 0, fail = 0;
const check = (ok, name, extra = '') => {
  if (ok) { pass++; console.log(`  ok   ${name}`); }
  else { fail++; console.log(`  FAIL ${name} ${extra}`); }
};

console.log('page card');

{
  const doc = buildSrcdoc('<p>hi</p>', { a: '</script><b>' });
  check(doc.indexOf('Content-Security-Policy') < doc.indexOf('<script>'), 'the CSP comes before any script');
  check(doc.indexOf('<script>') < doc.indexOf('<p>hi</p>'), 'the runtime runs before the page');
  check(!doc.slice(doc.indexOf('<script>'), doc.indexOf('</script>')).includes('</script><b>'), 'state cannot close the runtime script');
  check(CSP.includes("default-src 'none'") && !/connect-src/.test(CSP), 'the page gets no network');
  check(doc.indexOf('@layer seahelm') > doc.indexOf('Content-Security-Policy') && doc.indexOf('@layer seahelm') < doc.indexOf('<p>hi</p>'), "seahelm's look comes before the page's own CSS");
  check(buildSrcdoc('', null, { accent: '#123456' }).includes('--sh-accent:#123456') && buildSrcdoc('', null).includes('--sh-fg:#f2f2f7'), 'the theme comes from the host, with defaults');
  check(scriptJson(undefined) === 'null' && scriptJson(' ') === '"\\u2028"', 'script JSON escapes');
  check(buildSrcdoc('', { n: '$&' }).includes('"$&"'), 'a $ in state is not a replacement pattern');
}

{
  const ok = { activeIsFrame: true, activation: true, recent: [], now: 10000 };
  check(JSON.stringify(acceptAct({ type: 'act', name: ' pick ', data: { p: 'B' } }, ok)) === '{"name":"pick","data":{"p":"B"}}', 'a tap in the frame goes through, name trimmed');
  check(acceptAct({ type: 'act', name: 'pick' }, ok).data === null, 'no data is null');
  check(acceptAct({ type: 'act', name: 'pick' }, Object.assign({}, ok, { activeIsFrame: false })) === null, 'not focused: refused');
  check(acceptAct({ type: 'act', name: 'pick' }, Object.assign({}, ok, { activation: false })) === null, 'no user activation: refused');
  check(acceptAct({ type: 'act', name: 'pick' }, Object.assign({}, ok, { activation: null })) !== null, 'a browser that cannot say relies on focus');
  check(acceptAct({ type: 'act', name: '' }, ok) === null, 'empty name refused');
  check(acceptAct({ type: 'act', name: 'a\nb' }, ok) === null, 'control characters refused');
  check(acceptAct({ type: 'act', name: 'x'.repeat(65) }, ok) === null, 'long name refused');
  check(acceptAct({ type: 'act', name: 'big', data: 'x'.repeat(70000) }, ok) === null, 'big data refused');
  const cyclic = {}; cyclic.self = cyclic;
  check(acceptAct({ type: 'act', name: 'c', data: cyclic }, ok) === null, 'unserialisable data refused');
  check(acceptAct({ type: 'act', name: 'p' }, Object.assign({}, ok, { recent: [9500, 9600, 9700, 9800, 9900] })) === null, 'at most five a second');
  check(acceptAct({ type: 'act', name: 'p' }, Object.assign({}, ok, { recent: [8000, 8100, 8200, 8300, 8400] })) !== null, 'older ones do not count');
  check(acceptAct({ type: 'resize', name: 'p' }, ok) === null, 'only acts are actions');
}

{
  check(frameHeight(300, 1000, false) === 300, 'the page’s own height');
  check(frameHeight(5000, 1000, false) === 600, 'capped at 60% of the screen');
  check(frameHeight(0, 1000, false) === 180, 'a default before the page measures');
  check(frameHeight(10, 1000, false) === 80, 'never tiny');
  check(frameHeight(300, 1000, true) === 936, 'full screen less the header');
}

{
  const page = { id: 'p', kind: 'page', pane_session_key: 'k', message: 'Two plans', options: ['A'], labels: ['A'], page: { page_id: 'plans', rev: 1, state_rev: 1 } };
  const sug = { id: 's', kind: 'suggestion', pane_session_key: 'k', message: 'next', options: ['go'], labels: ['go'] };
  const q = { id: 'q', kind: 'choice', pane_session_key: 'k', message: 'Proceed?', options: ['Yes'], labels: ['Yes'] };
  check(buildDecisions([sug, page]).byPane.get('k').type === 'page', 'a page outranks a suggestion');
  check(buildDecisions([page, sug]).byPane.get('k').type === 'page', 'whichever comes first');
  check(buildDecisions([page, q]).byPane.get('k').type === 'question', 'a question outranks a page');
  const d = buildDecisions([page]).byPane.get('k');
  check(d.page.page_id === 'plans' && d.prompt === 'Two plans' && d.options[0] === 'A', 'a page decision carries its page, title and fallback');
}

console.log(`\n${pass} passed, ${fail} failed`);
process.exit(fail ? 1 : 0);
