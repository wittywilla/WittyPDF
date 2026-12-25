// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors

// The made-up host of scripts/browser.mjs: a page that puts the reader view in a sandboxed frame under the
// content rules a view has, answers the view bridge, serves a tiny PDF made in memory (with ranges, as the
// host's reader file does) and the module's routes from memory. The Rust tests prove the routes.
import { existsSync, readFileSync } from 'node:fs'
import { extname, join } from 'node:path'

const TYPES = { '.html': 'text/html', '.js': 'text/javascript', '.mjs': 'text/javascript', '.css': 'text/css', '.wasm': 'application/wasm' }

/**
 * A PDF of made-up pages, each with one line of text in a base font that is not embedded (so pdf.js needs its own
 * font files). With `outline`, the document has a table of contents: two chapters, the first with one section.
 */
export function madeUpPdf(lines = ['Alpha page, with a needle in it', 'The second page is about nothing', 'Third page: another needle here'], { outline = true, split = true } = {}) {
  const objs = []
  const add = (s) => objs.push(s) && objs.length
  const pages = lines.length
  const pageRef = (i) => 4 + i * 2
  const outlineAt = 4 + pages * 2 // the number of the outline's root
  const fontTwo = outlineAt + (outline ? 4 : 0) // a second font, for a phrase over two text pieces
  add(`<< /Type /Catalog /Pages 2 0 R${outline ? ` /Outlines ${outlineAt} 0 R` : ''} >>`)
  add(`<< /Type /Pages /Kids [${lines.map((_, i) => `${pageRef(i)} 0 R`).join(' ')}] /Count ${pages} >>`)
  add('<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>')
  lines.forEach((l, i) => {
    // On the second page of a document with `split`, a phrase runs over two text pieces in two fonts.
    const stream = `BT /F1 ${l.length > 40 ? 6 : 24} Tf 72 700 Td (${l.replace(/[()\\]/g, '\\$&')}) Tj ET` + (split && i === 1 ? ' BT /F1 24 Tf 72 640 Td (cross) Tj ET BT /F2 24 Tf 130 640 Td (ing the line) Tj ET' : '')
    add(`<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 3 0 R /F2 ${fontTwo} 0 R >> >> /Contents ${5 + i * 2} 0 R >>`)
    add(`<< /Length ${stream.length} >>\nstream\n${stream}\nendstream`)
  })
  if (outline) {
    const [root, one, section, two] = [outlineAt, outlineAt + 1, outlineAt + 2, outlineAt + 3]
    add(`<< /Type /Outlines /First ${one} 0 R /Last ${two} 0 R /Count 3 >>`)
    add(`<< /Title (Chapter one) /Parent ${root} 0 R /Next ${two} 0 R /First ${section} 0 R /Last ${section} 0 R /Count 1 /Dest [${pageRef(0)} 0 R /Fit] >>`)
    add(`<< /Title (Section 1.1) /Parent ${one} 0 R /Dest [${pageRef(Math.min(1, pages - 1))} 0 R /Fit] >>`)
    add(`<< /Title (Chapter two) /Parent ${root} 0 R /Prev ${one} 0 R /Dest [${pageRef(pages - 1)} 0 R /Fit] >>`)
  }
  add('<< /Type /Font /Subtype /Type1 /BaseFont /Courier >>')
  return finish(objs)
}

function finish(objs, trailer = '') {
  let out = '%PDF-1.4\n'
  const at = []
  objs.forEach((o, i) => {
    at.push(out.length)
    out += `${i + 1} 0 obj\n${o}\nendobj\n`
  })
  const xref = out.length
  out += `xref\n0 ${objs.length + 1}\n0000000000 65535 f \n${at.map((n) => String(n).padStart(10, '0') + ' 00000 n \n').join('')}`
  out += `trailer\n<< /Size ${objs.length + 1} /Root 1 0 R${trailer} >>\nstartxref\n${xref}\n%%EOF\n`
  return Buffer.from(out, 'latin1')
}

