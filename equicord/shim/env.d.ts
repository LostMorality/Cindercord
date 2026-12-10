// SPDX-License-Identifier: GPL-3.0-or-later
// Web globals the shim and the builder test for before using, or that esbuild's `inject` of
// locals.ts supplies at bundle time. QuickJS has none of them on its own; these declarations
// only let the type check (tsconfig.json) see what the code already guards.

declare const performance: { now(): number } | undefined;
declare const Blob: (new (parts: unknown[], options?: { type?: string }) => { type: string; arrayBuffer(): Promise<ArrayBuffer> }) | undefined;
// eslint-disable-next-line @typescript-eslint/no-explicit-any
declare function setTimeout(fn: (...args: any[]) => void, ms?: number, ...args: unknown[]): unknown;
declare function clearTimeout(id: unknown): void;
declare const URL: typeof import("./locals").URL;
type URL = import("./locals").URL;
// eslint-disable-next-line @typescript-eslint/no-explicit-any
declare function setInterval(fn: (...args: any[]) => void, ms?: number, ...args: unknown[]): unknown;
declare function clearInterval(id: unknown): void;
