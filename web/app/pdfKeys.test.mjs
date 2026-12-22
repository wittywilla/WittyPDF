// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors
// What a key does in the PDF reader, and that an open panel or pop-up keeps its keys.
import { test } from 'node:test'
import assert from 'node:assert/strict'
import { pdfKey } from './pdfKeys.ts'

test('page keys, space and a remote\'s Channel buttons move a screen', () => {
  for (const k of ['PageDown', ' ', 'ChannelDown']) assert.equal(pdfKey(k, false, false), 'down', k)
  for (const k of ['PageUp', 'ChannelUp']) assert.equal(pdfKey(k, false, false), 'up', k)
})

test('left and right turn pages unless the pages fill the width, where the reader scrolls', () => {
  assert.equal(pdfKey('ArrowRight', false, false), 'next')
  assert.equal(pdfKey('ArrowLeft', false, false), 'prev')
  assert.equal(pdfKey('ArrowRight', false, true), null)
  assert.equal(pdfKey('Home', false, false), 'first')
  assert.equal(pdfKey('End', false, true), 'last')
})

test('with a panel or pop-up open, none of them reach the pages', () => {
  for (const k of ['PageDown', ' ', 'ChannelDown', 'PageUp', 'ArrowRight', 'ArrowLeft', 'Home', 'End']) assert.equal(pdfKey(k, true, false), null, k)
})

test('in a document read from right to left, the next page is on the left', () => {
  assert.equal(pdfKey('ArrowLeft', false, false, true), 'next')
  assert.equal(pdfKey('ArrowRight', false, false, true), 'prev')
  assert.equal(pdfKey('PageDown', false, false, true), 'down')
})
