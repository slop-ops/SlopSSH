// The single path for text entering a terminal from the clipboard or a snippet.

export interface PasteTarget {
  /** Where the text will go, shown before anything is sent. */
  label: string
  /** False once the shell can no longer take input. */
  isAlive(): boolean
  /** xterm's paste: normalises newlines and honours bracketed paste. */
  paste(text: string): void
  send(data: string): void
}

export interface PasteOptions {
  warnMultiline: boolean
  confirm(request: { text: string; label: string }): Promise<boolean>
  /** Press Enter afterwards, as running a snippet does. Several lines are then
   * always previewed: each one runs as soon as it arrives. */
  execute?: boolean
}

/** Control characters that could end bracketed paste early and run text. */
export function sanitizePaste(text: string): string {
  return text.replace(/[\x1b\x9b]/g, '')
}

export function isMultiline(text: string): boolean {
  return /[\r\n]/.test(text)
}

export async function pasteText(target: PasteTarget, text: string, options: PasteOptions): Promise<boolean> {
  const clean = sanitizePaste(text)
  if (!clean || !target.isAlive()) return false
  if ((options.warnMultiline || options.execute) && isMultiline(clean)) {
    if (!(await options.confirm({ text: clean, label: target.label }))) return false
    // The shell may have gone while the dialog was open.
    if (!target.isAlive()) return false
  }
  target.paste(clean)
  if (options.execute) target.send('\r')
  return true
}
