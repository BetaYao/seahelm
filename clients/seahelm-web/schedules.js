// Schedules: First Mate's scheduled tasks, global, as the desktop clients'
// Schedules panel shows them — a sheet opened from the list's title bar
// (`schedule.list` every 10 s while open), each with Run now, an enable
// switch, Edit and Delete, and a form to add or edit one. A paired page is the
// user (seahelm-gateway refuses share pages), so what it adds runs at once.
//
// The pure half (cron ↔ preset, the job sent, words) is tested by
// devbroker/schedules-test.js; `open` is the sheet.
(function (root, factory) {
  const api = factory();
  if (typeof module === 'object' && module.exports) module.exports = api;
  else root.SeahelmSchedules = api;
})(typeof self !== 'undefined' ? self : this, function () {
  'use strict';

  const PRESETS = ['daily', 'weekdays', 'weekly', 'monthly', 'once', 'cron'];

  const num = (s, lo, hi) => (/^\d{1,2}$/.test(s) && +s >= lo && +s <= hi ? +s : null);

  /** A cron the presets can say, as `{preset, hour, minute, dow, dom}`;
   *  anything else is `{preset: 'cron'}`, left as written. */
  function presetOf(cron) {
    const f = String(cron || '').trim().split(/\s+/);
    const other = { preset: 'cron', hour: 9, minute: 0, dow: 1, dom: 1 };
    if (f.length !== 5) return other;
    const minute = num(f[0], 0, 59), hour = num(f[1], 0, 23);
    if (minute == null || hour == null || f[3] !== '*') return other;
    const base = { hour, minute, dow: 1, dom: 1 };
    if (f[2] === '*' && f[4] === '*') return { ...base, preset: 'daily' };
    if (f[2] === '*' && f[4] === '1-5') return { ...base, preset: 'weekdays' };
    const dow = num(f[4], 0, 7);
    if (f[2] === '*' && dow != null) return { ...base, preset: 'weekly', dow: dow % 7 };
    const dom = num(f[2], 1, 31);
    if (dom != null && f[4] === '*') return { ...base, preset: 'monthly', dom };
    return other;
  }

  /** The cron for a preset (null for `once`, the raw text for `cron`). */
  function cronOf(t) {
    const m = t.minute, h = t.hour;
    switch (t.preset) {
      case 'daily': return `${m} ${h} * * *`;
      case 'weekdays': return `${m} ${h} * * 1-5`;
      case 'weekly': return `${m} ${h} * * ${t.dow}`;
      case 'monthly': return `${m} ${h} ${t.dom} * *`;
      case 'cron': return String(t.cron || '').trim();
      default: return null;
    }
  }

  const validName = (n) => /^[A-Za-z0-9_-]{1,80}$/.test(n);
  const pad = (n) => String(n).padStart(2, '0');

  /** The job as `schedule.add` / `update` take it: absent keys left out
   *  (the core refuses null). `f`: the form's values. */
  function jobOf(f) {
    const job = {
      name: f.name.trim(),
      brief: f.brief.trim(),
      enabled: f.enabled !== false,
      budget: { max_minutes: f.maxMinutes, pause_above_usage: f.pauseAbove == null ? 80 : f.pauseAbove },
    };
    if (f.preset === 'once') job.at = `${f.date} ${pad(f.hour)}:${pad(f.minute)}`;
    else job.cron = cronOf(f);
    if (f.kind === 'project') {
      job.kind = 'project';
      if (f.repo) job.repo = f.repo;
      if (f.agent) job.agent = f.agent;
    }
    return job;
  }

  /** What is wrong with the form, or '' (the core checks again). */
  function problem(f, T) {
    if (!validName(f.name.trim())) return T.badName;
    if (!f.brief.trim()) return T.needBrief;
    if (f.kind === 'project' && !f.repo) return T.needRepo;
    if (f.preset === 'once' && !/^\d{4}-\d{2}-\d{2}$/.test(f.date || '')) return T.needDate;
    if (f.preset === 'cron' && String(f.cron || '').trim().split(/\s+/).length !== 5) return T.badCron;
    if (!(f.maxMinutes >= 1 && f.maxMinutes <= 600)) return T.badMinutes;
    return '';
  }

  /** The form's starting values: a new task, or `job` as the core listed it. */
  function formOf(job, today) {
    if (!job) {
      return { editing: false, name: '', kind: 'research', repo: null, agent: '', preset: 'daily', hour: 9, minute: 0,
        dow: 1, dom: 1, date: today, cron: '', brief: '', maxMinutes: 30, pauseAbove: 80, enabled: true };
    }
    const b = job.budget || {};
    const base = { editing: true, name: job.name, kind: job.kind === 'project' ? 'project' : 'research',
      repo: job.repo || null, agent: job.agent || '', brief: job.brief || '', maxMinutes: b.max_minutes || 30,
      pauseAbove: b.pause_above_usage == null ? 80 : b.pause_above_usage, enabled: !!job.enabled, cron: job.cron || '',
      date: today };
    const at = /^(\d{4}-\d{2}-\d{2}) (\d{1,2}):(\d{2})$/.exec(job.at || '');
    if (at) return { ...base, preset: 'once', date: at[1], hour: +at[2], minute: +at[3], dow: 1, dom: 1 };
    return { ...base, ...presetOf(job.cron) };
  }

  const STR = {
    en: {
      title: 'Schedules', add: 'Add', edit: 'Edit schedule', newOne: 'New schedule', cancel: 'Cancel', save: 'Save',
      close: 'Close', empty: 'No schedules yet. Add one, or ask an agent to.',
      off: 'First Mate is off — schedules won’t run.', paused: 'First Mate is paused — schedules won’t run.', turnOn: 'Turn on',
      status: { enabled: 'On', disabled: 'Off', pending: 'Waiting for you to enable', unconfirmed: 'Changed outside seahelm — enable to confirm' },
      research: 'Research', running: 'Running', next: 'Next', last: 'Last', ok: 'done', timedOut: 'timed out', failed: 'failed',
      runNow: 'Run now', editBtn: 'Edit', del: 'Delete', confirmDel: 'Delete?', open: 'Open', started: 'Started',
      name: 'Name', type: 'Type', project: 'Project task', projectLabel: 'Project', agent: 'Agent', dflt: 'Default',
      when: 'When', time: 'Time', date: 'Date', day: 'Day of month', cron: 'Cron (minute hour day month weekday)',
      brief: 'What should it do?', minutes: 'At most (minutes)',
      presets: { daily: 'Every day', weekdays: 'Weekdays', weekly: 'Weekly', monthly: 'Monthly', once: 'Once', cron: 'Cron' },
      days: ['Sun', 'Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat'],
      researchHint: 'An agent writes a report in ~/seahelm-research.',
      projectHint: 'An agent starts on this in a new worktree of the project.',
      badName: 'Name: letters, digits, - and _ only.', needBrief: 'Say what it should do.', needRepo: 'Pick a project.',
      needDate: 'Pick a date.', badCron: 'A cron has five fields.', badMinutes: 'Minutes: 1 to 600.',
      noProjects: 'No projects on the Mac yet.', loading: 'Loading…', notConnected: 'Not connected',
      in: (s) => `in ${s}`, ago: (s) => `${s} ago`,
    },
    zh: {
      title: '定时任务', add: '添加', edit: '编辑定时任务', newOne: '新定时任务', cancel: '取消', save: '保存',
      close: '关闭', empty: '还没有定时任务。点 + 添加，或让 agent 帮你加。',
      off: 'First Mate 已关闭，定时任务不会运行。', paused: 'First Mate 已暂停，定时任务不会运行。', turnOn: '开启',
      status: { enabled: '已启用', disabled: '已停用', pending: '等你启用', unconfirmed: '在 seahelm 外被改过，启用即确认' },
      research: '调研', running: '运行中', next: '下次', last: '上次', ok: '完成', timedOut: '超时', failed: '失败',
      runNow: '立即运行', editBtn: '编辑', del: '删除', confirmDel: '确认删除？', open: '打开', started: '开始于',
      name: '名称', type: '类型', project: '项目任务', projectLabel: '项目', agent: 'Agent', dflt: '默认',
      when: '时间', time: '几点', date: '日期', day: '每月几号', cron: 'Cron（分 时 日 月 周）',
      brief: '要做什么？', minutes: '最长（分钟）',
      presets: { daily: '每天', weekdays: '工作日', weekly: '每周', monthly: '每月', once: '一次性', cron: '高级（cron）' },
      days: ['周日', '周一', '周二', '周三', '周四', '周五', '周六'],
      researchHint: 'Agent 在 ~/seahelm-research 写一份报告。',
      projectHint: 'Agent 在这个项目的新 worktree 里开始做。',
      badName: '名称只能用字母、数字、- 和 _。', needBrief: '写一下要做什么。', needRepo: '选一个项目。',
      needDate: '选一个日期。', badCron: 'cron 要五段。', badMinutes: '分钟数 1 到 600。',
      noProjects: 'Mac 上还没有项目。', loading: '加载中…', notConnected: '未连接',
      in: (s) => `${s}后`, ago: (s) => `${s}前`,
    },
  };

  /** "3 h", "2 天" — the gap between two unix times, roughly. */
  function span(sec, zh) {
    const s = Math.abs(sec);
    const [n, u] = s < 3600 ? [Math.max(1, Math.round(s / 60)), zh ? ' 分钟' : ' min']
      : s < 86400 * 2 ? [Math.round(s / 3600), zh ? ' 小时' : ' h'] : [Math.round(s / 86400), zh ? ' 天' : ' d'];
    return `${n}${u}`;
  }

  /** A unix time as local "Wed 09:00" (today: just the time), plus how far. */
  function when(unix, now, zh) {
    const T = zh ? STR.zh : STR.en;
    const d = new Date(unix * 1000), n = new Date(now * 1000);
    const hm = `${pad(d.getHours())}:${pad(d.getMinutes())}`;
    const sameDay = d.toDateString() === n.toDateString();
    const date = sameDay ? '' : Math.abs(unix - now) < 6 * 86400 ? `${T.days[d.getDay()]} ` : `${d.getMonth() + 1}/${d.getDate()} `;
    const rel = unix >= now ? T.in(span(unix - now, zh)) : T.ago(span(now - unix, zh));
    return `${date}${hm} · ${rel}`;
  }

  // ── the sheet ──────────────────────────────────────────────────────────
  // ctx: {send(method, params, cb({ok, result, error})), zh(), linked(),
  //       openPane(sessionKey, worktreePath), turnOn(), toast(text, bad)}
  let ctx = null, el = null, timer = null;
  const st = { data: null, error: '', form: null, options: null, saving: false, confirm: null, busy: new Set() };

  const esc = (s) => String(s == null ? '' : s).replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
  const T = () => (ctx && ctx.zh() ? STR.zh : STR.en);
  const today = () => { const d = new Date(); return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`; };
  const base = (p) => String(p || '').replace(/\/+$/, '').split('/').pop();

  function call(method, params, done) {
    if (!ctx.linked()) { st.error = T().notConnected; render(); return; }
    ctx.send(method, params, (r) => {
      if (!r || r.ok === false) st.error = (r && r.error && r.error.message) || `${method} failed`;
      else st.error = '';
      done && done(r && r.ok !== false ? r.result : null);
    });
  }

  function refresh() {
    call('schedule.list', {}, (res) => { if (res) st.data = res; render(); });
  }

  function build(doc) {
    const s = doc.createElement('div');
    s.className = 'sheet sc-sheet';
    s.hidden = true;
    s.innerHTML = '<div class="sheet-card sc-card" role="dialog" aria-modal="true" aria-labelledby="scTitle">'
      + '<div class="sheet-grab"></div><div class="sheet-head"><button type="button" data-act="left"></button>'
      + '<h2 id="scTitle"></h2><button type="button" data-act="right"></button></div>'
      + '<div class="sheet-body sc-body"></div></div>';
    s.addEventListener('click', onClick);
    s.addEventListener('input', onInput);
    s.addEventListener('change', onInput);
    doc.addEventListener('keydown', (ev) => {
      if (ev.key !== 'Escape' || s.hidden) return;
      ev.preventDefault(); ev.stopPropagation();
      if (st.form) { st.form = null; render(); } else close();
    }, true);
    doc.body.appendChild(s);
    return s;
  }

  function open(context) {
    ctx = context;
    el = el || build(document);
    st.form = null; st.confirm = null; st.error = '';
    el.hidden = false;
    render();
    refresh();
    clearInterval(timer);
    timer = setInterval(() => { if (!st.form) refresh(); }, 10000);
  }

  function close() {
    if (!el) return;
    el.hidden = true;
    clearInterval(timer); timer = null;
    st.form = null;
  }

  function render() {
    if (!el || el.hidden) return;
    const t = T();
    const [left, right] = el.querySelectorAll('.sheet-head button');
    const title = el.querySelector('#scTitle');
    const body = el.querySelector('.sc-body');
    if (st.form) {
      title.textContent = st.form.editing ? t.edit : t.newOne;
      left.textContent = t.cancel;
      right.textContent = t.save;
      right.disabled = st.saving;
      right.hidden = false;
      body.innerHTML = renderForm(t);
      return;
    }
    title.textContent = t.title;
    left.textContent = t.close;
    right.textContent = t.add;
    right.disabled = false;
    body.innerHTML = renderList(t);
  }

  function renderList(t) {
    const d = st.data;
    const err = st.error ? `<div class="nw-error">${esc(st.error)}</div>` : '';
    if (!d) return `${err}<div class="sc-empty">${esc(t.loading)}</div>`;
    // An older core sends no first_mate: say nothing rather than "off".
    const fm = d.first_mate || { running: true };
    const banner = !fm.running
      ? `<div class="sc-banner"><span>${esc(t.off)}</span><button type="button" data-act="turn-on">${esc(t.turnOn)}</button></div>`
      : fm.paused ? `<div class="sc-banner"><span>${esc(t.paused)}</span></div>` : '';
    const jobs = d.schedules || [];
    const rows = jobs.map((j) => renderRow(j, t)).join('');
    const invalid = (d.invalid || []).map((i) => `<div class="sc-invalid">schedules.yml #${esc(i.index)} ${esc(i.name || '')}</div>`).join('');
    return `${banner}${err}${rows || `<div class="sc-empty">${esc(t.empty)}</div>`}${invalid}<div class="sc-pad"></div>`;
  }

  function renderRow(j, t) {
    const now = Date.now() / 1000;
    const zh = ctx.zh();
    const n = esc(j.name);
    const kind = j.kind === 'project' ? esc(base(j.repo)) : esc(t.research);
    const status = t.status[j.status] || j.status;
    const next = j.status === 'enabled' && j.next_run ? `<span>${esc(t.next)} ${esc(when(j.next_run, now, zh))}</span>` : '';
    const lr = j.last_run;
    let last = '';
    if (lr) {
      const how = lr.timed_out ? t.timedOut : lr.ok === false ? t.failed : lr.finished ? t.ok : t.running;
      const at = lr.started ? when(lr.started, now, zh) : '';
      const openBtn = lr.pane_session_key || lr.worktree_path
        ? `<button type="button" data-act="open" data-name="${n}">${esc(t.open)}</button>` : '';
      last = `<div class="sc-last"><span>${esc(t.last)} ${esc(at)} · ${esc(how)}</span>${openBtn}`
        + (lr.summary ? `<div class="sc-summary">${esc(lr.summary)}</div>` : '') + '</div>';
    }
    const busy = st.busy.has(j.name);
    const del = st.confirm === j.name ? t.confirmDel : t.del;
    return `<div class="sc-row${j.enabled ? '' : ' off'}">`
      + `<div class="sc-top"><div class="sc-name"><b>${n}</b><span class="sc-kind">${kind}</span></div>`
      + `<label class="sc-switch"><input type="checkbox" data-act="toggle" data-name="${n}"${j.enabled ? ' checked' : ''}${busy ? ' disabled' : ''}><i></i></label></div>`
      + `<div class="sc-meta"><span>${esc(j.when_text || j.cron || j.at || '')}</span><span class="sc-status s-${esc(j.status)}">${esc(status)}</span>`
      + (j.running ? `<span class="sc-running">${esc(t.running)}</span>` : '') + `${next}</div>`
      + `<div class="sc-brief" title="${esc(j.brief)}">${esc(j.brief)}</div>${last}`
      + `<div class="sc-actions"><button type="button" data-act="run" data-name="${n}"${busy || j.running ? ' disabled' : ''}>${esc(t.runNow)}</button>`
      + `<button type="button" data-act="edit" data-name="${n}">${esc(t.editBtn)}</button>`
      + `<button type="button" class="danger" data-act="delete" data-name="${n}">${esc(del)}</button></div></div>`;
  }

  function chips(field, items, on) {
    return `<div class="nw-chips">${items.map(([v, label]) => `<button type="button" data-act="pick" data-field="${field}" data-value="${esc(v)}"${String(v) === String(on) ? ' class="on"' : ''}>${esc(label)}</button>`).join('')}</div>`;
  }

  function renderForm(t) {
    const f = st.form;
    const o = st.options || {};
    const repos = o.repos || [];
    const names = repos.map((r) => r.name);
    const out = [];
    out.push(`<div class="sheet-label">${esc(t.name)}</div><input class="sc-input" data-field="name" value="${esc(f.name)}"${f.editing ? ' disabled' : ''} autocapitalize="off" autocorrect="off" spellcheck="false" placeholder="daily-tests">`);
    out.push(`<div class="sheet-label">${esc(t.type)}</div>${chips('kind', [['research', t.research], ['project', t.project]], f.kind)}`);
    out.push(`<div class="sheet-hint">${esc(f.kind === 'project' ? t.projectHint : t.researchHint)}</div>`);
    if (f.kind === 'project') {
      const list = !st.options ? `<span class="muted">${esc(t.loading)}</span>`
        : repos.length ? repos.map((r) => {
          const dup = names.filter((n) => n === r.name).length > 1;
          const label = dup ? `<span class="nw-name"><span>${esc(r.name)}</span><span class="nw-path">${esc(r.path)}</span></span>` : esc(r.name);
          return `<button type="button" data-act="pick" data-field="repo" data-value="${esc(r.path)}"${r.path === f.repo ? ' class="on"' : ''}>${label}</button>`;
        }).join('') : `<span class="muted">${esc(t.noProjects)}</span>`;
      out.push(`<div class="sheet-label">${esc(t.projectLabel)}</div><div class="nw-list">${list}</div>`);
      out.push(`<div class="sheet-label">${esc(t.agent)}</div>${chips('agent', [['', t.dflt], ...(o.agents || []).map((a) => [a.id, a.label])], f.agent)}`);
    }
    out.push(`<div class="sheet-label">${esc(t.when)}</div>${chips('preset', PRESETS.map((p) => [p, t.presets[p]]), f.preset)}`);
    if (f.preset === 'cron') {
      out.push(`<div class="sheet-label">${esc(t.cron)}</div><input class="sc-input mono" data-field="cron" value="${esc(f.cron)}" placeholder="0 9 * * 1-5" autocapitalize="off" spellcheck="false">`);
    } else {
      if (f.preset === 'weekly') out.push(chips('dow', [1, 2, 3, 4, 5, 6, 0].map((d) => [d, t.days[d]]), f.dow));
      if (f.preset === 'monthly') out.push(`<div class="sheet-label">${esc(t.day)}</div><input class="sc-input" type="number" min="1" max="31" data-field="dom" value="${f.dom}">`);
      if (f.preset === 'once') out.push(`<div class="sheet-label">${esc(t.date)}</div><input class="sc-input" type="date" data-field="date" value="${esc(f.date)}">`);
      out.push(`<div class="sheet-label">${esc(t.time)}</div><input class="sc-input" type="time" data-field="time" value="${pad(f.hour)}:${pad(f.minute)}">`);
    }
    out.push(`<div class="sheet-label">${esc(t.brief)}</div><textarea class="sc-input sc-brief-in" data-field="brief" rows="4">${esc(f.brief)}</textarea>`);
    out.push(`<div class="sheet-label">${esc(t.minutes)}</div><input class="sc-input" type="number" min="1" max="600" data-field="maxMinutes" value="${f.maxMinutes}">`);
    out.push(`<div class="nw-error"${st.error ? '' : ' hidden'}>${esc(st.error)}</div><div class="sc-pad"></div>`);
    return out.join('');
  }

  // Typing must not re-render (it would drop the caret): fields only store.
  function onInput(ev) {
    const f = st.form;
    const field = ev.target.dataset && ev.target.dataset.field;
    if (!f || !field) return;
    const v = ev.target.value;
    if (field === 'time') {
      const m = /^(\d{1,2}):(\d{2})/.exec(v);
      if (m) { f.hour = +m[1]; f.minute = +m[2]; }
    } else if (field === 'dom' || field === 'maxMinutes') f[field] = parseInt(v, 10) || 0;
    else f[field] = v;
  }

  function job(name) { return ((st.data && st.data.schedules) || []).find((j) => j.name === name); }

  function startForm(j) {
    st.form = formOf(j, today());
    st.error = '';
    render();
    if (!st.options) call('worktree.options', {}, (res) => { st.options = res || { repos: [], agents: [] }; render(); });
    else if (st.form.kind === 'project' && !st.form.repo && st.options.repos && st.options.repos.length === 1) st.form.repo = st.options.repos[0].path;
  }

  function save() {
    const f = st.form;
    const bad = problem(f, T());
    if (bad) { st.error = bad; render(); return; }
    st.saving = true;
    render();
    call(f.editing ? 'schedule.update' : 'schedule.add', jobOf(f), (res) => {
      st.saving = false;
      if (res) { st.form = null; refresh(); }
      render();
    });
  }

  function act(name, method, params) {
    st.busy.add(name);
    render();
    call(method, params, (res) => {
      st.busy.delete(name);
      if (res && method === 'schedule.run_now') ctx.toast(T().running);
      refresh();
    });
  }

  function onClick(ev) {
    if (ev.target === el) { close(); return; }
    const b = ev.target.closest('[data-act]');
    if (!b) return;
    const name = b.dataset.name;
    switch (b.dataset.act) {
      case 'left': if (st.form) { st.form = null; st.error = ''; render(); } else close(); break;
      case 'right': if (st.form) save(); else startForm(null); break;
      case 'turn-on': close(); ctx.turnOn(); break;
      case 'toggle': act(name, 'schedule.set_enabled', { name, enabled: b.checked }); break;
      case 'run': act(name, 'schedule.run_now', { name }); break;
      case 'edit': { const j = job(name); if (j) startForm(j); break; }
      case 'delete':
        if (st.confirm !== name) { st.confirm = name; render(); setTimeout(() => { if (st.confirm === name) { st.confirm = null; render(); } }, 4000); break; }
        st.confirm = null;
        act(name, 'schedule.remove', { name });
        break;
      case 'open': {
        const lr = (job(name) || {}).last_run || {};
        close();
        ctx.openPane(lr.pane_session_key, lr.worktree_path);
        break;
      }
      case 'pick': {
        const f = st.form, field = b.dataset.field, v = b.dataset.value;
        if (!f) break;
        f[field] = field === 'dow' ? +v : v;
        if (field === 'kind' && v === 'project' && !f.repo && st.options && st.options.repos && st.options.repos.length === 1) f.repo = st.options.repos[0].path;
        render();
        break;
      }
    }
  }

  return { presetOf, cronOf, jobOf, formOf, problem, validName, when, STR, open, close, refresh,
    isOpen: () => !!el && !el.hidden };
});
