// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors
// Builds the reader view of WittyPDF (views.read in witty.json) into the folder its `root` names:
// web/dist/read/ with an index.html, one script and one stylesheet, and pdf.js's own files next to them:
// the library's two builds with their workers, and the decoders and tables it fetches when a page needs them (pdfjs/wasm,
// pdfjs/iccs, pdfjs/cmaps, pdfjs/standard_fonts). A view runs under strict content rules, so the page has no
// inline script or style and loads nothing from outside.
//
//   npm run build
import { cpSync, existsSync, mkdirSync, rmSync, writeFileSync } from 'node:fs'
import { join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'
import { build } from 'esbuild'

const root = resolve(fileURLToPath(new URL('..', import.meta.url)))

export const views = {
  read: { title: 'PDF reader', entry: 'web/app/read.tsx' },
}

/** What of pdfjs-dist goes into the view as it is: [from, to] in the package and in `pdfjs/`. */
export const PDFJS_FILES = [
  // The library's two builds, each with its worker: the view loads the one the browser can run (web/app/library.ts).
  ['build/pdf.min.mjs', '../pdf.min.mjs'],
  ['build/pdf.worker.min.mjs', '../pdf.worker.min.mjs'],
  ['legacy/build/pdf.min.mjs', '../pdf.legacy.min.mjs'],
  ['legacy/build/pdf.worker.min.mjs', '../pdf.worker.legacy.min.mjs'],
  ['wasm', 'wasm'],
  ['iccs', 'iccs'],
  ['cmaps', 'cmaps'],
  ['standard_fonts', 'standard_fonts'],
]

const page = (title) => `<!doctype html>
<html lang="en" data-mode="dark">
  <head>
    <meta charset="utf-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover" />
    <title>${title}</title>
    <link rel="icon" href="data:," />
    <link rel="stylesheet" href="./app.css" />
    <script type="module" src="./app.js"></script>
  </head>
  <body>
    <div id="root"></div>
  </body>
</html>
`

/** Builds every view into `<out>/<view>/`. */
export async function buildViews(out = join(root, 'web/dist')) {
  rmSync(out, { recursive: true, force: true })
  for (const [name, v] of Object.entries(views)) {
    const dir = join(out, name)
    mkdirSync(dir, { recursive: true })
    await build({
      entryPoints: { app: join(root, v.entry) },
      outdir: dir,
      bundle: true,
      format: 'esm',
      platform: 'browser',
      // Older TVs' web views read this far; what they lack of the library comes with its legacy build.
      target: ['es2020'],
      jsx: 'automatic',
      minify: true,
      sourcemap: false,
      legalComments: 'none',
      define: { 'process.env.NODE_ENV': '"production"' },
      // pdf.js reaches for these only when it runs in Node; a browser never gets there.
      external: ['node:*', 'fs', 'path', 'url', 'http', 'https', 'canvas', '@napi-rs/canvas'],
      logLevel: 'warning',
    })
    writeFileSync(join(dir, 'index.html'), page(v.title))
    const pdfjs = join(root, 'node_modules/pdfjs-dist')
    mkdirSync(join(dir, 'pdfjs'), { recursive: true })
    for (const [from, to] of PDFJS_FILES) {
      const src = join(pdfjs, from)
      if (!existsSync(src)) throw new Error(`pdfjs-dist has no ${from}: the view needs it`)
      cpSync(src, join(dir, 'pdfjs', to), { recursive: true })
    }
  }
  return out
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  await buildViews()
  console.log('Built web/dist/read')
}
