// schedules-test.js — the schedules sheet's cron presets and the job it sends.
//
// Run:  node devbroker/schedules-test.js
'use strict';

const { presetOf, cronOf, jobOf, formOf, problem, validName, when, STR } = require('../schedules.js');

let pass = 0, fail = 0;
const check = (ok, name, extra = '') => {
  if (ok) { pass++; console.log(`  ok   ${name}`); }
  else { fail++; console.log(`  FAIL ${name} ${extra}`); }
};
const eq = (a, b) => JSON.stringify(a) === JSON.stringify(b);

console.log('schedules');

for (const c of ['0 9 * * *', '30 18 * * 1-5', '5 7 * * 3', '0 8 15 * *']) {
  const p = presetOf(c);
  check(p.preset !== 'cron' && cronOf(p) === c, `${c} round-trips through its preset`, JSON.stringify(p));
}
check(presetOf('0 9 * * 7').dow === 0, 'Sunday as 7 reads as 0');
for (const c of ['*/15 * * * *', '0 9 1 1 *', '0 9 * * 1,3', 'nonsense', '']) {
  check(presetOf(c).preset === 'cron', `"${c}" stays raw cron`);
}

const f = formOf(null, '2026-12-09');
f.name = 'nightly'; f.brief = ' run the tests '; f.kind = 'project'; f.repo = '/r/app'; f.preset = 'weekdays';
f.hour = 6; f.minute = 5;
check(eq(jobOf(f), { name: 'nightly', brief: 'run the tests', enabled: true,
  budget: { max_minutes: 30, pause_above_usage: 80 }, cron: '5 6 * * 1-5', kind: 'project', repo: '/r/app' }),
  'a project task: no agent key when Default', JSON.stringify(jobOf(f)));

const once = formOf(null, '2026-12-09');
Object.assign(once, { name: 'x', brief: 'b', preset: 'once', date: '2026-12-10', hour: 15, minute: 0 });
const j = jobOf(once);
check(j.at === '2026-12-10 15:00' && !('cron' in j) && !('kind' in j) && !('repo' in j), 'a one-off sends at, no cron, no kind');

const edited = formOf({ name: 'r', cron: '0 9 * * 1', brief: 'b', enabled: false, kind: 'research',
  budget: { max_minutes: 45, pause_above_usage: 70 } }, '2026-12-09');
check(edited.editing && edited.preset === 'weekly' && edited.dow === 1 && edited.maxMinutes === 45, 'editing reads the cron back as a preset');
check(eq(jobOf(edited).budget, { max_minutes: 45, pause_above_usage: 70 }) && jobOf(edited).enabled === false,
  'editing keeps the budget and the switch');
const editOnce = formOf({ name: 'o', at: '2026-12-24 08:30', brief: 'b', enabled: true }, '2026-12-09');
check(editOnce.preset === 'once' && editOnce.date === '2026-12-24' && editOnce.hour === 8 && editOnce.minute === 30,
  'editing a one-off reads its date and time');

check(validName('daily-tests_2') && !validName('has space') && !validName('') && !validName('中文'), 'names: letters, digits, - and _');
const T = STR.en;
check(problem({ ...f, repo: null }, T) === T.needRepo, 'a project task needs a project');
check(problem({ ...f, brief: '  ' }, T) === T.needBrief, 'a brief is needed');
check(problem({ ...f, preset: 'cron', cron: '0 9 *' }, T) === T.badCron, 'a cron needs five fields');
check(problem(f, T) === '', 'a complete form passes');

const now = Date.UTC(2026, 11, 9, 1, 0) / 1000;
check(/in 2 h$/.test(when(now + 7200, now, false)), 'two hours ahead reads "in 2 h"', when(now + 7200, now, false));
check(/3 天前$/.test(when(now - 3 * 86400, now, true)), 'three days ago reads 3 天前', when(now - 3 * 86400, now, true));

console.log(`\n${pass} passed, ${fail} failed`);
process.exit(fail ? 1 : 0);
