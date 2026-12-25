// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors
// WittyPDF's reader view, checked without a browser (scripts/browser.mjs drives one):
//  - witty.json's view is the one the build makes, in the folder it names, with a page that runs under a
//    view's strict content rules (one module script, one stylesheet, no inline script or style, nothing
//    from outside) and pdf.js's worker and decoders beside it as the view's own files;
//  - witty.json claims pdf for the reader and does not take books apart (no `book`), and scans it;
//  - every route the view calls is one api.json documents, and every route has its caller;
//  - settings.json's three choices are what the reader reads and writes;
//  - a PDF is opened as untrusted, with pdf.js unable to compile code from a document;
//  - the look is built on the view tokens: every variable the styles use is defined;
//  - what 0.9 had in its place is gone.
import { existsSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'
import { test } from 'node:test'
import assert from 'node:assert/strict'
import { PDFJS_FILES, buildViews, views } from './build.mjs'

const root = resolve(fileURLToPath(new URL('..', import.meta.url)))
const text = (f) => readFileSync(join(root, f), 'utf8')
const json = (f) => JSON.parse(text(f))
const manifest = json('witty.json')
const api = json('api.json')
const settings = json('settings.json')

const walk = (dir) => readdirSync(dir).flatMap((n) => (statSync(join(dir, n)).isDirectory() ? walk(join(dir, n)).map((f) => join(n, f)) : [n]))

test('witty.json declares the view the build makes, and the page holds nothing a view may not load', async () => {
  assert.deepEqual(Object.keys(manifest.views).sort(), Object.keys(views).sort())
  const out = mkdtempSync(join(tmpdir(), 'wittypdf-'))
  try {
    await buildViews(out)
    for (const [name, v] of Object.entries(manifest.views)) {
      assert.equal(v.root, `web/dist/${name}`, `${name}'s root is where the build writes it`)
      assert.equal(v.title, views[name].title)
      assert.equal(v.fallback, false, 'a reader has no page of screens to fall back to')
      const files = readdirSync(join(out, name)).sort()
      assert.deepEqual(files, ['app.css', 'app.js', 'index.html', 'pdf.legacy.min.mjs', 'pdf.min.mjs', 'pdf.worker.legacy.min.mjs', 'pdf.worker.min.mjs', 'pdfjs'])
      const html = readFileSync(join(out, name, 'index.html'), 'utf8')
      assert.deepEqual([...html.matchAll(/<script\b[^>]*>/g)].map((m) => m[0]), ['<script type="module" src="./app.js">'], 'one module script')
      assert.ok(!/<script[^>]*>\s*[^<\s]/.test(html), 'no inline script')
      assert.ok(!/<style|\sstyle=|\son\w+=/i.test(html), 'no inline style or handler')
      assert.ok(!/(?:src|href)=["']?(?:https?:)?\/\//.test(html), 'nothing from outside')
      assert.ok(!/url\(\s*["']?(?:https?:)?\/\//.test(readFileSync(join(out, name, 'app.css'), 'utf8')), 'the stylesheet loads nothing from outside')
      // pdf.js's own files: the worker, the WASM decoders, the colour profiles, the tables and the base fonts.
      const pdfjs = walk(join(out, name, 'pdfjs'))
      for (const dir of ['wasm', 'iccs', 'cmaps', 'standard_fonts']) assert.ok(pdfjs.some((f) => f.startsWith(dir + '/') || f.startsWith(dir + '\\')), `pdfjs/${dir} has files`)
      assert.ok(pdfjs.some((f) => f.endsWith('.wasm')), 'a WASM decoder')
      assert.ok(PDFJS_FILES.length === 8)
      const app = readFileSync(join(out, name, 'app.js'), 'utf8')
      assert.ok(app.includes('pdf.worker.min.mjs') && app.includes('pdfjs/'), 'the reader looks for them next to itself')
      assert.ok(!/https?:\/\/[a-z0-9.-]+\.[a-z]{2,}\/[^"'`\s]*\.(?:js|mjs|wasm)/i.test(app.replace(/https?:\/\/(?:www\.)?(?:w3\.org|github\.com|mozilla\.org|developer\.mozilla\.org|react\.dev|reactjs\.org)[^"'`\s]*/g, '')), 'no script or decoder is fetched from outside')
    }
  } finally {
    rmSync(out, { recursive: true, force: true })
  }
})

test('the module reads pdf, and takes the book apart for the host: the four routes are the host\'s', () => {
  assert.deepEqual(manifest.extends.readers, [{ formats: ['pdf'], view: 'read', book: true }])
  const ops = new Map(Object.values(api.paths).flatMap((p) => Object.values(p).map((o) => [o.operationId, o])))
  for (const host of ['readerInfo', 'readerPage', 'readerChapter', 'readerSearch']) assert.equal(ops.get(host)?.['x-witty-auth'], 'host', host)
  assert.deepEqual(manifest.extends.scan.extensions, ['.pdf'], 'the program reads titles, authors and covers')
})

test('every route the kit calls is one api.json documents, and every route has its caller', () => {
  const documented = new Map()
  for (const [path, item] of Object.entries(api.paths)) for (const op of Object.values(item)) documented.set(op.operationId, { path, op })
  // The operation ids WittyInk's adaptHost calls (kit/host.ts `OP`); read from the kit when it is installed.
  let used = ['listAnnotations', 'addAnnotation', 'updateAnnotation', 'removeAnnotation', 'getReaderSettings', 'putReaderSettings', 'define', 'saveNotesFile', 'addNotesFile']
  const kit = join(root, 'node_modules/@wittywilla/wittyink/kit/host.ts')
  if (existsSync(kit)) {
    const block = /export const OP = \{([\s\S]*?)\} as const/.exec(readFileSync(kit, 'utf8'))[1]
    assert.deepEqual([...block.matchAll(/(\w+):/g)].map((m) => m[1]).sort(), [...used].sort(), 'the kit calls the ids this module documents')
  }
  // The place is the view's own (web/place.ts), and Markdown is also a download for apps.
  used = [...used, 'getPlace', 'putPlace', 'exportNotes', 'checkBook']
  // An app asks these to move what a person keeps.
  used = [...used, 'exportKept', 'importKept']
  // And these to draw the pages itself (book: true).
  assert.equal(manifest.extends.readers[0].book, true)
  used = [...used, 'readerInfo', 'readerPage', 'readerWords', 'readerChapter', 'readerSearch']
  for (const id of used) assert.ok(documented.has(id), `${id} is not in api.json`)
  for (const id of documented.keys()) assert.ok(used.includes(id), `${id} is in api.json and nothing calls it`)
  const paths = [...documented.values()].map((d) => d.path).sort()
  assert.deepEqual(paths, ['/kept', '/kept', '/reader/define', '/reader/settings', '/reader/settings', '/reader/{item}/annotations', '/reader/{item}/annotations', '/reader/{item}/annotations/{id}', '/reader/{item}/annotations/{id}', '/reader/{item}/chapter', '/reader/{item}/check', '/reader/{item}/info', '/reader/{item}/notes.json', '/reader/{item}/notes.json', '/reader/{item}/notes.md', '/reader/{item}/pages/{n}', '/reader/{item}/pages/{n}/words', '/reader/{item}/place', '/reader/{item}/place', '/reader/{item}/search'])
  // The view is built on the kit's adapter and the SDK's reader host, copies of the SDK's own files.
  const read = text('web/app/read.tsx')
  assert.ok(read.includes('await readerHost(witty)') && read.includes('await adaptHost(witty'))
  assert.ok(manifest.permissions.some((p) => p.capability === 'features.use' && p.features.includes('reader.ink')), 'it uses WittyInk\'s reader.ink')
  assert.deepEqual(manifest.uses, [{ name: 'reader.ink', range: '>=1.0.0 <2.0.0', optional: true }])
  assert.ok(documented.get('getReaderSettings').op.responses['200'].content['application/json'].schema.$ref.endsWith('SettingsAnswer'))
  assert.ok('define' in api.components.schemas.SettingsAnswer.properties, 'the settings answer says whether Define is offered')
})

test('the reader\'s choices of settings.json are the ones the reader reads and writes', () => {
  const props = settings.properties
  assert.deepEqual(Object.keys(props).sort(), ['dictionary', 'pageColour', 'twoPages', 'zoom'])
  for (const [k, p] of Object.entries(props)) assert.equal(p['x-witty-scope'], k === 'dictionary' ? undefined : 'person', k)
  assert.deepEqual(props.zoom.oneOf.map((c) => c.const), ['width', 'page'])
  assert.deepEqual(props.pageColour.oneOf.map((c) => c.const), ['normal', 'sepia', 'dark'])
  assert.deepEqual([props.zoom.default, props.twoPages.default, props.pageColour.default], ['width', false, 'normal'])
  const prefs = text('web/app/prefs.ts')
  assert.ok(prefs.includes("['width', 'page']") && prefs.includes("['normal', 'sepia', 'dark']"), 'prefs.ts reads the same values')
  assert.ok(prefs.includes('twoPages') && prefs.includes('pageColour'))
})

test('a PDF is opened untrusted: no scripts or forms, read in parts, from files of the view\'s own', () => {
  const src = text('web/app/PdfReader.tsx')
  const calls = [...src.matchAll(/pdfjs\.getDocument\(\{([^}]*)\}\)/g)].map((m) => m[1])
  assert.ok(calls.length > 0, 'getDocument is called')
  for (const opts of calls) {
    // What the host passes comes first, so these always win.
    assert.match(opts, /^\s*\.\.\.host\.pdf,/)
    assert.match(opts, /enableXfa: false/)
    assert.match(opts, /disableAutoFetch: true/)
    assert.match(opts, /rangeChunkSize: 1 << 18/)
    for (const o of ['wasmUrl: ASSETS', 'iccUrl: ASSETS', 'cMapUrl: ASSETS', 'standardFontDataUrl: ASSETS']) assert.ok(opts.includes(o), o)
    assert.ok(!/enableScripting\s*:\s*true|isEvalSupported\s*:\s*true/.test(opts))
  }
  const library = text('web/app/library.ts')
  assert.ok(library.includes("'./pdf.worker.min.mjs'") && library.includes("'./pdf.worker.legacy.min.mjs'") && library.includes('new URL(') , 'the workers are the view\'s own')
  assert.match(src, /new URL\('\.\/pdfjs\/', OWN\)/)
  // A locked file is refused before pdf.js is given it, and once more if pdf.js finds a lock.
  const view = text('web/app/read.tsx')
  assert.ok(view.indexOf("call('checkBook'") > 0 && view.indexOf("call('checkBook'") < view.indexOf('await readerHost(witty)'), 'the module is asked first')
  assert.match(src, /info\?\.EncryptFilterName\) throw/)
  assert.ok(!/onPassword|password\s*:/.test(src), 'no password is ever asked for or given')
  // A link leaves the document only by the question of OpenAddress.tsx, and nothing of a PDF's own actions runs.
  assert.ok(!/\.open\(/.test(src) && !/getJSActions|hasJSActions|saveDocument|AnnotationLayer|location\s*=/.test(src))
  assert.equal([...text('web/app/OpenAddress.tsx').matchAll(/host\.open\(/g)].length, 1)
  // The reader never reaches for what a view's frame doesn't have.
  assert.ok(!/sessionStorage|document\.cookie|window\.open\(|indexedDB/.test(src))
  // pdf.js 6.5 dropped isEvalSupported along with the code that compiled fonts with eval;
  // make sure the pdf.js the reader ships has no way to build code from a document.
  if (existsSync(join(root, 'node_modules/pdfjs-dist'))) {
    for (const f of ['build/pdf.min.mjs', 'build/pdf.worker.min.mjs', 'legacy/build/pdf.min.mjs', 'legacy/build/pdf.worker.min.mjs']) {
      const lib = text(`node_modules/pdfjs-dist/${f}`)
      assert.doesNotMatch(lib, /\bnew Function\s*\(|[^.\w$]eval\s*\(/, `${f} can compile code`)
    }
    assert.equal(json('node_modules/pdfjs-dist/package.json').version, '6.5.438', 'pdf.js is the pinned one')
  }
  assert.equal(json('package.json').dependencies['pdfjs-dist'], '6.5.438', 'pinned, not a range')
})

test('the look is built on the view tokens: every variable the styles use has a value', () => {
  const css = [text('web/app/view.css'), text('web/app/pdf.css'), text('web/failed.css')]
  const ink = 'node_modules/@wittywilla/wittyink'
  if (existsSync(join(root, ink))) for (const f of ['reader.css', 'kit.css']) css.push(text(`${ink}/kit/${f}`))
  const all = css.join('\n')
  const defined = new Set([...all.matchAll(/(--[a-z0-9-]+)\s*:/g)].map((m) => m[1]))
  const used = new Set([...all.matchAll(/var\((--[a-z0-9-]+)/g)].map((m) => m[1]))
  // Given by the components: a note's or an ink's own colour, and how deep a row of the contents is.
  for (const name of ['--dot', '--depth']) defined.add(name)
  for (const name of used) assert.ok(defined.has(name), `${name} is used and never given a value`)
  // The tokens the bridge sets are the base of the rest: no sheet has a colour of its own, but for the paper a page is on.
  const view = text('web/app/view.css')
  for (const token of ['--surface', '--surface-raised', '--text', '--text-muted', '--accent', '--on-accent', '--border', '--field', '--danger', '--focus']) assert.ok(view.includes(token), token)
  for (const [i, sheet] of css.entries()) {
    if (i === 0) continue
    const own = sheet.replace(/\/\*[\s\S]*?\*\//g, '').replace(/--paper: #[0-9a-f]+/g, '')
    assert.deepEqual(own.match(/#[0-9a-f]{3,8}\b|\b(?:rgba?|hsla?)\(/gi) ?? [], [], `sheet ${i} has colours of its own`)
  }
})

test('nothing of 0.9 is left, and the settings page is the host\'s', () => {
  for (const gone of ['module.json', 'integration.json', 'sdui.json', 'register.ts', 'index.ts', 'PdfReader.tsx', 'pdfKeys.ts', 'pdf.css', 'sdui', 'crates/wittypdf/src/store.rs']) assert.ok(!existsSync(join(root, gone)), `${gone} is 0.9's`)
  assert.deepEqual(manifest.ui.documents, ['screens.json'])
  const files = readdirSync(root, { recursive: true }).filter((f) => !/node_modules|target|\.git[\\/]|web[\\/]dist/.test(f))
  assert.deepEqual(files.filter((f) => f.endsWith('.go')), [], 'no Go')
})

test('the version is one: witty.json, package.json and Cargo.toml', () => {
  const cargo = /\[workspace\.package\][\s\S]*?\nversion = "([^"]+)"/.exec(text('Cargo.toml'))[1]
  assert.equal(json('package.json').version, manifest.version)
  assert.equal(cargo, manifest.version)
})

test('the permissions say why, and ask for no more than the routes use', () => {
  const caps = manifest.permissions.map((p) => p.capability)
  assert.deepEqual(caps, ['data', 'features.provide', 'features.use', 'history.read', 'history.write', 'library.read', 'library.write', 'media.read', 'programs', 'network'])
  for (const p of manifest.permissions) assert.ok(p.why.length > 20, p.capability)
  assert.deepEqual(manifest.permissions.at(-1).hosts, ['api.dictionaryapi.dev'])
  assert.deepEqual(manifest.permissions.at(-2).programs, ['main'], 'no program but its own')
})

test('every setting reads as plain words and every choice has a name', () => {
  for (const [key, p] of Object.entries(json('settings.json').properties)) {
    assert.equal(p.enum, undefined, `${key}: choices are oneOf, each with a title`)
    for (const c of p.oneOf ?? []) assert.ok(c.title?.trim(), `${key}: ${c.const} has a title`)
    assert.doesNotMatch(p.description ?? '', /choices:|\(Group|Key[A-Z]/, key)
  }
})
