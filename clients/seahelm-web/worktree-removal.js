// A worktree being deleted from the list: shown as "Deleting…" until the
// delete answers, then kept off the list.
//
// `worktree.delete` runs in seahelm-core, which ends the worktree's panes as
// it goes, so the row lost its panes, and with them its place in the list,
// before the delete had even answered. Then the desktop app, which still held
// those panes, mirrored them back into the core on its next sync, and the row
// came back until the app noticed they were gone. So, while it runs, the row
// stays put with its last known look, marked as deleting; once deleted it is
// hidden for as long as anything stale may still name it.
(function (root, factory) {
  const api = factory();
  if (typeof module === 'object' && module.exports) module.exports = api;
  else root.SeahelmWorktreeRemoval = api;
})(typeof self !== 'undefined' ? self : this, function () {
  'use strict';

  /** How long a deleted worktree stays hidden at least: past the desktop's
   *  next sync and a snapshot or two after it. */
  const SETTLE_MS = 15000;
  /** And at most, whatever still names it: a worktree made again at the same
   *  path must show up. */
  const MAX_MS = 5 * 60 * 1000;

  /**
   * @param {object} [o]
   * @param {()=>number} [o.now]
   */
  function createRemovals(o = {}) {
    const now = o.now || (() => Date.now());
    // path → { phase: 'deleting' | 'gone', row, at }
    const byPath = new Map();

    return {
      /** The user confirmed a delete of `row`. */
      begin(row) {
        byPath.set(row.path, { phase: 'deleting', row, at: now() });
      },
      /** The delete was refused or failed: the row is itself again. */
      fail(path) {
        byPath.delete(path);
      },
      /** The delete answered success. */
      done(path) {
        const e = byPath.get(path);
        byPath.set(path, { phase: 'gone', row: e && e.row, at: now() });
      },
      isDeleting(path) {
        const e = byPath.get(path);
        return !!e && e.phase === 'deleting';
      },
      /**
       * The rows to draw, from the rows the panes and worktrees make up now:
       * a deleting row marked `deleting` (its last known row when the panes
       * are already gone), a deleted one left out.
       */
      apply(rows) {
        if (!byPath.size) return rows;
        const t = now();
        const present = new Set(rows.map(r => r.path));
        for (const [path, e] of [...byPath]) {
          if (e.phase !== 'gone') continue;
          const age = t - e.at;
          if (age > MAX_MS || (age > SETTLE_MS && !present.has(path))) byPath.delete(path);
        }
        const out = [];
        for (const r of rows) {
          const e = byPath.get(r.path);
          if (!e) out.push(r);
          else if (e.phase === 'deleting') out.push(Object.assign({}, r, { deleting: true }));
        }
        for (const [path, e] of byPath) {
          if (e.phase === 'deleting' && !present.has(path) && e.row) {
            out.push(Object.assign({}, e.row, { deleting: true }));
          }
        }
        return out;
      },
    };
  }

  return { createRemovals, SETTLE_MS, MAX_MS };
});
