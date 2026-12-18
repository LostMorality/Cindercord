// SPDX-License-Identifier: GPL-3.0-or-later
// Browser globals for Equicord code that touches the DOM. Phoenix has no DOM: these are quiet
// stand-ins, so a plugin that reads `document`, `window` or `navigator` at load (or checks the
// reply bar before a send) loads and runs its other parts. Lookups find nothing (null or empty
// lists), listeners are kept but never fire, elements are inert objects that remember what is
// set on them. Handed to every module as parameters by locals.ts, never put on globalThis.

import { Player } from "./audio";
import { pendingReply } from "./state";

type Listener = (...a: unknown[]) => void;

type ListenerOptions = boolean | { once?: boolean; signal?: { aborted?: boolean; addEventListener?: (type: string, fn: () => void) => void } };

class EventTargetStub {
  private listeners = new Map<string, Set<Listener>>();
  private once = new WeakSet<Listener>();
  addEventListener(type: string, fn: Listener, options?: ListenerOptions) {
    if (typeof fn !== "function") return;
    const opts = typeof options === "object" && options ? options : {};
    if (opts.signal?.aborted) return;
    let set = this.listeners.get(type);
    if (!set) this.listeners.set(type, (set = new Set()));
    set.add(fn);
    if (opts.once) this.once.add(fn);
    opts.signal?.addEventListener?.("abort", () => this.removeEventListener(type, fn));
  }
  removeEventListener(type: string, fn: Listener, _options?: ListenerOptions) {
    this.listeners.get(type)?.delete(fn);
  }
  dispatchEvent(event: { type?: string; defaultPrevented?: boolean }) {
    const set = event && typeof event.type === "string" ? this.listeners.get(event.type) : undefined;
    if (set) {
      for (const fn of [...set]) {
        if (this.once.has(fn)) {
          this.once.delete(fn);
          set.delete(fn);
        }
        try {
          fn.call(this, event);
        } catch { /* a listener's own problem */ }
      }
    }
    return !event?.defaultPrevented;
  }
}

class ClassListStub {
  private names = new Set<string>();
  add(...n: string[]) {
    n.forEach((x) => this.names.add(String(x)));
  }
  remove(...n: string[]) {
    n.forEach((x) => this.names.delete(String(x)));
  }
  toggle(n: string, force?: boolean) {
    const on = force ?? !this.names.has(n);
    if (on) this.names.add(n);
    else this.names.delete(n);
    return on;
  }
  contains(n: string) {
    return this.names.has(n);
  }
  replace(a: string, b: string) {
    if (!this.names.delete(a)) return false;
    this.names.add(b);
    return true;
  }
  get length() {
    return this.names.size;
  }
  toString() {
    return [...this.names].join(" ");
  }
}

export class NodeStub extends EventTargetStub {
  nodeType = 1;
  childNodes: NodeStub[] = [];
  parentNode: NodeStub | null = null;
  textContent = "";
  get children() {
    return this.childNodes;
  }
  get firstChild() {
    return this.childNodes[0] ?? null;
  }
  get lastChild() {
    return this.childNodes[this.childNodes.length - 1] ?? null;
  }
  get parentElement() {
    return this.parentNode;
  }
  appendChild<T extends NodeStub>(c: T): T {
    if (c && typeof c === "object") {
      c.parentNode = this;
      this.childNodes.push(c);
    }
    return c;
  }
  append(...c: unknown[]) {
    for (const x of c) if (x instanceof NodeStub) this.appendChild(x);
  }
  prepend(...c: unknown[]) {
    for (const x of c.reverse()) if (x instanceof NodeStub) {
      x.parentNode = this;
      this.childNodes.unshift(x);
    }
  }
  insertBefore<T extends NodeStub>(c: T): T {
    return this.appendChild(c);
  }
  removeChild<T extends NodeStub>(c: T): T {
    const at = this.childNodes.indexOf(c);
    if (at >= 0) this.childNodes.splice(at, 1);
    if (c) c.parentNode = null;
    return c;
  }
  replaceChild<T extends NodeStub>(n: T, old: NodeStub): NodeStub {
    const at = this.childNodes.indexOf(old);
    if (at >= 0) this.childNodes[at] = n;
    return old;
  }
  remove() {
    this.parentNode?.removeChild(this);
  }
  contains(n: unknown) {
    return n === this || this.childNodes.some((c) => c.contains(n));
  }
  cloneNode() {
    return new ElementStub("div");
  }
  hasChildNodes() {
    return this.childNodes.length > 0;
  }
  getRootNode() {
    return this;
  }
  querySelector(_s: string): NodeStub | null {
    return null;
  }
  querySelectorAll(_s: string): unknown[] {
    return [];
  }
  getElementsByClassName(_s: string): unknown[] {
    return [];
  }
  getElementsByTagName(_s: string): unknown[] {
    return [];
  }
  closest(_s: string): null {
    return null;
  }
  matches(_s: string) {
    return false;
  }
}

