// The browser side against the real module: build it first (`make wasm`).
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { FocusScoreSound } from '../src/sound.js';

const wasm = process.env.FOCUSSCORE_WASM
  ?? new URL('../../target/wasm32-unknown-unknown/release/focusscore_ffi.wasm', import.meta.url);
const module = new WebAssembly.Module(readFileSync(wasm));
const pomodoro = { seed: 5, ambiance: 'music', pomodoro: true, beat: true };

function play(sound, frames, block) {
  const left = new Float32Array(frames);
  const right = new Float32Array(frames);
  for (let at = 0; at < frames; at += block) {
    const n = Math.min(block, frames - at);
    sound.fill(left.subarray(at, at + n), right.subarray(at, at + n));
  }
  return [left, right];
}

test('a pomodoro plays, tells its blocks and skips to the next', () => {
  const sound = new FocusScoreSound(module, pomodoro);
  assert.equal(sound.rate, 48000);
  play(sound, 48000 * 3, 128);
  assert.ok(Math.abs(sound.position - 3) < 1e-9);
  assert.equal(sound.length, 130 * 60 + 8);
  const marks = sound.marks();
  assert.equal(marks.length, 9);
  assert.deepEqual(marks[1], { at: 1500, name: 'pause 1' });
  assert.equal(sound.current().name, 'work 1');
  sound.skipTo(1500);
  assert.equal(sound.current().name, 'pause 1');
  const [left] = play(sound, 4800, 128);
  assert.ok(left.some((s) => s !== 0));
  sound.free();
});

test('F7: the worklet\'s 128-frame quanta give the same sound as long blocks', () => {
  const [a] = play(new FocusScoreSound(module, pomodoro), 48000 * 2, 128);
  const [b] = play(new FocusScoreSound(module, pomodoro), 48000 * 2, 5000);
  assert.deepEqual(a, b);
});

test('an endless sound has no end and no blocks', () => {
  const sound = new FocusScoreSound(module, { seed: 1, ambiance: 'brown', pomodoro: false, beat: false });
  assert.equal(sound.length, null);
  assert.deepEqual(sound.marks(), []);
  assert.equal(sound.current(), null);
});

test('the processor fills both channels and tells its position', async () => {
  const sent = [];
  globalThis.AudioWorkletProcessor = class {
    constructor() {
      this.port = { postMessage: (m) => sent.push(m), onmessage: null };
    }
  };
  let registered;
  globalThis.registerProcessor = (name, cls) => { registered = { name, cls }; };
  await import('../src/processor.js');
  assert.equal(registered.name, 'focusscore');
  const processor = new registered.cls({ processorOptions: { module, request: pomodoro } });
  const out = [[new Float32Array(128), new Float32Array(128)]];
  for (let i = 0; i < 400; i++) assert.equal(processor.process([], out), true);
  assert.ok(out[0][0].some((s) => s !== 0));
  const told = sent.filter((m) => m.type === 'position');
  assert.ok(told.length >= 4);
  assert.equal(told.at(-1).current.name, 'work 1');
  processor.port.onmessage({ data: { type: 'skip', seconds: 1500 } });
  assert.equal(sent.at(-1).current.name, 'pause 1');
  processor.port.onmessage({ data: { type: 'marks' } });
  assert.equal(sent.at(-1).marks.length, 9);
  // A mono output still plays.
  assert.equal(processor.process([], [[new Float32Array(128)]]), true);
});
