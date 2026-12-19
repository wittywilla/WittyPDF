// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors

// The reader kit: what WittyInk's ReaderHost was in 0.9, built from the view bridge. A reader (WittyComics,
// WittyPDF, WittyEbook) keeps its React code and gets the same object it always had:
//
//   import { connect } from './witty.js'
//   import { readerHost } from './witty-reader.js'
//   const host = await readerHost(await connect())
//
// It needs nothing but the bridge: copy this file next to witty.js (the bridge) in the view.

/**
 * @typedef {import('./bridge.js').Ann} Ann
 * @typedef {import('./bridge.js').BookMeta} BookMeta
 * @typedef {import('./bridge.js').SearchHit} SearchHit
 * @typedef {import('./bridge.js').Definition} Definition
 * @typedef {{ spine: string[], toc: { title: string, href: string }[], words: number[] }} EpubInfo
 */

/**
 * What a reader talks to the app through, as WittyInk's `ReaderHost`, with these differences, all
 * because a view's calls are asynchronous and its addresses run out:
 *
 * - `comic.pageUrl(n)` and `epub.chapterUrl(path)` answer a promise of the address, not the address.
 *   The kit keeps each for 8 minutes (an address lasts 10) and asks for it only once at a time.
 * - `epub.chapterHtml(path)` is new: the chapter's HTML, to put in a shadow root of the view's own document.
 *   A frame can't load the address itself, nor can the view read into any nested frame (another origin).
 * - `pdf` holds `url` only. `wasmUrl` and `iccUrl` are the reader's own files, which it sets itself.
 * - `settings.get(module)` answers at once, from what was read when the host was made, and
 *   `settings.save(module, values)` merges into it. The settings are the person's, shared by every
 *   reader module, so `module` isn't used.
 * - `define` is there only when the host has a dictionary.
 *
 * @typedef {object} ReaderHost
 * @property {string} key a stable id of the book, for settings that belong to one book
 * @property {BookMeta} book
 * @property {string} format `epub`, `pdf`, `cbz` or any other format the reader claims
 * @property {string} [reading] comics: `ltr`, `rtl` or `webtoon`
 * @property {number} start the saved place: a chapter or page, plus how far into it
 * @property {(position: number, total: number) => void} saveProgress
 * @property {{ list(): Promise<Ann[]>, add(a: Partial<Ann>): Promise<Ann>, update(a: Ann, patch: Partial<Ann>): Promise<void>, remove(a: Ann): Promise<void> }} annotations
 * @property {{ url: string }} [pdf]
 * @property {{ pages: number, pageUrl(n: number): Promise<string> }} [comic]
 * @property {{ info: EpubInfo, chapterUrl(path: string): Promise<string>, chapterHtml(path: string): Promise<string>, search(q: string): Promise<SearchHit[]> }} [epub]
 * @property {(word: string) => Promise<Definition[]>} [define]
 * @property {(message: string) => void} toast
 * @property {() => void} close
 * @property {(level: 'error' | 'warn', message: string, detail?: { stack?: string, page?: string }) => void} report
 * @property {{ get(module: string): Record<string, unknown>, save(module: string, values: Record<string, unknown>): void }} settings
 */

/** How long the kit keeps an address: less than the 10 minutes it lasts. */
const KEEP = 8 * 60 * 1000

/**
 * Builds the reader host of the book this view was opened for. It fails when the view wasn't
 * opened for a book (`witty.params` has no `item`).
 * @param {import('./bridge.js').Witty} witty what `connect()` answered
 * @param {{ fetch?: typeof fetch, now?: () => number }} [env] for tests
 * @returns {Promise<ReaderHost>}
 */
export async function readerHost(witty, { fetch: get = globalThis.fetch, now = Date.now } = {}) {
  const p = witty.params
  if (!p || typeof p.item !== 'string' || typeof p.format !== 'string' || !p.book) {
    throw Object.assign(new Error('This view was not opened for a book: the host gives a reader its item, format and book'), { name: 'WittyError' })
  }
  const r = witty.reader
  const quiet = (/** @type {Promise<unknown>} */ call) => call.then(() => {}, () => {})

  /** Addresses, each kept until it is about to run out, and asked for once at a time. @param {(k: any) => Promise<{ url: string }>} ask */
  const kept = (ask) => {
    const have = new Map()
    return {
      /** @param {any} k @param {boolean} [fresh] */
      url(k, fresh = false) {
        const h = have.get(k)
        if (h && !fresh && now() - h.at < KEEP) return h.url
        const url = ask(k).then((a) => a.url)
        have.set(k, { at: now(), url })
        url.catch(() => have.get(k)?.url === url && have.delete(k))
        return url
      },
    }
  }

  /** @type {ReaderHost} */
  const host = {
    key: p.key,
    book: p.book,
    format: p.format,
    ...(p.reading !== undefined && { reading: p.reading }),
    start: p.start ?? 0,
    saveProgress: (position, total) => void quiet(r.progress(position, total)),
    annotations: {
      list: async () => (await r.annotations.list()).annotations,
      add: async (a) => {
        // The host makes the id and the time.
        const { id, created, ...fields } = a
        return (await r.annotations.add({ ...fields, kind: fields.kind ?? 'bookmark' })).annotation
      },
      update: async (a, patch) => {
        const { id, kind, created, ...fields } = patch
        await r.annotations.update(a.id, fields)
      },
      remove: async (a) => {
        await r.annotations.remove(a.id)
      },
    },
    toast: (message) => void quiet(witty.notify(message)),
    close: () => void quiet(witty.close()),
    report: (level, message, detail) => void quiet(r.report(level, message, detail)),
    settings: { get: () => ({}), save: () => {} },
  }

  // The reader settings of this person, which every reader module shares.
  let values = {}
  try {
    values = (await r.settings.get()).values ?? {}
  } catch {
    // Nothing is saved, or the host can't say: the reader starts with its own defaults.
  }
  let saving = Promise.resolve()
  host.settings = {
    get: () => ({ ...values }),
    save: (_module, changes) => {
      values = { ...values, ...changes }
      const all = values
      // One after the other, so the last save is the one that is kept.
      saving = saving.then(() => r.settings.save(all)).then(() => {}, () => host.report('warn', 'the reader settings could not be saved'))
    },
  }

  if (p.format === 'pdf') {
    host.pdf = { url: (await r.file()).url }
  } else if (p.format === 'cbz') {
    const pages = kept((n) => r.page(n))
    host.comic = { pages: (await r.info()).pages ?? 0, pageUrl: (n) => pages.url(n) }
  } else if (p.format === 'epub') {
    const chapters = kept((path) => r.chapter(path))
    const info = await r.info()
    host.epub = {
      info: { spine: info.spine ?? [], toc: info.toc ?? [], words: info.words ?? [] },
      chapterUrl: (path) => chapters.url(path),
      async chapterHtml(path) {
        // An address that ran out is asked for again, once.
        for (let again = false; ; again = true) {
          const res = await get(await chapters.url(path, again)).catch(() => null)
          if (res?.ok) return res.text()
          if (again) throw new Error(`HTTP ${res?.status ?? 'unreachable'}`)
        }
      },
      search: async (q) => (await r.search(q)).hits,
    }
  }

  // A dictionary is there when the host says so: the call is answered with WM4017 if it isn't.
  try {
    await r.define('a')
    host.define = async (word) => (await r.define(word)).definitions
  } catch (e) {
    if (e?.problem?.code !== 'WM4017') host.define = async (word) => (await r.define(word)).definitions
  }
  return host
}
