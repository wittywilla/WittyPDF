// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors
// Which links of a PDF may be followed, and that nothing but a place in the file or a web address ever is.
import { test } from 'node:test'
import assert from 'node:assert/strict'
import { linkName, linksOf, namedPage, nearest, webAddress } from './links.ts'

const view = { width: 100, height: 200, convertToViewportRectangle: ([a, b, c, d]) => [a, 200 - b, c, 200 - d] }
const rect = [10, 150, 60, 170]
const find = async (dest) => (dest === 'here' ? { page: 4, frac: 0.5 } : null)

test('only http and https addresses are web addresses', () => {
  assert.equal(webAddress('https://example.org/a?b=c'), 'https://example.org/a?b=c')
  assert.equal(webAddress('http://example.org'), 'http://example.org/')
  for (const u of ['javascript:alert(1)', 'file:///etc/hosts', 'data:text/html,x', 'ftp://example.org/', 'mailto:a@example.org', 'tel:1', 'vbscript:x', 'blob:https://example.org/1', 'intent://x', 'other.pdf', '//example.org', '', null, 7, {}]) assert.equal(webAddress(u), null, String(u))
  assert.equal(webAddress('https://example.org@example.net/'), null, 'an address that looks like another site’s')
  assert.equal(webAddress('https://example.org/' + 'a'.repeat(3000)), null)
})

test('a place in the file and a web address are links; scripts, programs, files and forms are not', async () => {
  const a = (more) => ({ subtype: 'Link', rect, ...more })
  const links = await linksOf([
    a({ dest: 'here' }), a({ dest: 'nowhere' }), a({ url: 'https://example.org/' }), a({ action: 'NextPage' }),
    a({ actions: { Action: ['app.alert(1)'] } }), a({ unsafeUrl: 'file:///x' }), a({ url: 'file:///x' }), a({ attachment: { filename: 'x' } }), a({ resetForm: {} }),
    a({ setOCGState: {} }), a({ action: 'Print' }), a({ action: 'SaveAs' }), a({}), { subtype: 'Widget', rect, url: 'https://example.org/' },
    a({ dest: 'here', rect: [500, 500, 600, 600] }), a({ dest: 'here', rect: [NaN, 0, 1, 1] }),
  ], 1, 9, view, find)
  assert.deepEqual(links.map((l) => l.to), [{ spot: { page: 4, frac: 0.5 } }, { url: 'https://example.org/' }, { spot: { page: 2, frac: 0 } }])
  const { x, y, w, h } = links[0].area
  assert.deepEqual([x, y, w, h].map((v) => Math.round(v * 100) / 100), [0.1, 0.15, 0.5, 0.1])
})

test('a named action stays in the document', () => {
  assert.deepEqual(['NextPage', 'PrevPage', 'FirstPage', 'LastPage', 'Quit'].map((a) => namedPage(a, 0, 3)), [1, null, 0, 2, null])
})

test('a finger reaches the nearest link within its size', () => {
  const line = (n) => ({ r: { left: 0, right: 200, top: n * 14, bottom: n * 14 + 12 }, it: n })
  assert.equal(nearest(50, 13.4, [line(0), line(1)]), 1)
  assert.equal(nearest(50, 27, [line(0)]), 0)
  assert.equal(nearest(50, 40, [line(0)]), null)
  assert.equal(nearest(210, 5, [line(0)]), null, 'a wide link isn’t widened')
})

test('a link says where it leads', () => {
  assert.equal(linkName('See the map', { spot: { page: 6, frac: 0 } }), 'See the map, page 7')
  assert.equal(linkName('', { url: 'https://example.org/x' }), 'Web page at example.org')
})
