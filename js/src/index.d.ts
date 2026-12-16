export const RATE: 48000;

export interface FocusRequest {
  seed: number | bigint;
  ambiance: 'music' | 'brown' | 'coherence' | 'meditation' | 'hypnosis' | 'sleep';
  pomodoro: boolean;
  beat: boolean;
}

export interface Mark {
  at: number;
  name: string;
}

export interface Position {
  position: number;
  length: number | null;
  current: Mark | null;
}

export interface Playing {
  context: AudioContext;
  node: AudioWorkletNode;
  skipTo(seconds: number): void;
  marks(): Promise<Mark[]>;
  pause(): Promise<void>;
  resume(): Promise<void>;
  stop(): void;
}

export function playFocusScore(options: {
  request: FocusRequest;
  wasm: string | URL;
  processor?: string | URL;
  context?: AudioContext;
  destination?: AudioNode;
  onPosition?: (state: Position) => void;
}): Promise<Playing>;
