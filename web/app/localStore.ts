// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors
// A view's frame has no storage of its own (it has no origin, so `localStorage` throws). WittyInk's kit
// keeps the pen's colours and sizes (`wms.ink`), what each highlight colour means (`wms.reader.labels`) and
// whether a pen was seen (`wms.ink.pen`) there, and the reader reads them back the same way. This is the
// `localStorage` they get instead: a small store in the person's reader settings (the `local` choice), so
// what was kept on one device now follows the person. It is put in front of the kit before anything reads it.

/** The most a single entry may be, in characters; more is not kept. */
export const MAX_ENTRY = 4000
/** The most entries. */
export const MAX_ENTRIES = 16

type Reads = () => Record<string, unknown> | undefined
type Writes = (local: Record<string, string>) => void

/** The storage: reads what the settings hold, and writes the whole `local` choice on every change. */
export function localStore(read: Reads, write: Writes): Storage {
  const all = (): Record<string, string> => {
    const v = read()
    const out: Record<string, string> = {}
    if (v && typeof v === 'object' && !Array.isArray(v)) for (const [k, s] of Object.entries(v)) if (typeof s === 'string') out[k] = s
    return out
  }
  const store = {
    get length() { return Object.keys(all()).length },
    key: (i: number) => Object.keys(all())[i] ?? null,
    getItem: (k: string) => all()[String(k)] ?? null,
    setItem: (k: string, v: string) => {
      const cur = all()
      const s = String(v)
      if (s.length > MAX_ENTRY || (!(String(k) in cur) && Object.keys(cur).length >= MAX_ENTRIES)) return
      write({ ...cur, [String(k)]: s })
    },
    removeItem: (k: string) => {
      const cur = all()
      if (!(String(k) in cur)) return
      delete cur[String(k)]
      write(cur)
    },
    clear: () => write({}),
  }
  return store as unknown as Storage
}

/** Puts a store where the page's `localStorage` is. False if the browser won't have it. */
export function installLocalStore(store: Storage, win: Window = window): boolean {
  try {
    Object.defineProperty(win, 'localStorage', { configurable: true, get: () => store })
    return win.localStorage === store
  } catch {
    return false
  }
}
