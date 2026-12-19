// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors
// What the reader remembers about how a person likes to read: where each choice is kept, what is believed.
import { test } from 'node:test'
import assert from 'node:assert/strict'
import { DEF, MAX_BOOKS, bookZoom, loadPrefs, toSettings, withBookZoom } from './prefs.ts'

test('nothing kept: fit width, one page, as printed', () => {
  assert.deepEqual(loadPrefs(undefined, 'k'), DEF)
  assert.deepEqual(loadPrefs({}, 'k'), { zoom: 'width', spread: false, theme: 'normal' })
})

test('the settings page decides the fit, two pages and the page colour', () => {
  assert.deepEqual(loadPrefs({ zoom: 'page', twoPages: true, pageColour: 'sepia' }, 'k'), { zoom: 'page', spread: true, theme: 'sepia' })
})

test('what a server says is checked, not trusted', () => {
  const v = { zoom: 'huge', twoPages: 'yes', pageColour: 'red', books: { k: { zoom: 'big' } } }
  assert.deepEqual(loadPrefs(v, 'k'), DEF)
  assert.deepEqual(loadPrefs({ books: 'x' }, 'k'), DEF)
  assert.deepEqual(loadPrefs({ books: ['k'] }, 'k'), DEF)
  for (const z of [0, -1, 9, Infinity, NaN, null, '2']) assert.equal(bookZoom({ books: { k: { zoom: z } } }, 'k'), undefined, String(z))
})

test('a zoom in percent is one book\'s own, and wins over the fit', () => {
  const v = { zoom: 'page', books: { a: { zoom: 1.5, at: 1 }, b: { zoom: 2, at: 2 } } }
  assert.equal(loadPrefs(v, 'a').zoom, 1.5)
  assert.equal(loadPrefs(v, 'b').zoom, 2)
  assert.equal(loadPrefs(v, 'c').zoom, 'page', 'a book with none follows the fit')
})

test('a fit goes to the person\'s settings and frees the book\'s own zoom; a percent is only the book\'s', () => {
  const have = { zoom: 'page', books: { k: { zoom: 2, at: 5 }, o: { zoom: 1.25, at: 4 } } }
  assert.deepEqual(toSettings({ zoom: 'width', spread: true, theme: 'dark' }, have, 'k', 9), { twoPages: true, pageColour: 'dark', zoom: 'width', books: { o: { zoom: 1.25, at: 4 } } })
  const pct = toSettings({ zoom: 1.5, spread: false, theme: 'normal' }, have, 'k', 9)
  assert.equal(pct.zoom, undefined, 'a percent never reaches the settings page')
  assert.deepEqual(pct.books, { k: { zoom: 1.5, at: 9 }, o: { zoom: 1.25, at: 4 } })
  const none = toSettings({ zoom: 'page', spread: false, theme: 'normal' }, { zoom: 'width' }, 'k')
  assert.equal(none.books, undefined, 'no zoom of the book\'s to free, nothing to send')
})

test('only the latest books keep a zoom', () => {
  let books = {}
  for (let i = 0; i < MAX_BOOKS + 5; i++) books = withBookZoom(books, 'b' + i, 1 + i / 100, i)
  assert.equal(Object.keys(books).length, MAX_BOOKS)
  assert.ok(!('b0' in books) && 'b' + (MAX_BOOKS + 4) in books)
  const again = withBookZoom(books, 'b' + (MAX_BOOKS + 4), 3, 1e9)
  assert.equal(again['b' + (MAX_BOOKS + 4)].zoom, 3)
  assert.equal(Object.keys(again).length, MAX_BOOKS, 'a book that is already there takes no more room')
  assert.deepEqual(withBookZoom({ x: { zoom: 'bad' }, y: 5, z: { zoom: 2, at: 1 } }, 'k', null), { z: { zoom: 2, at: 1 } }, 'junk is dropped')
})

test('what is kept for 60 books fits the 16 KB of a person\'s choices', () => {
  let books = {}
  for (let i = 0; i < MAX_BOOKS; i++) books = withBookZoom(books, 'k'.repeat(64) + i, 1.123456, 1e13 + i)
  assert.ok(JSON.stringify(books).length < 8 * 1024, String(JSON.stringify(books).length))
})
