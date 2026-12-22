// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors
// The words under a stroke of the highlighter, so it marks the text and not the paper: the spans of
// pdf.js's text layer that the stroke crosses, cut to the letters it covers and widened to whole words.

const inWord = (c: string | undefined) => !!c && /[\p{L}\p{N}'’-]/u.test(c)

/** Letters `a` to `b` of a text, widened to whole words. */
export function wholeWords(text: string, a: number, b: number): [number, number] {
  while (a > 0 && inWord(text[a - 1]) && inWord(text[a])) a--
  while (b < text.length && inWord(text[b]) && inWord(text[b - 1])) b++
  return [a, b]
}

export type Marked = { quote: string; rects: DOMRect[] }

/**
 * What a stroke covers on `page` (in the window's pixels), or null when it isn't a line over text: it goes up
 * and down too much, is shorter than a letter is high, or there is no text under it.
 */
export function textUnder(page: Element, x1: number, x2: number, y1: number, y2: number): Marked | null {
  const y = (y1 + y2) / 2
  const found: { el: Element; r: DOMRect }[] = []
  for (const el of page.querySelectorAll('.textLayer span')) {
    if (el.querySelector('span') || !el.textContent) continue
    const r = el.getBoundingClientRect()
    if (r.top <= y && r.bottom >= y && r.left < x2 && r.right > x1) found.push({ el, r })
  }
  if (!found.length) return null
  const high = Math.max(...found.map((f) => f.r.height))
  if (y2 - y1 >= high * 1.6 || x2 - x1 <= high) return null
  found.sort((a, b) => a.r.left - b.r.left)
  const rects: DOMRect[] = []
  let quote = ''
  let end = 0
  for (const { el, r } of found) {
    const node = el.firstChild
    if (!(node instanceof Text)) continue
    const range = document.createRange()
    let a = -1, b = -1
    for (let i = 0; i < node.length; i++) {
      range.setStart(node, i); range.setEnd(node, i + 1)
      const c = range.getBoundingClientRect()
      const mid = (c.left + c.right) / 2
      if (mid >= x1 && mid <= x2) { if (a < 0) a = i; b = i + 1 }
    }
    if (a < 0) continue
    ;[a, b] = wholeWords(node.data, a, b)
    range.setStart(node, a); range.setEnd(node, b)
    if (quote && r.left - end > high * 0.15 && !/\s$/.test(quote)) quote += ' '
    quote += node.data.slice(a, b)
    end = r.right
    rects.push(...range.getClientRects())
  }
  return quote.trim() && rects.length ? { quote, rects } : null
}