export class ElementStub extends NodeStub {
  tagName: string;
  nodeName: string;
  id = "";
  className = "";
  innerHTML = "";
  innerText = "";
  outerHTML = "";
  value = "";
  src = "";
  href = "";
  style: Record<string, unknown> = { setProperty() {}, removeProperty() {}, getPropertyValue: () => "" };
  dataset: Record<string, string> = {};
  classList = new ClassListStub();
  scrollTop = 0;
  scrollLeft = 0;
  scrollHeight = 0;
  clientHeight = 0;
  clientWidth = 0;
  offsetHeight = 0;
  offsetWidth = 0;
  private attrs = new Map<string, string>();
  constructor(tag: string) {
    super();
    this.tagName = String(tag).toUpperCase();
    this.nodeName = this.tagName;
  }
  setAttribute(k: string, v: unknown) {
    this.attrs.set(String(k), String(v));
  }
  getAttribute(k: string) {
    return this.attrs.get(String(k)) ?? null;
  }
  hasAttribute(k: string) {
    return this.attrs.has(String(k));
  }
  removeAttribute(k: string) {
    this.attrs.delete(String(k));
  }
  getBoundingClientRect() {
    return { x: 0, y: 0, top: 0, left: 0, right: 0, bottom: 0, width: 0, height: 0, toJSON() {} };
  }
  getClientRects() {
    return [];
  }
  focus() {}
  blur() {}
  click() {}
  scrollIntoView() {}
  scrollTo() {}
  animate() {
    return { finished: Promise.resolve(), cancel() {}, play() {}, pause() {} };
  }
  attachShadow() {
    return new ElementStub("shadow-root");
  }
  // Canvas: no 2D context on Phoenix.
  getContext(): null {
    return null;
  }
  toDataURL() {
    return "data:,";
  }
  play() {
    return Promise.resolve();
  }
  pause() {}
  load() {}
}

const storageMap = new Map<string, string>();
const storagePrefix = "localStorage:";
function persisted(): Phoenix.Storage | undefined {
  try {
    return typeof phoenix !== "undefined" && phoenix?.storage && typeof phoenix.storage.get === "function" ? phoenix.storage : undefined;
  } catch {
    return undefined;
  }
}

/** localStorage over the plugin's own storage file (memory only where it has none). */
export const localStorage = {
  getItem(k: string): string | null {
    const key = String(k);
    if (storageMap.has(key)) return storageMap.get(key)!;
    const v = persisted()?.get<string>(storagePrefix + key);
    return typeof v === "string" ? v : null;
  },
  setItem(k: string, v: unknown) {
    const key = String(k);
    storageMap.set(key, String(v));
    try {
      persisted()?.set(storagePrefix + key, String(v));
    } catch { /* storage full or read-only: memory still has it */ }
  },
  removeItem(k: string) {
    storageMap.delete(String(k));
    try {
      persisted()?.delete(storagePrefix + String(k));
    } catch { /* gone from memory at least */ }
  },
  clear() {
    for (const k of storageMap.keys()) localStorage.removeItem(k);
  },
  key(i: number): string | null {
    return [...storageMap.keys()][i] ?? null;
  },
  get length() {
    return storageMap.size;
  },
};
const sessionMap = new Map<string, string>();
export const sessionStorage = {
  getItem: (k: string) => sessionMap.get(String(k)) ?? null,
  setItem: (k: string, v: unknown) => void sessionMap.set(String(k), String(v)),
  removeItem: (k: string) => void sessionMap.delete(String(k)),
  clear: () => sessionMap.clear(),
  key: (i: number) => [...sessionMap.keys()][i] ?? null,
  get length() {
    return sessionMap.size;
  },
};

