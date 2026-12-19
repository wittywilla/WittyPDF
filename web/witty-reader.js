// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors

// The reader kit of WittyPDF's view: what WittyInk's ReaderHost was in 0.9, built from the view bridge
// (witty.js). A copy of the SDK's sdk/ts/reader.js at ac2013e, trimmed to a PDF and changed in the three
// places the host bridge is giving up (reader.annotations, reader.settings, reader.define): they are the
// module's own person routes now, called with witty.call(<operationId>), and `settings` is shaped for them.
//
//   import { connect } from './witty.js'
//   import { readerHost } from './witty-reader.js'
//   const host = await readerHost(await connect())
//
// What differs from the SDK's kit:
// - annotations:  listAnnotations, addAnnotation, updateAnnotation, deleteAnnotation (api.json).
// - define:       defineWord, always there (this module has the dictionary).
// - settings:     getReaderSettings / putReaderSettings. `get('wittypdf')` is the person's values as they
//                 are (zoom, twoPages, pageColour, books, local); `get(<other module>)` is that module's own
//                 object inside them (WittyInk's `wittyink`). `save` merges at the top level, one write after
//                 the other so the last one wins, and keeps what the route answers.
// - copy, device: `copy(text)` is the bridge's `witty.copy`, which arrives with the next SDK; until then it
//                 does nothing and answers false. `device` is what the app runs on (`tv`, `phone`, ...).

/** How long the kit waits after the last settings change before it writes. */
export const SAVE_AFTER = 400

/** What a person's settings route is: one call at a time, and the last write wins. */
function settingsStore(call, report, first) {
  let values = first
  let saving = Promise.resolve()
  let timer = null
  let pending = {}
  const flush = () => {
    timer = null
    const changes = pending
    pending = {}
    saving = saving
      .then(() => call('putReaderSettings', { body: { values: changes } }))
      .then(
        (a) => {
          // What the server has now, for the choices nobody here touched since.
          values = { ...(a?.values ?? values), ...pending }
        },
        () => report('warn', 'the reader settings could not be saved'),
      )
    return saving
  }
  return {
    get: (module) => {
      if (module === 'wittypdf') return { ...values }
      const own = values[module]
      return own && typeof own === 'object' && !Array.isArray(own) ? { ...own } : {}
    },
    save: (module, changes) => {
      const top = module === 'wittypdf' ? changes : { [module]: { ...(values[module] ?? {}), ...changes } }
      values = { ...values, ...top }
      pending = { ...pending, ...top }
      clearTimeout(timer)
      timer = setTimeout(flush, SAVE_AFTER)
    },
    /** Writes what is waiting now (the view is closing). */
    flush: () => {
      clearTimeout(timer)
      return Object.keys(pending).length ? flush() : saving
    },
  }
}

/**
 * Builds the reader host of the book this view was opened for. It fails when the view wasn't
 * opened for a book (`witty.params` has no `item`).
 * @param {import('./witty.js').Witty} witty what `connect()` answered
 */
export async function readerHost(witty) {
  const p = witty.params
  if (!p || typeof p.item !== 'string' || typeof p.format !== 'string' || !p.book) {
    throw Object.assign(new Error('This view was not opened for a book: the host gives a reader its item, format and book'), { name: 'WittyError' })
  }
  const r = witty.reader
  const item = p.item
  const quiet = (call) => call.then(() => {}, () => {})
  const call = (operation, o) => witty.call(operation, o)
  const report = (level, message, detail) => void quiet(r.report(level, message, detail))

  // The person's choices: if they can't be read the reader starts with its own defaults.
  let first = {}
  try {
    first = (await call('getReaderSettings')).values ?? {}
  } catch {
    report('warn', 'the reader settings could not be read')
  }
  const settings = settingsStore(call, report, first)

  /** @type {any} */
  const host = {
    key: p.key,
    book: p.book,
    format: p.format,
    start: p.start ?? 0,
    device: witty.hello?.device,
    saveProgress: (position, total) => void quiet(r.progress(position, total)),
    annotations: {
      list: async () => (await call('listAnnotations', { path: { item } })).annotations,
      add: async (a) => {
        // The module makes the id and the time.
        const { id, created, ...fields } = a
        return (await call('addAnnotation', { path: { item }, body: { ...fields, kind: fields.kind ?? 'bookmark' } })).annotation
      },
      update: async (a, patch) => {
        const { id, kind, created, ...fields } = patch
        await call('updateAnnotation', { path: { item, id: a.id }, body: fields })
      },
      remove: async (a) => {
        await call('deleteAnnotation', { path: { item, id: a.id } })
      },
    },
    define: async (word) => (await call('defineWord', { query: { word } })).definitions,
    toast: (message) => void quiet(witty.notify(message)),
    close: () => {
      void quiet(settings.flush().then(() => witty.close()))
    },
    report,
    settings,
    // TODO(sdk): witty.copy({ text }) comes with the next SDK rev; until then nothing is copied, and nothing shows.
    copy: async (text) => {
      if (typeof witty.copy !== 'function') return false
      try {
        await witty.copy({ text })
        return true
      } catch {
        return false
      }
    },
    save: (file) => witty.save(file),
  }
  host.pdf = { url: (await r.file()).url }
  return host
}
