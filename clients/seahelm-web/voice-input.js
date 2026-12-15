// The composer's microphone. The page records what the user says, decodes
// it here — whatever the browser recorded, webm/Opus in Chrome, mp4/AAC in
// Safari — into 16 kHz mono 16-bit WAV, and sends that to the gateway
// (`voice.transcribe`), where whisper.cpp writes it down on the Mac. The
// words go into the field at the caret for the user to read before sending:
// a misheard order to an agent costs more than a tap.
//
// `encodeWav`, `insertWords`, `clockLabel` and `available` know nothing of the
// DOM and are tested in node; `Recorder` and `toWav` need a browser.
(function (root, factory) {
  const api = factory();
  if (typeof module === 'object' && module.exports) module.exports = api;
  else root.SeahelmVoice = api;
})(typeof self !== 'undefined' ? self : this, function () {
  'use strict';

  // What whisper reads.
  const RATE = 16000;
  // The longest recording: the gateway's socket takes one message of it
  // (2 minutes of 16-bit 16 kHz is 3.8 MB, 5 MB as base64).
  const MAX_SECONDS = 120;

  /** Whether the gateway offers voice: its `voice` state on sign-in is
   *  anything but off, missing (an older gateway) or unbuilt. */
  function offered(state) {
    return typeof state === 'string' && !['off', 'unavailable', ''].includes(state);
  }

  /** Whether this page can record: a secure context (https, or localhost)
   *  with getUserMedia and MediaRecorder. Over plain http to a LAN or
   *  Tailscale address the browser gives no microphone at all. */
  function available(env) {
    const e = env || (typeof window !== 'undefined' ? window : {});
    return !!(e.isSecureContext && e.navigator && e.navigator.mediaDevices &&
      typeof e.navigator.mediaDevices.getUserMedia === 'function' && typeof e.MediaRecorder === 'function');
  }

  /** `samples` (floats in −1…1, mono, at `rate`) as a 16-bit PCM WAV file. */
  function encodeWav(samples, rate) {
    const n = samples.length;
    const buf = new ArrayBuffer(44 + n * 2);
    const v = new DataView(buf);
    const text = (at, s) => { for (let i = 0; i < s.length; i++) v.setUint8(at + i, s.charCodeAt(i)); };
    text(0, 'RIFF'); v.setUint32(4, 36 + n * 2, true); text(8, 'WAVE');
    text(12, 'fmt '); v.setUint32(16, 16, true); v.setUint16(20, 1, true); v.setUint16(22, 1, true);
    v.setUint32(24, rate, true); v.setUint32(28, rate * 2, true); v.setUint16(32, 2, true); v.setUint16(34, 16, true);
    text(36, 'data'); v.setUint32(40, n * 2, true);
    for (let i = 0; i < n; i++) {
      const s = Math.max(-1, Math.min(1, samples[i]));
      v.setInt16(44 + i * 2, s < 0 ? s * 0x8000 : s * 0x7fff, true);
    }
    return buf;
  }

  const CJK = /[　-〿぀-ヿ㐀-鿿豈-﫿＀-￯]/;

  /** `words` put into `value` in place of the selection `start`…`end`, with
   *  a space where two Latin words would otherwise run together (none next
   *  to Chinese or Japanese, none at a line's edge). The new text and where
   *  the caret goes. */
  function insertWords(value, start, end, words) {
    const w = String(words || '').trim();
    const before = value.slice(0, start);
    const after = value.slice(end);
    if (!w) return { value, caret: end };
    const prev = before.slice(-1);
    const next = after.slice(0, 1);
    const gapBefore = prev && !/\s/.test(prev) && !CJK.test(prev) && !CJK.test(w[0]) ? ' ' : '';
    const gapAfter = next && !/\s/.test(next) && !CJK.test(next) && !CJK.test(w[w.length - 1]) ? ' ' : '';
    const inserted = gapBefore + w + gapAfter;
    return { value: before + inserted + after, caret: before.length + gapBefore.length + w.length };
  }

  /** "0:07", for the recording clock. */
  function clockLabel(ms) {
    const s = Math.max(0, Math.floor(ms / 1000));
    return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
  }

  /** One recording at a time: `start` asks for the microphone (the browser
   *  asks the user the first time), `stop` resolves the WAV, `cancel` drops
   *  it. The track is let go as soon as recording ends, so the browser's
   *  "microphone in use" mark goes away. */
  class Recorder {
    constructor() { this.rec = null; this.stream = null; this.chunks = []; this.startedAt = 0; }

    get recording() { return !!this.rec; }

    async start() {
      if (this.rec) return;
      this.stream = await navigator.mediaDevices.getUserMedia({ audio: { echoCancellation: true, noiseSuppression: true, channelCount: 1 } });
      this.chunks = [];
      this.rec = new MediaRecorder(this.stream);
      this.rec.ondataavailable = (e) => { if (e.data && e.data.size) this.chunks.push(e.data); };
      this.rec.start();
      this.startedAt = Date.now();
    }

    /** The recording as WAV bytes (an ArrayBuffer). */
    stop() {
      const rec = this.rec;
      if (!rec) return Promise.reject(new Error('not recording'));
      return new Promise((resolve, reject) => {
        rec.onstop = async () => {
          const type = rec.mimeType || (this.chunks[0] && this.chunks[0].type) || '';
          const blob = new Blob(this.chunks, { type });
          this.release();
          try {
            resolve(await toWav(blob));
          } catch (e) {
            reject(e);
          }
        };
        rec.onerror = (e) => { this.release(); reject(e.error || e); };
        rec.stop();
      });
    }

    cancel() {
      if (!this.rec) return;
      this.rec.onstop = null;
      try { this.rec.stop(); } catch (e) {}
      this.release();
    }

    release() {
      if (this.stream) this.stream.getTracks().forEach((t) => t.stop());
      this.stream = null;
      this.rec = null;
      this.chunks = [];
    }
  }

  /** A recorded Blob as 16 kHz mono WAV: decoded by the browser, mixed down
   *  and resampled by an OfflineAudioContext. */
  async function toWav(blob) {
    const Ctx = self.AudioContext || self.webkitAudioContext;
    const ctx = new Ctx();
    let decoded;
    try {
      const bytes = await blob.arrayBuffer();
      decoded = await new Promise((resolve, reject) => {
        // Safari before 14.1 knows only the callback form.
        const p = ctx.decodeAudioData(bytes, resolve, reject);
        if (p && p.then) p.then(resolve, reject);
      });
    } finally {
      if (ctx.close) ctx.close().catch(() => {});
    }
    const OfflineCtx = self.OfflineAudioContext || self.webkitOfflineAudioContext;
    const frames = Math.max(1, Math.ceil(decoded.duration * RATE));
    const off = new OfflineCtx(1, frames, RATE);
    const src = off.createBufferSource();
    src.buffer = decoded;
    src.connect(off.destination);
    src.start();
    const mixed = await off.startRendering();
    return encodeWav(mixed.getChannelData(0), RATE);
  }

  /** An ArrayBuffer as base64, a slice at a time (one big apply overflows). */
  function toBase64(buf) {
    const bytes = new Uint8Array(buf);
    let s = '';
    for (let i = 0; i < bytes.length; i += 0x8000) s += String.fromCharCode.apply(null, bytes.subarray(i, i + 0x8000));
    return typeof btoa === 'function' ? btoa(s) : Buffer.from(s, 'binary').toString('base64');
  }

  return { RATE, MAX_SECONDS, offered, available, encodeWav, insertWords, clockLabel, toBase64, Recorder };
});
