// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors
// The reader view (views.read in witty.json): opens the PDF the host gives it, with pdf.js, and keeps
// what the person writes in it with the module's own routes (WittyInk's adaptHost names them). A PDF that
// can't be opened gets a page that says why, with a way to try again.
import { createRoot } from 'react-dom/client'
import { adaptHost, HostContext } from '@wittywilla/wittyink'
import { connect } from '../witty.js'
import { Failed, type Words } from '../failed'
import { keepPlace } from '../place'
import { readerHost } from '../witty-reader.js'
import PdfReader, { type Problem } from './PdfReader'
import { loadLibrary } from './library'
import { listen } from './remote'
import '@wittywilla/wittyink/kit.css'
import './view.css'

const root = createRoot(document.getElementById('root')!)

/** Why the PDF isn't open, in words: what happened, and what to do. */
function why(f: Problem): Words {
  if (f.code === 'WM4015' || f.code === 'WM4019') return { title: 'No reader for this format', body: 'WittyPDF reads PDF files. Another reader module may open this one.' }
  if (f.code === 'password' || f.code === 'PDF423') return { title: 'This PDF is protected by a password', body: 'Protected files can’t be opened here, also those that other programs open without asking for the password. Open it in another program, or use a copy without protection.' }
  const more = [f.message, f.fix].filter(Boolean).map((s) => s!.trim().replace(/[^.!?]$/, '$&.')).join(' ')
  if (f.code === 'locked' || f.code === 'unreadable') return { title: 'This PDF can’t be opened', body: more || 'The file may be damaged.' }
  if (f.code === 'stalled') return { title: 'This PDF is taking too long to open', body: 'Its pages never arrived. Check the connection, then try again.' }
  if (f.status === 404) return { title: 'This PDF isn’t here', body: 'It was moved or removed, or you may not open it.' }
  return { title: 'This PDF can’t be opened right now', body: more || 'Something went wrong. Try again in a moment.' }
}

let witty: Awaited<ReturnType<typeof connect>> | undefined

function fail(problem: Problem) {
  const w = witty
  // A format without a reader stays without one: there is nothing to try again.
  const never = problem.code === 'WM4015' || problem.code === 'WM4019'
  const again = () => { root.render(<div className="spinner" role="status" aria-label="Opening the PDF" />); void open() }
  root.render(<Failed {...why(problem)} retry={never ? undefined : again} close={w && (() => void w.close())} />)
}

/** What the page is told of the app: its language and the way it is written, and whether this is a TV. */
function page(hello?: { locale?: string; device?: string }) {
  const html = document.documentElement
  try {
    const locale = new Intl.Locale(hello?.locale || 'en') as Intl.Locale & { getTextInfo?(): { direction?: string }; textInfo?: { direction?: string } }
    html.dir = (locale.getTextInfo?.() ?? locale.textInfo)?.direction ?? (/^(ar|dv|fa|he|ku|ps|sd|ug|ur|yi)$/.test(locale.language) ? 'rtl' : 'ltr')
  } catch { html.dir = 'ltr' }
  html.classList.toggle('tv-mode', hello?.device === 'tv')
}

/** Opens the PDF, or says why it can't be and lets the person try again. */
async function open() {
  try {
    if (!witty) {
      witty = await connect()
      listen(witty as never)
      page(witty.hello)
      // The app's Back closes a panel first, goes back from a link next, then closes the book.
      witty.on('back', () => { window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' })); return true })
    }
    const { call } = witty
    // A locked file is refused here, before anything of it is drawn. When this can't be asked, nothing is opened.
    await call('checkBook', { path: { item: String(witty.params?.item ?? '') } })
    const base = await keepPlace((op, args) => call(op, args), String(witty.params?.item ?? ''), await readerHost(witty))
    const host = Object.assign(await adaptHost(witty as never, base as never), { device: witty.hello?.device })
    if (base.failure) return fail(base.failure)
    await loadLibrary(import.meta.url)
    document.title = host.book.title
    // A key of its own each time, so trying again opens the document again.
    root.render(<HostContext.Provider value={host}><PdfReader key={Date.now()} fail={fail} /></HostContext.Provider>)
  } catch (e) {
    fail((e as { problem?: Problem }).problem ?? { message: (e as Error)?.message })
  }
}
void open()