class DocumentStub extends NodeStub {
  nodeType = 9;
  readyState = "complete";
  visibilityState = "visible";
  hidden = false;
  cookie = "";
  title = "Discord";
  referrer = "";
  documentElement = new ElementStub("html");
  head = new ElementStub("head");
  body = new ElementStub("body");
  activeElement: ElementStub | null = null;
  fonts = { ready: Promise.resolve(), add() {}, delete() {}, check: () => true, load: () => Promise.resolve([]) };
  createElement(tag: string) {
    return String(tag).toLowerCase() === "audio" ? new Audio() : new ElementStub(tag);
  }
  createElementNS(_ns: string, tag: string) {
    return new ElementStub(tag);
  }
  // Key presses in the chat box reach document keydown/keyup listeners (KeyboardSounds).
  override addEventListener(type: string, fn: Listener, options?: ListenerOptions) {
    super.addEventListener(type, fn, options);
    if (type === "keydown" || type === "keyup") bridgeKeys();
  }
  createTextNode(text: string) {
    const n = new NodeStub();
    n.nodeType = 3;
    n.textContent = String(text);
    return n;
  }
  createDocumentFragment() {
    return new ElementStub("#fragment");
  }
  createComment() {
    return new NodeStub();
  }
  getElementById(_id: string): null {
    return null;
  }
  // The chat bar's reply strip, for plugins that check it before a send (MessageBurst).
  override querySelector(s: string): NodeStub | null {
    return /replyBar/.test(String(s)) && pendingReply() ? new ElementStub("div") : null;
  }
  hasFocus() {
    return true;
  }
  execCommand() {
    return false;
  }
  getSelection() {
    return { toString: () => "", rangeCount: 0, removeAllRanges() {}, addRange() {} };
  }
  createRange() {
    return { selectNodeContents() {}, setStart() {}, setEnd() {}, collapse() {}, getBoundingClientRect: () => ({ top: 0, left: 0, width: 0, height: 0 }) };
  }
  elementFromPoint(): null {
    return null;
  }
  exitFullscreen() {
    return Promise.resolve();
  }
}

export const document = new DocumentStub();

// Discord's key names to a browser's KeyboardEvent.code.
const KEY_CODES: Record<string, string> = {
  backspace: "Backspace", enter: "Enter", tab: "Tab", space: "Space", escape: "Escape",
  delete: "Delete", insert: "Insert", home: "Home", end: "End", pageup: "PageUp", pagedown: "PageDown",
  up: "ArrowUp", down: "ArrowDown", left: "ArrowLeft", right: "ArrowRight", capslock: "CapsLock",
  "-": "Minus", "=": "Equal", "[": "BracketLeft", "]": "BracketRight", "\\": "Backslash",
  ";": "Semicolon", "'": "Quote", ",": "Comma", ".": "Period", "/": "Slash", "`": "Backquote",
};
const KEY_NAMES: Record<string, string> = {
  backspace: "Backspace", enter: "Enter", tab: "Tab", space: " ", escape: "Escape", delete: "Delete",
  insert: "Insert", home: "Home", end: "End", pageup: "PageUp", pagedown: "PageDown", up: "ArrowUp",
  down: "ArrowDown", left: "ArrowLeft", right: "ArrowRight", capslock: "CapsLock",
};

