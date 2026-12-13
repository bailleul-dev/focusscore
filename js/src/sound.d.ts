import type { FocusRequest, Mark } from './index';

export class FocusScoreSound {
  constructor(module: WebAssembly.Module, request: FocusRequest);
  readonly rate: number;
  fill(left: Float32Array, right: Float32Array): void;
  readonly position: number;
  readonly length: number | null;
  skipTo(seconds: number): void;
  marks(): Mark[];
  current(): Mark | null;
  free(): void;
}
