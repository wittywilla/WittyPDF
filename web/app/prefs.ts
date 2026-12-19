// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors
// What the PDF reader remembers about how a person likes to read, and where it is kept. The server's own
// settings page has three (zoom, two pages across, page colour: settings.json), so those live there and the
// reader reads and writes them through the module's /reader/settings route, which keeps both in step. A zoom
// in percent is one book's: it is kept with the book's key, a few books' worth. Everything is checked on the
// way in, since it comes from a server.

export type Zoom = 'width' | 'page' | number
export type Prefs = { zoom: Zoom; spread: boolean; theme: 'normal' | 'sepia' | 'dark' }
export type Values = Record<string, unknown>

const enumOf = <T extends string>(v: unknown, allowed: readonly T[], fallback: T): T => (typeof v === 'string' && (allowed as readonly string[]).includes(v) ? (v as T) : fallback)
const boolOf = (v: unknown, fallback: boolean) => (typeof v === 'boolean' ? v : fallback)

export const DEF: Prefs = { zoom: 'width', spread: false, theme: 'normal' }
/** How many books' own zoom is remembered: the oldest go first. */
export const MAX_BOOKS = 60
/** The least and the most a zoom in percent may be (pdf.js's steps stop at 4). */
const ZOOM_MIN = 0.1
const ZOOM_MAX = 8

type Books = Record<string, { zoom?: number; at?: number }>

const isRecord = (v: unknown): v is Record<string, unknown> => !!v && typeof v === 'object' && !Array.isArray(v)

/** A book's own zoom, if one was kept for the key and it makes sense. */
export function bookZoom(v: Values | undefined, key: string): number | undefined {
  const b = isRecord(v?.books) ? (v!.books as Books)[key] : undefined
  const z = b?.zoom
  return typeof z === 'number' && Number.isFinite(z) && z >= ZOOM_MIN && z <= ZOOM_MAX ? z : undefined
}

/** The reader's choices: the book's own zoom first, then what the person's settings say, then the defaults. */
export function loadPrefs(v: Values | undefined, key: string): Prefs {
  const own = bookZoom(v, key)
  return {
    zoom: own ?? enumOf(v?.zoom, ['width', 'page'] as const, 'width'),
    spread: boolOf(v?.twoPages, DEF.spread),
    theme: enumOf(v?.pageColour, ['normal', 'sepia', 'dark'] as const, DEF.theme),
  }
}

/** The books' own zooms with this book's put in (or taken out, for a fit), the oldest dropped past the limit. */
export function withBookZoom(books: unknown, key: string, zoom: number | null, now = Date.now()): Books {
  const out: Books = {}
  if (isRecord(books)) for (const [k, b] of Object.entries(books)) if (k !== key && isRecord(b) && typeof b.zoom === 'number') out[k] = { zoom: b.zoom, at: typeof b.at === 'number' ? b.at : 0 }
  if (zoom !== null) out[key] = { zoom: Math.round(zoom * 1000) / 1000, at: now }
  const keep = Object.entries(out).sort((a, b) => (b[1].at ?? 0) - (a[1].at ?? 0)).slice(0, MAX_BOOKS)
  return Object.fromEntries(keep)
}

/** What to save for a change of choices: a fit goes to the person's settings (and frees the book's own zoom); a percent is this book's. */
export function toSettings(p: Prefs, v: Values | undefined, key: string, now = Date.now()): Values {
  const out: Values = { twoPages: p.spread, pageColour: p.theme }
  if (typeof p.zoom === 'string') out.zoom = p.zoom
  const had = bookZoom(v, key) !== undefined
  if (typeof p.zoom === 'number') out.books = withBookZoom(v?.books, key, p.zoom, now)
  else if (had) out.books = withBookZoom(v?.books, key, null, now)
  return out
}
