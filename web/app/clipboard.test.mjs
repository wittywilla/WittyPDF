// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors
// WittyInk copies with navigator.clipboard; in the view it is the app's copy.
import { test } from 'node:test'
import assert from 'node:assert/strict'
import { clipboardFor, installClipboard } from './clipboard.ts'

test('writeText asks the app, and says no when the app did not copy', async () => {
  const asked = []
  const board = clipboardFor(async (t) => { asked.push(t); return t !== 'no' })
  await board.writeText('yes')
  await assert.rejects(board.writeText('no'), (e) => e.name === 'NotAllowedError')
  assert.deepEqual(asked, ['yes', 'no'])
})

test('it is where the kit looks', async () => {
  const nav = {}
  Object.defineProperty(nav, 'clipboard', { configurable: true, get() { throw new Error('blocked') } })
  const board = clipboardFor(async () => true)
  assert.equal(installClipboard(board, nav), true)
  await nav.clipboard.writeText('x')
})
