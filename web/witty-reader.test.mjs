// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors
// The reader kit of the view (witty-reader.js), over a made-up bridge: the annotations, definitions and
// settings go to the module's own routes by operation id; the file, progress and reports go to the host's.
import { test, mock } from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { SAVE_AFTER, readerHost } from './witty-reader.js'

const api = JSON.parse(readFileSync(new URL('../api.json', import.meta.url), 'utf8'))
const operations = new Set(Object.values(api.paths).flatMap((p) => Object.values(p).map((o) => o.operationId)))

/** A bridge with a module behind it: `answer(operation, o)` says what a route answers. */
function bridge({ answer = () => ({}), params = {}, hello = { device: 'desktop' }, copy } = {}) {
  const calls = []
  const host = []
  const witty = {
    hello,
    params: { item: '10', format: 'pdf', start: 2.5, key: 'book-key', book: { title: 'T', author: 'A' }, ...params },
    call: async (operation, o = {}) => {
      assert.ok(operations.has(operation), `${operation} is not a route of api.json`)
      calls.push([operation, o])
      return answer(operation, o)
    },
    notify: async (t) => host.push(['notify', t]),
    close: async () => host.push(['close']),
    save: async (f) => { host.push(['save', f.name]); return { saved: true } },
    reader: {
      file: async () => ({ url: 'http://h/api/reader/file?ticket=t', size: 100 }),
      progress: async (p, t) => host.push(['progress', p, t]),
      report: async (l, m, d) => host.push(['report', l, m, d]),
    },
    ...(copy && { copy }),
  }
  return { witty, calls, host }
}

const settle = () => new Promise((ok) => setImmediate(ok))

test('a view that was not opened for a book is refused', async () => {
  for (const params of [{ item: undefined }, { format: undefined }, { book: undefined }]) {
    const { witty } = bridge({ params })
    await assert.rejects(readerHost(witty), /not opened for a book/)
  }
})

test('the book comes from the params and the file from the host', async () => {
  const { witty } = bridge()
  const h = await readerHost(witty)
  assert.deepEqual([h.key, h.format, h.start, h.book, h.device], ['book-key', 'pdf', 2.5, { title: 'T', author: 'A' }, 'desktop'])
  assert.deepEqual(h.pdf, { url: 'http://h/api/reader/file?ticket=t' }, 'the address only: the reader has its own decoders')
})

test('annotations are the module\'s own routes for this book', async () => {
  const stored = { id: 7, kind: 'highlight', chapter: 1, pos: 1.2, quote: 'q', prefix: '', suffix: '', color: 'yellow', note: '', created: 5 }
  const { witty, calls } = bridge({
    answer: (op) => (op === 'listAnnotations' ? { annotations: [stored] } : op === 'addAnnotation' ? { annotation: stored } : {}),
  })
  const h = await readerHost(witty)
  assert.deepEqual(await h.annotations.list(), [stored])
  const made = await h.annotations.add({ id: 0, created: 9, kind: 'highlight', chapter: 1, quote: 'q' })
  assert.deepEqual(made, stored)
  await h.annotations.add({ chapter: 2 })
  await h.annotations.update(stored, { id: 99, kind: 'ink', created: 1, note: 'n', color: 'green' })
  await h.annotations.remove(stored)
  const named = calls.filter(([op]) => op !== 'getReaderSettings')
  assert.deepEqual(named[0], ['listAnnotations', { path: { item: '10' } }])
  assert.deepEqual(named[1], ['addAnnotation', { path: { item: '10' }, body: { kind: 'highlight', chapter: 1, quote: 'q' } }], 'the module makes the id and the time')
  assert.deepEqual(named[2][1].body, { chapter: 2, kind: 'bookmark' }, 'a kind is always sent')
  assert.deepEqual(named[3], ['updateAnnotation', { path: { item: '10', id: 7 }, body: { note: 'n', color: 'green' } }], 'the kind, id and time never change')
  assert.deepEqual(named[4], ['deleteAnnotation', { path: { item: '10', id: 7 } }])
})

test('a failing route reaches the reader, which says so', async () => {
  const { witty } = bridge({ answer: (op) => { if (op === 'addAnnotation') throw new Error('too many'); return { values: {} } } })
  const h = await readerHost(witty)
  await assert.rejects(h.annotations.add({ kind: 'ink' }), /too many/)
})

test('define is the dictionary of the module, always offered', async () => {
  const { witty, calls } = bridge({ answer: (op) => (op === 'defineWord' ? { definitions: [{ word: 'w' }] } : { values: {} }) })
  const h = await readerHost(witty)
  assert.deepEqual(await h.define('word'), [{ word: 'w' }])
  assert.deepEqual(calls.at(-1), ['defineWord', { query: { word: 'word' } }])
})

test('progress, notices and reports go to the host', async () => {
  const { witty, host } = bridge()
  const h = await readerHost(witty)
  h.saveProgress(3.25, 40)
  h.toast('Bookmarked')
  h.report('warn', 'a PDF could not be opened', { stack: 's' })
  await settle()
  assert.deepEqual(host, [['progress', 3.25, 40], ['notify', 'Bookmarked'], ['report', 'warn', 'a PDF could not be opened', { stack: 's' }]])
})

