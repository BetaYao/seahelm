// pane-pick-test.js — which pane a worktree opens on.
//
// Run:  node devbroker/pane-pick-test.js
'use strict';

const { pickPane, statusLabel, decisionLabel, panesMatchingShare } = require('../pane-pick.js');

let pass = 0, fail = 0;
const check = (ok, name, extra = '') => {
  if (ok) { pass++; console.log(`  ok   ${name}`); }
  else { fail++; console.log(`  FAIL ${name} ${extra}`); }
};
const panes = (...statuses) => statuses.map((status, i) => [`p${i}`, { status }]);

console.log('pane pick');

check(pickPane(panes('running', 'waiting', 'idle'), null) === 'p1',
  'a pane waiting on you wins over a running one');
check(pickPane(panes('running', 'failed'), null) === 'p1', 'a failed pane wins over a running one');
check(pickPane(panes('failed', 'waiting'), null) === 'p1', 'waiting outranks failed');
check(pickPane(panes('idle', 'running'), null) === 'p1', 'running wins over idle');
check(pickPane(panes('waiting', 'waiting'), null) === 'p0', 'ties go to the first in display order');

check(pickPane(panes('idle', 'idle', 'done'), 'p2') === 'p2', 'with nothing live, the last pane selected');
check(pickPane(panes('idle', 'running', 'waiting', 'failed'), 'p0') === 'p0', 'the last pane selected outranks every status');
check(pickPane(panes('idle', 'idle'), 'gone') === 'p0', 'a remembered pane that closed is ignored');
check(pickPane(panes('idle', 'unknown'), null) === 'p0', 'otherwise the first pane');

check(pickPane(panes('running', 'unread'), null) === 'p1', 'an unread finish wins over a running pane');
check(pickPane(panes('unread', 'failed'), null) === 'p1', 'a failed pane outranks an unread finish');
check(statusLabel('unread') === 'Finished', 'an unread finish is spelled out');

// A suggestion arrives as the agent finishes, so its pane reads idle.
const withDecision = panes('running', 'idle', 'waiting');
withDecision[1][1].decision = true;
check(pickPane(withDecision, null) === 'p1', 'an open decision outranks running and waiting alike');
check(pickPane(withDecision, 'p0') === 'p1', 'and the last pane selected');

// An untagged suggestion only offers next steps: it asks for nobody.
const withOffer = panes('idle', 'idle', 'waiting');
withOffer[1][1].offer = true;
check(pickPane(withOffer, 'p0') === 'p0', 'the last pane selected outranks a suggestion on offer');
check(pickPane(withOffer, null) === 'p1', 'with none remembered, a suggestion still outranks statuses');
check(pickPane(withOffer, 'gone') === 'p1', 'and so it does when the remembered pane closed');

const { needsUser } = require('../pane-pick.js');
check(needsUser({ type: 'question' }), 'a question needs the user');
check(needsUser({ type: 'page', card: {} }), 'so does a page card');
check(needsUser({ type: 'suggest', card: { waiting: true } }), 'and a [waiting] suggestion');
check(!needsUser({ type: 'suggest', card: { waiting: false } }), 'an untagged suggestion does not');
check(!needsUser({ type: 'suggest' }), 'nor one with no card to say');
check(!needsUser(undefined), 'no decision needs nobody');

check(pickPane([], 'p0') === null, 'no panes, no pick');
check(pickPane(null, null) === null, 'and no list is the same');

check(statusLabel('waiting') === 'Needs you', 'waiting reads as needing you');
check(statusLabel('failed') === 'Error', 'failed reads as an error');
check(statusLabel('unknown') === '', 'unknown says nothing rather than guess');
check(statusLabel('bogus') === '', 'and so does a status it has never heard of');
check(decisionLabel('suggest') === 'Suggestion', 'a suggestion is labelled as one');
check(decisionLabel('question') === 'Needs you', 'an open question needs you');
check(decisionLabel(undefined) === null, 'no decision, no label');

const fleet = [
  { pane_session_key: 'seahelm-a', pane_id: 'id-a' },
  { pane_session_key: 'seahelm-b', pane_id: 'id-b' },
];
check(panesMatchingShare(fleet, null).length === 2, 'no share key keeps the fleet');
check(panesMatchingShare(fleet, 'seahelm-b').map(p => p.pane_id).join() === 'id-b',
  'a session key keeps only that pane');
check(panesMatchingShare(fleet, 'id-a').map(p => p.pane_session_key).join() === 'seahelm-a',
  'a pane id keeps only that pane');
check(panesMatchingShare(fleet, 'missing').length === 0, 'an unknown pane shares nothing');

console.log(`\n${pass} passed, ${fail} failed`);
process.exit(fail ? 1 : 0);
