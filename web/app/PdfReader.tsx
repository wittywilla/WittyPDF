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
import * as pdfjs from 'pdfjs-dist/build/pdf.mjs'
import type { PDFDocumentProxy, PDFPageProxy, RenderTask } from 'pdfjs-dist/build/pdf.mjs'
import { centerline, cite, colorName, Define, Field, fill, HighlightEditor, hits, IconBack, IconBookmark, IconContents, IconHandwriting, IconNext, IconNotes, IconPrev, IconSearch, IconSettings, IconSpeaker, IconStop, IconZoomIn, IconZoomOut, InkBar, InkDefs, InkStroke, loadInk, NotesPanel, outline, pointPressure, Range, saveInk, laterSaver, NotesFiles, SelectionBar, Sheet, useAnnotations, useColorLabels, useHost, type Ann, type DrawTool, type InkPrefs, type Stroke } from '@wittywilla/wittyink'
import './pdf.css'
import { pdfKey } from './pdfKeys'
import { loadPrefs, toSettings, type Prefs } from './prefs'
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

// The worker and the decoders are this view's own files (scripts/build.mjs puts them next to app.js).
const OWN = import.meta.url
pdfjs.GlobalWorkerOptions.workerSrc = new URL('./pdf.worker.min.mjs', OWN).href
const ASSETS = new URL('./pdfjs/', OWN).href

// The reader host of the kit (adaptHost), and the device the view runs on (read.tsx adds it).
type Host = ReturnType<typeof useHost> & { device?: string; finished?(done: boolean): void }

/** Why a document isn't open: the server's problem, or `password` and `unreadable` for what pdf.js found. */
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
}