function keyCode(name: string): string {
  if (/^[a-z]$/.test(name)) return `Key${name.toUpperCase()}`;
  if (/^[0-9]$/.test(name)) return `Digit${name}`;
  if (/^f([1-9]|1[0-9]|2[0-4])$/.test(name)) return name.toUpperCase();
  return KEY_CODES[name] ?? name;
}

let keysBridged = false;
// Keys go to document, then bubble to window, as in a browser.
const keyTargets: EventTargetStub[] = [];
function bridgeKeys() {
  if (keysBridged || !phoenix.surfaces) return;
  keysBridged = true;
  type ComposerKey = { key: string; ctrl: boolean; shift: boolean; alt: boolean; meta: boolean; text?: string | null; repeat: boolean };
  try {
    phoenix.surfaces.on("composer", "key", (p: ComposerKey) => {
      // A held key repeats keydown in a browser, but listeners that track held keys ignore those.
      if (!p || typeof p.key !== "string" || p.repeat) return undefined;
      const name = p.key.toLowerCase();
      const key = p.text && [...p.text].length === 1 ? p.text : KEY_NAMES[name] ?? (p.shift ? p.key.toUpperCase() : p.key);
      // A keydown listener that calls preventDefault() keeps the key from the chat box, as in a
      // browser.
      let consumed = false;
      for (const type of ["keydown", "keyup"]) {
        const event = new KeyboardEvent(type);
        event.cancelable = true;
        event.bubbles = true;
        event.key = key;
        event.code = keyCode(name);
        event.shiftKey = !!p.shift;
        event.ctrlKey = !!p.ctrl;
        event.altKey = !!p.alt;
        event.metaKey = !!p.meta;
        event.target = document;
        for (const target of keyTargets) {
          if (event.cancelBubble) break;
          event.currentTarget = target;
          target.dispatchEvent(event);
        }
        if (type === "keydown" && event.defaultPrevented) consumed = true;
      }
      return consumed ? { handled: true } : undefined;
    });
  } catch (e) {
    keysBridged = false;
    phoenix.log.warn("[dom] chat box keys are unavailable:", e instanceof Error ? e.message : String(e));
  }
}

class ObserverStub {
  constructor(_cb?: unknown) {}
  observe() {}
  unobserve() {}
  disconnect() {}
  takeRecords() {
    return [];
  }
}
export class MutationObserver extends ObserverStub {}
export class ResizeObserver extends ObserverStub {}
export class IntersectionObserver extends ObserverStub {}

export class Event {
  type: string;
  defaultPrevented = false;
  bubbles = false;
  cancelable = false;
  target: unknown = null;
  currentTarget: unknown = null;
  timeStamp = Date.now();
  constructor(type: string, init?: Record<string, unknown>) {
    this.type = String(type);
    if (init) Object.assign(this, init);
  }
  preventDefault() {
    this.defaultPrevented = true;
  }
  cancelBubble = false;
  stopPropagation() {
    this.cancelBubble = true;
  }
  stopImmediatePropagation() {
    this.cancelBubble = true;
  }
}
export class CustomEvent extends Event {
  detail: unknown;
  constructor(type: string, init?: { detail?: unknown }) {
    super(type, init as Record<string, unknown>);
    this.detail = init?.detail ?? null;
  }
}
export class KeyboardEvent extends Event {
  key = "";
  code = "";
  shiftKey = false;
  ctrlKey = false;
  altKey = false;
  metaKey = false;
}
export class MouseEvent extends Event {
  button = 0;
  clientX = 0;
  clientY = 0;
  shiftKey = false;
  ctrlKey = false;
  altKey = false;
  metaKey = false;
}

export class Image extends ElementStub {
  onload: unknown = null;
  onerror: unknown = null;
  naturalWidth = 0;
  naturalHeight = 0;
  complete = false;
  constructor(width?: number, height?: number) {
    super("img");
    if (typeof width === "number") this.clientWidth = width;
    if (typeof height === "number") this.clientHeight = height;
  }
  decode() {
    return Promise.reject(new Error("images cannot be decoded on Phoenix"));
  }
}
type MediaHandler = ((event: Event) => void) | null;
const MEDIA_EVENTS = [
  "loadstart", "loadedmetadata", "loadeddata", "canplay", "canplaythrough", "play", "playing",
  "pause", "ended", "error", "volumechange", "ratechange", "seeking", "seeked", "emptied",
] as const;

