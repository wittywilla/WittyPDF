// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors
// The notes as a Markdown file, and its name.
import { test } from 'node:test'
import assert from 'node:assert/strict'
import { notesFileName, notesMarkdown } from './notes.ts'

const ann = (o) => ({ id: 1, kind: 'highlight', chapter: 0, pos: 0, quote: '', prefix: '', suffix: '', color: 'yellow', note: '', created: 0, ...o })
const page = (c) => `Page ${c + 1}`

test('quotes, bookmarks and notes by page, and handwriting counted', () => {
  const md = notesMarkdown(
    { title: 'A Title', author: 'An Author' },
    [
      ann({ chapter: 0, quote: '  some   spaced\nwords ', note: 'why' }),
      ann({ id: 2, kind: 'bookmark', chapter: 0, quote: 'Page 1' }),
      ann({ id: 3, chapter: 3, quote: 'later', color: 'green' }),
      ann({ id: 4, kind: 'ink', chapter: 3, data: '{}' }),
      ann({ id: 5, kind: 'ink', chapter: 4, data: '{}' }),
    ],
    { green: 'Key idea' },
    page,
  )
  assert.equal(md, ['# A Title', '*An Author*', '', '## Page 1', '', '> some spaced words', '', 'why', '', '- Bookmark: Page 1…', '', '## Page 4', '', '> later', '', '— **Key idea**', '', '*2 handwritten strokes are kept in the reader.*'].join('\n'))
})

test('no author, no notes: a title only', () => {
  assert.equal(notesMarkdown({ title: 'T' }, [], {}, page), '# T\n\n')
})

test('the file name is one a bridge takes', () => {
  assert.equal(notesFileName('A: B/C'), 'A B C - notes.md')
  assert.equal(notesFileName('...'), 'Notes - notes.md')
  assert.equal(notesFileName('   '), 'Notes - notes.md')
  for (const t of ['x'.repeat(500), 'a?b*c|d<e>f"g\\h', 'tab\there\u0001']) {
    const n = notesFileName(t)
    assert.ok(n.length >= 1 && n.length <= 120, n.length)
    assert.ok(!/[\/\\:*?"<>|\u0000-\u001f]/.test(n), n)
    assert.ok(n.endsWith(' - notes.md'))
  }
})