const Page = memo(function Page({ doc, index, size, scale, draw, theme, boxes, strokes, dark, bookmarked, mark, active, onSize, onBad }: PageProps) {
  const canvas = useRef<HTMLCanvasElement | null>(null)
  const text = useRef<HTMLDivElement | null>(null)
  const drawn = useRef(false)
  const [bad, setBad] = useState(false) // the page can't be drawn
  const [tries, setTries] = useState(0)
  const [laid, setLaid] = useState(0) // counts the times the text layer was made, so the marks are made again
  useEffect(() => {
    if (!draw) {
      // Off screen: give the memory back.
      if (canvas.current) { canvas.current.width = 0; canvas.current.height = 0 }
      if (text.current) text.current.replaceChildren()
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
      layer = new pdfjs.TextLayer({ textContentSource: page.streamTextContent(), container: text.current, viewport: vp })
      try { await layer.render(); if (!gone) setLaid((k) => k + 1) } catch { /* cancelled */ }
    }).catch(failed)
    return () => { gone = true; task?.cancel(); layer?.cancel() }
  }, [doc, index, scale, draw, tries]) // eslint-disable-line react-hooks/exhaustive-deps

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
      x.classList.remove('pdf-hit', 'pdf-hit-now')
      const t = x.tagName === 'BR' ? ' ' : x.textContent || ''
      if (x.tagName !== 'BR') spans.push({ el: x, from: joined.length, to: joined.length + t.length })
      joined += t
    }
    const want = mark.toLowerCase()
    if (!want) return
    const low = joined.toLowerCase()
    let target: HTMLElement | null = null
    let n = 0
    for (let at = low.indexOf(want); at >= 0; at = low.indexOf(want, at + want.length), n++) {
      for (const sp of spans) {
        if (sp.to <= at || sp.from >= at + want.length) continue
        sp.el.classList.add('pdf-hit')
        if (n === active) { sp.el.classList.add('pdf-hit-now'); target ??= sp.el }
      }
    }
    target?.scrollIntoView({ block: 'center', inline: 'nearest' })
  }, [mark, active, laid])

  return (
    <div className="pdf-page" data-page={index} style={{ width: size.w * scale, height: size.h * scale, ['--scale-factor' as any]: scale }}>
      <canvas ref={canvas} style={{ filter: FILTERS[theme] }} aria-hidden="true" />
      <div className="pdf-marks" aria-hidden="true">
        {boxes.map(({ a, b }, i) => (
          <div key={a.id + ':' + i} data-ann={a.id} className={a.note ? 'noted' : ''}
            style={{ left: `${b[1] * 100}%`, top: `${b[2] * 100}%`, width: `${b[3] * 100}%`, height: `${b[4] * 100}%`, background: fill(a.color, dark ? 0.45 : 0.4) }} />
        ))}
      </div>
      <div ref={text} className="textLayer" />
      <svg className="pdf-ink" viewBox={`0 0 ${size.w} ${size.h}`} preserveAspectRatio="none" aria-hidden="true">
        {strokes.map(({ a, s }) => <InkStroke key={a.id} s={s} color={a.color} blend={!dark} grain="ink-grain-pdf" />)}
      </svg>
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

type OutlineItem = { title: string; dest: any; depth: number; kids: boolean }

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
  const [tab, setTab] = useState<'outline' | 'pages'>('outline')
  const [outlineItems, setOutline] = useState<OutlineItem[] | null>(null)
  const [sel, setSel] = useState<{ x: number; y: number; y2: number; quote: string; boxes: Box[] } | null>(null)
  const [edit, setEdit] = useState<{ ann: Ann; x: number; y: number } | null>(null)
  const [define, setDefine] = useState<string | null>(null)
  const [query, setQuery] = useState('')
  const [found, setFound] = useState<{ page: number; snippet: string }[] | null>(null)
  const [find, setFind] = useState<{ q: string; at: number } | null>(null)
  const [strip, setStrip] = useState(false)
  const [closed, setClosed] = useState<Set<number>>(() => new Set())
  const [outlineAt, setOutlineAt] = useState<number[]>([])
  const pagesRef = useRef<HTMLDivElement | null>(null)
  const gesture = useRef({ f: 1, timer: 0 as any, ox: 0, oy: 0, cx: 0, cy: 0 })
  const [bar, setBar] = useState(true)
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
    task.promise.then(async (d) => {
      const first = (await d.getPage(1)).getViewport({ scale: 1 })
      if (gone) return
      setSizes(Array.from({ length: d.numPages }, () => ({ w: first.width, h: first.height })))
      const start = host.start
      keep.current = { page: Math.min(d.numPages - 1, Math.floor(start)), frac: start % 1 }
      setDoc(d)
    }).catch((e) => {
      if (gone) return
      const locked = e?.name === 'PasswordException'
      host.report?.('warn', locked ? 'a PDF is password-protected' : 'a PDF could not be opened', locked ? undefined : { stack: errText(e) })
      // The server's answer (gone, not allowed, away) isn't the file's fault.
      if (locked) fail({ code: 'password' })
      else if (e?.name === 'ResponseException') fail(e.status ? { status: e.status } : {})
      else fail({ code: 'unreadable' })
    })
    return () => { gone = true; task.destroy() }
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
  }, [doc])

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
    setQuery(q); setPanel('search'); setFound(null); setFind(null)
    const want = q.trim().toLowerCase()
    if (!doc) { waiting.current = q; return } // asked before the document is there: asked again when it is
    if (want.length < 2) { setFound([]); return }
    const out: { page: number; snippet: string }[] = []
    for (let i = 0; i < n && out.length < 300; i++) {
      const t = await pageText(i)
      const low = t.toLowerCase()
      for (let at = low.indexOf(want); at >= 0 && out.length < 300; at = low.indexOf(want, at + want.length)) {
        out.push({ page: i, snippet: '…' + t.slice(Math.max(0, at - 50), at + want.length + 50).replace(/\s+/g, ' ') + '…' })
      }
      if (i % 20 === 19) setFound([...out]) // results appear while a long book is searched
    }
    setFound(out)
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
      const walk = (items: any[] | null, depth: number) => items?.forEach((x) => { flat.push({ title: x.title, dest: x.dest, depth, kids: !!x.items?.length }); walk(x.items, depth + 1) })
      walk(o, 0)
      setOutline(flat)
      // The page of every entry, to show which part the reader is in.
      Promise.all(flat.map(async (o) => {
        try { const d = typeof o.dest === 'string' ? await doc.getDestination(o.dest) : o.dest; return !d ? -1 : typeof d[0] === 'number' ? d[0] : await doc.getPageIndex(d[0]) } catch { return -1 }
      })).then(setOutlineAt)
    }).catch(() => setOutline([]))
  }, [doc])
  const goDest = async (dest: any) => {
    if (!doc) return
    try {
      const d = typeof dest === 'string' ? await doc.getDestination(dest) : dest
      if (!d) return
      const idx = typeof d[0] === 'number' ? d[0] : await doc.getPageIndex(d[0])
      // [ref, /XYZ, left, top, zoom]: top is in points from the page bottom.
      const top = d[1]?.name === 'XYZ' && typeof d[3] === 'number' ? 1 - d[3] / (sizes[idx]?.h || 1) : 0
      goTo(idx, Math.max(0, top))
    } catch { /* broken link in the PDF */ }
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
  const onKey = (e: KeyboardEvent) => {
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
      if (panel || sel || edit || define) { setPanel(null); setSel(null); setEdit(null); setDefine(null) } else if (find) setFind(null); else if (inkMode) setInkMode(false); else close()
      return
    }
    if (e.key === 'F3' && find && found?.length) { e.preventDefault(); goHit(find.at + (e.shiftKey ? -1 : 1)); return }
    if ((e.target as HTMLElement)?.closest?.('[data-rove]') && ['ArrowDown', 'ArrowUp', 'ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(e.key)) return
    if (!sc) return
    const overlay = !!(panel || sel || edit || define)
    const move = pdfKey(e.key, overlay, p.zoom === 'width')
    if (move) e.preventDefault()
    if (move === 'down') sc.scrollBy({ top: sc.clientHeight * 0.9 })
    else if (move === 'up') sc.scrollBy({ top: -sc.clientHeight * 0.9 })
    else if (move === 'next') goTo(current + cols)
    else if (move === 'prev') goTo(current - cols)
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
      <div ref={scroller} className={'pdf-scroll' + (inkMode ? ' pdf-inking' : '')} onScroll={onScroll} onClick={onClick}
        onMouseUp={() => setTimeout(onSelect, 0)} onTouchEnd={() => setTimeout(onSelect, 250)}
        onPointerDown={onPointerDown} onPointerMove={onPointerMove} onPointerUp={onPointerUp} onPointerCancel={onPointerUp}>
        {!doc && <div className="spinner" />}
        {doc && (
          <div ref={pagesRef} className={'pdf-pages' + (cols === 2 ? ' spread' : '')} style={{ gap: GAP }}>
            {sizes.map((s, i) => (
              <Page key={i} doc={doc} index={i} size={s} scale={scale} draw={near.has(i)} theme={p.theme} dark={dark}
                boxes={byPage.boxes.get(i) || NONE} strokes={byPage.strokes.get(i) || NONE} bookmarked={bookmarks.has(i)} mark={mark} active={activeOn(i)} onSize={onSize} onBad={onBad} />
            ))}
          </div>
        )}
      </div>
      <svg className="pdf-live" aria-hidden="true"><InkDefs id="ink-grain-pdf" freq={0.7} /><path ref={live} strokeLinecap="round" strokeLinejoin="round" /></svg>

      <div className={'reader-bar' + (bar || panel || inkMode ? '' : ' hidden')}>
        <button className="ibtn" onClick={close} aria-label="Close the document" title="Close (Esc)"><IconBack /></button>
        <div className="rd-titles"><b>{it.title}</b>{it.author && <span>{it.author}</span>}</div>
        <div className="pdf-zoom rd-wide" role="group" aria-label="Zoom">
          <button className="ibtn" onClick={() => zoomBy(-1)} aria-label="Zoom out" title="Zoom out (−)"><IconZoomOut /></button>
          <button className="pdf-zoom-level" onClick={() => setZoom(p.zoom === 'width' ? 'page' : 'width')} title={p.zoom === 'width' ? 'Fit the whole page' : 'Fit the width'}>{p.zoom === 'width' ? 'Fit width' : p.zoom === 'page' ? 'Fit page' : `${Math.round(scale * 100)}%`}</button>
          <button className="ibtn" onClick={() => zoomBy(1)} aria-label="Zoom in" title="Zoom in (+)"><IconZoomIn /></button>
        </div>
        <span className="rd-gap rd-wide" />
        <button className={'ibtn' + (panel === 'contents' ? ' on' : '')} onClick={() => setPanel(panel === 'contents' ? null : 'contents')} aria-label="Contents and pages" title="Contents and pages"><IconContents /></button>
        <button className={'ibtn' + (strip ? ' on' : '')} onClick={() => setStrip(!strip)} aria-pressed={strip} aria-label="Page thumbnails" title="Page thumbnails"><IconContents /></button>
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
          extra={<><span className="ink-sep" /><button className="ink-tool" onClick={() => goTo(current - cols)} disabled={current <= 0} aria-label="Previous page" title="Previous page"><IconPrev /></button><button className="ink-tool" onClick={() => goTo(current + cols)} disabled={current >= n - 1} aria-label="Next page" title="Next page"><IconNext /></button></>} />
      ) : (
        <div className={'reader-foot' + (bar || panel ? '' : ' hidden')}>
          <button className="ibtn" onClick={() => goTo(current - cols)} disabled={current <= 0} aria-label="Previous page" title="Previous page"><IconPrev /></button>
          <Range min={0} max={Math.max(0, n - 1)} value={current} label="Page" valueText={`Page ${current + 1} of ${n}`} onChange={(v) => goTo(v)} />
          <button className="ibtn" onClick={() => goTo(current + cols)} disabled={current >= n - 1} aria-label="Next page" title="Next page"><IconNext /></button>
          <div className="rd-foot-info">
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

      {find && found && found.length > 0 && !panel && (
        <div className="pdf-find" role="group" aria-label="Search results">
          <button className="ibtn" onClick={() => goHit(find.at - 1)} aria-label="Previous match" title="Previous match (Shift+F3)"><IconPrev /></button>
          <span aria-live="polite">{find.at + 1} of {found.length}{found.length >= 300 ? '+' : ''} for “{find.q}”</span>
          <button className="ibtn" onClick={() => goHit(find.at + 1)} aria-label="Next match" title="Next match (F3)"><IconNext /></button>
          <button className="ibtn" onClick={() => setFind(null)} aria-label="Close search" title="Close search">×</button>
        </div>
      )}

      {panel && (
        <Sheet title={{ contents: 'Contents', notes: 'Notes & highlights', search: 'Search', display: 'Display' }[panel]} onClose={() => setPanel(null)}>
          {panel === 'contents' && (
            <>
              <div className="seg pdf-tabs">{(['outline', 'pages'] as const).map((v) => <button key={v} className={tab === v ? 'active' : ''} aria-pressed={tab === v} onClick={() => setTab(v)}>{v === 'outline' ? 'Outline' : 'Pages'}</button>)}</div>
              {tab === 'outline' && (outlineItems === null ? <div className="spinner" /> : outlineItems.length === 0
                ? <div className="rd-empty"><b>No outline</b><p>This document has no table of contents. Pages shows every page.</p></div>
                : <div className="pdf-outline" data-rove onKeyDown={rove} role="group" aria-label="Outline">{(() => {
                  let cur = -1
                  outlineAt.forEach((pg, i) => { if (pg >= 0 && pg <= current) cur = i })
                  const rows: React.JSX.Element[] = []
                  let skip: number | null = null
                  outlineItems.forEach((o, i) => {
                    if (skip !== null && o.depth > skip) return
                    skip = closed.has(i) && o.kids ? o.depth : null
                    rows.push(
                      <div key={i} className="pdf-ol-row" style={{ paddingLeft: 4 + o.depth * 16 }}>
                        {o.kids
                          ? <button className="pdf-ol-toggle" aria-expanded={!closed.has(i)} aria-label={`${closed.has(i) ? 'Expand' : 'Collapse'} ${o.title}`} onClick={() => setClosed((c) => { const n2 = new Set(c); if (n2.has(i)) n2.delete(i); else n2.add(i); return n2 })}>{closed.has(i) ? '▸' : '▾'}</button>
                          : <span className="pdf-ol-gap" />}
                        <button className={'rd-list-item' + (o.depth ? ' sub' : '') + (i === cur ? ' on' : '')} aria-current={i === cur ? 'location' : undefined} onClick={() => { goDest(o.dest); setPanel(null) }}>{o.title}</button>
                      </div>,
                    )
                  })
                  return rows
                })()}</div>)}
              {tab === 'pages' && doc && <div className="pdf-thumbs" data-rove onKeyDown={rove}>{sizes.map((_, i) => <Thumb key={i} doc={doc} index={i} current={i === current} go={() => { goTo(i); setPanel(null) }} />)}</div>}
            </>
          )}
          {panel === 'notes' && (<>
            <NotesPanel anns={anns} labels={labels} setLabel={setLabel} place={place} remove={deleteAnn}
              open={(a) => { goTo(a.chapter, Math.max(0, a.pos - a.chapter - 0.05)); setPanel(null) }} />
            <NotesFiles it={it} anns={anns} labels={labels} heading={place} reload={A.reload} />
          </>)}
          {panel === 'search' && (
            <>
              <div>
                <input className="input" type="search" autoFocus value={query} onChange={(e) => setQuery(e.target.value)} onKeyDown={(e) => { if (e.key === 'Enter') { if (find && found?.length && find.q === query.trim()) goHit(find.at + (e.shiftKey ? -1 : 1)); else search(query) } }} placeholder="Search in this document" aria-label="Search in this document" />
              </div>
              {found === null && query && <div className="spinner" />}
              {found && <div className="rd-count">{found.length === 0 ? 'No matches' : `${found.length}${found.length >= 300 ? '+' : ''} matches`}</div>}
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
              <Field label="Page colour">
                <div className="seg">{([['normal', 'As printed'], ['sepia', 'Sepia'], ['dark', 'Dark']] as const).map(([v, l]) => <button key={v} className={p.theme === v ? 'active' : ''} onClick={() => setPrefs({ theme: v })}>{l}</button>)}</div>
                <p className="muted small">Dark shows light text on dark pages; pictures change colour too.</p>
              </Field>
              <p className="muted small">{host.device === 'tv' ? 'The arrows turn pages. Back closes the document.' : 'Ctrl + scroll, or + and −, zoom. Arrow keys and Page Up / Down turn pages.'}</p>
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
      {define && <Define word={define} onClose={() => setDefine(null)} />}
    </div>
  )
}

const NONE: never[] = []
