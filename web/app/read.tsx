// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors
// The reader view (views.read in witty.json): opens the PDF the host gives it, with pdf.js, and keeps
// what the person writes in it with the module's own routes.
import { createRoot } from 'react-dom/client'
import { HostContext } from '@wittywilla/wittyink'
import { connect } from '../witty.js'
import { readerHost } from '../witty-reader.js'
import PdfReader from './PdfReader'
import { clipboardFor, installClipboard } from './clipboard'
import { installLocalStore, localStore } from './localStore'
import '@wittywilla/wittyink/kit.css'
import './view.css'

const root = document.getElementById('root')!

function Failure({ text }: { text: string }) {
  return <div className="reader center"><div className="error" role="alert">{text}</div></div>
}

async function start() {
  const witty = await connect()
  const host = await readerHost(witty)
  // Where the kit keeps the pen and the colour meanings, and how it copies: the person's settings, and the app.
  installLocalStore(
    localStore(
      () => host.settings.get('wittypdf').local as Record<string, unknown> | undefined,
      (local) => host.settings.save('wittypdf', { local }),
    ),
  )
  installClipboard(clipboardFor(host.copy))
  // The app's Back closes a panel first, then the book.
  witty.on('back', () => { window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' })); return true })
  createRoot(root).render(<HostContext.Provider value={host}><PdfReader /></HostContext.Provider>)
}

start().catch((e) => {
  createRoot(root).render(<Failure text={e instanceof Error && e.message ? e.message : 'This PDF can’t be opened.'} />)
})
