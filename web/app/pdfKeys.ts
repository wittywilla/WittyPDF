// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors
// What a key does to the pages: a keyboard's page keys, space and arrows, and a TV remote's
// Channel buttons. With a panel or pop-up open (contents, search, a definition, a selection's
// menu) the keys are its own, so a remote moves through it without the pages moving behind it.
// fitWidth: pages fill the width, so left and right are left to scroll sideways.
// rightToLeft: the document is read from right to left, so its next page is on the left.

export type PdfMove = 'down' | 'up' | 'next' | 'prev' | 'first' | 'last'

export function pdfKey(key: string, overlay: boolean, fitWidth: boolean, rightToLeft = false): PdfMove | null {
  if (overlay) return null
  switch (key) {
    case 'PageDown': case ' ': case 'ChannelDown': return 'down'
    case 'PageUp': case 'ChannelUp': return 'up'
    case 'ArrowRight': return fitWidth ? null : rightToLeft ? 'prev' : 'next'
    case 'ArrowLeft': return fitWidth ? null : rightToLeft ? 'next' : 'prev'
    case 'Home': return 'first'
    case 'End': return 'last'
    default: return null
  }
}
