// voice-input-test.js — the composer's microphone: WAV out, words in.
//
// Run:  node devbroker/voice-input-test.js
'use strict';

const { RATE, HOLD_MS, offered, available, encodeWav, insertWords, clockLabel, toBase64, Downsampler, toPcm16, pressOutcome } = require('../voice-input.js');

let pass = 0, fail = 0;
const check = (ok, name, extra = '') => {
  if (ok) { pass++; console.log(`  ok   ${name}`); }
  else { fail++; console.log(`  FAIL ${name} ${extra}`); }
};

console.log('voice input');

// The WAV the gateway's `audio::wav_to_pcm` reads.
const wav = new DataView(encodeWav(new Float32Array([0, 0.5, -1, 2]), RATE));
const tag = (at) => String.fromCharCode(...[0, 1, 2, 3].map((i) => wav.getUint8(at + i)));
check(tag(0) === 'RIFF' && tag(8) === 'WAVE' && tag(12) === 'fmt ' && tag(36) === 'data', 'a RIFF/WAVE file with fmt and data');
check(wav.getUint16(20, true) === 1 && wav.getUint16(22, true) === 1 && wav.getUint32(24, true) === 16000 && wav.getUint16(34, true) === 16,
  'PCM, mono, 16 kHz, 16-bit');
check(wav.getUint32(40, true) === 8 && wav.byteLength === 52, 'the data size is two bytes a sample');
check(wav.getInt16(46, true) === 16383 && wav.getInt16(48, true) === -32768, 'samples scale to 16 bits');
check(wav.getInt16(50, true) === 32767, 'a sample past 1 is clipped, not wrapped');

let r = insertWords('', 0, 0, ' 把测试跑一遍 ');
check(r.value === '把测试跑一遍' && r.caret === 6, 'into an empty field, trimmed');
r = insertWords('run', 3, 3, 'the tests');
check(r.value === 'run the tests' && r.caret === 13, 'a space between Latin words');
r = insertWords('先', 1, 1, '跑测试');
check(r.value === '先跑测试', 'no space between Chinese');
r = insertWords('fix ', 4, 4, 'it');
check(r.value === 'fix it', 'no second space after one already there');
r = insertWords('a b', 1, 2, 'and');
check(r.value === 'a and b' && r.caret === 5, 'over a selection, with spaces both sides');
r = insertWords('PR', 0, 0, '合并');
check(r.value === '合并PR', 'none between Chinese and a following word');
r = insertWords('keep', 4, 4, '');
check(r.value === 'keep' && r.caret === 4, 'nothing heard changes nothing');

check(clockLabel(0) === '0:00' && clockLabel(7900) === '0:07' && clockLabel(125000) === '2:05', 'the clock reads m:ss');

check(offered('ready') && offered('fetching') && offered('absent') && offered('failed'), 'offered while voice is on');
check(!offered('off') && !offered('unavailable') && !offered(undefined), 'not offered while off, unbuilt or unknown');

const md = { getUserMedia() {} };
check(available({ isSecureContext: true, navigator: { mediaDevices: md }, MediaRecorder: function () {} }), 'a secure page with a recorder can record');
check(!available({ isSecureContext: false, navigator: { mediaDevices: md }, MediaRecorder: function () {} }), 'plain http to a LAN address cannot');
check(!available({ isSecureContext: true, navigator: {}, MediaRecorder: function () {} }), 'nor without getUserMedia');

const big = new Uint8Array(100000).map((_, i) => i & 255);
check(Buffer.from(toBase64(big.buffer), 'base64').equals(Buffer.from(big)), 'base64 survives a large buffer');

// Live recording: 48 kHz in, 16 kHz out, a chunk at a time.
const down = new Downsampler(48000, RATE);
const a = down.push(new Float32Array([0, 0.3, 0.6, 0.9, 0.9, 0.9, 1]));
check(a.length === 2 && Math.abs(a[0] - 0.3) < 1e-6 && Math.abs(a[1] - 0.9) < 1e-6, 'each output is the mean of three inputs');
const b = down.push(new Float32Array([1, 1, 0, 0, 0]));
check(b.length === 2 && b[0] === 1 && b[1] === 0, 'a sample left over carries into the next chunk');
const odd = new Downsampler(44100, RATE);
let n = 0;
for (let i = 0; i < 10; i++) n += odd.push(new Float32Array(4410)).length;
check(Math.abs(n - 16000) <= 1, 'one second at 44.1 kHz is one second at 16 kHz', String(n));
const pcm = new DataView(toPcm16(new Float32Array([0.5, -1, 2])));
check(pcm.byteLength === 6 && pcm.getInt16(0, true) === 16383 && pcm.getInt16(2, true) === -32768 && pcm.getInt16(4, true) === 32767,
  'PCM is little-endian 16-bit, clipped');

check(pressOutcome(100, 0, 0) === 'tap', 'a short press is a tap');
check(pressOutcome(HOLD_MS, 3, -10) === 'hold', 'held, a little wobble is still a hold');
check(pressOutcome(2000, 0, -70) === 'cancel', 'held and slid up cancels');
check(pressOutcome(2000, 130, 0) === 'cancel', 'held and slid far sideways cancels');
check(pressOutcome(2000, 0, 50) === 'hold', 'down a little does not');

console.log(`\n${pass} passed, ${fail} failed`);
process.exit(fail ? 1 : 0);