// An audio element on the host's player (audio.ts). Properties read like a browser's: volume
// 0..1, currentTime and duration in seconds, play() returns a promise. Events fire on the next
// tick through both addEventListener and the on<event> properties. There is no timeupdate
// stream: read currentTime when it is needed.
export class Audio extends ElementStub {
  declare src: string;
  declare volume: number;
  declare muted: boolean;
  declare loop: boolean;
  declare playbackRate: number;
  declare currentTime: number;
  declare readonly duration: number;
  declare readonly paused: boolean;
  declare readonly ended: boolean;
  autoplay = false;
  preload = "auto";
  crossOrigin: string | null = null;
  defaultPlaybackRate = 1;
  readyState = 0;
  networkState = 0;
  error: { code: number; message: string } | null = null;
  private player: Player | null = null;
  private url = "";
  private level = 1;
  private silent = false;
  private looping = false;
  private rate = 1;
  private startAt = 0;
  private lastPosition = 0;
  private lastDuration = Number.NaN;
  private isPaused = true;
  private isEnded = false;
  private failure: Error | null = null;

  constructor(src?: string) {
    super("audio");
    for (const kind of MEDIA_EVENTS) (this as unknown as Record<string, MediaHandler>)[`on${kind}`] = null;
    const self = this;
    Object.defineProperties(this, {
      src: {
        get: () => self.url,
        set: (value: unknown) => self.setSource(value == null ? "" : String(value)),
        enumerable: true,
        configurable: true,
      },
      volume: {
        get: () => self.level,
        set: (value: unknown) => {
          const v = Number(value);
          if (!Number.isFinite(v) || v < 0 || v > 1) throw new RangeError("volume must be between 0 and 1");
          if (v === self.level) return;
          self.level = v;
          if (self.player) self.player.volume = v * 100;
          self.fire("volumechange");
        },
        enumerable: true,
        configurable: true,
      },
      muted: {
        get: () => self.silent,
        set: (value: unknown) => {
          const on = !!value;
          if (on === self.silent) return;
          self.silent = on;
          if (self.player) on ? self.player.mute() : self.player.unmute();
          self.fire("volumechange");
        },
        enumerable: true,
        configurable: true,
      },
      loop: {
        get: () => self.looping,
        set: (value: unknown) => {
          self.looping = !!value;
          self.player?.setLoop(self.looping);
        },
        enumerable: true,
        configurable: true,
      },
      playbackRate: {
        get: () => self.rate,
        set: (value: unknown) => {
          const v = Number(value);
          if (!Number.isFinite(v) || v <= 0 || v === self.rate) return;
          self.rate = v;
          if (self.player) self.player.speed = v;
          self.fire("ratechange");
        },
        enumerable: true,
        configurable: true,
      },
      currentTime: {
        get: () => self.position(),
        set: (value: unknown) => {
          const t = Math.max(0, Number(value) || 0);
          self.fire("seeking");
          self.isEnded = false;
          self.lastPosition = t;
          if (self.player) self.player.seek(t);
          else self.startAt = t;
          self.fire("seeked");
        },
        enumerable: true,
        configurable: true,
      },
      duration: { get: () => self.length(), enumerable: true, configurable: true },
      paused: { get: () => self.isPaused, enumerable: true, configurable: true },
      ended: { get: () => self.isEnded, enumerable: true, configurable: true },
    });
    if (src != null && src !== "") this.setSource(String(src));
  }

  private fire(type: string) {
    Promise.resolve().then(() => {
      const event = new Event(type);
      event.target = this;
      event.currentTarget = this;
      const handler = (this as unknown as Record<string, MediaHandler>)[`on${type}`];
      if (typeof handler === "function") {
        try {
          handler.call(this, event);
        } catch { /* a handler's own problem */ }
      }
      this.dispatchEvent(event);
    });
  }