/** A PDF that wants a password: the file is complete, but what it asks for is not the empty password pdf.js tries. */
export function lockedPdf() {
  const hex = (n) => '<' + 'ab'.repeat(n) + '>'
  const objs = [
    '<< /Type /Catalog /Pages 2 0 R >>',
    '<< /Type /Pages /Kids [3 0 R] /Count 1 >>',
    '<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>',
    `<< /Filter /Standard /V 1 /R 2 /O ${hex(32)} /U ${hex(32)} /P -4 >>`,
  ]
  return finish(objs, ` /Encrypt 4 0 R /ID [${hex(16)} ${hex(16)}]`)
}

/** Not a PDF at all, as a damaged download would be. */
export const brokenPdf = () => Buffer.from('this was a document once, and now it is not\n'.repeat(40))

/** Many words (60 a page on 8 pages: more than the search keeps), for the search's cap of 300; a page's text off its edge is not text pdf.js gives. */
export const manyPdf = () => madeUpPdf(Array.from({ length: 8 }, () => 'zz '.repeat(60)), { outline: false, split: false })

/** The file of each made-up document, by name (the ticket of the file address). */
export const DOCS = { main: () => madeUpPdf(), locked: lockedPdf, broken: brokenPdf, many: manyPdf }

const HOST_PAGE = `<!doctype html><meta charset="utf-8"><title>host</title>
<style>html,body,iframe{margin:0;width:100%;height:100%;border:0}</style>
<iframe id="v" sandbox="allow-scripts"></iframe>
<script src="/host.js"></script>`

const HOST_JS = `
const frame = document.getElementById('v')
window.__log = []
const params = { item: '10', format: 'pdf', start: 0, key: 'made-up-key', book: { title: 'A made-up document', author: 'Nobody' } }
const answers = {
  hello: () => ({ api: '7', module: 'wittypdf', view: 'read', params, person: { id: 'p1', name: 'Alex', admin: true }, device: 'web', platform: 'web', theme: { mode: 'dark', tokens: { surface: '#101216', surfaceRaised: '#181b21', text: '#eceef2', textMuted: '#a6acb8', accent: '#9c85ff', onAccent: '#111111', border: '#2a2f3a', field: '#1f232c', danger: '#ff6b7a', focus: '#c0b2ff', radius: 8, font: 'system-ui, sans-serif' } }, locale: 'en' }),
  call: async (p) => {
    const r = await fetch('/api/' + p.operation, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(p) })
    const j = await r.json()
    if (!r.ok) throw { code: -32000, message: j.message || 'failed', data: { code: 'failed', status: r.status } }
    return j
  },
  'reader.file': () => ({ url: location.origin + '/api/reader/file?ticket=' + (new URLSearchParams(location.search).get('doc') || 'main'), size: 0 }),
  'reader.progress': (p) => { window.__log.push(['progress', p.position, p.total]); return {} },
  'reader.report': (p) => { window.__log.push(['report', p.level, p.message]); return {} },
  open: (p) => { window.__log.push(['open', p.url]); return { opened: true } },
  notify: (p) => { window.__log.push(['notify', p.text]); return {} },
  save: (p) => { window.__log.push(['save', p.name, p.type]); return { saved: true } },
  close: () => { window.__log.push(['close']); return {} },
  resize: () => ({}),
}
frame.addEventListener('load', () => {
  const { port1, port2 } = new MessageChannel()
  window.__port = port1
  port1.onmessage = async ({ data: m }) => {
    if (!m.method || m.id === undefined) return
    try { port1.postMessage({ jsonrpc: '2.0', id: m.id, result: await answers[m.method](m.params) }) }
    catch (e) { port1.postMessage({ jsonrpc: '2.0', id: m.id, error: e && e.message !== undefined ? e : { code: -32000, message: String(e) } }) }
  }
  frame.contentWindow.postMessage({ witty: 7 }, '*', [port2])
})
frame.src = '/view/read/index.html'
`

