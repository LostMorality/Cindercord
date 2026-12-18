// SPDX-License-Identifier: GPL-3.0-or-later
// @api/AudioPlayer on phoenix.surfaces "audio". Discord's own sounds, http(s) URLs, base64 data
// URIs and file paths play through the host's player (Media Foundation + WASAPI on Windows);
// blob: URLs have no host to fetch them from and report an error. `speed` changes the sample
// rate, so it shifts pitch where a browser keeps it.

export type AudioProcessor = (data: PreprocessAudioData) => void;
export type AudioCallback = () => void;
export type AudioErrorHandler = (error: Error) => void;
export const audioProcessorFunctions: Record<string, AudioProcessor> = {};

export enum AudioType {
  URL = "url",
  DATA = "data-uri",
  BLOB = "blob",
  PATH = "file-path",
  DISCORD = "discord",
  OTHER = "other",
}

export interface PreprocessAudioData {
  audio: string;
  readonly type: AudioType;
  volume: number;
  speed: number;
}

export interface AudioPlayerOptions {
  volume?: number;
  speed?: number;
  preload?: boolean;
  persistent?: boolean;
  onEnded?: AudioCallback;
  onError?: AudioErrorHandler;
}

export interface AudioPlayerInterface {
  audio: string;
  readonly type: AudioType;
  readonly duration: Promise<number> | null;
  time: Promise<number> | null;
  paused: Promise<boolean> | null;
  muted: Promise<boolean> | null;
  volume: number;
  speed: number;
  preload: boolean;
  persistent: boolean;
  load(): void;
  loop(): void;
  play(): void;
  pause(): void;
  stop(restart?: boolean): void;
  restart(): void;
  seek(time: number): void;
  mute(): void;
  unmute(): void;
  delete(): void;
}

export interface Status {
  position_ms: number;
  duration_ms: number | null;
  paused: boolean;
  ended: boolean;
}

const clamp = (value: number, low: number, high: number) => Math.max(low, Math.min(high, Number.isFinite(value) ? value : low));

function report(what: string, e: unknown) {
  phoenix.log.warn(`[audio] ${what}:`, e instanceof Error ? e.message : String(e));
}

function audioCall(op: string, args?: unknown): unknown {
  const surfaces = phoenix.surfaces;
  if (!surfaces) throw new Error("audio needs a newer Phoenix");
  return surfaces.call("audio", op, args);
}

// One listener per event kind, routing by id to the players that are playing.
const ended = new Map<number, () => void>();
const failed = new Map<number, (error: string) => void>();
let listening = false;

function listen() {
  if (listening || !phoenix.surfaces) return;
  listening = true;
  try {
    phoenix.surfaces.on("audio", "playback-ended", (p: { id: number }) => {
      const done = ended.get(p.id);
      ended.delete(p.id);
      failed.delete(p.id);
      done?.();
    });
    phoenix.surfaces.on("audio", "playback-error", (p: { id: number; error: string }) => {
      const fail = failed.get(p.id);
      ended.delete(p.id);
      failed.delete(p.id);
      fail?.(p.error);
    });
  } catch (e) {
    report("events are unavailable", e);
  }
}

let defaultSounds: string[] | null = null;

/** Returns an array of all internal Discord audio filenames. */
export function defaultAudioNames(): string[] {
  if (defaultSounds) return defaultSounds;
  try {
    const names = audioCall("sounds");
    defaultSounds = Array.isArray(names) ? names.filter((n): n is string => typeof n === "string") : [];
  } catch (e) {
    report("Discord's sounds are unavailable", e);
    defaultSounds = [];
  }
  return defaultSounds;
}

export function identifyAudioType(audio: string): AudioType {
  if (defaultAudioNames().includes(audio)) return AudioType.DISCORD;
  try {
    const url = new URL(audio);
    if (url.protocol === "http:" || url.protocol === "https:") return AudioType.URL;
    if (url.protocol === "data:") return AudioType.DATA;
    if (url.protocol === "blob:") return AudioType.BLOB;
    if (url.protocol === "file:") return AudioType.PATH;
    return AudioType.OTHER;
  } catch {
    return AudioType.OTHER;
  }
}

