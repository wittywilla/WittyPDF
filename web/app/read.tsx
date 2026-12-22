// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors
// The reader view (views.read in witty.json): opens the PDF the host gives it, with pdf.js, and keeps
// what the person writes in it with the module's own routes (WittyInk's adaptHost names them).
import { createRoot } from 'react-dom/client'
import { adaptHost, HostContext } from '@wittywilla/wittyink'
import { connect } from '../witty.js'
import { readerHost } from '../witty-reader.js'
import PdfReader from './PdfReader'
import '@wittywilla/wittyink/kit.css'
import './view.css'

const root = document.getElementById('root')!

function Failure({ text }: { text: string }) {
  return <div className="reader center"><div className="error" role="alert">{text}</div></div>
}

async function start() {
  const witty = await connect()
  const base = await readerHost(witty)
  if (base.failure) throw new Error([base.failure.message, base.failure.fix].filter(Boolean).join(' '))
  const host = Object.assign(await adaptHost(witty, base), { device: witty.hello?.device })
  // The app's Back closes a panel first, then the book.
  witty.on('back', () => { window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' })); return true })
  createRoot(root).render(<HostContext.Provider value={host}><PdfReader /></HostContext.Provider>)
}

start().catch((e) => {
  createRoot(root).render(<Failure text={e instanceof Error && e.message ? e.message : 'This PDF can’t be opened.'} />)
})
