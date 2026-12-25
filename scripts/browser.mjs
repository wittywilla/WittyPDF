// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors

// Opens WittyPDF's reader view in a headless Chrome the way a host does, and reads a made-up PDF in it as a
// person would: the pages are drawn (their pixels are checked), the text is selectable, a search finds
// its words, a bookmark and the display choices reach the module's routes, and no request is blocked by the
// view's content rules and no error is on the page. It needs Node 22 or later, Chrome and a built module
// (npm run build), and nothing from npm:
//
//   node scripts/browser.mjs [screenshots-folder]
//
// scripts/browser-host.mjs is the host: a page that puts the view in a sandboxed frame (no origin, scripts
// of its own files only), answers the view bridge, serves a tiny PDF made in memory with byte ranges, and
// gives the module's routes from memory. The Rust tests prove the routes themselves. Chrome gets a new
// profile that is thrown away, and makes no sound (--mute-audio).
import assert from 'node:assert/strict'
import { spawn } from 'node:child_process'
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'
import { createInterface } from 'node:readline'
import { createServer } from 'node:http'
import { fixtures } from './browser-host.mjs'

const [shots] = process.argv.slice(2)
const module = resolve(dirname(fileURLToPath(import.meta.url)), '..')
const chrome = [
  process.env.CHROME,
  '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
  'C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe',
  '/usr/bin/google-chrome',
  '/usr/bin/chromium',
].find((f) => f && existsSync(f))
assert(chrome, 'Chrome is missing. Set CHROME to its program.')

const profile = mkdtempSync(join(tmpdir(), 'wittypdf-'))
const running = []
const start = (file, args) => {
  const p = spawn(file, args, { stdio: ['ignore', 'pipe', 'pipe'] })
  running.push(p)
  return p
}
/** The first line of a stream that matches. The rest is read too, so the program never waits. */
const line = (stream, re) =>
  new Promise((ok, no) => {
    const late = setTimeout(() => no(new Error(`nothing said ${re}`)), 180_000)
    createInterface({ input: stream }).on('line', (l) => {
      const m = re.exec(l)
      if (m) {
        clearTimeout(late)
        ok(m[1])
      }
    })
  })

