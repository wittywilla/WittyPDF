// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors
// The links a page has, out of what pdf.js says of its annotations: to a place in the file, or to a web address.
// Everything else a link can ask for (a script, a program, another file, a form to send) is not a link here: it is
// never offered, so it can't be followed. No React and no pdf.js, so it is tested on its own.

/** A place in the document: a page, from 0, and how far down it. */
export type Spot = { page: number; frac: number }
/** Where a link leads. */
export type Target = { spot: Spot } | { url: string }
/** A part of the page, in fractions of its size. */
export type Area = { x: number; y: number; w: number; h: number }
export type Link = { key: string; area: Area; to: Target }

/** The most links one page shows. */
export const MOST_LINKS = 2000
/** The longest address that is opened: what the app takes. */
const MOST_URL = 2048

/**
 * A web address a link may lead to, written out in full (a name in other letters as the network has it), or null. Only
 * http and https, and none that carries a name and password: those are made to look like another site's.
 */
export function webAddress(raw: unknown): string | null {
  if (typeof raw !== 'string') return null
  try {
    const u = new URL(raw)
    if ((u.protocol !== 'http:' && u.protocol !== 'https:') || !u.hostname || u.username || u.password) return null
    return u.href.length <= MOST_URL ? u.href : null
  } catch { return null }
}

/** The page a named action goes to, from `page` of `pages`; null for one that isn't a page. */
export function namedPage(action: unknown, page: number, pages: number): number | null {
  const to = action === 'NextPage' ? page + 1 : action === 'PrevPage' ? page - 1 : action === 'FirstPage' ? 0 : action === 'LastPage' ? pages - 1 : -1
  return to >= 0 && to < pages ? to : null
}

/** How a page is laid out: pdf.js's viewport at any scale. */
type View = { width: number; height: number; convertToViewportRectangle(r: number[]): number[] }

/** The part of the page a link covers, kept to the page; null when nothing of it is on the page. */
export function areaOf(rect: unknown, view: View): Area | null {
  if (!Array.isArray(rect) || rect.length !== 4 || !rect.every(Number.isFinite)) return null
  const [a, b, c, d] = view.convertToViewportRectangle(rect)
  const cut = (v: number, most: number) => Math.max(0, Math.min(1, v / most))
  const x = cut(Math.min(a, c), view.width), y = cut(Math.min(b, d), view.height)
  const w = cut(Math.max(a, c), view.width) - x, h = cut(Math.max(b, d), view.height) - y
  return w > 0 && h > 0 ? { x, y, w, h } : null
}

/**
 * The links of page `page` of `pages`. `find` says where a destination of the file is, or null when there is no such
 * place: a link that leads nowhere is left out.
 */
export async function linksOf(annotations: any[], page: number, pages: number, view: View, find: (dest: any) => Promise<Spot | null>): Promise<Link[]> {
  const found = await Promise.all(annotations.filter((a) => a?.subtype === 'Link').slice(0, MOST_LINKS).map(async (a, i): Promise<Link | null> => {
    const area = areaOf(a.rect, view)
    if (!area) return null
    const key = `${page}:${i}`
    if (a.dest) {
      const spot = await find(a.dest).catch(() => null)
      return spot && { key, area, to: { spot } }
    }
    const url = webAddress(a.url)
    if (url) return { key, area, to: { url } }
    const to = namedPage(a.action, page, pages)
    return to === null ? null : { key, area, to: { spot: { page: to, frac: 0 } } }
  }))
  return found.filter((l) => l !== null)
}

/** The size a finger needs, in pixels. */
export const TOUCH = 44

/**
 * The link a finger meant: the nearest one whose touch size (44 pixels at least, around its middle) holds the point.
 * Links are often lines of a list, so each keeps its own size on the page and the nearest one wins.
 */
export function nearest<T>(x: number, y: number, links: { r: { left: number; top: number; right: number; bottom: number }; it: T }[]): T | null {
  let best: T | null = null
  let far = Infinity
  for (const { r, it } of links) {
    const dx = Math.max(r.left - x, 0, x - r.right), dy = Math.max(r.top - y, 0, y - r.bottom)
    if (dx > Math.max(0, (TOUCH - (r.right - r.left)) / 2) || dy > Math.max(0, (TOUCH - (r.bottom - r.top)) / 2)) continue
    const d = Math.hypot(dx, dy)
    if (d < far) { far = d; best = it }
  }
  return best
}

/** The words of a page's text layer that lie under `area` of it, for the link's name. */
export function wordsUnder(page: Element, area: Area): string {
  const p = page.getBoundingClientRect()
  const x1 = p.left + area.x * p.width, x2 = x1 + area.w * p.width
  const y1 = p.top + area.y * p.height, y2 = y1 + area.h * p.height
  const parts: string[] = []
  for (const el of page.querySelectorAll('.textLayer span')) {
    const node = el.firstChild
    if (!(node instanceof Text) || el.childNodes.length > 1) continue
    const r = el.getBoundingClientRect()
    const mid = (r.top + r.bottom) / 2
    if (mid < y1 || mid > y2 || r.right <= x1 || r.left >= x2) continue
    if (r.left >= x1 - 2 && r.right <= x2 + 2) { parts.push(node.data); continue }
    const range = document.createRange()
    let part = ''
    for (let i = 0; i < node.length; i++) {
      range.setStart(node, i); range.setEnd(node, i + 1)
      const c = range.getBoundingClientRect()
      const at = (c.left + c.right) / 2
      if (at >= x1 && at <= x2) part += node.data[i]
    }
    parts.push(part)
  }
  return parts.join(' ').replace(/\s+/g, ' ').trim().slice(0, 200)
}

/** A link's name, as a screen reader says it: its words and where it leads. */
export function linkName(words: string, to: Target): string {
  const where = 'url' in to ? `web page at ${new URL(to.url).host}` : `page ${to.spot.page + 1}`
  return words ? `${words}, ${where}` : where[0].toUpperCase() + where.slice(1)
}
