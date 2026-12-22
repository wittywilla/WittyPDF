// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors
import { test } from 'node:test'
import assert from 'node:assert/strict'
import { wholeWords } from './snap.ts'

test('a stroke over part of a word marks the whole word, and no more', () => {
  const s = 'The reader’s well-kept notes, twice.'
  const cut = (a, b) => s.slice(...wholeWords(s, a, b))
  assert.equal(cut(6, 9), 'reader’s')
  assert.equal(cut(6, 15), 'reader’s well-kept')
  assert.equal(cut(3, 4), ' ', 'a space alone stays one')
  assert.equal(cut(25, 28), 'notes')
  assert.equal(cut(0, s.length), s)
})