/** The request handler of the made-up host. `state` is what the module "has stored", for the test to look at. */
export function fixtures(module, state = { annotations: [], settings: {}, next: 1, requests: [] }) {
  const files = Object.fromEntries(Object.entries(DOCS).map(([k, f]) => [k, f()]))
  return (req, res) => {
    const url = new URL(req.url, 'http://x')
    const send = (code, type, body, extra = {}) => { res.writeHead(code, { 'content-type': type, 'cache-control': 'no-store', ...extra }); res.end(body) }
    const json = (o, code = 200) => send(code, 'application/json', JSON.stringify(o))
    state.requests.push(`${req.method} ${url.pathname}`)
    if (url.pathname === '/favicon.ico') return send(204, 'text/plain', '')
    if (url.pathname === '/') return send(200, 'text/html', HOST_PAGE)
    if (url.pathname === '/host.js') return send(200, 'text/javascript', HOST_JS)
    if (url.pathname === '/state') return json(state)
    if (url.pathname.startsWith('/view/')) {
      const [, , name, ...rest] = url.pathname.split('/')
      const file = join(module, 'web/dist', name, rest.join('/') || 'index.html')
      if (!existsSync(file)) return send(404, 'text/plain', 'no')
      const origin = `http://${req.headers.host}`
      // What a host gives a reader view: its own files, and the book's file and the reader routes on this
      // server. The view's own files in connect-src and worker-src are what the next SDK adds (pdf.js
      // fetches its decoders and starts its worker from them); wasm-unsafe-eval is for the decoders.
      const own = `${origin}/view/read/`
      const csp = `default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; img-src 'self' blob: data:; font-src 'self' blob: data:; connect-src ${origin}/api/reader/ ${own}; worker-src blob: ${own}; base-uri 'none'; form-action 'none'`
      return send(200, TYPES[extname(file)] || 'application/octet-stream', readFileSync(file), { 'content-security-policy': csp, 'access-control-allow-origin': '*' })
    }
    if (url.pathname === '/api/reader/file') {
      const pdf = files[url.searchParams.get('ticket')]
      if (!pdf) return send(403, 'text/plain', 'no')
      const range = /^bytes=(\d*)-(\d*)$/.exec(req.headers.range ?? '')
      const base = { 'accept-ranges': 'bytes', 'access-control-allow-origin': '*', 'access-control-expose-headers': 'content-range, content-length, accept-ranges' }
      if (!range) return send(200, 'application/pdf', pdf, base)
      const from = range[1] === '' ? Math.max(0, pdf.length - Number(range[2])) : Number(range[1])
      const to = range[1] === '' || range[2] === '' ? pdf.length - 1 : Math.min(Number(range[2]), pdf.length - 1)
      return send(206, 'application/pdf', pdf.subarray(from, to + 1), { ...base, 'content-range': `bytes ${from}-${to}/${pdf.length}` })
    }
    const op = /^\/api\/(\w+)$/.exec(url.pathname)
    if (!op) return send(404, 'text/plain', 'no')
    let body = ''
    req.on('data', (c) => (body += c))
    req.on('end', () => {
      const { operation, path = {}, body: b = {} } = body ? JSON.parse(body) : {}
      switch (operation) {
        case 'listAnnotations': return json({ annotations: state.annotations.filter((a) => a.item === path.item).map(({ item, ...a }) => a) })
        case 'addAnnotation': {
          const a = { id: state.next++, created: 1_700_000_000 + state.next, kind: 'highlight', chapter: 0, pos: 0, quote: '', prefix: '', suffix: '', color: '', note: '', ...b, item: path.item }
          state.annotations.push(a)
          const { item, ...out } = a
          return json({ annotation: out })
        }
        case 'updateAnnotation': { const a = state.annotations.find((x) => x.id === Number(path.id)); if (!a) return json({ message: 'no' }, 404); Object.assign(a, b); return json({}) }
        case 'removeAnnotation': state.annotations = state.annotations.filter((x) => x.id !== Number(path.id)); return json({})
        case 'getReaderSettings': return json({ values: state.settings, define: true, files: true })
        case 'putReaderSettings': state.settings = { ...state.settings, ...b.values }; return json({ values: state.settings })
        case 'checkBook': return json({})
        case 'getPlace': return json({ place: state.places?.[path.item] ?? null })
        case 'putPlace': (state.places ??= {})[path.item] = b; return json({})
        case 'saveNotesFile': return json({ format: 'witty-notes', version: 1, made: 0, books: [] })
        case 'addNotesFile': return json({ added: 0 })
        case 'define': return json({ definitions: [{ word: 'needle', meanings: [{ partOfSpeech: 'noun', definitions: [{ definition: 'a thin pointed tool' }] }] }] })
        default: return json({ message: `no route ${operation}` }, 404)
      }
    })
  }
}
