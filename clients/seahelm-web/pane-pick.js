// Which pane a worktree opens on, and what a worktree row says about itself.
//
// The fleet list stops at the worktree: panes are chosen in the detail, from
// the tabs above the timeline or terminal. So opening a worktree has to land on
// one of its panes without being told which — and the useful answer is the one
// that wants you. A Codex pane waiting on a permission prompt beside a Claude
// that is happily running is why you tapped the row; opening on the Claude
// would make you hunt for it.
//
// Order: a decision that needs you (a question to answer, a page card, a
// suggestion tagged `[waiting]`), then the pane last selected in this
// worktree, then next steps on offer (an untagged suggestion), then waiting on
// you, then failed, then finished but unread, then running, then whatever
// comes first. A decision that needs you outranks everything because it
// arrives as the agent stops — its pane reads idle, and ranking by status
// alone opened the worktree on a busy neighbour with the card nowhere in
// sight. The pane last selected comes next: coming back to a worktree lands
// where you left it. A suggestion that only offers next steps asks for
// nobody, so it does not pull you off that pane; it still beats statuses.
//
// Nothing here knows about the DOM; statuses are whatever normStatus produced.
(function (root, factory) {
  const api = factory();
  if (typeof module === 'object' && module.exports) module.exports = api;
  else root.SeahelmPanePick = api;
})(typeof self !== 'undefined' ? self : this, function () {
  'use strict';

  // `unread` is idle with a finished turn nobody has looked at: something to
  // read, so above the work still in flight.
  const RANK = { waiting: 1, failed: 2, unread: 3, running: 4 };

  /**
   * @param {Array<[string, {status:string, decision?:boolean, offer?:boolean}]>} panes
   *   [key, pane] in display order; `decision` a card that needs the user,
   *   `offer` an untagged suggestion
   * @param {string|null} lastKey  the pane last shown for this worktree
   * @returns {string|null} the key to open on
   */
  function pickPane(panes, lastKey) {
    if (!Array.isArray(panes) || !panes.length) return null;
    const decided = panes.find(([, pane]) => pane && pane.decision);
    if (decided) return decided[0];
    if (lastKey && panes.some(([key]) => key === lastKey)) return lastKey;
    const offered = panes.find(([, pane]) => pane && pane.offer);
    if (offered) return offered[0];
    let best = null, bestRank = 99;
    for (const [key, pane] of panes) {
      const rank = RANK[pane && pane.status];
      if (rank !== undefined && rank < bestRank) { best = key; bestRank = rank; }
    }
    return best !== null ? best : panes[0][0];
  }

  // What the row spells out beside its dot, so the state is never colour alone.
  const STATUS_LABEL = {
    running: 'Running', waiting: 'Needs you', failed: 'Error',
    done: 'Exited', idle: 'Idle', unread: 'Finished', unknown: '',
  };

  function statusLabel(status) {
    return STATUS_LABEL[status] ?? '';
  }

  /** What a row or tab says when one of its panes holds an open decision —
   *  which speaks louder than its status. `null` when there is none. */
  function decisionLabel(kind) {
    if (kind === 'question') return 'Needs you';
    if (kind === 'suggest') return 'Suggestion';
    if (kind === 'page') return 'Page';
    return null;
  }

  /** Panes a `?pane=` share link is allowed to show. No key means the whole
   *  fleet. A key keeps the pane whose session key or id matches, and nothing
   *  else — the shared page is that pane alone. */
  function panesMatchingShare(panes, shareKey) {
    if (!shareKey) return panes || [];
    return (panes || []).filter((p) => {
      const key = p.pane_session_key || p.pane_id;
      return key === shareKey || p.pane_id === shareKey;
    });
  }

  /** Whether a pane's open decision (card-model.js's `toDecision`) needs the
   *  user: a question or a page does, a suggestion only when tagged
   *  `[waiting]` (`card.waiting`). */
  function needsUser(decision) {
    if (!decision) return false;
    if (decision.type === 'suggest') return !!(decision.card && decision.card.waiting === true);
    return true;
  }

  return { pickPane, needsUser, statusLabel, decisionLabel, STATUS_LABEL, panesMatchingShare };
});