const state = { annotations: [], settings: {}, next: 1, requests: [] }
let server
try {
  server = createServer(fixtures(module, state)).listen(0, '127.0.0.1')
  await new Promise((ok) => server.on('listening', ok))
  const page = `http://127.0.0.1:${server.address().port}/`
  const browser = start(chrome, ['--headless=new', ...(process.env.CI ? ['--no-sandbox'] : []), '--mute-audio', '--no-first-run', '--disable-gpu', '--disable-gpu-compositing', '--disable-software-rasterizer', '--remote-debugging-port=0', `--user-data-dir=${profile}`, '--window-size=1280,900', 'about:blank'])
  const ws = new WebSocket(await line(browser.stderr, /(ws:\S+)/))
  await new Promise((ok, no) => {
    ws.onopen = ok
    ws.onerror = no
  })

  let last = 0
  const waiting = new Map()
  const bad = []
  const frames = new Map()
  const send = (method, params = {}, sessionId) =>
    new Promise((ok, no) => {
      const id = ++last
      waiting.set(id, (m) => (m.error ? no(new Error(`${method}: ${m.error.message}`)) : ok(m.result)))
      ws.send(JSON.stringify({ id, method, params, sessionId }))
    })
  const ready = (s) =>
    Promise.all([
      send('Runtime.enable', {}, s),
      send('Log.enable', {}, s),
      send('Target.setAutoAttach', { autoAttach: true, waitForDebuggerOnStart: false, flatten: true }, s),
    ])
  ws.onmessage = ({ data }) => {
    const m = JSON.parse(data)
    if (m.id) {
      waiting.get(m.id)(m)
      return
    }
    const p = m.params
    if (m.method === 'Runtime.exceptionThrown') bad.push(p.exceptionDetails.exception?.description ?? p.exceptionDetails.text)
    if (m.method === 'Log.entryAdded' && p.entry.level === 'error') bad.push(`${p.entry.text} ${p.entry.url ?? ''}`)
    if (m.method === 'Runtime.executionContextCreated') frames.set(p.context.auxData.frameId, { session: m.sessionId, context: p.context.id })
    if (m.method === 'Target.attachedToTarget') ready(p.sessionId).catch(() => {}) // it may be gone already
  }
  const { targetInfos } = await send('Target.getTargets')
  const { sessionId } = await send('Target.attachToTarget', { targetId: targetInfos.find((t) => t.type === 'page').targetId, flatten: true })
  await ready(sessionId)

  const run = async (expression, at = { session: sessionId }) => {
    const r = await send('Runtime.evaluate', { expression, contextId: at.context, awaitPromise: true, returnByValue: true }, at.session)
    if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description ?? r.exceptionDetails.text)
    return r.result.value
  }
  const seen = async () => { let out = ''; for (const [id, at] of frames) out += `[${id === top ? 'page' : 'frame'}] ${(await run('document.body.innerText', at).catch(() => '?')).slice(0, 400)}\n`; return out }
  let top = ''
  const until = async (what, f, ms = 15_000) => {
    const end = Date.now() + ms
    for (;;) {
      const v = await f().catch(() => null)
      if (v) return v
      if (Date.now() > end) throw new Error(`it never came: ${what}\n${bad.join('\n')}\n${await seen().catch(() => '')}`)
      await new Promise((r) => setTimeout(r, 100))
    }
  }
  const shot = async (name) => {
    if (!shots) return
    const { data } = await send('Page.captureScreenshot', {}, sessionId)
    writeFileSync(join(shots, `${name}.png`), Buffer.from(data, 'base64'))
  }

  if (shots) mkdirSync(shots, { recursive: true })
  const frameOf = async () => {
    for (const [id, at] of frames) if (id !== top && (await run('location.protocol', at).catch(() => '')) === 'http:' && (await run('!!document.getElementById("root")', at).catch(() => false))) return at
    return null
  }
  const open = async (view, doc = 'main') => {
    await send('Page.navigate', { url: `${page}?view=${view}&doc=${doc}` }, sessionId)
    top = (await send('Page.getFrameTree', {}, sessionId)).frameTree.frame.id
    return until(`the ${view} view is there`, async () => {
      const at = await frameOf()
      return at && (await run('document.getElementById("root").children.length > 0', at)) ? at : null
    })
  }
  const hostLog = () => run('JSON.stringify(window.__log)')
  const ui = (js) => run(js, view)
  // Real input, for what a script-made event can't do: the frame refuses focus that no person asked for.
  const realClick = async (selector) => {
    const r = JSON.parse(await ui(`(() => { const r = document.querySelector(${JSON.stringify(selector)}).getBoundingClientRect(); return JSON.stringify({ x: r.x + r.width / 2, y: r.y + r.height / 2 }) })()`))
    const f = JSON.parse(await run("(() => { const r = document.getElementById('v').getBoundingClientRect(); return JSON.stringify({ x: r.x, y: r.y }) })()"))
    const at = { x: f.x + r.x, y: f.y + r.y }
    await send('Input.dispatchMouseEvent', { type: 'mouseMoved', ...at }, sessionId)
    for (const type of ['mousePressed', 'mouseReleased']) await send('Input.dispatchMouseEvent', { type, ...at, button: 'left', buttons: type === 'mousePressed' ? 1 : 0, clickCount: 1 }, sessionId)
  }
  const press = async (key, code) => {
    for (const type of ['rawKeyDown', 'keyUp']) await send('Input.dispatchKeyEvent', { type, key, code, windowsVirtualKeyCode: { ArrowDown: 40, ArrowUp: 38 }[key] }, sessionId)
  }
  const click = (label) => ui(`document.querySelector('[aria-label=${JSON.stringify(label)}]').click()`)

  // The document opens: three pages, drawn with real pixels, with their text selectable.
  let view = await open('read')
  assert.equal(await run('origin', view), 'null', 'a view has no origin')
  assert.equal(await run("fetch('/api/getMe', { method: 'POST' }).then(() => 'let in', () => 'refused')", view), 'refused', 'a view reaches nothing itself')
  bad.length = 0 // refused on purpose
  assert.equal(await ui("document.querySelectorAll('style, script:not([src])').length"), 0, 'no inline script or style is in the page')
  await until('three pages', async () => (await ui("document.querySelectorAll('.pdf-page').length")) === 3)
  await until('the first page is drawn, not blank', () =>
    ui(`(() => { const c = document.querySelector('.pdf-page canvas'); if (!c || !c.width) return false
      const d = c.getContext('2d').getImageData(0, 0, c.width, c.height).data
      for (let i = 0; i < d.length; i += 4) if (d[i] < 128 && d[i + 3] > 0) return true
      return false })()`),
  )
  await until('its text is selectable', async () => /Alpha page, with a needle/.test(await ui("document.querySelector('.pdf-page .textLayer')?.textContent ?? ''")))
  // The text that is selected and marked lies on the printed text: both begin and end at the same places.
  const lies = await ui(`(() => {
    const page = document.querySelector('.pdf-page'), c = page.querySelector('canvas'), p = page.getBoundingClientRect()
    const d = c.getContext('2d').getImageData(0, 0, c.width, c.height).data
    let l = c.width, r = 0, t = c.height, b = 0
    for (let y = 0; y < c.height; y++) for (let x = 0; x < c.width; x++) if (d[(y * c.width + x) * 4] < 100) { l = Math.min(l, x); r = Math.max(r, x); t = Math.min(t, y); b = Math.max(b, y) }
    const s = page.querySelector('.textLayer span').getBoundingClientRect()
    return { ink: [l / c.width, r / c.width, t / c.height, b / c.height], text: [(s.left - p.left) / p.width, (s.right - p.left) / p.width, (s.top - p.top) / p.height, (s.bottom - p.top) / p.height] }
  })()`)
  assert.ok(Math.abs(lies.ink[0] - lies.text[0]) < 0.01 && Math.abs(lies.ink[1] - lies.text[1]) < 0.01, `the text is as wide as it is printed: ${JSON.stringify(lies)}`)
  assert.ok(lies.text[2] <= lies.ink[2] + 0.005 && lies.text[3] >= lies.ink[3] - 0.005, `the text is as high as it is printed: ${JSON.stringify(lies)}`)
  await shot('page')
  assert.ok(state.requests.some((r) => r === 'GET /api/reader/file'), 'the file came from the host')
  await until('the position is reported to the host', async () => /"progress"/.test(await hostLog()))

  // Search stays in the view: the word is found on two pages.
  await click('Search in the document')
  await until('the search box', () => ui("!!document.querySelector('input[type=search]')"))
  await ui(`(() => { const i = document.querySelector('input[type=search]'); Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(i, 'needle'); i.dispatchEvent(new Event('input', { bubbles: true })); })()`)
  await ui("document.querySelector('input[type=search]').dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }))")
  await until('two matches', async () => /2 matches/.test(await ui('document.body.innerText')))
  await shot('search')
  await ui("document.querySelectorAll('.ep-hit')[1].click()")
  await until('the search closes on the match', async () => !(await ui("!!document.querySelector('.ep-hit')")))
  // The words stay marked on the pages, the hit being looked at more strongly, and Next and Previous go round.
  const findText = () => ui("document.querySelector('.pdf-find span')?.textContent ?? ''")
  await until('the search bar says where it is', async () => /2 of 2 for “needle”/.test(await findText()))
  await until('the words are marked on the page', () => ui("document.querySelectorAll('.pdf-hit').length >= 1 && document.querySelectorAll('.pdf-hit-now').length === 1"))
  await click('Next match')
  await until('Next goes round to the first', async () => /1 of 2/.test(await findText()))
  await until('and the page of it is the current one', async () => (await ui("document.querySelector('.pdf-hit-now')?.closest('.pdf-page')?.dataset.page")) === '0')
  await click('Previous match')
  await until('Previous goes back', async () => /2 of 2/.test(await findText()))
  await ui("window.dispatchEvent(new KeyboardEvent('keydown', { key: 'F3', bubbles: true }))")
  await until('F3 is Next', async () => /1 of 2/.test(await findText()))
  await shot('find')
  await click('Close search')
  await until('the marks go with the search', () => ui("!document.querySelector('.pdf-hit, .pdf-find')"))

  // A phrase that runs over two text pieces (two fonts on one line) is one hit with one mark.
  await click('Search in the document')
  await until('the search box again', () => ui("!!document.querySelector('input[type=search]')"))
  await ui(`(() => { const i = document.querySelector('input[type=search]'); Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(i, 'crossing the line'); i.dispatchEvent(new Event('input', { bubbles: true })) })()`)
  await ui("document.querySelector('input[type=search]').dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }))")
  await until('one match', async () => /1 matches/.test(await ui('document.body.innerText')))
  await click('Search in the document')
  await until('one mark runs over both text pieces', () => ui("(() => { const m = [...document.querySelectorAll('.pdf-hit-now')], line = [...document.querySelectorAll('.pdf-page[data-page=\"1\"] .textLayer span')].map((x) => x.getBoundingClientRect()).filter((r) => m[0] && r.width && Math.abs(r.top - m[0].getBoundingClientRect().top) < r.height / 2); if (m.length !== 1 || line.length < 2) return false; const r = m[0].getBoundingClientRect(); return Math.abs(r.left - Math.min(...line.map((l) => l.left))) < 2 && Math.abs(r.right - Math.max(...line.map((l) => l.right))) < 2 })()"))
  await shot('split-hit')
  await click('Close search')
  await until('and the marks go', () => ui("!document.querySelector('.pdf-hit, .pdf-find')"))

  // Zoom: the steps, the keys, and the fit.
  const level = () => ui("document.querySelector('.pdf-zoom-level')?.textContent ?? ''")
  assert.equal(await level(), 'Fit width')
  await click('Zoom in')
  await until('one step up', async () => (await level()) === '300%')
  await click('Zoom out')
  await until('one step down', async () => (await level()) === '200%')
  await ui("window.dispatchEvent(new KeyboardEvent('keydown', { key: '+', bubbles: true }))")
  await until('+ is a step up', async () => (await level()) === '300%')
  await ui("window.dispatchEvent(new KeyboardEvent('keydown', { key: '0', ctrlKey: true, bubbles: true }))")
  await until('Ctrl 0 fits the width', async () => (await level()) === 'Fit width')
  // A wheel with Ctrl follows the pointer: the pages are scaled where they are, then the zoom is set once, to a value between steps.
  await ui(`(() => { const sc = document.querySelector('.pdf-scroll'); const r = sc.getBoundingClientRect()
    sc.dispatchEvent(new WheelEvent('wheel', { ctrlKey: true, deltaY: -30, clientX: r.x + r.width / 2, clientY: r.y + r.height / 2, bubbles: true, cancelable: true })) })()`)
  assert.match(await ui("document.querySelector('.pdf-pages').style.transform"), /^scale\(1\.\d+\)$/, 'the pages follow the wheel at once')
  await until('and the zoom is set when it stops', async () => /^2[5-9]\d%$/.test(await level()))
  assert.equal(await ui("document.querySelector('.pdf-pages').style.transform"), '', 'the live scale is gone')
  await ui("window.dispatchEvent(new KeyboardEvent('keydown', { key: '0', ctrlKey: true, bubbles: true }))")
  await until('fit again', async () => (await level()) === 'Fit width')

  // The outline: nested, collapsible, goes to the page, and says where the reader is.
  const here = () => ui("document.querySelector('input[aria-label=\"Go to page\"]').value")
  await click('Contents')
  await until('the outline', async () => /Chapter one[\s\S]*Section 1\.1[\s\S]*Chapter two/.test(await ui("document.querySelector('.pdf-outline')?.innerText ?? ''")))
  await click('Collapse Chapter one')
  await until('a collapsed chapter hides its section', async () => !/Section 1\.1/.test(await ui("document.querySelector('.pdf-outline').innerText")))
  await click('Expand Chapter one')
  await until('and shows it again', async () => /Section 1\.1/.test(await ui("document.querySelector('.pdf-outline').innerText")))
  await ui("[...document.querySelectorAll('.pdf-outline .rd-list-item')].find((b) => b.textContent === 'Chapter two').click()")
  await until('the panel closes and the third page shows', async () => (await here()) === '3' && !(await ui("!!document.querySelector('.pdf-outline')")))
  await click('Contents')
  await until('the part the reader is in is marked', async () => (await ui("document.querySelector('.pdf-outline [aria-current=location]')?.textContent")) === 'Chapter two')
  await realClick('.pdf-ol-toggle')
  await press('ArrowDown', 'ArrowDown')
  await until('the arrow keys move between entries', async () => (await ui('document.activeElement?.textContent')) === 'Chapter one')
  await ui("document.querySelector('button[aria-label=\"Contents\"]').click()")

  // The thumbnail strip: every page, drawn, the current one marked, a click goes there, the arrows move between them.
  await ui("document.querySelector('button[aria-label=\"Page thumbnails\"]').click()")
  await until('three thumbnails', async () => (await ui("document.querySelectorAll('.pdf-strip .pdf-thumb').length")) === 3)
  await until('they are drawn', () => ui(`[...document.querySelectorAll('.pdf-strip canvas')].every((c) => { const d = c.getContext('2d').getImageData(0, 0, c.width, c.height).data; for (let i = 0; i < d.length; i += 4) if (d[i] < 100) return true; return false })`))
  assert.equal(await ui("document.querySelector('.pdf-strip [aria-current=page]')?.getAttribute('aria-label')"), 'Page 3', 'the current page is marked')
  await ui("document.querySelector('.pdf-strip .pdf-thumb').click()")
  await until('a click goes to the page', async () => (await here()) === '1')
  await realClick('.pdf-strip .pdf-thumb')
  await press('ArrowDown', 'ArrowDown')
  await until('the arrows move between thumbnails', async () => (await ui('document.activeElement?.getAttribute("aria-label")')) === 'Page 2')
  assert.equal(await here(), '1', 'and do not turn the page')
  await shot('strip')

  // Selecting text on the page offers the highlights, and a highlight is kept with its boxes.
  await ui(`(() => { const sp = document.querySelector('.pdf-page .textLayer span'); const r = document.createRange(); r.selectNodeContents(sp)
    const s = getSelection(); s.removeAllRanges(); s.addRange(r); document.querySelector('.pdf-scroll').dispatchEvent(new MouseEvent('mouseup', { bubbles: true })) })()`)
  await until('the selection bar', () => ui("!!document.querySelector('[aria-label=\"Selected text\"]')"))
  await click('Highlight yellow')
  await until('the module keeps the highlight', async () => state.annotations.some((a) => a.kind === 'highlight' && /Alpha/.test(a.quote) && JSON.parse(a.data).length >= 1))

  // A bookmark is kept by the module's route, for this item.
  await click('Bookmark this page')
  await until('the module keeps a bookmark', async () => state.annotations.filter((x) => x.kind === 'bookmark').length === 1 && state.annotations.every((x) => x.item === '10'))

  // A choice of the display goes to the person's reader settings, for the settings page to see.
  await click('Display settings')
  await until('the display choices', () => ui("!![...document.querySelectorAll('.ep-display button')].find((b) => b.textContent === 'Two pages')"))
  await ui("[...document.querySelectorAll('.ep-display button')].find((b) => b.textContent === 'Two pages').click()")
  await ui("[...document.querySelectorAll('.ep-display button')].find((b) => b.textContent === 'Sepia').click()")
  await until('the choices are saved', async () => state.settings.twoPages === true && state.settings.pageColour === 'sepia')
  await shot('display')

  // Closing hands the view back to the host.
  await click('Close the document')
  await until('the host is asked to close', async () => /"close"/.test(await hostLog()))
  assert.ok(!/"report","(error|warn)"/.test(await hostLog()), 'the reader reported no trouble: ' + (await hostLog()))
  // A script-made click isn't a person's, so the frame refuses the focus the page moves into the search box; nothing else is left out.
  const ignored = (m) => /focus-without-user-activation/.test(m)
  assert.deepEqual(bad.filter((m) => !ignored(m)), [], 'the view loads without an error or a blocked request')

  // A PDF that asks for a password, one that is damaged, and a search that has more than 300 hits.
  view = await open('read', 'locked')
  await until('the password message', async () => /protected by a password/.test(await ui('document.body.innerText')))
  await until('and it is reported as a warning, without the address', async () => /"report","warn","a PDF is password-protected"/.test(await hostLog()))
  assert.ok(await ui("!!document.querySelector('.wk-failed .btn')"), 'with a Back button')
  view = await open('read', 'broken')
  await until('the damaged-file message', async () => /can’t be opened\s+The file may be damaged/.test(await ui('document.body.innerText')))
  await until('and it is reported', async () => /"report","warn","a PDF could not be opened"/.test(await hostLog()))
  assert.ok(!/ticket=/.test(await hostLog()), 'a ticket never reaches the log')
  view = await open('read', 'many')
  await until('the page is there', () => ui("document.querySelectorAll('.pdf-page').length === 8"))
  await click('Search in the document')
  await until('the search box', () => ui("!!document.querySelector('input[type=search]')"))
  await ui(`(() => { const i = document.querySelector('input[type=search]'); Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(i, 'zz'); i.dispatchEvent(new Event('input', { bubbles: true })) })()`)
  await ui("document.querySelector('input[type=search]').dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }))")
  await until('the search stops at 300', async () => /300\+ matches/.test(await ui('document.body.innerText')))
  bad.length = 0
  console.log('WittyPDF reader works')
} finally {
  server?.close()
  for (const p of running) p.kill('SIGINT')
  await Promise.all(running.map((p) => p.exitCode ?? p.signalCode ?? new Promise((r) => p.on('exit', r))))
  rmSync(profile, { recursive: true, force: true, maxRetries: 5 })
}
