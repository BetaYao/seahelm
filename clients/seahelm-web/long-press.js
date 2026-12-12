// Long press → a row's menu, the touch screen's right click.
//
// A finger held still on a row for `delay` ms opens its menu; moving past
// `slop` px first is a scroll and opens nothing. The click the browser sends
// when that finger lifts must not also open the row, so `takeClick()` answers
// true once after a press fired, and the row's click handler drops it.
//
// Mouse input is not a press here: a mouse has a right button, which the page
// takes through `contextmenu`. Android also sends `contextmenu` on a long
// press; `fire` is guarded so the two never open the menu twice.
(function (root, factory) {
  const api = factory();
  if (typeof module === 'object' && module.exports) module.exports = api;
  else root.SeahelmLongPress = api;
})(typeof self !== 'undefined' ? self : this, function () {
  'use strict';

  /**
   * @param {object} o
   * @param {(x:number, y:number)=>void} o.fire   the press held long enough
   * @param {number} [o.delay=450]
   * @param {number} [o.slop=10]
   * @param {(fn:()=>void, ms:number)=>any} [o.setTimer]
   * @param {(t:any)=>void} [o.clearTimer]
   */
  function createLongPress(o) {
    const delay = o.delay == null ? 450 : o.delay;
    const slop = o.slop == null ? 10 : o.slop;
    const setTimer = o.setTimer || ((fn, ms) => setTimeout(fn, ms));
    const clearTimer = o.clearTimer || ((t) => clearTimeout(t));

    let timer = null;
    let x0 = 0, y0 = 0;
    let fired = false;        // this press opened the menu
    let swallow = false;      // the next click belongs to it

    const cancel = () => {
      if (timer != null) clearTimer(timer);
      timer = null;
    };
    const open = (x, y) => {
      cancel();
      if (fired) return;
      fired = true;
      swallow = true;
      o.fire(x, y);
    };

    return {
      /** pointerdown. `kind` is the event's pointerType. */
      down(kind, x, y) {
        cancel();
        fired = false;
        swallow = false;
        if (kind === 'mouse') return;
        x0 = x; y0 = y;
        timer = setTimer(() => { timer = null; open(x0, y0); }, delay);
      },
      move(x, y) {
        if (timer != null && Math.hypot(x - x0, y - y0) > slop) cancel();
      },
      /** pointerup / pointercancel: a press let go early is a tap. The press
       *  is over either way, so a later right click opens the menu again. */
      up() { cancel(); fired = false; },
      /** contextmenu: a right click, or Android's own long press. */
      contextmenu(x, y) {
        if (fired) return;
        open(x, y);
      },
      /** For the row's click handler: true once after a press opened the menu. */
      takeClick() {
        const s = swallow;
        swallow = false;
        return s;
      },
    };
  }

  return { createLongPress };
});
