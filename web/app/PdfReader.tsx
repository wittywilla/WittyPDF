// SPDX-License-Identifier: AGPL-3.0-or-later
//
// WittyPDF - PDFs with selectable text, zoom, outline, thumbnails and search.
// Copyright (C) 2026 WittyWilla and contributors
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU Affero General Public License as published
// by the Free Software Foundation, either version 3 of the License, or
// (at your option) any later version.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See the
// GNU Affero General Public License for more details.
//
// You should have received a copy of the GNU Affero General Public License
// along with this program. If not, see <https://www.gnu.org/licenses/>.

import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import type { PDFDocumentProxy, PDFPageProxy, RenderTask } from 'pdfjs-dist/build/pdf.mjs'
import { centerline, cite, colorName, Define, Field, fill, HighlightEditor, hits, IconBack, IconBookmark, IconClose, IconContents, IconDown, IconHandwriting, IconNext, IconNotes, IconPrev, IconSearch, IconSettings, IconSpeaker, IconStop, IconZoomIn, IconZoomOut, InkBar, InkDefs, InkStroke, loadInk, NotesPanel, outline, pointPressure, Range, remoteKey, roveKey, saveInk, laterSaver, NotesFiles, SelectionBar, Sheet, useAnnotations, useColorLabels, useHost, type Ann, type DrawTool, type InkPrefs, type Stroke } from '@wittywilla/wittyink'
import './pdf.css'
import { pdfjs } from './library'
import { linkName, linksOf, nearest, webAddress, wordsUnder, type Link, type Spot } from './links'
import { OpenAddress } from './OpenAddress'
import { pdfKey } from './pdfKeys'
import { loadPrefs, toSettings, type Prefs } from './prefs'
import { onRemote } from './remote'
import { textUnder } from './snap'
import { whenVoices } from './speech'

// WittyPDF: the PDF reader, for papers, textbooks and scans: pages drawn by pdf.js
// (loaded only when a PDF is opened) with selectable text, zoom, one or two
// pages across, outline and page thumbnails, search, and the same study
// tools as the EPUB reader: highlights with notes, handwriting with pen
// pressure, bookmarks, definitions and citations.
//
// Pages never reflow in a PDF, so highlights are kept as boxes on the page
// (fractions of its size) and ink in PDF points. Only pages near the screen
// are drawn, and canvases are capped in size, so long books stay light on
// low-end hardware.

// The library, its worker and the decoders are this view's own files (scripts/build.mjs puts them next to app.js).
const OWN = import.meta.url
const ASSETS = new URL('./pdfjs/', OWN).href

// The reader host of the kit (adaptHost), and the device the view runs on (read.tsx adds it).
type Host = ReturnType<typeof useHost> & { device?: string; finished?(done: boolean): void }

/** Why a document isn't open: the app's problem, or `password` and `unreadable` for what pdf.js found. */
export type Problem = { message?: string; code?: string; status?: number; fix?: string }