  private setSource(url: string) {
    this.release();
    this.url = url;
    this.startAt = 0;
    this.lastPosition = 0;
    this.lastDuration = Number.NaN;
    this.isEnded = false;
    this.failure = null;
    this.error = null;
    this.isPaused = true;
    this.readyState = 0;
    if (!url) {
      this.fire("emptied");
      return;
    }
    this.announceLoaded();
    if (this.autoplay) void this.play().catch(() => {});
  }

  private announceLoaded() {
    this.readyState = 4;
    this.networkState = 1;
    for (const kind of ["loadstart", "loadedmetadata", "loadeddata", "canplay", "canplaythrough"]) this.fire(kind);
  }

  private ensurePlayer(): Player {
    if (this.player) return this.player;
    const player = new Player(this.url, {
      volume: this.level * 100,
      speed: this.rate,
      onEnded: () => {
        if (this.player !== player) return;
        this.lastPosition = this.length() || this.lastPosition;
        this.isPaused = true;
        this.isEnded = true;
        this.fire("pause");
        this.fire("ended");
      },
      onError: (e) => {
        if (this.player !== player) return;
        this.failure = e;
        this.error = { code: 4, message: e.message };
        this.isPaused = true;
        this.fire("error");
      },
    });
    if (this.silent) player.mute();
    player.setLoop(this.looping);
    if (this.startAt > 0) player.seek(this.startAt);
    this.startAt = 0;
    this.player = player;
    return player;
  }

  private release() {
    const player = this.player;
    this.player = null;
    player?.stop();
  }

  private position(): number {
    const s = this.player?.status();
    if (s) this.lastPosition = s.position_ms / 1000;
    return this.player ? this.lastPosition : this.startAt || this.lastPosition;
  }

  private length(): number {
    const s = this.player?.status();
    if (s && s.duration_ms != null) this.lastDuration = s.duration_ms / 1000;
    return this.lastDuration;
  }

  play(): Promise<void> {
    if (!this.url) return Promise.reject(new Error("NotSupportedError: the element has no source"));
    const player = this.ensurePlayer();
    if (this.isEnded) {
      this.isEnded = false;
      player.seek(0);
    }
    this.failure = null;
    player.play();
    if (this.failure) return Promise.reject(this.failure);
    if (this.isPaused) {
      this.isPaused = false;
      this.fire("play");
    }
    this.fire("playing");
    return Promise.resolve();
  }

  pause() {
    if (this.isPaused) return;
    this.position();
    this.player?.pause();
    this.isPaused = true;
    this.fire("pause");
  }

  load() {
    const url = this.url;
    this.setSource(url);
  }

  fastSeek(time: number) {
    this.currentTime = time;
  }

  canPlayType(type: string) {
    return /^audio\/(mpeg|mp3|ogg|wav|x-wav|webm|aac|mp4|flac)/i.test(String(type)) ? "maybe" : "";
  }
}
export const HTMLElement = ElementStub;
export const Element = ElementStub;
export const Node = NodeStub;
export const EventTarget = EventTargetStub;
export const HTMLDivElement = ElementStub;
export const HTMLInputElement = ElementStub;
export const HTMLTextAreaElement = ElementStub;
export const HTMLImageElement = ElementStub;
export const HTMLCanvasElement = ElementStub;
export const HTMLAudioElement = Audio;
export const HTMLMediaElement = Audio;

