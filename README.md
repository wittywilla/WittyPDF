# WittyPDF

A PDF reader for papers, textbooks and scans, and a shelf for them. It is a module of [WittyMediaServer](https://github.com/wittywilla/WittyMediaServer), built on [WittyInk](https://github.com/wittywilla/WittyInk) for highlights, notes and handwriting. PDFs with a password aren't opened, and scripts in a PDF never run.

The Rust version (0.10, module API 7) is in the making on the `testing` branch. It is built but not tested yet, so expect rough edges.

| Where | What |
|---|---|
| `web/` | The reader view, on pdf.js |
| `crates/witty-pdf` | Reading, contents, search, covers, the shelf and the store of notes as a plain library, with no server in it |
| `crates/wittypdf` | The module: a thin layer over that library |
| [docs/RUST-PORT.md](docs/RUST-PORT.md) | How it is put together, and its limits |

## Licence

GNU Affero General Public License v3.0 (or later): see [LICENSE](LICENSE) and [NOTICE](NOTICE). If you redistribute it or build on it, please keep the NOTICE attribution.

It uses pdf.js (`pdfjs-dist`), Copyright Mozilla Foundation, under Apache-2.0. The text-layer styles in `pdf.css` are adapted from pdf.js.

## Legal

WittyPDF is an independent open-source project. It isn't associated with, sponsored by or endorsed
by any publisher, rights holder, service or other media software project. No documents come with it,
and it doesn't check the ones you open: you're responsible for having the rights to them. Any
third-party names here only describe what it works with, and belong to their owners. It's provided
“as is”, with no warranty; see [LICENSE](LICENSE). Local law applies to how you use it. This isn't
legal advice.