test('the choices are read once, and a module\'s own part is its object', async () => {
  const values = { zoom: 'page', twoPages: true, pageColour: 'sepia', books: { 'book-key': { zoom: 1.5 } }, wittyink: { pressure: false } }
  const { witty, calls } = bridge({ answer: () => ({ values }) })
  const h = await readerHost(witty)
  assert.equal(calls.filter(([op]) => op === 'getReaderSettings').length, 1)
  assert.deepEqual(h.settings.get('wittypdf'), values)
  assert.deepEqual(h.settings.get('wittyink'), { pressure: false })
  assert.deepEqual(h.settings.get('nobody'), {})
  h.settings.get('wittypdf').zoom = 'width'
  assert.equal(h.settings.get('wittypdf').zoom, 'page', 'a copy: the reader can\'t change them by accident')
})

test('settings the server can\'t say leave the reader its own defaults, and a log line', async () => {
  const { witty, host } = bridge({ answer: () => { throw new Error('down') } })
  const h = await readerHost(witty)
  assert.deepEqual(h.settings.get('wittypdf'), {})
  await settle()
  assert.deepEqual(host.map((x) => x.slice(0, 3)), [['report', 'warn', 'the reader settings could not be read']])
})

test('changes are written a moment after the last one, together, and what is written is merged', async () => {
  mock.timers.enable({ apis: ['setTimeout'] })
  try {
    const { witty, calls } = bridge({ answer: (op, o) => (op === 'putReaderSettings' ? { values: { ...o.body.values, zoom: 'width' } } : { values: { zoom: 'width' } }) })
    const h = await readerHost(witty)
    h.settings.save('wittypdf', { pageColour: 'dark' })
    h.settings.save('wittypdf', { twoPages: true })
    h.settings.save('wittyink', { pressure: false })
    h.settings.save('wittyink', { snap: false })
    assert.equal(h.settings.get('wittypdf').pageColour, 'dark', 'the reader sees it at once')
    assert.deepEqual(h.settings.get('wittyink'), { pressure: false, snap: false })
    assert.equal(calls.filter(([op]) => op === 'putReaderSettings').length, 0)
    mock.timers.tick(SAVE_AFTER - 1)
    assert.equal(calls.filter(([op]) => op === 'putReaderSettings').length, 0)
    mock.timers.tick(1)
    await settle()
    const puts = calls.filter(([op]) => op === 'putReaderSettings')
    assert.equal(puts.length, 1)
    assert.deepEqual(puts[0][1], { body: { values: { pageColour: 'dark', twoPages: true, wittyink: { pressure: false, snap: false } } } })
    assert.deepEqual(h.settings.get('wittypdf').zoom, 'width', 'and it keeps what the server answered')
  } finally {
    mock.timers.reset()
  }
})

test('closing writes what is waiting first, then closes', async () => {
  mock.timers.enable({ apis: ['setTimeout'] })
  try {
    const { witty, calls, host } = bridge()
    const h = await readerHost(witty)
    h.settings.save('wittypdf', { zoom: 'page' })
    h.close()
    await settle()
    await settle()
    assert.ok(calls.some(([op, o]) => op === 'putReaderSettings' && o.body.values.zoom === 'page'))
    assert.deepEqual(host.at(-1), ['close'])
    // Nothing waiting: it closes at once.
    h.close()
    await settle()
    assert.equal(host.filter((x) => x[0] === 'close').length, 2)
  } finally {
    mock.timers.reset()
  }
})

test('a settings write that fails is a log line, and the next one is tried', async () => {
  mock.timers.enable({ apis: ['setTimeout'] })
  try {
    let fail = true
    const { witty, host } = bridge({ answer: (op, o) => { if (op === 'putReaderSettings' && fail) throw new Error('no'); return { values: o?.body?.values ?? {} } } })
    const h = await readerHost(witty)
    h.settings.save('wittypdf', { zoom: 'page' })
    mock.timers.tick(SAVE_AFTER)
    await settle()
    assert.deepEqual(host.filter((x) => x[0] === 'report').map((x) => x[2]), ['the reader settings could not be saved'])
    fail = false
    h.settings.save('wittypdf', { zoom: 'width' })
    mock.timers.tick(SAVE_AFTER)
    await settle()
    assert.equal(h.settings.get('wittypdf').zoom, 'width')
  } finally {
    mock.timers.reset()
  }
})

test('copy is the bridge\'s, and nothing until the bridge has it', async () => {
  const none = await readerHost(bridge().witty)
  assert.equal(await none.copy('x'), false)
  const got = []
  const some = await readerHost(bridge({ copy: async ({ text }) => { got.push(text); return { copied: true } } }).witty)
  assert.equal(await some.copy('quote'), true)
  assert.deepEqual(got, ['quote'])
  const broken = await readerHost(bridge({ copy: async () => { throw new Error('refused') } }).witty)
  assert.equal(await broken.copy('x'), false)
})

test('saving a file is the bridge\'s', async () => {
  const { witty, host } = bridge()
  const h = await readerHost(witty)
  assert.deepEqual(await h.save({ name: 'n.md', type: 'text/markdown', data: 'x' }), { saved: true })
  assert.deepEqual(host, [['save', 'n.md']])
})
