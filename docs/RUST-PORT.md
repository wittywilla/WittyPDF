# The Rust port

WittyPDF 0.5 was a TypeScript web bundle on module API 6 (React on WittyInk around pdf.js, with an `sdui.json` settings entry and no program of its own). It is now a module on module API 7 (`witty.json`, `api.json`, `settings.json`): a reader view and a small Rust program for the person routes. This file says what became what, which tests prove which behaviour, and what is still missing from the SDK or the host. The rows are in `docs/plans/parity/wittypdf.md`.

## What it is now

- **No `book: true`.** The host serves the PDF (`witty.reader.file()`, with range requests) and reads its title and page count itself. `extends.readers` is `[{ formats: ["pdf"], view: "read" }]`, so `api.json` has none of the book routes.
- **`crates/wittypdf`**, on demand, `idleStop` 2m. It serves only the person routes: annotations, the reader settings, and define.
- **`views.read`** (`root: web/dist/read`, `fallback: false`): `web/app/read.tsx` renders `PdfReader.tsx` on the reader kit `web/witty-reader.js`. pdf.js 6.5.438 (the modern build) with its worker, WASM decoders, colour profiles, character maps and base fonts as the view's own files (`pdf.worker.min.mjs` and `pdfjs/` next to `app.js`; `scripts/build.mjs`). Scripts and forms stay off (`enableXfa: false`, no scripting). Search stays in the view (pdf.js, 300 matches at most). WittyInk is bundled from `github:wittywilla/WittyInk#v0.5.0`.
- **`settings.json`**: zoom, two pages across, page colour, all `x-witty-scope: person`.
- **No `screens.json`.** 0.9 had one SDUI entry, the settings page "PDFs", and the host now draws it from `settings.json` (group "View", with the footer "Your choices in a PDF change these too").

## One store for the three choices

The settings page and the reader agree because they read and write one store: **the host's person settings** (`settings.json`). The reader view reads and writes everything through one module route, `GET`/`PUT /reader/settings` (the kit's `adaptHost`; it names the routes). The module merges three places:

| What | Kept in |
|---|---|
| `zoom` (`width` or `page`), `twoPages`, `pageColour` | the host's person settings (`get_settings().person` / `put_my_settings`), so the settings page shows them |
| a zoom in percent, per document (`books`, at most 60), and `penSeen` | the module (a percent is not a choice the page offers, so it is never sent to the host) |
| handwriting (pressure, only a pen draws, a pen writes at once, snap) and what each colour means (the eight `INK_SETTING_KEYS`) | WittyInk's `reader.ink` shared feature (`witty_ink::fetch` / `store`), the same in every reader; optional: without WittyInk the reader has the kit's defaults and these are dropped |

The kit's pen tool and colour names stay on the device through `witty.storage` (`host.local`). `wms.pdfreader`, `wms.ink.pen` and the other `localStorage` entries of 0.9 are gone: a view has no `localStorage`. Each `PUT` is at most 16 KB and what is kept is at most 16 KB; a `null` removes a key. The answer of `GET` says `define: true` (this module has a dictionary), so the reader offers Define.

## Names: 0.9 to 0.10

| 0.9 | 0.10 |
|---|---|
| `module.json`, `integration.json` | `witty.json` |
| `sdui.json` (settings entry, theme scope) | `settings.json` (the theme scope is gone: the view is built on the shared view tokens, `web/app/view.css`) |
| `register.ts`, `index.ts` (the standalone export, `ReaderHost.pdf`) | `web/app/read.tsx` (`adaptHost(witty, await readerHost(witty))`, the kit's adapter on the SDK's `web/reader.js`); no embedding |
| `kit/web`, the Go kit workflows, `scripts/test-web.mjs` (old) | `scripts/build.mjs`, `scripts/test-web.mjs`, the Photos workflows (`.github/workflows`) |
| `PdfReader.tsx` (`loadPrefs`, `savePrefs`, `toSettings`, `PREFS_KEY`, `DEF`) | `web/app/prefs.ts` (`loadPrefs`, `toSettings`, `bookZoom`, `withBookZoom`) |
| `exportNotes` of the kit (a download link) | the kit's `exportNotes(host, ...)`, which saves with `witty.save` |
| `host.annotations`, `host.define`, `host.settings` of the app | module routes `listAnnotations`, `addAnnotation`, `updateAnnotation`, `removeAnnotation`, `getReaderSettings`, `putReaderSettings`, `define` (`routes.rs`) |
| `tv-mode` class | `host.device === 'tv'` |
| the app's annotations table (`/api/items/{id}/annotations`, `/api/annotations/{aid}`) | `store.rs` `Db` (rusqlite, `wittypdf.db`) |
| the app's dictionary (`/api/dictionary`) | `define.rs` (`api.dictionaryapi.dev` through the egress proxy; kept 30 days, 2000 words at most) |
| the app's cleanup of a deleted person's notes | `state.rs` `heard` on `user.deleted` |

