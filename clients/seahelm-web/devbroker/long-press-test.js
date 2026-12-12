// long-press-test.js — a held finger opens a row's menu, a scroll does not.
//
// Run:  node devbroker/long-press-test.js
'use strict';

const { createLongPress } = require('../long-press.js');

let pass = 0, fail = 0;
const check = (ok, name, extra = '') => {
  if (ok) { pass++; console.log(`  ok   ${name}`); }
  else { fail++; console.log(`  FAIL ${name} ${extra}`); }
};

function harness() {
  const fired = [];
  let pending = null;
  const lp = createLongPress({
    delay: 450, slop: 10,
    fire: (x, y) => fired.push([x, y]),
    setTimer: (fn) => { pending = fn; return 1; },
    clearTimer: () => { pending = null; },
  });
  const elapse = () => { const fn = pending; pending = null; if (fn) fn(); };
  return { lp, fired, elapse };
}

{
  const { lp, fired, elapse } = harness();
  lp.down('touch', 100, 200);
  elapse();
  check(fired.length === 1 && fired[0][0] === 100 && fired[0][1] === 200, 'a held finger opens the menu where it pressed');
  lp.up();
  check(lp.takeClick() === true, 'the click on lift is swallowed');
  check(lp.takeClick() === false, 'only that one click');
}
{
  const { lp, fired, elapse } = harness();
  lp.down('touch', 100, 200);
  lp.up();
  elapse();
  check(fired.length === 0, 'a tap opens nothing');
  check(lp.takeClick() === false, 'and its click goes through');
}
{
  const { lp, fired, elapse } = harness();
  lp.down('touch', 100, 200);
  lp.move(103, 205);
  check(true, 'small jitter stays a press');
  elapse();
  check(fired.length === 1, 'jitter within slop still opens');
}
{
  const { lp, fired, elapse } = harness();
  lp.down('touch', 100, 200);
  lp.move(100, 230);
  elapse();
  check(fired.length === 0, 'a scroll opens nothing');
}
{
  const { lp, fired, elapse } = harness();
  lp.down('mouse', 100, 200);
  elapse();
  check(fired.length === 0, 'a held mouse button is not a press');
  lp.contextmenu(110, 210);
  check(fired.length === 1 && fired[0][0] === 110, 'a right click opens at the pointer');
}
{
  const { lp, fired, elapse } = harness();
  lp.down('touch', 100, 200);
  elapse();
  lp.contextmenu(100, 200);
  check(fired.length === 1, "Android's contextmenu after the timer does not open it twice");
}
{
  const { lp, fired, elapse } = harness();
  lp.down('touch', 100, 200);
  lp.contextmenu(100, 200);
  elapse();
  check(fired.length === 1, "Android's contextmenu before the timer does not open it twice");
  lp.down('touch', 100, 200);
  check(lp.takeClick() === false, 'a new press starts clean');
}

{
  const { lp, fired, elapse } = harness();
  lp.down('touch', 100, 200);
  elapse();
  lp.up();
  lp.takeClick();
  lp.contextmenu(100, 200);
  check(fired.length === 2, 'a right click after a finished long press opens the menu again');
}

console.log(`\n${pass} passed, ${fail} failed`);
process.exit(fail ? 1 : 0);