export function addAudioProcessor(key: string, processor: AudioProcessor): void {
  audioProcessorFunctions[key] = processor;
}

export function removeAudioProcessor(key: string): void {
  delete audioProcessorFunctions[key];
}

function filePath(url: string): string {
  const path = decodeURIComponent(new URL(url).pathname);
  return /^\/[A-Za-z]:/.test(path) ? path.slice(1) : path;
}

export class Player implements AudioPlayerInterface {
  private original: PreprocessAudioData;
  private current: PreprocessAudioData;
  private id: number | null = null;
  private looping = false;
  private isMuted = false;
  private wasPaused = false;
  /** A seek made before anything played, applied when playback starts (the element's currentTime). */
  private pendingSeekMs: number | null = null;
  preload: boolean;
  persistent: boolean;
  private onEnded?: AudioCallback;
  private onError?: AudioErrorHandler;

  constructor(audio: string, options: AudioPlayerOptions) {
    const type = identifyAudioType(audio);
    this.original = {
      audio,
      type,
      volume: clamp(options.volume ?? 100, 0, 100),
      speed: clamp(options.speed ?? 1, 0.0625, 16),
    };
    this.current = { ...this.original };
    this.preload = !!options.preload;
    this.persistent = !!options.persistent;
    this.onEnded = options.onEnded;
    this.onError = options.onError;
    this.process();
  }

  private process() {
    const data: PreprocessAudioData = { ...this.original, type: identifyAudioType(this.original.audio) };
    for (const [key, processor] of Object.entries(audioProcessorFunctions)) {
      try {
        processor(data);
      } catch (e) {
        report(`audio processor ${key} failed`, e);
      }
    }
    this.current = {
      audio: data.audio,
      type: identifyAudioType(data.audio),
      volume: clamp(data.volume, 0, 100),
      speed: clamp(data.speed, 0.0625, 16),
    };
    this.apply();
  }

  private apply() {
    if (this.id === null) return;
    try {
      audioCall("set", { id: this.id, volume: this.isMuted ? 0 : this.current.volume, speed: this.current.speed, loop: this.looping });
    } catch { /* it already ended */ }
  }

  private fail(error: unknown) {
    const err = error instanceof Error ? error : new Error(String(error));
    if (this.onError) this.onError(err);
    else report(`could not play audio ${this.current.audio.slice(0, 80)}`, err);
  }

  private source(): Record<string, unknown> | null {
    const { audio, type } = this.current;
    switch (type) {
      case AudioType.DISCORD:
        return { sound: audio };
      case AudioType.URL:
      case AudioType.DATA:
        return { url: audio };
      case AudioType.PATH:
        return { file: filePath(audio) };
      default:
        return null;
    }
  }

  /** Where the current sound is, or null when nothing is playing. */
  status(): Status | null {
    if (this.id === null) return null;
    try {
      return audioCall("status", { id: this.id }) as Status;
    } catch {
      return null;
    }
  }

  get audio() { return this.current.audio; }
  set audio(value: string) { this.original.audio = value; this.process(); }
  get type() { return this.current.type; }
  get volume() { return this.current.volume; }
  set volume(value: number) { this.original.volume = clamp(value, 0, 100); this.process(); }
  get speed() { return this.current.speed; }
  set speed(value: number) { this.original.speed = clamp(value, 0.0625, 16); this.process(); }

