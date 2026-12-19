// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors
// The notes of a book as a Markdown file, for the person to keep (the Export button of the notes panel).
// WittyInk's own export saves with a link's download, which a view's frame can't do: the app saves it.
import type { Ann, BookMeta } from '@wittywilla/wittyink'

/** The Markdown: the book, then each page's quotes, bookmarks and notes. Handwriting is only counted. */
export function notesMarkdown(it: BookMeta, anns: Ann[], labels: Record<string, string>, heading: (page: number) => string): string {
  const lines = [`# ${it.title}`, it.author ? `*${it.author}*` : '', '']
  let last = -1
  for (const a of anns.filter((x) => x.kind !== 'ink')) {
    if (a.chapter !== last) { lines.push(`## ${heading(a.chapter)}`, ''); last = a.chapter }
    if (a.kind === 'bookmark') lines.push(`- Bookmark: ${a.quote}…`)
    else lines.push(`> ${a.quote.replace(/\s+/g, ' ').trim()}`, ...(labels[a.color] ? ['', `— **${labels[a.color]}**`] : []))
    if (a.note) lines.push('', a.note)
    lines.push('')
  }
  const strokes = anns.filter((x) => x.kind === 'ink').length
  if (strokes) lines.push(`*${strokes} handwritten strokes are kept in the reader.*`)
  return lines.join('\n')
}

/** A file name for the notes: no folder, none of the marks a bridge refuses, at most 120 characters. */
export function notesFileName(title: string): string {
  const clean = title.replace(/[\/\\:*?"<>|\u0000-\u001f]/g, ' ').replace(/\s+/g, ' ').trim().replace(/^\.+$/, '')
  const suffix = ' - notes.md'
  return (clean || 'Notes').slice(0, 120 - suffix.length).trim() + suffix
}
