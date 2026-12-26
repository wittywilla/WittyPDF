# Changelog

What changed in WittyPDF, newest first. What changed before it had a repository of its own is in the
[WittyMediaServer changelog](https://github.com/wittywilla/WittyMediaServer/blob/master/CHANGELOG.md).

## 0.6.0-alpha

### What's new

- **Setting up is in one place**: libraries are added and scanned in the server's Settings, Libraries, and the extra PDF reader page is gone. With no library, PDFs says what it is for and how to start. The pages of a series, an author and a genre show their name again.
- **Selecting, highlighting and searching mark the words themselves.** The invisible text lay smaller than the printed text, so marks landed beside it; now they cover it, on turned pages too, and a search marks only what was found.
- **The reader follows the look**: no colors of its own flash before the app's arrive, and buttons have the look's corner.
- Pages can be drawn on the server again, for covers and for apps: the module asks to start its own drawing program. The update asks an administrator to allow it.
- A PDF that never finishes opening says so, with a way back, instead of waiting for ever.
- **Settings read as plain words:** every choice has a name, and explanations are full sentences.
- A plain first page gives way to the first of the next few with a drawing.
- PDFs already in the library get their covers when the module is updated.
- **The whole first page is the cover**, whatever its shape: portrait, landscape or square. A picture lying beside the file stays the cover.
- **Covers come after a later scan too:** each book left without one is offered one when a scan of its library finishes.
- **A cover that can't be made is said in the server's log**, once for each file, with the reason.
- **With no books library the shelf says so**, and an administrator has a button to add one.
- **Made for WittyMediaServer 0.10.** Module API 7. The reader is a view of the module (`views.read`), and a small Rust program keeps each person's notes, highlights, handwriting, display choices and word lookups. The host serves the PDF itself.

- **The reader opens in the web views of older TVs too:** where a browser lacks what the newest build of the PDF library needs, its older build is loaded.
- **Contents and Page thumbnails are two different buttons:** the first opens the document's own table of contents, the second shows every page small beside it.
- **A shelf of PDFs:** Continue reading, next in a series, new, and tabs for every PDF, series, authors and genres, with search. Mark as read and back.
- **Titles, authors, pages and covers** are read from the files when a library is scanned.
- **Save and bring back your notes:** as Markdown, or as a file that this and the other readers take back. Nothing is added twice.
- **A highlighter stroke over text marks the text** (switch it off in the pen's choices). Previous and next page are in the handwriting bar.
- **A PDF that can't be opened** gets a page that says why, with Try again. A damaged page says so and leaves the others readable.
- **Your notes in PDFs show in WittyInk's page of all your notes.**
- An administrator can switch the online dictionary off.
- **Links in a PDF work:** to a page or a named place in the file, with Back to where the link was, and to the web. A web link shows its whole address and asks before it opens; only http and https do. Nothing else a PDF asks for ever runs: no scripts, programs, files or forms. Links are reached by mouse, touch, keyboard and a remote, and a screen reader reads them as links.
- **A remote's Next, Previous and Stop** turn the pages, in the direction the document is read, and keep the place.
- **Apps can draw the pages themselves** (`book: true`): the contents and page sizes, a page as a picture of the width they ask for, its words in reading order with where each is (`readerWords`, at most 20,000 a page), and a search. Only one page of the file is held at a time, so a scan of hundreds of megabytes opens in the same memory as a letter, and it gets a cover too.
- **Everything you keep moves in one file** (`/kept`): notes, handwriting, bookmarks and places, for the books you may open.

### Changed

- Your place is kept by the module too, so the shelf shows it wherever it runs.
- Notes and places are refused for a book you may not open, on every route, not only when they are added.
- The three display choices (zoom, two pages, page color) live in one place, the person's settings; the settings page and the reader agree. A zoom in percent is kept per document by the module.
- Search stays in the reader. Read aloud shows only when the device has a voice.
- Long words of a note are cut to the limits of the file of notes (a quote 4,000 characters, a note 10,000) instead of refused.
- Notes are exported through the app's save, not a download link.

- Copy and Cite go through the app's clipboard, and links open outside the app.
- A PDF that can't be read says why.
- A protected PDF is refused before anything of it is read, also one that other programs open without asking for its password.
- A damaged PDF is mended within a set amount of work and time, or given up. Pages for covers and apps are drawn by a second run of the program that holds one page and nothing else, and is ended when that page takes too long; other pages and books go on.
- The shelf and the reader go by the newer of the place kept here and the place the app keeps, so reading on in another app isn't lost.
- The reader takes all its colors, sizes and spaces from the app's own, with touch targets of 44 pixels, less motion when asked, right-to-left languages and text at 200%.

## 0.5.0

### What's new

- **Made for WittyMediaServer 0.9.** Module API 6, built with WittyModule 0.6.0, for servers 0.9.0-alpha to 0.9.x. Servers 0.8.x keep the 0.4.x line.

### Changed and fixed

- **An open panel keeps its keys** (#24): with the contents, search, notes, a definition or a selection's menu open, the arrows, space and page keys no longer move the pages behind it, so a TV remote can move through the panel.
- **A TV remote's Channel up and down turn pages** (#24).

### Developer notes

- `pdfKeys.ts` says which key moves the pages, and none while a panel is open; tested in `pdfKeys.test.mjs`, now part of `npm test` (with `--experimental-strip-types` for Node 22).

## 0.4.5

- **Fixed:** apps that check WittyPDF's types (WittyReader) build again with pdf.js 6.5.438. The reader no longer passes pdf.js an option it dropped; fonts still never run as code.

## 0.4.4

- **Updated dependencies:** actions/setup-go from 7.0.0 to 7.1.0; vite from 8.3.5 to 8.3.8; pdfjs-dist from 6.4.299 to 6.5.438.

## 0.4.3

- **Back on any TV remote closes the document** (or the open panel first). Some remotes' Back button did nothing in the reader. Back no longer also leaves the page before it, as it could with some remotes.
- **Long documents use less memory.** Pages you've scrolled past give back what the reader kept to draw them.
- **On a television,** the display settings explain the remote's arrows and Back instead of Ctrl, + and − and Page Up.
- **Fixed:** closing the page list while its small pictures were still on their way could leave errors behind in the browser.
- **Safer documents:** PDFs open without the reader compiling code for their fonts.

## Developer notes for 0.4.3

- Back keys (`preventDefault`, so the browser does not go back as well): `Escape`, `GoBack`, `BrowserBack`, `Back` and `XF86Back`.
- A page that was drawn and goes off screen calls `PDFPageProxy.cleanup()` (only those: asking for undrawn pages would fetch them).
- `Thumb` ignores a page that arrives after it unmounted and catches a `getPage` rejected by a destroyed document.

## 0.4.2

- The README's pictures are retaken from WittyMediaServer 0.8.0-alpha.

## 0.4.1

- The first release on module API 5. The tag v0.4.0 was made before these build changes and was never published.

- Built on WittyModule 0.5.4 and module API 5: its workflows and SDUI kit are WittyModule 0.5.4's.
- **WittyPDF 0.4.0: module API 5.** `integration.json` claims the `pdf` format with the readers hook (`web.readers`), and the bundle exports `register(host)`, which hands the app the reader for it (`{ readers: { pdf: … } }`). The app finds a reader by what the modules in use claim, loading WittyInk first; it no longer keeps a map of formats to readers of its own. The default export stays, for apps that embed the reader (WittyReader).
- Built with WittyModule's one builder (`kit/web/build-bundle.mjs`, Vite 8); this repository's own copy of the builder is gone. `npm test` checks that `register` hands over exactly the formats `integration.json` claims.
- **Settings in every app's Settings, under Modules** (`sdui.json`, each profile's own): fit width or page, two pages across, and page colour. A PDF opens with them on every device, and changes made while reading are saved to them. The reading surface itself stays in the reader.
- A PDF that can't be opened, or is password-protected, is now reported to the host's log (`host.report`), with no addresses' query strings in it.
- **Module API 4**, for WittyMediaServer 0.8.0-alpha and later: the module carries its own server-driven UI in `sdui.json`, which `wittymodule pack` puts in every archive.
- Carries `sdui.json` with its theme scope, so an administrator can give the PDF reader colours of its own. Its pages come with WittyInk, which every reader shares.
- **WittyPDF 0.3.0:** Fits WittyMediaServer 0.8.x.

- A PDF with a password says so in plain words, instead of showing the error from inside the PDF reader. It doesn't ask for the password: nothing here opens protected files.
- Module API 3 and WittyMediaServer 0.6.0-alpha: this is how a server gets it now, with no copy compiled in.
- Uses pdf.js 6.4.299. It has no eval option to turn off any more, and fetches its image decoders from the folder the host names (`pdf.wasmUrl`, `pdf.iccUrl`).
- WittyPDF is now a project of its own, developed and released from this repository.
