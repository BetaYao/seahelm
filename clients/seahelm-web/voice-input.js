// The composer's microphone. With a gateway that streams (`voice_stream` at
// sign-in), `StreamRecorder` sends 16 kHz 16-bit PCM every half second
// (`voice.stream_append`) and the words so far come back as the user speaks
// (`voice.partial`); closing the stream gives the words that stay. With an
// older gateway, `Recorder` records the whole clip, decodes it here —
// webm/Opus in Chrome, mp4/AAC in Safari — into a 16 kHz mono WAV, and
// sends that (`voice.transcribe`). Either way whisper.cpp writes the words
// down on the Mac and they go into the field at the caret, for the user to
// read before sending — a misheard order to an agent costs more than a tap —
// unless the user chose to send on letting go of a held microphone.
//
// `encodeWav`, `insertWords`, `clockLabel`, `available`, `Downsampler`,
// `toPcm16` and `pressOutcome` know nothing of the DOM and are tested in
// node; `Recorder`, `StreamRecorder` and `toWav` need a browser.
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

  /** Sound at `from` Hz brought down to `to` Hz as it arrives, a chunk at a
   *  time: each output sample is the mean of the input samples it stands for
   *  (a box filter — enough to keep speech from aliasing). */
  class Downsampler {
    constructor(from, to) { this.step = from / to; this.next = this.step; this.at = 0; this.sum = 0; this.n = 0; }
    push(input) {
      const out = new Float32Array(Math.ceil((input.length + 1) / this.step) + 1);
      let k = 0;
      for (let i = 0; i < input.length; i++) {
        this.sum += input[i]; this.n++; this.at++;
        if (this.at >= this.next) { out[k++] = this.sum / this.n; this.sum = 0; this.n = 0; this.next += this.step; }
      }
      return out.subarray(0, k);
    }
  }

  /** Floats in −1…1 as little-endian 16-bit PCM. */
  function toPcm16(samples) {
    const buf = new ArrayBuffer(samples.length * 2);
    const v = new DataView(buf);
    for (let i = 0; i < samples.length; i++) {
      const s = Math.max(-1, Math.min(1, samples[i]));
      v.setInt16(i * 2, s < 0 ? s * 0x8000 : s * 0x7fff, true);
    }
    return buf;
  }

  // A press of the microphone held this long records until it is let go;
  // shorter is a tap, and recording goes on until the next one.
  const HOLD_MS = 350;
  // Held, the pointer moved this far up — or this far any way — cancels.
  const CANCEL_UP_PX = 60;
  const CANCEL_ANY_PX = 120;

  /** What a press of the microphone meant once let go or moved: `cancel`
   *  (slid away, as in a messaging app), `hold` (talked while holding), or
   *  `tap`. `dy` is negative upwards. */
  function pressOutcome(heldMs, dx, dy) {
    if (-dy >= CANCEL_UP_PX || Math.hypot(dx, dy) >= CANCEL_ANY_PX) return 'cancel';
    return heldMs >= HOLD_MS ? 'hold' : 'tap';
  }

  /** Records 16 kHz mono PCM and hands it on every half second
   *  (`onChunk(ArrayBuffer)`), so the Mac writes the words down while the
   *  user is still speaking. Taps the microphone through Web Audio, which
   *  every browser that has getUserMedia has (a ScriptProcessor: an
   *  AudioWorklet would need a module URL the page's policy may refuse). */
  class StreamRecorder {
    constructor(onChunk) { this.onChunk = onChunk; this.ctx = null; this.stream = null; this.timer = null; this.pending = []; this.startedAt = 0; this.samples = 0; }

    get recording() { return !!this.ctx; }

    async start() {
      if (this.ctx) return;
      // Made before the first await, while the press still counts as the
      // user's gesture: Safari keeps an AudioContext made later suspended.
      const Ctx = self.AudioContext || self.webkitAudioContext;
      const ctx = this.ctx = new Ctx();
      if (ctx.resume) ctx.resume().catch(() => {});
      this.startedAt = Date.now();
      let stream;
      try {
        stream = await navigator.mediaDevices.getUserMedia({ audio: { echoCancellation: true, noiseSuppression: true, channelCount: 1 } });
      } catch (e) {
        this.release();
        throw e;
      }
      if (this.ctx !== ctx) {   // cancelled while the browser asked
        stream.getTracks().forEach((t) => t.stop());
        const e = new Error('cancelled'); e.name = 'AbortError'; throw e;
      }
      this.stream = stream;
      const down = new Downsampler(ctx.sampleRate, RATE);
      const src = ctx.createMediaStreamSource(stream);
      const tap = ctx.createScriptProcessor(4096, 1, 1);
      const mute = ctx.createGain();
      mute.gain.value = 0;
      tap.onaudioprocess = (e) => {
        const out = down.push(e.inputBuffer.getChannelData(0));
        if (out.length) { this.pending.push(Float32Array.from(out)); this.samples += out.length; }
      };
      src.connect(tap); tap.connect(mute); mute.connect(ctx.destination);
      this.nodes = [src, tap, mute];
      this.timer = setInterval(() => this.flush(), 500);
    }

    flush() {
      if (!this.pending.length) return;
      const n = this.pending.reduce((a, b) => a + b.length, 0);
      const all = new Float32Array(n);
      let at = 0;
      for (const p of this.pending) { all.set(p, at); at += p.length; }
      this.pending = [];
      this.onChunk(toPcm16(all));
    }

    /** Hand on what is left and let the microphone go. */
    stop() { this.flush(); this.release(); }

    /** Let the microphone go, dropping what was not handed on. */
    cancel() { this.pending = []; this.release(); }

    release() {
      if (this.timer) clearInterval(this.timer);
      this.timer = null;
      for (const n of this.nodes || []) { try { n.disconnect(); } catch (e) {} }
      this.nodes = null;
      if (this.stream) this.stream.getTracks().forEach((t) => t.stop());
      this.stream = null;
      if (this.ctx && this.ctx.close) this.ctx.close().catch(() => {});
      this.ctx = null;
    }
  }

  /** An ArrayBuffer as base64, a slice at a time (one big apply overflows). */
  function toBase64(buf) {
    const bytes = new Uint8Array(buf);
    let s = '';
    for (let i = 0; i < bytes.length; i += 0x8000) s += String.fromCharCode.apply(null, bytes.subarray(i, i + 0x8000));
    return typeof btoa === 'function' ? btoa(s) : Buffer.from(s, 'binary').toString('base64');
  }

  return { RATE, MAX_SECONDS, HOLD_MS, offered, available, encodeWav, insertWords, clockLabel, toBase64, Recorder,
    Downsampler, toPcm16, pressOutcome, StreamRecorder };
});
