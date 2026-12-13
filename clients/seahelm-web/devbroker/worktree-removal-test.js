// worktree-removal-test.js — a deleted worktree's row reads "Deleting…", then
// stays gone even when a stale snapshot names it again.
//
// Run:  node devbroker/worktree-removal-test.js
'use strict';

const { createRemovals, SETTLE_MS, MAX_MS } = require('../worktree-removal.js');

let pass = 0, fail = 0;
const check = (ok, name, extra = '') => {
  if (ok) { pass++; console.log(`  ok   ${name}`); }
  else { fail++; console.log(`  FAIL ${name} ${extra}`); }
};

const row = (path, extra = {}) => Object.assign({ path, title: path.split('/').pop(), panes: [['k', {}]] }, extra);

function harness() {
  let t = 1000;
  const rm = createRemovals({ now: () => t });
  return { rm, advance: (ms) => { t += ms; } };
}

{
  const { rm } = harness();
  const rows = [row('/w/a'), row('/w/b')];
  check(rm.apply(rows) === rows, 'nothing removed: rows pass through untouched');
}

{
  const { rm } = harness();
  rm.begin(row('/w/a'));
  const out = rm.apply([row('/w/a'), row('/w/b')]);
  check(out.length === 2, 'deleting row stays listed');
  check(out[0].deleting === true && out[1].deleting === undefined, 'only the deleting row is marked');
  check(rm.isDeleting('/w/a') && !rm.isDeleting('/w/b'), 'isDeleting names it');
}

{
  const { rm } = harness();
  rm.begin(row('/w/a', { title: 'alpha' }));
  // The core ended its panes before answering: the row is gone from the data.
  const out = rm.apply([row('/w/b')]);
  const a = out.find(r => r.path === '/w/a');
  check(!!a && a.deleting && a.title === 'alpha', 'panes gone mid-delete: last known row kept, marked');
}

{
  const { rm, advance } = harness();
  rm.begin(row('/w/a'));
  rm.done('/w/a');
  check(!rm.isDeleting('/w/a'), 'done: no longer deleting');
  check(!rm.apply([row('/w/b')]).some(r => r.path === '/w/a'), 'done: gone from the list');
  advance(3000);
  // The desktop mirrored its stale panes back: a snapshot names it again.
  check(!rm.apply([row('/w/a'), row('/w/b')]).some(r => r.path === '/w/a'), 'stale snapshot does not bring it back');
  advance(SETTLE_MS);
  check(!rm.apply([row('/w/a'), row('/w/b')]).some(r => r.path === '/w/a'),
    'still named after settling: still hidden');
  rm.apply([row('/w/b')]);            // the stale panes finally went
  check(rm.apply([row('/w/a')]).some(r => r.path === '/w/a'),
    'absent once after settling: forgotten, a new worktree there shows');
}

{
  const { rm, advance } = harness();
  rm.begin(row('/w/a'));
  rm.done('/w/a');
  advance(MAX_MS + 1);
  check(rm.apply([row('/w/a')]).some(r => r.path === '/w/a'), 'never absent: forgotten after the cap');
}

{
  const { rm } = harness();
  rm.begin(row('/w/a'));
  rm.fail('/w/a');
  const out = rm.apply([row('/w/a')]);
  check(out.length === 1 && !out[0].deleting, 'failed delete: row is itself again');
}

{
  const { rm } = harness();
  rm.done('/w/x');                    // answered without a begin (defensive)
  check(!rm.apply([row('/w/x')]).some(r => r.path === '/w/x'), 'done without begin still hides');
}

console.log(`\n${pass} passed, ${fail} failed`);
process.exit(fail ? 1 : 0);
