// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors
// Asks before a link of a document leaves it: the whole address is on show, and nothing opens until the person says so.
import { useEffect, useRef, useState } from 'react'
import { useHost } from '@wittywilla/wittyink'

export function OpenAddress({ url, done }: { url: string; done: () => void }) {
  const host = useHost()
  const box = useRef<HTMLDivElement | null>(null)
  const [busy, setBusy] = useState(false)
  const [failed, setFailed] = useState(false)
  // Not opening is where the focus starts, so a key pressed too often opens nothing.
  useEffect(() => { box.current?.querySelector<HTMLElement>('[data-stay]')?.focus() }, [])
  const open = async () => {
    setBusy(true); setFailed(false)
    if (await host.open(url)) return done()
    setBusy(false); setFailed(true)
  }
  const copy = async () => { if (await host.copy(url)) host.toast('Address copied') ; else host.toast('The address could not be copied here') }
  // The dialog keeps the focus: Tab goes round in it, and so do a remote's arrows.
  const onKey = (e: React.KeyboardEvent) => {
    if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); return done() }
    const step = e.key === 'Tab' ? (e.shiftKey ? -1 : 1) : e.key === 'ArrowRight' || e.key === 'ArrowDown' ? 1 : e.key === 'ArrowLeft' || e.key === 'ArrowUp' ? -1 : 0
    if (!step) return
    e.preventDefault()
    const all = [...(box.current?.querySelectorAll<HTMLElement>('button:not([disabled])') ?? [])]
    all[(all.indexOf(document.activeElement as HTMLElement) + step + all.length) % all.length]?.focus()
  }
  return (
    <div className="pdf-ask-back" onClick={(e) => { if (e.target === e.currentTarget) done() }}>
      <div ref={box} className="pdf-ask" role="alertdialog" aria-modal="true" aria-labelledby="pdf-ask-title" aria-describedby="pdf-ask-url" onKeyDown={onKey}>
        <h2 id="pdf-ask-title">Open this web page?</h2>
        <p id="pdf-ask-url"><b>{new URL(url).host}</b><span dir="ltr">{url}</span></p>
        {failed && <p className="pdf-ask-failed" role="alert">It couldn’t be opened here. You can copy the address.</p>}
        <div className="pdf-ask-row">
          <button type="button" className="btn ghost" data-stay onClick={done}>Stay here</button>
          <button type="button" className="btn ghost" onClick={() => void copy()}>Copy the address</button>
          <button type="button" className="btn primary" disabled={busy} aria-busy={busy} onClick={() => void open()}>Open</button>
        </div>
      </div>
    </div>
  )
}
