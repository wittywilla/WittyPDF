// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors
// Which build of pdf.js draws the pages. The library ships two: its newest, and a "legacy" one that brings
// what an older browser lacks, such as the web view of an older TV. Only the one that is needed is loaded,
// each with its own worker; both lie next to app.js (scripts/build.mjs).
import type * as Library from 'pdfjs-dist/build/pdf.mjs'

/** pdf.js, once `loadLibrary` has run. */
export let pdfjs: typeof Library

/** Whether this browser has what the newest build of pdf.js calls without bringing it along. */
export function newest(g: any = globalThis): boolean {
  return [g.Map?.prototype.getOrInsertComputed, g.Math?.sumPrecise, g.Promise?.try, g.Promise?.withResolvers,
    g.URL?.parse, g.AbortSignal?.any, g.Uint8Array?.fromBase64].every((f) => typeof f === 'function')
}

/** Loads the build this browser can run. `base` is app.js's own address. */
export async function loadLibrary(base: string): Promise<void> {
  if (pdfjs) return
  const now = newest()
  const loaded = (await import(new URL(now ? './pdf.min.mjs' : './pdf.legacy.min.mjs', base).href)) as typeof Library
  loaded.GlobalWorkerOptions.workerSrc = new URL(now ? './pdf.worker.min.mjs' : './pdf.worker.legacy.min.mjs', base).href
  pdfjs = loaded
}