// Phoenix has no socket API for plugins. A socket here never connects: it reports an error and a
// close right after it is made, which is what a plugin sees when the app it talks to (a local
// overlay, a music player) is not running, so it falls back the same way.
let socketWarned = false;
export class WebSocket extends EventTargetStub {
  static readonly CONNECTING = 0;
  static readonly OPEN = 1;
  static readonly CLOSING = 2;
  static readonly CLOSED = 3;
  readonly CONNECTING = 0;
  readonly OPEN = 1;
  readonly CLOSING = 2;
  readonly CLOSED = 3;
  readonly url: string;
  readonly protocol = "";
  readonly extensions = "";
  readyState = 0;
  bufferedAmount = 0;
  binaryType = "blob";
  onopen: Listener | null = null;
  onmessage: Listener | null = null;
  onerror: Listener | null = null;
  onclose: Listener | null = null;
  constructor(url: string | { toString(): string }, _protocols?: string | string[]) {
    super();
    this.url = String(url);
    if (!socketWarned) {
      socketWarned = true;
      phoenix.log.warn("[dom] WebSocket is not available to plugins; connections always fail:", this.url);
    }
    void Promise.resolve().then(() => this.fail());
  }
  private fail() {
    if (this.readyState === 3) return;
    this.readyState = 3;
    this.emit(new Event("error"));
    const close = Object.assign(new Event("close"), { code: 1006, reason: "", wasClean: false });
    this.emit(close);
  }
  private emit(event: Event) {
    const handler = (this as unknown as Record<string, unknown>)[`on${event.type}`];
    if (typeof handler === "function") {
      try {
        handler.call(this, event);
      } catch { /* a listener's own problem */ }
    }
    this.dispatchEvent(event);
  }
  send(_data: unknown) {
    if (this.readyState === 0) throw new Error("InvalidStateError: the socket is still connecting");
  }
  close(_code?: number, _reason?: string) {
    this.fail();
  }
}
export const HTMLVideoElement = ElementStub;
export const SVGElement = ElementStub;
export const DOMParser = class {
  parseFromString() {
    return new DocumentStub();
  }
};

function openLink(url: string) {
  try {
    const open = (phoenix.ui as { openUrl?: (u: string) => void }).openUrl;
    if (typeof open === "function") open(String(url));
  } catch (e) {
    phoenix.log.warn("[dom] could not open a link:", String(e));
  }
}

export const location = {
  href: "https://discord.com/channels/@me",
  origin: "https://discord.com",
  protocol: "https:",
  host: "discord.com",
  hostname: "discord.com",
  port: "",
  pathname: "/channels/@me",
  search: "",
  hash: "",
  assign: openLink,
  replace: openLink,
  reload() {},
  toString() {
    return location.href;
  },
};

export const navigator = {
  userAgent: "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/134.0.0.0 Safari/537.36",
  platform: "Win32",
  language: "en-US",
  languages: ["en-US", "en"],
  vendor: "",
  onLine: true,
  hardwareConcurrency: 8,
  deviceMemory: 8,
  maxTouchPoints: 0,
  cookieEnabled: false,
  clipboard: {
    writeText: async (text: string) => {
      phoenix.ui.copy(String(text));
    },
    readText: async () => "",
    write: async () => {
      throw new Error("only text can be copied on Phoenix");
    },
  },
  permissions: { query: async () => ({ state: "denied" }) },
  mediaDevices: undefined,
  serviceWorker: undefined,
  sendBeacon: () => false,
  vibrate: () => false,
};

export function atob(input: string): string {
  const chars = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
  const s = String(input).replace(/[\t\n\f\r ]+/g, "");
  if (s.length % 4 === 1 || /[^A-Za-z0-9+/=]/.test(s) || /=[^=]/.test(s)) {
    throw new Error("InvalidCharacterError: the string to be decoded is not correctly encoded.");
  }
  let out = "";
  let buf = 0;
  let bits = 0;
  for (const c of s.replace(/=+$/, "")) {
    buf = (buf << 6) | chars.indexOf(c);
    bits += 6;
    if (bits >= 8) {
      bits -= 8;
      out += String.fromCharCode((buf >> bits) & 0xff);
    }
  }
  return out;
}

