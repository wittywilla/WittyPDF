// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors
// Read aloud is offered only when the browser has a voice, even one that arrives a moment late.
import { test, mock } from 'node:test'
import assert from 'node:assert/strict'
import { whenVoices } from './speech.ts'

function synth(voices = []) {
  const heard = new Set()
  return {
    voices,
    getVoices() { return this.voices },
    addEventListener(n, f) { assert.equal(n, 'voiceschanged'); heard.add(f) },
    removeEventListener(n, f) { heard.delete(f) },
    arrive(v) { this.voices = v; for (const f of [...heard]) f() },
    get listeners() { return heard.size },
  }
}

test('no engine: no button', () => {
  const got = []
  whenVoices(undefined, (r) => got.push(r))
  assert.deepEqual(got, [false])
})

test('a voice at once: the button, and nothing left listening', () => {
  const s = synth(['v'])
  const got = []
  whenVoices(s, (r) => got.push(r))
  assert.deepEqual(got, [true])
  assert.equal(s.listeners, 0)
})

test('a voice that arrives later: the button then', () => {
  mock.timers.enable({ apis: ['setTimeout'] })
  try {
    const s = synth()
    const got = []
    whenVoices(s, (r) => got.push(r), 1500)
    assert.deepEqual(got, [])
    mock.timers.tick(700)
    s.arrive(['v'])
    assert.deepEqual(got, [true])
    mock.timers.tick(5000)
    assert.deepEqual(got, [true], 'told once')
    assert.equal(s.listeners, 0)
  } finally {
    mock.timers.reset()
  }
})

test('still none after voiceschanged and the wait: no button', () => {
  mock.timers.enable({ apis: ['setTimeout'] })
  try {
    const s = synth()
    const got = []
    whenVoices(s, (r) => got.push(r), 1500)
    s.arrive([])
    assert.deepEqual(got, [], 'an empty list is not a voice')
    mock.timers.tick(1500)
    assert.deepEqual(got, [false])
    assert.equal(s.listeners, 0)
  } finally {
    mock.timers.reset()
  }
})

test('stopping it tells no one', () => {
  mock.timers.enable({ apis: ['setTimeout'] })
  try {
    const s = synth()
    const got = []
    const stop = whenVoices(s, (r) => got.push(r), 1500)
    stop()
    mock.timers.tick(5000)
    s.arrive(['v'])
    assert.deepEqual(got, [])
    assert.equal(s.listeners, 0)
  } finally {
    mock.timers.reset()
  }
})