  get duration(): Promise<number> | null {
    const s = this.status();
    return s?.duration_ms != null ? Promise.resolve(s.duration_ms / 1000) : null;
  }
  get time(): Promise<number> | null {
    const s = this.status();
    return s ? Promise.resolve(s.position_ms / 1000) : null;
  }
  // Equicord types these as the getter's promise; a plain value is what callers assign.
  set time(value: number | Promise<number> | null) { if (typeof value === "number") this.seek(value); }
  get paused(): Promise<boolean> | null {
    const s = this.status();
    return s ? Promise.resolve(s.paused || s.ended) : null;
  }
  set paused(value: boolean | Promise<boolean> | null) { if (typeof value === "boolean") value ? this.pause() : this.play(); }
  get muted(): Promise<boolean> | null { return this.id === null ? null : Promise.resolve(this.isMuted); }
  set muted(value: boolean | Promise<boolean> | null) { if (typeof value === "boolean") value ? this.mute() : this.unmute(); }

  load() { /* the host loads when it plays */ }

  loop() {
    this.looping = true;
    if (this.id === null) this.play();
    else this.apply();
  }

  play() {
    if (this.id !== null) {
      const s = this.status();
      if (s && !s.ended) {
        // Like an audio element: play() while playing does nothing, and after pause() it resumes.
        if (!s.paused && !this.wasPaused) return;
        try {
          audioCall("resume", { id: this.id });
          this.wasPaused = false;
          return;
        } catch { /* it ended meanwhile: start over */ }
      }
      this.release();
    }
    const source = this.source();
    if (!source) {
      this.fail(new Error(`${this.current.type} audio is not supported here`));
      return;
    }
    listen();
    try {
      const { id } = audioCall("play", {
        ...source,
        volume: this.isMuted ? 0 : this.current.volume,
        speed: this.current.speed,
        loop: this.looping,
      }) as { id: number };
      this.id = id;
      this.wasPaused = false;
      if (this.pendingSeekMs !== null) {
        const ms = this.pendingSeekMs;
        this.pendingSeekMs = null;
        try {
          audioCall("seek", { id, ms });
        } catch { /* too short to seek into */ }
      }
      ended.set(id, () => {
        if (this.id === id) this.id = null;
        this.onEnded?.();
      });
      failed.set(id, (error) => {
        if (this.id === id) this.id = null;
        this.fail(new Error(error));
      });
    } catch (e) {
      this.fail(e);
    }
  }

  pause() {
    if (this.id === null) return;
    try {
      audioCall("pause", { id: this.id });
      this.wasPaused = true;
    } catch { /* it already ended */ }
  }

  stop(restart?: boolean) {
    this.pendingSeekMs = null;
    if (restart && this.id !== null) {
      // As the original: back to the start and playing, on the same sound.
      try {
        audioCall("seek", { id: this.id, ms: 0 });
        if (this.wasPaused) audioCall("resume", { id: this.id });
        this.wasPaused = false;
        return;
      } catch { /* it already ended: play it again below */ }
    }
    this.release();
    if (restart) this.play();
  }

  /** Stops and forgets the current sound, keeping a pending seek. */
  private release() {
    if (this.id === null) return;
    const id = this.id;
    ended.delete(id);
    failed.delete(id);
    this.id = null;
    this.wasPaused = false;
    try {
      audioCall("stop", { id });
    } catch { /* it already ended */ }
  }

  restart() { this.stop(true); }

  seek(time: number) {
    const ms = Number.isFinite(time) ? Math.max(0, Math.round(time * 1000)) : 0;
    if (this.id === null) {
      this.pendingSeekMs = ms;
      return;
    }
    try {
      audioCall("seek", { id: this.id, ms });
    } catch {
      // It ended: like an ended element, the next play() starts from here.
      this.pendingSeekMs = ms;
    }
  }

  /** Turns looping on or off without starting playback, like an element's `loop`. */
  setLoop(on: boolean) { this.looping = on; this.apply(); }

  mute() { this.isMuted = true; this.apply(); }
  unmute() { this.isMuted = false; this.apply(); }
  delete() { this.stop(); }
}

export function createAudioPlayer(audio: string, options: AudioPlayerOptions = {}): AudioPlayerInterface {
  return new Player(audio, options);
}

export function playAudio(audio: string, options: AudioPlayerOptions = {}): AudioPlayerInterface {
  const player = createAudioPlayer(audio, options);
  player.play();
  return player;
}
