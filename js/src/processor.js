// The AudioWorkletProcessor that plays focusscore. Load it with
// `context.audioWorklet.addModule(...)`; `index.js` does it for you.
//
// processorOptions: { module: WebAssembly.Module, request }.
// Messages in:  {type: 'skip', seconds} | {type: 'marks'}
// Messages out: {type: 'position', position, length, current} about four
//               times a second, {type: 'marks', marks} when asked.

import { FocusScoreSound } from './sound.js';

/** How often the position is told, frames. */
const TELL_EVERY = 12000;

export class FocusScoreProcessor extends AudioWorkletProcessor {
  constructor(options) {
    super();
    const { module, request } = options.processorOptions;
    this.sound = new FocusScoreSound(module, request);
    this.spare = new Float32Array(128);
    this.untold = 0;
    this.port.onmessage = ({ data }) => {
      if (data?.type === 'skip') {
        this.sound.skipTo(data.seconds);
        this.tell();
      } else if (data?.type === 'marks') {
        this.port.postMessage({ type: 'marks', marks: this.sound.marks() });
      }
    };
  }

  process(_inputs, outputs) {
    const out = outputs[0];
    const left = out[0];
    if (!left) return true;
    let right = out[1];
    if (!right) {
      if (this.spare.length !== left.length) this.spare = new Float32Array(left.length);
      right = this.spare;
    }
    this.sound.fill(left, right);
    this.untold += left.length;
    if (this.untold >= TELL_EVERY) this.tell();
    return true;
  }

  tell() {
    this.untold = 0;
    this.port.postMessage({
      type: 'position',
      position: this.sound.position,
      length: this.sound.length,
      current: this.sound.current(),
    });
  }
}

registerProcessor('focusscore', FocusScoreProcessor);