export function btoa(input: string): string {
  const chars = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
  const s = String(input);
  let out = "";
  for (let i = 0; i < s.length; i += 3) {
    const a = s.charCodeAt(i);
    const b = i + 1 < s.length ? s.charCodeAt(i + 1) : NaN;
    const c = i + 2 < s.length ? s.charCodeAt(i + 2) : NaN;
    if (a > 0xff || b > 0xff || c > 0xff) throw new Error("InvalidCharacterError: the string contains characters outside of the Latin1 range.");
    const n = (a << 16) | ((b || 0) << 8) | (c || 0);
    out += chars[(n >> 18) & 63] + chars[(n >> 12) & 63] + (Number.isNaN(b) ? "=" : chars[(n >> 6) & 63]) + (Number.isNaN(c) ? "=" : chars[n & 63]);
  }
  return out;
}

type TimerFn = (fn: () => void, ms: number) => number;
let frameTimer: TimerFn | undefined;
let frameClear: ((id: number) => void) | undefined;
/** locals.ts hands its timers in, so animation frames ride on them. */
export function useTimers(set: TimerFn, clear: (id: number) => void) {
  frameTimer = set;
  frameClear = clear;
}
export function requestAnimationFrame(cb: (t: number) => void): number {
  return frameTimer ? frameTimer(() => cb(Date.now()), 16) : 0;
}
export function cancelAnimationFrame(id: number) {
  frameClear?.(id);
}
export function requestIdleCallback(cb: (d: { didTimeout: boolean; timeRemaining(): number }) => void): number {
  return frameTimer ? frameTimer(() => cb({ didTimeout: false, timeRemaining: () => 50 }), 1) : 0;
}
export function cancelIdleCallback(id: number) {
  frameClear?.(id);
}

export function getComputedStyle(_el?: unknown) {
  return new Proxy({ getPropertyValue: () => "" } as Record<string, unknown>, {
    get: (t, k) => (k in t ? t[k as string] : typeof k === "string" ? "" : undefined),
  });
}

export function matchMedia(query: string) {
  return {
    matches: /prefers-color-scheme:\s*dark/.test(String(query)),
    media: String(query),
    addEventListener() {},
    removeEventListener() {},
    addListener() {},
    removeListener() {},
    onchange: null,
  };
}

const windowOwn = new (class extends EventTargetStub {
  override addEventListener(type: string, fn: Listener, options?: ListenerOptions) {
    super.addEventListener(type, fn, options);
    if (type === "keydown" || type === "keyup") bridgeKeys();
  }
})() as EventTargetStub & Record<string, unknown>;
keyTargets.push(document, windowOwn);
Object.assign(windowOwn, {
  document,
  location,
  navigator,
  localStorage,
  sessionStorage,
  innerWidth: 1280,
  innerHeight: 720,
  outerWidth: 1280,
  outerHeight: 720,
  devicePixelRatio: 1,
  screen: { width: 1920, height: 1080, availWidth: 1920, availHeight: 1040, colorDepth: 24, pixelDepth: 24, orientation: { type: "landscape-primary", angle: 0 } },
  scrollX: 0,
  scrollY: 0,
  history: { length: 1, state: null, back() {}, forward() {}, go() {}, pushState() {}, replaceState() {} },
  performance: typeof performance !== "undefined" ? performance : { now: () => Date.now() },
  getComputedStyle,
  matchMedia,
  requestAnimationFrame,
  cancelAnimationFrame,
  requestIdleCallback,
  cancelIdleCallback,
  MutationObserver,
  ResizeObserver,
  IntersectionObserver,
  atob,
  btoa,
  open: (url?: string) => {
    if (url) openLink(url);
    return null;
  },
  close() {},
  focus() {},
  blur() {},
  alert() {},
  confirm: () => false,
  prompt: () => null,
  scrollTo() {},
  scrollBy() {},
  postMessage() {},
  getSelection: () => document.getSelection(),
  DiscordNative: undefined,
});

/** `window` (and `self`): the stand-ins above, plus whatever the plugin sets on it. */
export const window: Record<string, unknown> = windowOwn;
windowOwn.window = window;
windowOwn.self = window;
windowOwn.top = window;
windowOwn.parent = window;