Rust: `model.rs` (limits, `Fail`, `Ann`, `Input`), `store.rs`, `state.rs`, `host.rs` (the Host API as a trait, for tests), `define.rs`, `routes.rs` (`do_*` functions the router calls, and `ROUTES`), `main.rs`.

## Limits

20000 annotations for one person in one book, 200000 for one person; one annotation's `data` (ink) 256 KB; a quote 8000 bytes, prefix and suffix 1000, a note 16000, a colour 64; a page (`chapter`) 0 to 1,000,000; a request body 320 KB; settings 16 KB. A book that is not the person's to open, and an annotation that is another person's or another book's, answer 404.

## Tests

| What | Where |
|---|---|
| every route has its entry in `api.json` and the reverse | `tests::integration_routes` |
| `witty.json` matches the program (permissions, events, process, the view) | `tests::manifest_matches_the_program` |
| the three person keys are the settings page's | `tests::person_keys_are_the_settings_of_the_page` |
| nobody signed in, each person's own annotations, other people's ids answer 404, books one may not open | `tests::who_is_asking`, `each_person_has_their_own`, `books_that_are_not_theirs_to_open` |
| round trips, sizes, the caps, a full book, a restart | `tests::annotations_round_trip`, `sizes_and_limits`, `caps_are_the_documented_numbers_and_hold`, `a_full_book_says_so`, `notes_survive_a_restart` |
| the one store for the page and the reader, and what does not fit | `tests::settings_are_one_store_for_the_page_and_the_reader`, `settings_refuse_what_does_not_fit` |
| define: cache, a down dictionary (502, not kept), cut to size, a month and 2000 words | `tests::definitions`, `definitions_ask_for_a_word`, `a_dictionary_that_is_down_is_a_502_and_is_not_kept`, `what_the_dictionary_says_is_cut_to_size`, `the_dictionary_remembers_a_month_and_a_couple_of_thousand_words` |
| a deleted person is forgotten; uninstall and quiet; refusals are problems | `tests::user_deleted_forgets_a_person`, `uninstall_and_quiet`, `refusals_are_problems` |
| the reader's keys | `web/app/pdfKeys.test.mjs` (ported) |
| display choices, voices | `web/app/{prefs,speech}.test.mjs` |
| the kit\'s adapter (operation ids, settings, define, copy, save) and the SDK\'s reader host | WittyInk `tests/adapter.test.mjs`, WittyModule `sdk/ts/reader.test.mjs`; here `scripts/test-web.mjs` checks the ids against `api.json` |
| WittyInk shared settings: read, split off, sent on, refused, and absent | `tests::study_tools_are_wittyinks`, `without_wittyink_the_reader_still_works` |
| the build, the page, the manifest, the routes the view calls, untrusted PDFs, the view tokens | `scripts/test-web.mjs` |
| the view in headless Chrome against a made-up host and a made-up PDF (pages drawn, text, search, bookmark, display choices saved, close; no blocked request, no error, muted) | `scripts/browser.mjs`, `scripts/browser-host.mjs` |

`witty test` runs the real process and checks every route against `api.json`.

## Beyond 0.9 (branch improve/pdf)

- Search words stay marked on every drawn page, the hit being looked at more strongly; a bar steps Next and Previous (buttons, Enter and Shift+Enter in the box, F3 and Shift+F3).
- A thumbnail strip beside the pages (toggle in the bar), the current page marked and kept in view.
- Zoom that follows the wheel (Ctrl) and two fingers: the pages scale live around the pointer and the zoom is set once, to any value from 25% to 500%, keeping the point under the pointer.
- The outline nests and collapses, and marks the part the reader is in.
- Arrow keys, Home and End move between entries of the outline, the strip, the thumbnails and the hits (a remote has nothing else).
- Search, the page box and the zoom use no forms (a view's frame has no `allow-forms`).

## SDK and host gaps

- **The view's own files in `connect-src` and `worker-src`.** A reader view's `connect-src` is the socket prefix and `http://<host>/api/reader/`; its `worker-src` is `blob:`. pdf.js fetches its WASM decoders, colour profiles, character maps and fonts, and starts its worker, from the view's own files. The browser check gives the view those two (as the coming SDK revision will); until the SDK does, a real host may block them (a page that needs a decoder would not draw). Nothing in the module works around it.
- **`witty.copy` and `witty.open`** are not in the bridge yet. The kit's `host.copy` and `host.open` answer `false` until they are, so **Cite**, **Copy** and "More on Wiktionary" do nothing visible yet (`TODO` in the kit; no change here when the SDK adds them).
- A frame with `sandbox="allow-scripts"` has no `allow-forms`: the search box and the page box use the Enter key, not a form.
- **WittyInk** is pinned by commit (`0326785`, no tag yet): `package.json` for the kit, `Cargo.toml` for `witty-ink`.

## Memory and CPU

`witty test` at SDK `ac2013e` on the PC (Linux): main process 3.5 MB idle, 5.4 MB at most, of 8 MB (opt-level 3); 80 ms of CPU to start; 0.00% of a core idle. `main` is on demand and stops after two idle minutes. The process opens its database when the first route needs it.
