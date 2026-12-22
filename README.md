# WittyPDF

A PDF reader for papers, textbooks and scans. You need it to read PDFs in WittyMediaServer.

It's a module of [WittyMediaServer](https://github.com/wittywilla/WittyMediaServer) ([wittymediaserver.com](https://wittymediaserver.com)), on module API 7, built on [WittyInk](https://github.com/wittywilla/WittyInk). The same reader also runs in the [WittyReader](https://github.com/wittywilla/WittyReader) app.

<!-- pictures -->

![A PDF open in the reader](docs/images/reader-pdf.webp)

<sub>Earth as Art, NASA, public domain.</sub>

<!-- /pictures -->

## What it does

- **Continuous pages:** one or two across, fit width, fit page, or 50 to 400 percent.
- **Night reading:** dark or sepia pages.
- **Getting around:** the document's own contents, page thumbnails, and search across the whole document, with results arriving while a long file is searched.
- **Exact resume:** the page and how far down it.
- **Study tools from WittyInk:** highlights and notes, citations with page numbers, a pen with pressure, and reading aloud.
- **Light on small machines:** pdf.js loads only when a PDF is opened, only nearby pages are drawn, and large files stream in parts.
- **Safe with any PDF:** PDF scripts never run, and XFA forms are off.

pdf.js and its worker, which do the actual reading, stay with the app so they aren't carried twice. No documents come with it.

How to use it is in **Help** inside WittyMediaServer: see Books, PDFs and comics.

## How to get it

An admin adds it from the module store inside WittyMediaServer: **Settings, Module store**, then **Browse**, then **Install** beside WittyPDF. It is for servers 0.10.0-alpha and later (module API 7).

## What it needs

- [pdf.js](https://mozilla.github.io/pdf.js/), from `pdfjs-dist`, which draws the pages. Its worker, decoders, colour profiles and font files are the reader view's own files.
- [WittyInk](https://github.com/wittywilla/WittyInk), the reading kit, bundled into the view.
- A small program of its own (Rust, on demand, stops after two idle minutes) that keeps each person's notes, highlights, handwriting, display choices and word lookups.

## How it works

The host opens the PDF and serves it with range requests; the view reads it with pdf.js and asks the program for the person's notes. `witty.json` claims the `pdf` format for the reader (`extends.readers`) and does not take books apart. The settings page (**Settings, PDFs**: fit width or page, two pages across, page colour) is drawn by the host from `settings.json`; the reader's Display panel changes the same three choices. See [docs/RUST-PORT.md](docs/RUST-PORT.md) for what became what.

## Building and testing

Rust 1.95 or later and Node.js 22 or later.

```bash
cargo test --workspace
npm install
npm run build
npm test
witty check --strict
witty test
```

`npm run build` makes `web/dist/read/` with esbuild. `npm test` builds it and checks it without a browser. `node scripts/browser.mjs` opens the view in headless Chrome (no sound) against a made-up host with a tiny made-up PDF.

## Licence

GNU Affero General Public License v3.0 (or later): see [LICENSE](LICENSE) and [NOTICE](NOTICE). If you redistribute it or build on it, please keep the NOTICE attribution.

It uses pdf.js (`pdfjs-dist`), Copyright Mozilla Foundation, under Apache-2.0. The text-layer styles in `pdf.css` are adapted from pdf.js.

WittyPDF is part of the WittyMediaServer project: [server repository](https://github.com/wittywilla/WittyMediaServer), [wittymediaserver.com](https://wittymediaserver.com).



<!-- witty -->
## Releases

A `v<version>` tag that matches `witty.json` builds the packages, signs them and publishes a release
(`.github/workflows/release.yml`). The *withdraw* workflow on the *Actions* tab takes a version back.
<!-- /witty -->

## Legal

WittyPDF is an independent open-source project. It isn't associated with, sponsored by or endorsed
by any publisher, rights holder, service or other media software project. No documents come with it,
and it doesn't check the ones you open: you're responsible for having the rights to them. Any
third-party names here only describe what it works with, and belong to their owners. It's provided
“as is”, with no warranty; see [LICENSE](LICENSE). Local law applies to how you use it. This isn't
legal advice.
