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
  const browser = start(chrome, ['--headless=new', '--mute-audio', '--no-first-run', '--disable-gpu', '--disable-gpu-compositing', '--disable-software-rasterizer', '--remote-debugging-port=0', `--user-data-dir=${profile}`, '--window-size=1280,900', 'about:blank'])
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
  const open = async (view) => {
    await send('Page.navigate', { url: `${page}?view=${view}` }, sessionId)
    top = (await send('Page.getFrameTree', {}, sessionId)).frameTree.frame.id
    return until(`the ${view} view is there`, async () => {
      const at = await frameOf()
      return at && (await run('document.getElementById("root").children.length > 0', at)) ? at : null
    })
  }
  const hostLog = () => run('JSON.stringify(window.__log)')
  const ui = (js) => run(js, view)
  const click = (label) => ui(`document.querySelector('[aria-label=${JSON.stringify(label)}]').click()`)

  // The document opens: three pages, drawn with real pixels, with their text selectable.
  const view = await open('read')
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
  await shot('page')
  assert.ok(state.requests.some((r) => r === 'GET /api/reader/file'), 'the file came from the host')
  await until('the position is reported to the host', async () => /"progress"/.test(await hostLog()))

  // Search stays in the view: the word is found on two pages.
  await click('Search in the document')
  await until('the search box', () => ui("!!document.querySelector('input[type=search]')"))
  await ui(`(() => { const i = document.querySelector('input[type=search]'); Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(i, 'needle'); i.dispatchEvent(new Event('input', { bubbles: true })); i.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true })) })()`)
  await until('two matches', async () => /2 matches/.test(await ui('document.body.innerText')))
  await shot('search')
  await ui("document.querySelectorAll('.ep-hit')[1].click()")
  await until('the search closes on the match', async () => !(await ui("!!document.querySelector('.ep-hit')")))

  // A bookmark is kept by the module's route, for this item.
  await click('Bookmark this page')
  await until('the module keeps a bookmark', async () => state.annotations.length === 1 && state.annotations[0].kind === 'bookmark' && state.annotations[0].item === '10')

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
  console.log('WittyPDF reader works')
} finally {
  server?.close()
  for (const p of running) p.kill('SIGINT')
  await Promise.all(running.map((p) => p.exitCode ?? p.signalCode ?? new Promise((r) => p.on('exit', r))))
  rmSync(profile, { recursive: true, force: true, maxRetries: 5 })
}
