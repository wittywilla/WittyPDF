// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors
// Whether the browser can read aloud: it has a speech engine and at least one voice. Voices of some
// engines arrive a moment after the page (the `voiceschanged` event), and some systems have none, where the
// button would only fail, so it is left out then.

type Synth = Pick<SpeechSynthesis, 'getVoices' | 'addEventListener' | 'removeEventListener'>

/**
 * Tells `done(true)` as soon as there is a voice, or `done(false)` if there is none after `wait` ms (or
 * the engine is missing). Returns what stops it.
 */
export function whenVoices(synth: Synth | undefined, done: (ready: boolean) => void, wait = 1500): () => void {
  if (!synth) { done(false); return () => {} }
  let over = false
  const finish = (ready: boolean) => {
    if (over) return
    over = true
    clearTimeout(timer)
    synth.removeEventListener('voiceschanged', check)
    done(ready)
  }
  const check = () => { if (synth.getVoices().length > 0) finish(true) }
  const timer = setTimeout(() => finish(synth.getVoices().length > 0), wait)
  synth.addEventListener('voiceschanged', check)
  check()
  return () => { over = true; clearTimeout(timer); synth.removeEventListener('voiceschanged', check) }
}
