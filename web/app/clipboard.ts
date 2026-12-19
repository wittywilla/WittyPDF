// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors
// WittyInk's kit copies with `navigator.clipboard.writeText`, which a view's frame is not allowed to use. This
// gives it a `navigator.clipboard` that asks the app instead, through the reader host's `copy` (the bridge's
// `witty.copy`, which arrives with the next SDK; until then it copies nothing, and the kit's "Copied" is
// all there is to see).

/** What the kit calls: `writeText` answers when the app copied it, and refuses when it didn't. */
export function clipboardFor(copy: (text: string) => Promise<boolean>): Pick<Clipboard, 'writeText'> {
  return {
    writeText: async (text: string) => {
      if (!(await copy(String(text)))) throw new DOMException('Copying is not available here', 'NotAllowedError')
    },
  }
}

/** Puts it where the page's `navigator.clipboard` is. False if the browser won't have it. */
export function installClipboard(board: Pick<Clipboard, 'writeText'>, nav: Navigator = navigator): boolean {
  try {
    Object.defineProperty(nav, 'clipboard', { configurable: true, get: () => board })
    return nav.clipboard === (board as unknown as Clipboard)
  } catch {
    return false
  }
}
