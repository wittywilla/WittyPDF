// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors
// The storage a frame without an origin gets: the person's settings, in place of the device.
import { test } from 'node:test'
import assert from 'node:assert/strict'
import { MAX_ENTRIES, MAX_ENTRY, installLocalStore, localStore } from './localStore.ts'

function make(first = {}) {
  let kept = first
  const writes = []
  const s = localStore(() => kept, (v) => { kept = v; writes.push(v) })
  return { s, writes, get kept() { return kept } }
}

test('what the kit keeps comes back, as strings', () => {
  const { s, kept, writes } = make()
  assert.equal(s.getItem('wms.ink'), null)
  s.setItem('wms.ink', '{"tool":"pen"}')
  s.setItem('wms.ink.pen', 1)
  assert.equal(s.getItem('wms.ink'), '{"tool":"pen"}')
  assert.equal(s.getItem('wms.ink.pen'), '1')
  assert.equal(s.length, 2)
  assert.deepEqual([s.key(0), s.key(1), s.key(2)], ['wms.ink', 'wms.ink.pen', null])
  assert.equal(writes.length, 2)
})

test('it reads what was kept on another day', () => {
  const { s } = make({ 'wms.reader.labels': '{"yellow":"Key"}', junk: 5 })
  assert.equal(s.getItem('wms.reader.labels'), '{"yellow":"Key"}')
  assert.equal(s.getItem('junk'), null, 'only text is believed')
  assert.equal(s.length, 1)
})

test('what isn\'t a record is nothing', () => {
  for (const bad of [undefined, null, 'x', 5, ['a']]) assert.equal(localStore(() => bad, () => assert.fail('wrote')).length, 0)
})

test('remove and clear', () => {
  const m = make({ a: '1', b: '2' })
  m.s.removeItem('a')
  assert.deepEqual(m.kept, { b: '2' })
  m.s.removeItem('zzz')
  assert.equal(m.writes.length, 1, 'nothing to remove, nothing written')
  m.s.clear()
  assert.deepEqual(m.kept, {})
})

test('a little is kept, and no more', () => {
  const m = make()
  m.s.setItem('big', 'x'.repeat(MAX_ENTRY + 1))
  assert.equal(m.s.getItem('big'), null)
  m.s.setItem('ok', 'x'.repeat(MAX_ENTRY))
  assert.equal(m.s.getItem('ok').length, MAX_ENTRY)
  for (let i = 0; i < MAX_ENTRIES + 5; i++) m.s.setItem('k' + i, 'v')
  assert.equal(m.s.length, MAX_ENTRIES)
  m.s.setItem('ok', 'changed')
  assert.equal(m.s.getItem('ok'), 'changed', 'one that is there can change when it is full')
})

test('it takes the place of a localStorage that throws', () => {
  const win = {}
  Object.defineProperty(win, 'localStorage', { configurable: true, get() { throw new Error('SecurityError') } })
  const { s } = make()
  assert.equal(installLocalStore(s, win), true)
  win.localStorage.setItem('a', 'b')
  assert.equal(win.localStorage.getItem('a'), 'b')
  const fixed = {}
  Object.defineProperty(fixed, 'localStorage', { configurable: false, get() { return 1 } })
  assert.equal(installLocalStore(s, fixed), false, 'a browser that won\'t is told')
})