type Size = { w: number; h: number } // a page in PDF points
type Box = [number, number, number, number, number] // page, x, y, w, h (fractions of the page)
// An error's message for host.report: addresses lose their query strings
// (they can carry a token), and it is kept short.
const errText = (e: unknown) => String((e as Error)?.message || e || '').replace(/([a-z][a-z0-9+.-]*:\/\/[^\s?#"']*|\/[^\s?#"']*)[?#][^\s"']*/gi, '$1').slice(0, 500)
const GAP = 16
const MAX_PIXELS = 8e6 // per page canvas; keeps memory in check on phones and TVs
const ZOOM_LOW = 0.25
const ZOOM_TOP = 5
const ZOOMS = [0.5, 0.67, 0.8, 1, 1.25, 1.5, 2, 3, 4]
const FILTERS: Record<Prefs['theme'], string> = { normal: 'none', sepia: 'sepia(.35) brightness(.97)', dark: 'invert(.9) hue-rotate(180deg)' }

// How long nothing may be heard of a document being opened.
const STALL = 30_000

// Small pages in a grid: the kit's icons have none that says so.
const IconThumbs = () => <svg viewBox="0 0 24 24" width={20} height={20} fill="currentColor" aria-hidden="true"><path d="M4 3h6v8H4zm10 0h6v8h-6zM4 13h6v8H4zm10 0h6v8h-6z" /></svg>

// A rectangle of the window as a box on its page.
const boxOn = (page: number, r: DOMRect, pr: DOMRect): Box => [page, (r.left - pr.left) / pr.width, (r.top - pr.top) / pr.height, r.width / pr.width, r.height / pr.height]

// Joins the boxes of a selection that sit on the same line.
function mergeBoxes(boxes: Box[]): Box[] {
  const out: Box[] = []
  for (const b of [...boxes].sort((a, c) => a[0] - c[0] || a[2] - c[2] || a[1] - c[1])) {
    const last = out[out.length - 1]
    if (last && last[0] === b[0] && Math.abs(last[2] - b[2]) < Math.min(last[4], b[4]) * 0.5 && b[1] <= last[1] + last[3] + 0.01) {
      const x2 = Math.max(last[1] + last[3], b[1] + b[3]), y2 = Math.max(last[2] + last[4], b[2] + b[4])
      last[1] = Math.min(last[1], b[1]); last[2] = Math.min(last[2], b[2]); last[3] = x2 - last[1]; last[4] = y2 - last[2]
    } else out.push([...b] as Box)
  }
  return out.map((b) => b.map((v, i) => (i ? Math.round(v * 10000) / 10000 : v)) as Box)
}

// ---------------------------------------------------------------- one page

type PageProps = {
  doc: PDFDocumentProxy; index: number; size: Size; scale: number; draw: boolean; theme: Prefs['theme']
  boxes: { a: Ann; b: Box }[]; strokes: { a: Ann; s: Stroke }[]; dark: boolean; bookmarked: boolean; mark: string; active: number
  onSize: (i: number, s: Size) => void
  onBad: (e: unknown) => void
  find: (dest: any) => Promise<Spot | null>
  onLink: (l: Link) => void
}

const Page = memo(function Page({ doc, index, size, scale, draw, theme, boxes, strokes, dark, bookmarked, mark, active, onSize, onBad, find, onLink }: PageProps) {
  const canvas = useRef<HTMLCanvasElement | null>(null)
  const text = useRef<HTMLDivElement | null>(null)
  const drawn = useRef(false)
  const [bad, setBad] = useState(false) // the page can't be drawn
  const [tries, setTries] = useState(0)
  const [links, setLinks] = useState<Link[]>([])
  const [names, setNames] = useState<Record<string, string>>({})
  const [hits, setHits] = useState<{ b: Box; now: boolean }[]>([]) // where the search words are on the page
  const [laid, setLaid] = useState(0) // counts the times the text layer was made, so the marks are made again
  useEffect(() => {
    if (!draw) {
      // Off screen: give the memory back.
      if (canvas.current) { canvas.current.width = 0; canvas.current.height = 0 }
      if (text.current) text.current.replaceChildren()
      setLinks((l) => (l.length ? [] : l))
      // And pdf.js's own copy of the page (its drawing list and fonts), kept for every page
      // seen until the document closes otherwise. It is made again if the page comes back. Only a
      // page that was drawn: asking for the others would fetch every page of a long document.
      if (drawn.current) { drawn.current = false; doc.getPage(index + 1).then((pg) => pg.cleanup()).catch(() => {}) }
      return
    }
    let task: RenderTask | null = null
    let layer: pdfjs.TextLayer | null = null
    let gone = false
    drawn.current = true
    setBad(false)
    // Its links, for a page that is on show. A page whose links can't be read has none.
    doc.getPage(index + 1).then(async (page: PDFPageProxy) => {
      const l = await linksOf(await page.getAnnotations({ intent: 'display' }), index, doc.numPages, page.getViewport({ scale: 1 }), find)
      if (!gone) setLinks(l)
    }).catch(() => {})
    // A damaged page says so and leaves the rest of the document readable.
    const failed = (e: unknown) => { if (!gone && (e as Error)?.name !== 'RenderingCancelledException') { setBad(true); onBad(e) } }
    doc.getPage(index + 1).then(async (page: PDFPageProxy) => {
      if (gone) return
      const base = page.getViewport({ scale: 1 })
      if (Math.abs(base.width - size.w) > 0.5 || Math.abs(base.height - size.h) > 0.5) onSize(index, { w: base.width, h: base.height })
      const vp = page.getViewport({ scale })
      const ratio = Math.min(window.devicePixelRatio || 1, 2, Math.sqrt(MAX_PIXELS / (vp.width * vp.height)))
      const c = canvas.current!
      c.width = Math.floor(vp.width * ratio)
      c.height = Math.floor(vp.height * ratio)
      task = page.render({ canvas: c, canvasContext: c.getContext('2d', { alpha: false })!, viewport: vp, transform: ratio !== 1 ? [ratio, 0, 0, ratio, 0, 0] : undefined })
      try { await task.promise } catch (e) { return failed(e) }
      if (gone || !text.current) return
      text.current.replaceChildren()
      const el = text.current
      const factor = scale * page.userUnit
      el.style.setProperty('--total-scale-factor', String(factor))
      layer = new pdfjs.TextLayer({ textContentSource: page.streamTextContent(), container: el, viewport: vp })
      // pdf.js writes this size with round(), which an older web view doesn't know.
      const raw = vp.rawDims as { pageWidth: number; pageHeight: number }
      el.style.width = `${raw.pageWidth * factor}px`
      el.style.height = `${raw.pageHeight * factor}px`
      try { await layer.render(); if (!gone) setLaid((k) => k + 1) } catch { /* cancelled */ }
    }).catch(failed)
    return () => { gone = true; task?.cancel(); layer?.cancel() }
  }, [doc, index, scale, draw, tries]) // eslint-disable-line react-hooks/exhaustive-deps

  // Each link is named after the words under it, once they are there.
  useEffect(() => {
    const el = text.current?.parentElement
    if (el && links.length) setNames(Object.fromEntries(links.map((l) => [l.key, linkName(wordsUnder(el, l.area), l.to)])))
  }, [links, laid])

  // The search words stay marked on every drawn page, the hit being looked at more strongly. A hit is found in the
  // text of the whole page, as the search finds it, so one that runs from one text piece into the next is marked
  // in both, and the marks always agree with the count.
  useEffect(() => {
    const el = text.current
    if (!el) return
    const leaves = Array.from(el.querySelectorAll<HTMLElement>('span, br')).filter((x) => x.tagName === 'BR' || !x.querySelector('span'))
    const spans: { el: HTMLElement; from: number; to: number }[] = []
    let joined = ''
    for (const x of leaves) {
      const t = x.tagName === 'BR' ? ' ' : x.textContent || ''
      if (x.tagName !== 'BR') spans.push({ el: x, from: joined.length, to: joined.length + t.length })
      joined += t
    }
    const want = mark.toLowerCase()
    const paper = el.parentElement!.getBoundingClientRect()
    const found: { b: Box; now: boolean }[] = []
    if (!want) { setHits((h) => (h.length ? found : h)); return }
    const low = joined.toLowerCase()
    let target: HTMLElement | null = null
    let n = 0
    for (let at = low.indexOf(want); at >= 0; at = low.indexOf(want, at + want.length), n++) {
      const pieces: Box[] = []
      for (const sp of spans) {
        if (sp.to <= at || sp.from >= at + want.length) continue
        if (n === active) target ??= sp.el
        const node = sp.el.firstChild
        if (!(node instanceof Text)) continue
        const range = document.createRange()
        range.setStart(node, Math.max(0, at - sp.from))
        range.setEnd(node, Math.min(node.length, at + want.length - sp.from))
        for (const r of range.getClientRects()) if (r.width > 0) pieces.push(boxOn(index, r, paper))
      }
      for (const b of mergeBoxes(pieces)) found.push({ b, now: n === active })
    }
    setHits(found)
    target?.scrollIntoView({ block: 'center', inline: 'nearest' })
  }, [mark, active, laid])

  return (
    <div className="pdf-page" data-page={index} dir="ltr" tabIndex={-1} role="group" aria-label={`Page ${index + 1}`} style={{ width: size.w * scale, height: size.h * scale }}>
      <canvas ref={canvas} style={{ filter: FILTERS[theme] }} aria-hidden="true" />
      <div className="pdf-marks" aria-hidden="true">
        {boxes.map(({ a, b }, i) => (
          <div key={a.id + ':' + i} data-ann={a.id} className={a.note ? 'noted' : ''}
            style={{ left: `${b[1] * 100}%`, top: `${b[2] * 100}%`, width: `${b[3] * 100}%`, height: `${b[4] * 100}%`, background: fill(a.color, dark ? 0.45 : 0.4) }} />
        ))}
      </div>
      {hits.length > 0 && (
        <div className="pdf-hits" aria-hidden="true">
          {hits.map(({ b, now }, i) => <div key={i} className={now ? 'pdf-hit pdf-hit-now' : 'pdf-hit'} style={{ left: `${b[1] * 100}%`, top: `${b[2] * 100}%`, width: `${b[3] * 100}%`, height: `${b[4] * 100}%` }} />)}
        </div>
      )}
      <div ref={text} className="textLayer" />
      <svg className="pdf-ink" viewBox={`0 0 ${size.w} ${size.h}`} preserveAspectRatio="none" aria-hidden="true">
        {strokes.map(({ a, s }) => <InkStroke key={a.id} s={s} color={a.color} blend={!dark} grain="ink-grain-pdf" />)}
      </svg>
      {links.length > 0 && (
        <div className="pdf-links" role="group" aria-label={`Links on page ${index + 1}`}>
          {links.map((l) => (
            <button key={l.key} type="button" role="link" className="pdf-link" data-link={l.key} aria-label={names[l.key] ?? linkName('', l.to)}
              title={'url' in l.to ? l.to.url : `Go to page ${l.to.spot.page + 1}`} aria-haspopup={'url' in l.to ? 'dialog' : undefined}
              style={{ left: `${l.area.x * 100}%`, top: `${l.area.y * 100}%`, width: `${l.area.w * 100}%`, height: `${l.area.h * 100}%` }}
              onClick={(e) => { e.stopPropagation(); onLink(l) }} />
          ))}
        </div>
      )}
      {bookmarked && <div className="rd-ribbon" aria-label="Bookmarked page" />}
      {bad && draw && (
        <div className="pdf-bad" role="alert" onClick={(e) => e.stopPropagation()} onPointerDown={(e) => e.stopPropagation()}>
          <p>Page {index + 1} can’t be shown. It may be damaged.</p>
          <button type="button" className="btn sm" onClick={() => setTries((n) => n + 1)}>Try again</button>
        </div>
      )}
    </div>
  )
})

// A small picture of a page, drawn when it scrolls into the thumbnail list.
function Thumb({ doc, index, current, go }: { doc: PDFDocumentProxy; index: number; current: boolean; go: () => void }) {
  const c = useRef<HTMLCanvasElement | null>(null)
  const b = useRef<HTMLButtonElement | null>(null)
  useEffect(() => { if (current) b.current?.scrollIntoView({ block: 'nearest' }) }, [current])
  useEffect(() => {
    const el = c.current
    if (!el) return
    let task: RenderTask | null = null
    let gone = false
    const io = new IntersectionObserver(([e]) => {
      if (!e.isIntersecting || task) return
      io.disconnect()
      doc.getPage(index + 1).then((p) => {
        if (gone) return // the list closed while the page was on its way
        const vp = p.getViewport({ scale: 140 / p.getViewport({ scale: 1 }).width })
        el.width = vp.width; el.height = vp.height
        task = p.render({ canvas: el, canvasContext: el.getContext('2d')!, viewport: vp })
        task.promise.catch(() => {})
      }).catch(() => {}) // the document closed first
    })
    io.observe(el)
    return () => { gone = true; io.disconnect(); task?.cancel() }
  }, [doc, index])
  return (
    <button ref={b} className={'pdf-thumb' + (current ? ' on' : '')} onClick={go} aria-label={`Page ${index + 1}`} aria-current={current ? 'page' : undefined}>
      <canvas ref={c} width={140} height={180} /><span>{index + 1}</span>
    </button>
  )
}

type OutlineItem = { title: string; dest: any; url: string | null; depth: number; kids: boolean }

// Arrow keys, Home and End move between the buttons of a list (a TV remote has nothing else); the page keys leave it alone.
function rove(e: React.KeyboardEvent<HTMLElement>) {
  const keys = ['ArrowDown', 'ArrowUp', 'ArrowLeft', 'ArrowRight', 'Home', 'End']
  if (!keys.includes(e.key)) return
  const items = Array.from(e.currentTarget.querySelectorAll<HTMLElement>('button:not([disabled])'))
  const at = items.indexOf(document.activeElement as HTMLElement)
  if (!items.length) return
  e.preventDefault()
  const next = e.key === 'Home' ? 0 : e.key === 'End' ? items.length - 1 : Math.max(0, Math.min(items.length - 1, at + (e.key === 'ArrowDown' || e.key === 'ArrowRight' ? 1 : -1)))
  items[next].focus()
}

// ---------------------------------------------------------------- reader

export default function PdfReader({ fail }: { fail: (problem: Problem) => void }) {
  const host = useHost() as Host
  const { book: it, close, toast } = host
  const [doc, setDoc] = useState<PDFDocumentProxy | null>(null)
  const [sizes, setSizes] = useState<Size[]>([])
  const [p, setP] = useState<Prefs>(() => loadPrefs(host.settings.get(), host.key))
  const savePrefs = useMemo(() => laterSaver((v) => host.settings.save(v)), [host])
  const [voices, setVoices] = useState(false)
  useEffect(() => whenVoices(window.speechSynthesis, setVoices), [])
  const [width, setWidth] = useState(window.innerWidth)
  const [current, setCurrent] = useState(0)
  const [near, setNear] = useState<Set<number>>(new Set())
  const [panel, setPanel] = useState<null | 'contents' | 'notes' | 'search' | 'display'>(null)
  const [outlineItems, setOutline] = useState<OutlineItem[] | null>(null)
  const [sel, setSel] = useState<{ x: number; y: number; y2: number; quote: string; boxes: Box[] } | null>(null)
  const [edit, setEdit] = useState<{ ann: Ann; x: number; y: number } | null>(null)
  const [define, setDefine] = useState<string | null>(null)
  const [query, setQuery] = useState('')
  const [found, setFound] = useState<{ page: number; snippet: string }[] | null>(null)
  const [find, setFind] = useState<{ q: string; at: number } | null>(null)
  const [waitingFor, setWaitingFor] = useState(false) // a search is going on
  const [strip, setStrip] = useState(false)
  const [closed, setClosed] = useState<Set<number>>(() => new Set())
  const [outlineAt, setOutlineAt] = useState<number[]>([])
  const pagesRef = useRef<HTMLDivElement | null>(null)
  const gesture = useRef({ f: 1, timer: 0 as any, ox: 0, oy: 0, cx: 0, cy: 0 })
  const [bar, setBar] = useState(true)
  const [rtl, setRtl] = useState(false) // the document is read from right to left
  const [ask, setAsk] = useState<{ url: string; from: string | null } | null>(null) // a web address to open, and the link it is of
  // Where the person was at each link they followed, newest last.
  const [trail, setTrail] = useState<(Spot & { left: number; link: string })[]>([])
  const pointer = useRef('mouse')
  const [speaking, setSpeaking] = useState(false)
  const [ink, setInkState] = useState(() => loadInk(host))
  const [inkMode, setInkMode] = useState(false)
  useEffect(() => { if (inkMode) { setSel(null); setEdit(null); window.getSelection()?.removeAllRanges() } }, [inkMode])
  const A = useAnnotations()
  const anns = A.anns
  const [labels, setLabel] = useColorLabels()
  const scroller = useRef<HTMLDivElement | null>(null)
  const live = useRef<SVGPathElement | null>(null)
  const drawing = useRef<null | { id: number; tool: DrawTool | 'eraser'; page: number; pts: number[]; gone: Set<number> }>(null)
  const pan = useRef<null | { id: number; x: number; y: number; left: number; top: number }>(null)
  const texts = useRef<Map<number, string>>(new Map())
  const keep = useRef<{ page: number; frac: number; off?: number } | null>(null)
  const barTimer = useRef<any>(null)
  const saved = useRef(-1)
  const lastDraw = useRef(0)

  const setPrefs = (v: Partial<Prefs>) => setP((cur) => { const n = { ...cur, ...v }; savePrefs(toSettings(n, host.settings.get(), host.key)); return n })
  const setInk = (v: Partial<InkPrefs>) => setInkState((cur) => { const n = { ...cur, ...v }; saveInk(n, host); return n })
  const dark = p.theme === 'dark'
  const pokeBar = () => { setBar(true); clearTimeout(barTimer.current); barTimer.current = setTimeout(() => setBar(false), 3500) }
  useEffect(() => { pokeBar(); return () => clearTimeout(barTimer.current) }, []) // eslint-disable-line react-hooks/exhaustive-deps

  // Open the document. Scripts in PDFs never run (pdf.js has no scripting
  // here) and fonts are not compiled with eval (pdf.js 6.5 removed that path entirely).
  useEffect(() => {
    const task = pdfjs.getDocument({ ...host.pdf, enableXfa: false, disableAutoFetch: true, rangeChunkSize: 1 << 18, wasmUrl: ASSETS + 'wasm/', iccUrl: ASSETS + 'iccs/', cMapUrl: ASSETS + 'cmaps/', cMapPacked: true, standardFontDataUrl: ASSETS + 'standard_fonts/' })
    let gone = false
    // A document that never arrives says so: when nothing more of it is heard for this long, waiting is over.
    let quiet = 0
    const listen = () => {
      clearTimeout(quiet)
      quiet = window.setTimeout(() => {
        gone = true
        task.destroy()
        host.report?.('warn', 'a PDF never finished opening')
        fail({ code: 'stalled' })
      }, STALL)
    }
    listen()
    task.onProgress = () => { if (quiet) listen() }
    const heard = () => { clearTimeout(quiet); quiet = 0 }
    task.promise.then(async (d) => {
      // The module has refused a locked file before this (read.tsx). pdf.js mends files whose table the module couldn't
      // read, and opens one with only an owner password without asking: a lock found now is refused all the same.
      const info = (await d.getMetadata().catch(() => null))?.info as { EncryptFilterName?: string | null } | undefined
      if (info?.EncryptFilterName) throw Object.assign(new Error('locked'), { name: 'PasswordException' })
      const right = (await d.getViewerPreferences().catch(() => null))?.Direction === 'R2L'
      const first = (await d.getPage(1)).getViewport({ scale: 1 })
      if (gone) return
      heard()
      setRtl(right)
      setSizes(Array.from({ length: d.numPages }, () => ({ w: first.width, h: first.height })))
      const start = host.start
      keep.current = { page: Math.min(d.numPages - 1, Math.floor(start)), frac: start % 1 }
      setDoc(d)
    }).catch((e) => {
      if (gone) return
      heard()
      const locked = e?.name === 'PasswordException'
      host.report?.('warn', locked ? 'a PDF is password-protected' : 'a PDF could not be opened', locked ? undefined : { stack: errText(e) })
      // The app's answer (gone, not allowed, away) isn't the file's fault.
      if (locked) fail({ code: 'password' })
      else if (e?.name === 'ResponseException') fail(e.status ? { status: e.status } : {})
      else fail({ code: 'unreadable' })
    })
    return () => { gone = true; heard(); task.destroy() }
  }, [host.key]) // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    // A new width changes the fitted zoom: keep the place across it.
    const r = () => {
      const w = scroller.current?.clientWidth || window.innerWidth
      setWidth((old) => { if (old !== w && !keep.current && scroller.current) keep.current = where(); return w })
    }
    r()
    window.addEventListener('resize', r)
    return () => window.removeEventListener('resize', r)
  }, [doc, strip])

  // ---------------------------------------------------------- layout
  const n = sizes.length
  const cols = p.spread && n > 1 ? 2 : 1
  const maxW = useMemo(() => sizes.reduce((m, s) => Math.max(m, s.w), 1), [sizes])
  const maxH = useMemo(() => sizes.reduce((m, s) => Math.max(m, s.h), 1), [sizes])
  const scale = useMemo(() => {
    const avail = Math.max(200, width - 32 - (cols - 1) * GAP)
    if (p.zoom === 'width') return Math.min(4, avail / cols / maxW)
    if (p.zoom === 'page') return Math.min(avail / cols / maxW, (window.innerHeight - 40) / maxH)
    return p.zoom
  }, [p.zoom, width, cols, maxW, maxH])
  const pageEl = (i: number) => scroller.current?.querySelector(`[data-page="${i}"]`) as HTMLElement | null

  // Where the reader is: the page at the top of the window and how far down it.
  const where = () => {
    const sc = scroller.current
    if (!sc || !n) return { page: 0, frac: 0 }
    const top = sc.scrollTop + 8
    let lo = 0, hi = n - 1
    while (lo < hi) {
      const mid = (lo + hi + 1) >> 1
      if ((pageEl(mid)?.offsetTop ?? 0) <= top) lo = mid; else hi = mid - 1
    }
    const el = pageEl(lo)
    return { page: lo, frac: el ? Math.max(0, Math.min(0.999, (top - el.offsetTop) / el.offsetHeight)) : 0 }
  }
  const goTo = (page: number, frac = 0, smooth = false) => {
    const el = pageEl(Math.max(0, Math.min(n - 1, page)))
    if (el && scroller.current) scroller.current.scrollTo({ top: el.offsetTop + frac * el.offsetHeight - 8, behavior: smooth ? 'smooth' : 'auto' })
  }
  // A page on or back, the way the document is read; two at a time when two are across. False when it is there already.
  const turn = (dir: 1 | -1) => {
    const sc = scroller.current
    if (!sc || !n) return false
    const before = sc.scrollTop
    const row = Math.floor(where().page / cols) + dir
    if (row * cols >= n) sc.scrollTop = sc.scrollHeight // the end of the last page
    else goTo(Math.max(0, row) * cols)
    return Math.abs(sc.scrollTop - before) > 1
  }
  const atFirst = current < cols
  const atLast = Math.floor(current / cols) >= Math.floor((n - 1) / cols)
  // Keep the place across zoom and layout changes.
  useLayoutEffect(() => {
    if (keep.current && n) { const k = keep.current; keep.current = null; goTo(k.page, k.frac); if (k.off && scroller.current) scroller.current.scrollTop -= k.off - 8 }
    onScroll()
  }, [scale, cols, n]) // eslint-disable-line react-hooks/exhaustive-deps
  const setZoom = (z: Prefs['zoom']) => { keep.current = where(); setPrefs({ zoom: z }) }
  // The next step up or down from the zoom now (fitted zooms fall between steps).
  const zoomBy = (dir: 1 | -1) => {
    const next = dir > 0 ? ZOOMS.find((z) => z > scale + 0.01) : [...ZOOMS].reverse().find((z) => z < scale - 0.01)
    if (next) setZoom(next)
  }

  const onScroll = () => {
    const sc = scroller.current
    if (!sc || !n) return
    const w = where()
    setCurrent(w.page)
    // Draw pages within a screen and a half of the window.
    const lo = sc.scrollTop - sc.clientHeight * 1.5, hi = sc.scrollTop + sc.clientHeight * 2.5
    const s = new Set<number>()
    for (let i = Math.max(0, w.page - 6); i < Math.min(n, w.page + 12); i++) {
      const el = pageEl(i)
      if (el && el.offsetTop + el.offsetHeight > lo && el.offsetTop < hi) s.add(i)
    }
    setNear((old) => (old.size === s.size && [...s].every((i) => old.has(i)) ? old : s))
    const last = pageEl(n - 1)
    if (doc && last) host.finished?.(last.offsetTop + last.offsetHeight <= sc.scrollTop + sc.clientHeight + 4)
    const pos = w.page + w.frac
    if (Math.abs(pos - saved.current) > 0.05) {
      saved.current = pos
      clearTimeout((onScroll as any).t)
      ;(onScroll as any).t = setTimeout(() => host.saveProgress(pos, n), 800)
    }
  }
  const badReported = useRef(false)
  const onBad = useCallback((e: unknown) => { if (!badReported.current) { badReported.current = true; host.report?.('warn', 'a page of a PDF could not be drawn', { stack: errText(e) }) } }, [host])
  const onSize = useCallback((i: number, s: Size) => setSizes((cur) => { const c = [...cur]; c[i] = s; return c }), [])

  // Zoom that follows the fingers or the wheel: the pages are scaled where they are while it goes on, around the
  // point under the pointer, and the real zoom is set once it has stopped, so there is one redraw, not one a step.
  const commitZoom = () => {
    const g = gesture.current
    const pg = pagesRef.current
    clearTimeout(g.timer)
    const f = g.f
    g.f = 1
    if (!pg) return
    const under = (document.elementFromPoint(g.cx, g.cy) as HTMLElement | null)?.closest?.('[data-page]') as HTMLElement | null
    const r = under?.getBoundingClientRect()
    const off = scroller.current ? g.cy - scroller.current.getBoundingClientRect().top : 0
    pg.style.transform = ''
    pg.style.transformOrigin = ''
    if (Math.abs(f - 1) < 0.01) return
    keep.current = under && r ? { page: Number(under.dataset.page), frac: Math.max(0, Math.min(0.999, (g.cy - r.top) / r.height)), off } : where()
    setPrefs({ zoom: Math.round(scale * f * 100) / 100 })
  }
  const zoomLive = (factor: number, cx: number, cy: number) => {
    const pg = pagesRef.current
    if (!pg) return
    const g = gesture.current
    if (g.f === 1) {
      const r = pg.getBoundingClientRect()
      g.ox = cx - r.left
      g.oy = cy - r.top
    }
    g.cx = cx
    g.cy = cy
    g.f = Math.min(ZOOM_TOP / scale, Math.max(ZOOM_LOW / scale, g.f * factor))
    pg.style.transformOrigin = `${g.ox}px ${g.oy}px`
    pg.style.transform = `scale(${g.f})`
  }
  useEffect(() => {
    const sc = scroller.current
    if (!sc) return
    const g = gesture.current
    const wheel = (e: WheelEvent) => {
      if (!e.ctrlKey) return
      e.preventDefault() // the document zooms, not the whole app
      zoomLive(Math.exp(-e.deltaY * (e.deltaMode === 1 ? 0.05 : 0.01)), e.clientX, e.clientY)
      clearTimeout(g.timer)
      g.timer = setTimeout(commitZoom, 160)
    }
    let apart = 0
    const gap = (t: TouchList) => Math.hypot(t[0].clientX - t[1].clientX, t[0].clientY - t[1].clientY)
    const start = (e: TouchEvent) => { if (e.touches.length === 2) apart = gap(e.touches) }
    const move = (e: TouchEvent) => {
      if (e.touches.length !== 2 || !apart) return
      e.preventDefault()
      const d = gap(e.touches)
      zoomLive(d / apart, (e.touches[0].clientX + e.touches[1].clientX) / 2, (e.touches[0].clientY + e.touches[1].clientY) / 2)
      apart = d
    }
    const end = (e: TouchEvent) => { if (apart && e.touches.length < 2) { apart = 0; commitZoom() } }
    sc.addEventListener('wheel', wheel, { passive: false })
    sc.addEventListener('touchstart', start, { passive: true })
    sc.addEventListener('touchmove', move, { passive: false })
    sc.addEventListener('touchend', end)
    sc.addEventListener('touchcancel', end)
    return () => {
      sc.removeEventListener('wheel', wheel)
      sc.removeEventListener('touchstart', start)
      sc.removeEventListener('touchmove', move)
      sc.removeEventListener('touchend', end)
      sc.removeEventListener('touchcancel', end)
    }
  })

  // ---------------------------------------------------------- page text
  const pageText = async (i: number): Promise<string> => {
    const c = texts.current.get(i)
    if (c !== undefined || !doc) return c || ''
    const content = await (await doc.getPage(i + 1)).getTextContent()
    const t = content.items.map((x: any) => (x.str || '') + (x.hasEOL ? ' ' : '')).join('')
    texts.current.set(i, t)
    return t
  }
  const waiting = useRef<string | null>(null)
  useEffect(() => { if (doc && waiting.current !== null) { const q = waiting.current; waiting.current = null; void search(q) } }, [doc]) // eslint-disable-line react-hooks/exhaustive-deps
  const search = async (q: string) => {
    setQuery(q); setPanel('search'); setFound(null); setFind(null); setWaitingFor(true)
    const want = q.trim().toLowerCase()
    if (!doc) { waiting.current = q; return } // asked before the document is there: asked again when it is
    if (want.length < 2) { setFound([]); setWaitingFor(false); return }
    const out: { page: number; snippet: string }[] = []
    for (let i = 0; i < n && out.length < 300; i++) {
      const t = await pageText(i).catch(() => '') // a damaged page has no words to find
      const low = t.toLowerCase()
      for (let at = low.indexOf(want); at >= 0 && out.length < 300; at = low.indexOf(want, at + want.length)) {
        out.push({ page: i, snippet: '…' + t.slice(Math.max(0, at - 50), at + want.length + 50).replace(/\s+/g, ' ') + '…' })
      }
      if (i % 20 === 19) setFound([...out]) // results appear while a long book is searched
    }
    setFound(out)
    setWaitingFor(false)
    setFind(out.length ? { q: q.trim(), at: 0 } : null)
    if (out.length) goTo(out[0].page)
  }
  // The hit before or after the one being looked at, round and round.
  const goHit = (to: number) => {
    if (!found?.length || !find) return
    const at = ((to % found.length) + found.length) % found.length
    setFind({ q: find.q, at })
    goTo(found[at].page)
  }

  // ---------------------------------------------------------- outline
  useEffect(() => {
    if (!doc) return
    doc.getOutline().then((o) => {
      const flat: OutlineItem[] = []
      const walk = (items: any[] | null, depth: number) => items?.forEach((x) => { flat.push({ title: x.title, dest: x.dest, url: x.dest ? null : webAddress(x.url), depth, kids: !!x.items?.length }); walk(x.items, depth + 1) })
      walk(o, 0)
      setOutline(flat)
      // The page of every entry, to show which part the reader is in.
      Promise.all(flat.map(async (o) => {
        try { const d = typeof o.dest === 'string' ? await doc.getDestination(o.dest) : o.dest; return !d ? -1 : typeof d[0] === 'number' ? d[0] : await doc.getPageIndex(d[0]) } catch { return -1 }
      })).then(setOutlineAt)
    }).catch(() => setOutline([]))
  }, [doc])
  // Where a destination is, named or written out; null when the file has no such place.
  const findDest = useCallback(async (dest: any): Promise<Spot | null> => {
    if (!doc) return null
    try {
      const d = typeof dest === 'string' ? await doc.getDestination(dest) : dest
      if (!Array.isArray(d)) return null
      const page = typeof d[0] === 'number' ? d[0] : await doc.getPageIndex(d[0])
      if (!Number.isInteger(page) || page < 0 || page >= doc.numPages) return null
      // [page, /XYZ, left, top, zoom], [page, /FitH, top], [page, /FitR, left, bottom, right, top]: in points of the page.
      const kind = d[1]?.name
      const top = kind === 'XYZ' ? d[3] : kind === 'FitH' || kind === 'FitBH' ? d[2] : kind === 'FitR' ? d[5] : null
      if (typeof top !== 'number') return { page, frac: 0 }
      const view = (await doc.getPage(page + 1)).getViewport({ scale: 1 })
      const y = view.convertToViewportPoint(typeof d[2] === 'number' && kind !== 'FitH' && kind !== 'FitBH' ? d[2] : 0, top)[1]
      return { page, frac: Math.max(0, Math.min(0.999, y / view.height)) }
    } catch { return null } // a broken link in the PDF
  }, [doc])
  const goDest = async (dest: any) => {
    const to = await findDest(dest)
    if (to) goTo(to.page, to.frac)
    else toast('This place isn’t in the document')
  }

  // ---------------------------------------------------------- links
  const follow = (l: Link) => {
    if (inkMode || Date.now() - lastDraw.current < 400 || window.getSelection()?.toString()) return
    setSel(null); setEdit(null)
    if ('url' in l.to) { setAsk({ url: l.to.url, from: l.key }); return }
    const from = { ...where(), left: scroller.current?.scrollLeft ?? 0, link: l.key }
    setTrail((t) => [...t.slice(-49), from])
    goTo(l.to.spot.page, l.to.spot.frac)
    // A screen reader and the arrows go on from the page it leads to.
    pageEl(l.to.spot.page)?.focus({ preventScroll: true })
  }
  const followRef = useRef(follow)
  followRef.current = follow
  const onLink = useCallback((l: Link) => followRef.current(l), [])
  // The focus goes back to a link; its page may have to be drawn again first.
  const focusLink = (key: string, tries = 40) => {
    const el = scroller.current?.querySelector<HTMLElement>(`[data-link="${key}"]`)
    if (el) el.focus({ preventScroll: true })
    else if (tries > 0) setTimeout(() => focusLink(key, tries - 1), 50)
  }
  /** Back to where the last link was followed. */
  const goBack = () => {
    const to = trail[trail.length - 1]
    if (!to) return
    setTrail(trail.slice(0, -1))
    goTo(to.page, to.frac)
    if (scroller.current) scroller.current.scrollLeft = to.left
    pageEl(to.page)?.focus({ preventScroll: true })
    focusLink(to.link)
  }
  const askDone = () => { const from = ask?.from; setAsk(null); if (from) focusLink(from) }
  // On a TV, Up and Down go from link to link on the screen, and move the pages when there is no other that way.
  const stepLink = (dir: 1 | -1) => {
    const sc = scroller.current
    if (!sc) return
    const view = sc.getBoundingClientRect()
    const all = [...sc.querySelectorAll<HTMLElement>('.pdf-link')].map((el) => ({ el, r: el.getBoundingClientRect() }))
      .sort((a, b) => (Math.abs(a.r.top - b.r.top) < 4 ? a.r.left - b.r.left : a.r.top - b.r.top))
    const seen = (r: DOMRect) => r.top >= view.top && r.bottom <= view.bottom
    const at = all.findIndex((l) => l.el === document.activeElement)
    const rest = at >= 0 ? (dir > 0 ? all.slice(at + 1) : all.slice(0, at)) : all
    const ahead = rest.filter((l) => seen(l.r))
    const to = dir > 0 ? ahead[0] : ahead[ahead.length - 1]
    if (to) { to.el.focus({ preventScroll: true }); return }
    const before = sc.scrollTop
    sc.scrollBy({ top: dir * sc.clientHeight * 0.4 })
    // At either end, the bar that is there takes over.
    if (Math.abs(sc.scrollTop - before) < 1) document.querySelector<HTMLElement>(dir < 0 ? '.reader-bar button' : '.reader-foot button:not([disabled])')?.focus()
  }

  // ---------------------------------------------------------- selection
  const onSelect = () => {
    if (inkMode || drawing.current) return
    const s = window.getSelection()
    if (!s || s.isCollapsed || !s.rangeCount || !scroller.current?.contains(s.anchorNode)) { setSel(null); return }
    const quote = s.toString()
    if (!quote.trim()) { setSel(null); return }
    const range = s.getRangeAt(0)
    const boxes: Box[] = []
    for (const r of Array.from(range.getClientRects())) {
      if (r.width < 1 || r.height < 1) continue
      const el = (document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2) as HTMLElement | null)?.closest('[data-page]') as HTMLElement | null
      if (!el) continue
      boxes.push(boxOn(Number(el.dataset.page), r, el.getBoundingClientRect()))
    }
    if (!boxes.length) { setSel(null); return }
    const b = range.getBoundingClientRect()
    setSel({ x: b.left + b.width / 2, y: b.top, y2: b.bottom, quote, boxes: mergeBoxes(boxes) })
    setEdit(null)
  }
  const addHighlight = async (color: string, what: { quote: string; boxes: Box[] } | null = sel) => {
    if (!what) return null
    const page = what.boxes[0][0]
    const a = await A.add({ kind: 'highlight', chapter: page, pos: page + what.boxes[0][2], quote: what.quote, color: colorName(color), data: JSON.stringify(what.boxes) })
    window.getSelection()?.removeAllRanges()
    setSel(null)
    return a
  }
  const deleteAnn = (a: Ann, undoable = true) => { setEdit(null); return A.remove(a, undoable) }

  // Highlight boxes and ink strokes per page.
  const byPage = useMemo(() => {
    const boxes = new Map<number, { a: Ann; b: Box }[]>()
    const strokes = new Map<number, { a: Ann; s: Stroke }[]>()
    for (const a of anns) {
      if (!a.data) continue
      try {
        if (a.kind === 'highlight') for (const b of JSON.parse(a.data) as Box[]) { const l = boxes.get(b[0]) || []; l.push({ a, b }); boxes.set(b[0], l) }
        else if (a.kind === 'ink') { const l = strokes.get(a.chapter) || []; l.push({ a, s: JSON.parse(a.data) }); strokes.set(a.chapter, l) }
      } catch { /* damaged entry */ }
    }
    return { boxes, strokes }
  }, [anns])
  const bookmarks = useMemo(() => new Map(anns.filter((a) => a.kind === 'bookmark').map((a) => [a.chapter, a])), [anns])
  const toggleBookmark = async () => {
    const b = bookmarks.get(current)
    if (b) { await deleteAnn(b, false); return }
    const t = (await pageText(current)).trim().slice(0, 80)
    if (await A.create({ kind: 'bookmark', chapter: current, pos: current, quote: t || `Page ${current + 1}`, color: '' })) toast('Bookmarked')
  }

  // Clicking a highlight opens it (the text layer sits on top, so find it by position).
  const onClick = (e: React.MouseEvent) => {
    if (inkMode || Date.now() - lastDraw.current < 400 || window.getSelection()?.toString()) return
    const el = (e.target as HTMLElement).closest('[data-page]') as HTMLElement | null
    if (!el) { setEdit(null); return }
    const r = el.getBoundingClientRect()
    const x = (e.clientX - r.left) / r.width, y = (e.clientY - r.top) / r.height
    const hit = byPage.boxes.get(Number(el.dataset.page))?.find(({ b }) => x >= b[1] && x <= b[1] + b[3] && y >= b[2] && y <= b[2] + b[4])
    // A finger is wider than a line of text: the nearest link within its size is the one meant.
    const link = !hit && pointer.current === 'touch' ? nearest(e.clientX, e.clientY, [...el.querySelectorAll<HTMLElement>('.pdf-link')].map((x) => ({ r: x.getBoundingClientRect(), it: x }))) : null
    if (link) { link.click(); return }
    if (hit) setEdit({ ann: hit.a, x: e.clientX, y: e.clientY + 12 })
    else { setEdit(null); if (bar) setBar(false); else pokeBar() }
  }

  // ---------------------------------------------------------- ink
  // Strokes are kept in PDF points on their page, so they scale with zoom.
  const pageAt = (e: PointerEvent | React.PointerEvent) => {
    const el = (document.elementFromPoint(e.clientX, e.clientY) as HTMLElement | null)?.closest('[data-page]') as HTMLElement | null
    if (!el) return null
    const i = Number(el.dataset.page)
    const r = el.getBoundingClientRect()
    const k = r.width / (sizes[i]?.w || 1) // screen pixels per point
    return { i, r, k }
  }
  const onPointerDown = (e: React.PointerEvent) => {
    pointer.current = e.pointerType
    const pen = e.pointerType === 'pen'
    // The first time a pen is seen, only the pen draws (a finger then scrolls); it is remembered with the person's choices.
    if (pen && !ink.penOnly && host.settings.get().penSeen !== true) {
      host.settings.save({ penSeen: true })
      setInk({ penOnly: true })
    }
    // In ink mode with palm rejection, a finger moves the page instead.
    if (inkMode && ink.penOnly && e.pointerType === 'touch' && scroller.current) {
      pan.current = { id: e.pointerId, x: e.clientX, y: e.clientY, left: scroller.current.scrollLeft, top: scroller.current.scrollTop }
      return
    }
    const active = inkMode || (pen && ink.autoPen)
    if (!active || drawing.current) return
    // Outside ink mode a pen always writes; its eraser end or button erases.
    const eraser = (inkMode && ink.tool === 'eraser') || (pen && ((e.buttons & 32) !== 0 || (e.buttons & 2) !== 0))
    if (e.button !== 0 && !eraser) return
    const at = pageAt(e)
    if (!at) return
    e.preventDefault()
    setSel(null); setEdit(null)
    window.getSelection()?.removeAllRanges()
    try { (e.target as Element).setPointerCapture(e.pointerId) } catch { /* ignore */ }
    const tool: DrawTool | 'eraser' = eraser ? 'eraser' : ink.tool === 'eraser' ? 'pen' : ink.tool
    drawing.current = { id: e.pointerId, tool, page: at.i, pts: [], gone: new Set() }
    const lp = live.current
    if (lp && tool !== 'eraser') {
      const marker = tool === 'marker'
      lp.setAttribute('fill', marker ? 'none' : ink.color[tool])
      lp.setAttribute('stroke', marker ? ink.color[tool] : 'none')
      lp.setAttribute('stroke-width', String(ink.size[tool]))
      lp.setAttribute('opacity', String(ink.opacity[tool]))
      lp.style.mixBlendMode = marker && !dark ? 'multiply' : ''
    }
    addPoint(e.nativeEvent)
  }
  const addPoint = (e: PointerEvent) => {
    const dr = drawing.current!
    if (dr.tool === 'eraser') {
      const at = pageAt(e)
      if (!at) return
      const x = (e.clientX - at.r.left) / at.k, y = (e.clientY - at.r.top) / at.k
      for (const { a, s } of byPage.strokes.get(at.i) || []) {
        if (!dr.gone.has(a.id) && hits(s.pts, s.w, x, y, 6 / at.k)) { dr.gone.add(a.id); deleteAnn(a) }
      }
      return
    }
    const m = dr.pts.length
    if (m && Math.hypot(e.clientX - dr.pts[m - 3], e.clientY - dr.pts[m - 2]) < 0.75) return
    dr.pts.push(e.clientX, e.clientY, pointPressure(e, dr.tool, ink.pressure))
  }
  const onPointerMove = (e: React.PointerEvent) => {
    const pn = pan.current
    if (pn && e.pointerId === pn.id && scroller.current) {
      scroller.current.scrollLeft = pn.left - (e.clientX - pn.x)
      scroller.current.scrollTop = pn.top - (e.clientY - pn.y)
      return
    }
    const dr = drawing.current
    if (!dr || e.pointerId !== dr.id) return
    e.preventDefault()
    const all = e.nativeEvent.getCoalescedEvents?.() || []
    for (const c of all.length ? all : [e.nativeEvent]) addPoint(c)
    if (dr.tool !== 'eraser' && live.current) live.current.setAttribute('d', dr.tool === 'marker' ? centerline(dr.pts) : outline(dr.pts, ink.size[dr.tool], true))
  }
  const onPointerUp = async (e: React.PointerEvent) => {
    if (pan.current?.id === e.pointerId) { pan.current = null; return }
    const dr = drawing.current
    if (!dr || e.pointerId !== dr.id) return
    drawing.current = null
    lastDraw.current = Date.now()
    if (dr.tool === 'eraser' || !dr.pts.length) return
    const el = pageEl(dr.page)
    if (!el) { live.current?.setAttribute('d', ''); return }
    const r = el.getBoundingClientRect()
    // A highlighter line across text becomes a text highlight.
    if (dr.tool === 'marker' && ink.snap) {
      const xs = dr.pts.filter((_, i) => i % 3 === 0), ys = dr.pts.filter((_, i) => i % 3 === 1)
      const under = textUnder(el, Math.min(...xs), Math.max(...xs), Math.min(...ys), Math.max(...ys))
      if (under) {
        live.current?.setAttribute('d', '')
        await addHighlight(ink.color.marker, { quote: under.quote, boxes: mergeBoxes(under.rects.map((x) => boxOn(dr.page, x, r))) })
        return
      }
    }
    const k = r.width / (sizes[dr.page]?.w || 1)
    const pts = dr.pts.map((v, i) => (i % 3 === 2 ? Math.round(v * 100) / 100 : Math.round(((v - (i % 3 === 0 ? r.left : r.top)) / k) * 100) / 100))
    const s: Stroke = { t: dr.tool, w: Math.round((ink.size[dr.tool] / k) * 100) / 100, o: ink.opacity[dr.tool], a: 0, pts }
    await A.add({ kind: 'ink', chapter: dr.page, pos: dr.page + Math.max(0, pts[1] / (sizes[dr.page]?.h || 1)), quote: `Page ${dr.page + 1}`, color: ink.color[dr.tool], data: JSON.stringify(s) })
    live.current?.setAttribute('d', '')
  }

  // ---------------------------------------------------------- read aloud
  const speech = useRef({ stop: true })
  const readAloud = async (fromQuote?: string) => {
    const synth = window.speechSynthesis
    if (!synth) { toast('This browser cannot read aloud'); return }
    if (speaking) { speech.current.stop = true; synth.cancel(); setSpeaking(false); return }
    const token = { stop: false }
    speech.current = token
    setSpeaking(true)
    for (let i = current; i < n && !token.stop; i++) {
      let t = await pageText(i)
      if (fromQuote && i === current) { const at = t.indexOf(fromQuote.slice(0, 30)); if (at > 0) t = t.slice(at) }
      if (i !== current) goTo(i)
      // Sentences, so long pages are spoken in pieces the engine can handle.
      for (const part of t.replace(/-\n/g, '').replace(/\n/g, ' ').match(/[^.!?]+[.!?]*\s*/g) || []) {
        if (token.stop) break
        await new Promise<void>((done) => { const u = new SpeechSynthesisUtterance(part); u.onend = () => done(); u.onerror = () => done(); synth.speak(u) })
      }
    }
    setSpeaking(false)
  }
  useEffect(() => () => { speech.current.stop = true; window.speechSynthesis?.cancel() }, [])

  // ---------------------------------------------------------- keys
  const overlay = !!(panel || sel || edit || define || ask)
  const tv = host.device === 'tv'
  // Closing keeps the place first, also one that is not a second old.
  const leave = () => {
    clearTimeout((onScroll as any).t)
    if (doc && n) { const w = where(); host.saveProgress(w.page + w.frac, n); host.flushProgress?.() }
    close()
  }
  // A remote's next and previous turn the page, the way the document is read. With a panel open, or at either end of
  // the document, nothing was done and the app is told so.
  const remote = useRef<Parameters<typeof onRemote>[0]>(() => false)
  remote.current = (to) => {
    if (to === 'stop') { leave(); return true }
    return !overlay && turn(to === 'next' ? 1 : -1)
  }
  useEffect(() => onRemote((to) => remote.current(to)), [])

  // What a TV remote's arrows and OK do in the pages and the bars around them. True when it was one of those.
  const onTvKey = (e: KeyboardEvent) => {
    const at = e.target as HTMLElement
    const box = at.closest?.<HTMLElement>('.reader-bar, .reader-foot, .pdf-find')
    const up = e.key === 'ArrowUp', down = e.key === 'ArrowDown'
    if (box?.matches('.pdf-find')) {
      if (up || down) { pageEl(where().page)?.focus({ preventScroll: true }); return true }
      return at.tagName !== 'INPUT' && roveKey(box, e.key)
    }
    if (box) return remoteKey(e, pokeBar, () => pageEl(where().page)?.focus({ preventScroll: true }))
    if (at.closest?.('[data-rove], input, textarea, select')) return false
    if (up || down) { stepLink(down ? 1 : -1); return true }
    return remoteKey(e, pokeBar, () => pageEl(where().page)?.focus({ preventScroll: true }))
  }
  const onKey = (e: KeyboardEvent) => {
    if (tv && !overlay && !inkMode && onTvKey(e)) { e.preventDefault(); return }
    if ((e.target as HTMLElement)?.closest?.('input, textarea, select')) return
    const mod = e.ctrlKey || e.metaKey
    const sc = scroller.current
    if (mod && e.key.toLowerCase() === 'z') { e.preventDefault(); if (e.shiftKey) A.redo(); else A.undo(); return }
    if (mod && e.key.toLowerCase() === 'y') { e.preventDefault(); A.redo(); return }
    if (mod && (e.key === '=' || e.key === '+')) { e.preventDefault(); zoomBy(1); return }
    if (mod && e.key === '-') { e.preventDefault(); zoomBy(-1); return }
    if (mod && e.key === '0') { e.preventDefault(); setZoom('width'); return }
    if (mod) return
    if (['Escape', 'GoBack', 'BrowserBack', 'Back', 'XF86Back'].includes(e.key)) {
      e.preventDefault() // the browser's own Back would leave a page more
      if (ask) askDone()
      else if (panel || sel || edit || define) { setPanel(null); setSel(null); setEdit(null); setDefine(null) } else if (find) setFind(null); else if (inkMode) setInkMode(false); else if (trail.length) goBack(); else leave()
      return
    }
    if (e.key === 'F3' && find && found?.length) { e.preventDefault(); goHit(find.at + (e.shiftKey ? -1 : 1)); return }
    if ((e.target as HTMLElement)?.closest?.('[data-rove]') && ['ArrowDown', 'ArrowUp', 'ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(e.key)) return
    if (!sc) return
    const move = pdfKey(e.key, overlay, p.zoom === 'width', rtl)
    if (move) e.preventDefault()
    if (move === 'down') sc.scrollBy({ top: sc.clientHeight * 0.9 })
    else if (move === 'up') sc.scrollBy({ top: -sc.clientHeight * 0.9 })
    else if (move === 'next') turn(1)
    else if (move === 'prev') turn(-1)
    else if (move === 'first') goTo(0)
    else if (move === 'last') goTo(n - 1)
    else if (overlay) return
    else if (e.key === '+' || e.key === '=') zoomBy(1)
    else if (e.key === '-') zoomBy(-1)
    else if (e.key === 'b') toggleBookmark()
    else if (e.key === 'p') setInkMode(!inkMode)
    else if (e.key === 'e' && inkMode) setInk({ tool: 'eraser' })
    else if (e.key === '/') { e.preventDefault(); setPanel('search') }
  }
  const keyRef = useRef(onKey)
  keyRef.current = onKey
  useEffect(() => { const k = (e: KeyboardEvent) => keyRef.current(e); window.addEventListener('keydown', k); return () => window.removeEventListener('keydown', k) }, [])

  const place = (c: number) => `Page ${c + 1}`
  const mark = find?.q ?? ''
  const activeOn = (i: number) => {
    if (!find || !found?.[find.at] || found[find.at].page !== i) return -1
    let k = 0
    for (let j = 0; j < find.at; j++) if (found[j].page === i) k++
    return k
  }
  return (
    <div className={'reader pdf2' + (strip ? ' has-strip' : '') + (inkMode ? ' inking' : '') + (dark ? ' theme-dark' : '')} onMouseMove={(e) => { if (e.clientY < 72 || e.clientY > window.innerHeight - 96) pokeBar() }}>
      <div ref={scroller} dir="ltr" className={'pdf-scroll' + (inkMode ? ' pdf-inking' : '')} onScroll={onScroll} onClick={onClick}
        onMouseUp={() => setTimeout(onSelect, 0)} onTouchEnd={() => setTimeout(onSelect, 250)}
        onPointerDown={onPointerDown} onPointerMove={onPointerMove} onPointerUp={onPointerUp} onPointerCancel={onPointerUp}>
        {!doc && <div className="spinner" role="status" aria-label="Opening the PDF" />}
        {doc && (
          <div ref={pagesRef} className={'pdf-pages' + (cols === 2 ? ' spread' : '')} dir={rtl ? 'rtl' : 'ltr'} style={{ gap: GAP }}>
            {sizes.map((s, i) => (
              <Page key={i} doc={doc} index={i} size={s} scale={scale} draw={near.has(i)} theme={p.theme} dark={dark}
                boxes={byPage.boxes.get(i) || NONE} strokes={byPage.strokes.get(i) || NONE} bookmarked={bookmarks.has(i)} mark={mark} active={activeOn(i)} onSize={onSize} onBad={onBad} find={findDest} onLink={onLink} />
            ))}
          </div>
        )}
      </div>
      <svg className="pdf-live" aria-hidden="true"><InkDefs id="ink-grain-pdf" freq={0.7} /><path ref={live} strokeLinecap="round" strokeLinejoin="round" /></svg>

      <div className={'reader-bar' + (bar || panel || inkMode ? '' : ' hidden')}>
        <button className="ibtn" onClick={leave} aria-label="Close the document" title="Close (Esc)"><IconBack /></button>
        <div className="rd-titles"><b>{it.title}</b>{it.author && <span>{it.author}</span>}</div>
        <div className="pdf-zoom rd-wide" role="group" aria-label="Zoom">
          <button className="ibtn" onClick={() => zoomBy(-1)} aria-label="Zoom out" title="Zoom out (−)"><IconZoomOut /></button>
          <button className="pdf-zoom-level" onClick={() => setZoom(p.zoom === 'width' ? 'page' : 'width')} title={p.zoom === 'width' ? 'Fit the whole page' : 'Fit the width'}>{p.zoom === 'width' ? 'Fit width' : p.zoom === 'page' ? 'Fit page' : `${Math.round(scale * 100)}%`}</button>
          <button className="ibtn" onClick={() => zoomBy(1)} aria-label="Zoom in" title="Zoom in (+)"><IconZoomIn /></button>
        </div>
        <span className="rd-gap rd-wide" />
        <button className={'ibtn' + (panel === 'contents' ? ' on' : '')} onClick={() => setPanel(panel === 'contents' ? null : 'contents')} aria-label="Contents" title="Contents"><IconContents /></button>
        <button className={'ibtn' + (strip ? ' on' : '')} onClick={() => setStrip(!strip)} aria-pressed={strip} aria-label="Page thumbnails" title="Page thumbnails"><IconThumbs /></button>
        <button className={'ibtn' + (panel === 'search' ? ' on' : '')} onClick={() => setPanel(panel === 'search' ? null : 'search')} aria-label="Search in the document" title="Search (/)"><IconSearch /></button>
        <button className={'ibtn' + (panel === 'notes' ? ' on' : '')} onClick={() => setPanel(panel === 'notes' ? null : 'notes')} aria-label="Notes and highlights" title="Notes and highlights"><IconNotes /></button>
        <span className="rd-gap rd-wide" />
        <button className={'ibtn' + (inkMode ? ' on' : '')} onClick={() => setInkMode(!inkMode)} aria-pressed={inkMode} aria-label="Handwriting" title="Pen, pencil and highlighter (p)"><IconHandwriting /></button>
        <button className={'ibtn' + (bookmarks.has(current) ? ' on' : '')} onClick={toggleBookmark} aria-pressed={bookmarks.has(current)} aria-label="Bookmark this page" title="Bookmark (b)"><IconBookmark on={bookmarks.has(current)} /></button>
        {voices && <button className={'ibtn rd-wide' + (speaking ? ' on' : '')} onClick={() => readAloud()} aria-pressed={speaking} aria-label={speaking ? 'Stop reading aloud' : 'Read aloud'} title={speaking ? 'Stop reading' : 'Read aloud'}>{speaking ? <IconStop /> : <IconSpeaker />}</button>}
        <button className={'ibtn' + (panel === 'display' ? ' on' : '')} onClick={() => setPanel(panel === 'display' ? null : 'display')} aria-label="Display settings" title="Display"><IconSettings /></button>
      </div>

      {inkMode ? (
        <InkBar p={ink} set={setInk} undo={A.undo} redo={A.redo} canUndo={A.canUndo} canRedo={A.canRedo} done={() => setInkMode(false)}
          extra={<><span className="ink-sep" /><button className="ink-tool" onClick={() => turn(-1)} disabled={atFirst} aria-label="Previous page" title="Previous page"><IconPrev /></button><button className="ink-tool" onClick={() => turn(1)} disabled={atLast} aria-label="Next page" title="Next page"><IconNext /></button></>} />
      ) : (
        <div className={'reader-foot' + (bar || panel ? '' : ' hidden') } dir={rtl ? 'rtl' : 'ltr'}>
          <button className="ibtn" onClick={() => turn(-1)} disabled={atFirst} aria-label="Previous page" title="Previous page"><IconPrev /></button>
          <Range dir={rtl ? 'rtl' : 'ltr'} min={0} max={Math.max(0, n - 1)} value={current} label="Page" valueText={`Page ${current + 1} of ${n}`} onChange={(v) => goTo(v)} />
          <button className="ibtn" onClick={() => turn(1)} disabled={atLast} aria-label="Next page" title="Next page"><IconNext /></button>
          <div className="rd-foot-info" dir="auto">
            <span>Page</span>
            <input name="pg" className="pdf-pg" key={current} defaultValue={current + 1} inputMode="numeric" aria-label="Go to page" onFocus={(e) => e.target.select()} onKeyDown={(e) => { if (e.key === 'Enter') { const el = e.currentTarget; const v = Number(el.value); if (v >= 1 && v <= n) goTo(v - 1); el.blur() } }} />
            <span>of {n}</span>
            {n > 1 && <><span className="rd-dot">·</span><b>{Math.round(((current + 1) / n) * 100)}%</b></>}
          </div>
        </div>
      )}

      {strip && doc && (
        <nav className="pdf-strip" aria-label="Page thumbnails" data-rove onKeyDown={rove}>
          {sizes.map((_, i) => <Thumb key={i} doc={doc} index={i} current={i === current} go={() => goTo(i)} />)}
        </nav>
      )}

      {trail.length > 0 && !inkMode && !(find && found?.length) && (
        <button type="button" className="btn pdf-return" onClick={goBack} title="Back to where the link was (Esc)"><IconBack /> Back to page {trail[trail.length - 1].page + 1}</button>
      )}
      <p className="sr-only" role="status">{doc ? `Page ${current + 1} of ${n}` : ''}</p>

      {find && found && found.length > 0 && !panel && (
        <div className="pdf-find" role="group" aria-label="Search results">
          <button className="ibtn" onClick={() => goHit(find.at - 1)} aria-label="Previous match" title="Previous match (Shift+F3)"><IconPrev /></button>
          <span aria-live="polite">{find.at + 1} of {found.length}{found.length >= 300 ? '+' : ''} for “{find.q}”</span>
          <button className="ibtn" onClick={() => goHit(find.at + 1)} aria-label="Next match" title="Next match (F3)"><IconNext /></button>
          <button className="ibtn" onClick={() => setFind(null)} aria-label="Close search" title="Close search"><IconClose /></button>
        </div>
      )}

      {panel && (
        <Sheet title={{ contents: 'Contents', notes: 'Notes & highlights', search: 'Search', display: 'Display' }[panel]} onClose={() => setPanel(null)}>
          {panel === 'contents' && (
            <>
              {(outlineItems === null ? <div className="spinner" role="status" aria-label="Loading the outline" /> : outlineItems.length === 0
                ? <div className="rd-empty"><b>No outline</b><p>This document has no table of contents. Page thumbnails shows every page.</p></div>
                : <div className="pdf-outline" data-rove onKeyDown={rove} role="group" aria-label="Outline">{(() => {
                  let cur = -1
                  outlineAt.forEach((pg, i) => { if (pg >= 0 && pg <= current) cur = i })
                  const rows: React.JSX.Element[] = []
                  let skip: number | null = null
                  outlineItems.forEach((o, i) => {
                    if (skip !== null && o.depth > skip) return
                    skip = closed.has(i) && o.kids ? o.depth : null
                    rows.push(
                      <div key={i} className="pdf-ol-row" style={{ ['--depth' as string]: o.depth }}>
                        {o.kids
                          ? <button className="ibtn pdf-ol-toggle" aria-expanded={!closed.has(i)} aria-label={`${closed.has(i) ? 'Expand' : 'Collapse'} ${o.title}`} onClick={() => setClosed((c) => { const n2 = new Set(c); if (n2.has(i)) n2.delete(i); else n2.add(i); return n2 })}>{closed.has(i) ? <IconNext /> : <IconDown />}</button>
                          : <span className="pdf-ol-gap" />}
                        <button className={'rd-list-item' + (o.depth ? ' sub' : '') + (i === cur ? ' on' : '')} aria-current={i === cur ? 'location' : undefined} disabled={!o.dest && !o.url} onClick={() => { setPanel(null); if (o.url) setAsk({ url: o.url, from: null }); else void goDest(o.dest) }}>{o.title}</button>
                      </div>,
                    )
                  })
                  return rows
                })()}</div>)}
            </>
          )}
          {panel === 'notes' && (<>
            <NotesPanel anns={anns} labels={labels} setLabel={setLabel} place={place} remove={deleteAnn} state={A.state} retry={A.reload}
              open={(a) => { goTo(a.chapter, Math.max(0, a.pos - a.chapter - 0.05)); setPanel(null) }} />
            <NotesFiles it={it} anns={anns} labels={labels} heading={place} reload={A.reload} />
          </>)}
          {panel === 'search' && (
            <>
              <div>
                <input className="input" type="search" autoFocus value={query} onChange={(e) => setQuery(e.target.value)} onKeyDown={(e) => { if (e.key === 'Enter') { if (find && found?.length && find.q === query.trim()) goHit(find.at + (e.shiftKey ? -1 : 1)); else search(query) } }} placeholder="Search in this document" aria-label="Search in this document" />
              </div>
              {found === null && query && waitingFor && <div className="spinner" role="status" aria-label="Searching" />}
              {found && <div className="rd-count" role="status">{found.length === 0 ? 'No matches' : `${found.length}${found.length >= 300 ? '+' : ''} matches`}</div>}
              {!query && <p className="rd-empty">Type a word or phrase and press Enter.</p>}
              <div data-rove onKeyDown={rove}>{found?.map((h, i) => (
                <button key={i} className={'ep-hit' + (find?.at === i ? ' on' : '')} onClick={() => { setFind({ q: find?.q ?? query.trim(), at: i }); goTo(h.page); setPanel(null) }}>
                  <span className="ep-where">{place(h.page)}</span>{h.snippet}
                </button>
              ))}</div>
            </>
          )}
          {panel === 'display' && (
            <div className="ep-display">
              <Field label="Zoom" value={`${Math.round(scale * 100)}%`}>
                <div className="seg">
                  <button className={p.zoom === 'width' ? 'active' : ''} onClick={() => setZoom('width')}>Fit width</button>
                  <button className={p.zoom === 'page' ? 'active' : ''} onClick={() => setZoom('page')}>Fit page</button>
                  {[1, 1.5, 2].map((z) => <button key={z} className={p.zoom === z ? 'active' : ''} onClick={() => setZoom(z)}>{z * 100}%</button>)}
                </div>
              </Field>
              <Field label="Pages across">
                <div className="seg">
                  <button className={!p.spread ? 'active' : ''} onClick={() => { keep.current = where(); setPrefs({ spread: false }) }}>One page</button>
                  <button className={p.spread ? 'active' : ''} onClick={() => { keep.current = where(); setPrefs({ spread: true }) }}>Two pages</button>
                </div>
              </Field>
              <Field label="Page color">
                <div className="seg">{([['normal', 'As printed'], ['sepia', 'Sepia'], ['dark', 'Dark']] as const).map(([v, l]) => <button key={v} className={p.theme === v ? 'active' : ''} onClick={() => setPrefs({ theme: v })}>{l}</button>)}</div>
                <p className="muted small">Dark shows light text on dark pages; pictures change color too.</p>
              </Field>
              <p className="muted small">{host.device === 'tv' ? 'Left and right turn pages; up and down move, from link to link where there are any. OK shows the controls. Back closes the document.' : 'Ctrl + scroll, or + and −, zoom. Arrow keys and Page Up / Down turn pages.'}</p>
            </div>
          )}
        </Sheet>
      )}

      {sel && (
        <SelectionBar x={sel.x} y={sel.y} y2={sel.y2} quote={sel.quote} labels={labels} onHighlight={(c) => addHighlight(c)} onClose={() => setSel(null)}
          onNote={async () => { const s = sel; const a = await addHighlight('yellow'); if (a) setEdit({ ann: a, x: s.x, y: s.y2 }) }}
          onDefine={host.define ? setDefine : undefined} onCite={() => host.copy(cite(it, sel.quote, `p. ${sel.boxes[0][0] + 1}`))} onSearch={search}
          onRead={voices ? () => readAloud(sel.quote.trim()) : undefined} />
      )}
      {edit && (
        <HighlightEditor ann={edit.ann} x={edit.x} y={edit.y} labels={labels} onDone={() => setEdit(null)} onRemove={() => deleteAnn(edit.ann)}
          onColor={(c) => { A.update(edit.ann, { color: c }); setEdit({ ...edit, ann: { ...edit.ann, color: c } }) }} onNote={(note) => A.update(edit.ann, { note })}
          onCite={() => host.copy(cite(it, edit.ann.quote, `p. ${edit.ann.chapter + 1}`))} />
      )}
      {ask && <OpenAddress url={ask.url} done={askDone} />}
      {define && <Define word={define} onClose={() => setDefine(null)} />}
    </div>
  )
}

const NONE: never[] = []
