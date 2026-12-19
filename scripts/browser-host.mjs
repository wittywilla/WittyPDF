// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors

// The made-up host of scripts/browser.mjs: a page that puts the reader view in a sandboxed frame under the
// content rules a view has, answers the view bridge, serves a tiny PDF made in memory (with ranges, as the
// host's reader file does) and the module's routes from memory. The Rust tests prove the routes.
import { existsSync, readFileSync } from 'node:fs'
import { extname, join } from 'node:path'

const TYPES = { '.html': 'text/html', '.js': 'text/javascript', '.mjs': 'text/javascript', '.css': 'text/css', '.wasm': 'application/wasm' }

/** A PDF of made-up pages, each with one line of text in a base font that is not embedded (so pdf.js needs its own font files). */
export function madeUpPdf(lines = ['Alpha page, with a needle in it', 'The second page is about nothing', 'Third page: another needle here']) {
  const objs = []
  const add = (s) => objs.push(s) && objs.length
  add('<< /Type /Catalog /Pages 2 0 R >>')
  add(`<< /Type /Pages /Kids [${lines.map((_, i) => `${4 + i * 2} 0 R`).join(' ')}] /Count ${lines.length} >>`)
  add('<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>')
  lines.forEach((l, i) => {
    const stream = `BT /F1 24 Tf 72 700 Td (${l.replace(/[()\\]/g, '\\$&')}) Tj ET`
    add(`<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 3 0 R >> >> /Contents ${5 + i * 2} 0 R >>`)
    add(`<< /Length ${stream.length} >>\nstream\n${stream}\nendstream`)
  })
  let out = '%PDF-1.4\n'
  const at = []
  objs.forEach((o, i) => {
    at.push(out.length)
    out += `${i + 1} 0 obj\n${o}\nendobj\n`
  })
  const xref = out.length
  out += `xref\n0 ${objs.length + 1}\n0000000000 65535 f \n${at.map((n) => String(n).padStart(10, '0') + ' 00000 n \n').join('')}`
  out += `trailer\n<< /Size ${objs.length + 1} /Root 1 0 R >>\nstartxref\n${xref}\n%%EOF\n`
  return Buffer.from(out, 'latin1')
}

const HOST_PAGE = `<!doctype html><meta charset="utf-8"><title>host</title>
<style>html,body,iframe{margin:0;width:100%;height:100%;border:0}</style>
<iframe id="v" sandbox="allow-scripts"></iframe>
<script src="/host.js"></script>`

const HOST_JS = `
const frame = document.getElementById('v')
window.__log = []
const params = { item: '10', format: 'pdf', start: 0, key: 'made-up-key', book: { title: 'A made-up document', author: 'Nobody' } }
const answers = {
  hello: () => ({ api: '7', module: 'wittypdf', view: 'read', params, person: { id: 1, name: 'Alex', admin: true }, device: 'web', platform: 'web', theme: { mode: 'dark', tokens: {} }, locale: 'en' }),
  call: async (p) => {
    const r = await fetch('/api/' + p.operation, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(p) })
    const j = await r.json()
    if (!r.ok) throw { code: -32000, message: j.message || 'failed', data: { code: 'failed', status: r.status } }
    return j
  },
  'reader.file': () => ({ url: location.origin + '/api/reader/file?ticket=t', size: 0 }),
  'reader.progress': (p) => { window.__log.push(['progress', p.position, p.total]); return {} },
  'reader.report': (p) => { window.__log.push(['report', p.level, p.message]); return {} },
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
  const pdf = madeUpPdf()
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
      if (url.searchParams.get('ticket') !== 't') return send(403, 'text/plain', 'no')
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
        case 'getReaderSettings': return json({ values: state.settings, define: true })
        case 'putReaderSettings': state.settings = { ...state.settings, ...b.values }; return json({ values: state.settings })
        case 'define': return json({ definitions: [{ word: 'needle', meanings: [{ partOfSpeech: 'noun', definitions: [{ definition: 'a thin pointed tool' }] }] }] })
        default: return json({ message: `no route ${operation}` }, 404)
      }
    })
  }
}
