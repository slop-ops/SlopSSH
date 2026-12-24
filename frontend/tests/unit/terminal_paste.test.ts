import { describe, it, expect, vi } from 'vitest'
import { Terminal } from '@xterm/xterm'
import { pasteText, type PasteTarget } from '$lib/terminal/paste'

function target(alive = true) {
  const sent: string[] = []
  const value: PasteTarget & { sent: string[]; alive: boolean } = {
    label: 'prod — root@db1',
    sent,
    alive,
    isAlive: () => value.alive,
    paste: (text) => void sent.push(`paste:${text}`),
    send: (data) => void sent.push(`send:${data}`),
  }
  return value
}

describe('pasteText', () => {
  it('asks before multiline text, naming the destination, and sends nothing on cancel', async () => {
    const shell = target()
    const confirm = vi.fn(async () => false)
    expect(await pasteText(shell, 'rm a\nrm b', { warnMultiline: true, confirm })).toBe(false)
    expect(confirm).toHaveBeenCalledWith({ text: 'rm a\nrm b', label: 'prod — root@db1' })
    expect(shell.sent).toEqual([])
  })

  it('treats a single trailing newline as multiline, since it runs the command', async () => {
    const confirm = vi.fn(async () => true)
    await pasteText(target(), 'reboot\n', { warnMultiline: true, confirm })
    expect(confirm).toHaveBeenCalled()
  })

  it('does not ask for one line or when the warning is off', async () => {
    const shell = target()
    const confirm = vi.fn(async () => false)
    await pasteText(shell, 'ls', { warnMultiline: true, confirm })
    await pasteText(shell, 'a\nb', { warnMultiline: false, confirm })
    expect(confirm).not.toHaveBeenCalled()
    expect(shell.sent).toEqual(['paste:ls', 'paste:a\nb'])
  })

  it('runs a snippet after confirmation', async () => {
    const shell = target()
    await pasteText(shell, 'cd /\nls', { warnMultiline: true, confirm: async () => true, execute: true })
    expect(shell.sent).toEqual(['paste:cd /\nls', 'send:\r'])
  })

  it('previews a multiline snippet even when the paste warning is off', async () => {
    const shell = target()
    const confirm = vi.fn(async () => false)
    expect(await pasteText(shell, 'cd /\nrm x', { warnMultiline: false, confirm, execute: true })).toBe(false)
    expect(confirm).toHaveBeenCalledWith({ text: 'cd /\nrm x', label: 'prod — root@db1' })
    expect(shell.sent).toEqual([])
    await pasteText(shell, 'uptime', { warnMultiline: false, confirm, execute: true })
    expect(shell.sent).toEqual(['paste:uptime', 'send:\r'])
  })

  it('sends nothing when the shell ended while the dialog was open', async () => {
    const shell = target()
    const confirm = async () => {
      shell.alive = false
      return true
    }
    expect(await pasteText(shell, 'a\nb', { warnMultiline: true, confirm })).toBe(false)
    expect(shell.sent).toEqual([])
  })

  it('cannot be broken out of bracketed paste by the clipboard content', async () => {
    const xterm = new Terminal()
    // paste() also clears the textarea, which only exists once opened in a DOM.
    ;(xterm as unknown as { _core: { textarea: object } })._core.textarea = { value: '' }
    const output: string[] = []
    xterm.onData((data) => output.push(data))
    await new Promise<void>((resolve) => xterm.write('\x1b[?2004h', resolve))
    const shell: PasteTarget = { label: '', isAlive: () => true, paste: (t) => xterm.paste(t), send: () => {} }
    await pasteText(shell, 'echo a\x1b[201~\nrm -rf /\x9b201~', { warnMultiline: false, confirm: async () => true })
    expect(output).toEqual(['\x1b[200~echo a[201~\rrm -rf /201~\x1b[201~'])
    xterm.dispose()
  })
})
