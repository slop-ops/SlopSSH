import { describe, expect, it, vi } from 'vitest'
import type { Existing } from '$lib/api/files'
import { decide, type Answer } from '$lib/files/conflicts'
import { toBase64 } from '$lib/files/drag'
import { baseName, crumbs, isValidName, joinPath, parentPath, parseMode } from '$lib/files/paths'
import { applyUpdate, percent, reconcile, totals } from '$lib/files/queue'
import type { TransferProgress, TransferStatus } from '$lib/types'

describe('local and remote paths', () => {
  it('never joins a remote path with a backslash', () => {
    expect(joinPath('/home/a', 'b', false)).toBe('/home/a/b')
    expect(joinPath('/', 'b', false)).toBe('/b')
    // A backslash is an ordinary character in a POSIX name.
    expect(joinPath('/home/C:\\x', 'b', false)).toBe('/home/C:\\x/b')
    expect(parentPath('/home/a\\b', false)).toBe('/home')
    expect(baseName('/home/a\\b', false)).toBe('a\\b')
  })

  it('walks Windows drive and UNC paths', () => {
    expect(joinPath('C:\\Users\\me', 'f.txt', true)).toBe('C:\\Users\\me\\f.txt')
    expect(joinPath('C:\\', 'f.txt', true)).toBe('C:\\f.txt')
    expect(crumbs('C:\\Users\\me', true).map((c) => c.path)).toEqual(['C:\\', 'C:\\Users', 'C:\\Users\\me'])
    expect(parentPath('C:\\Users', true)).toBe('C:\\')
    expect(parentPath('C:\\', true)).toBe('C:\\')
    expect(parentPath('\\\\host\\share\\dir', true)).toBe('\\\\host\\share')
    expect(parentPath('\\\\host\\share', true)).toBe('\\\\host\\share')
    expect(parentPath('/', true)).toBe('/')
  })

  it('refuses names that would leave the folder', () => {
    for (const name of ['', '.', '..', 'a/b', '../x', 'a\0b']) expect(isValidName(name, false)).toBe(false)
    expect(isValidName("a 'b' $(c)\\d", false)).toBe(true)
    expect(isValidName('..\\x', true, 'C:\\tmp')).toBe(false)
    expect(isValidName('a:stream', true, 'C:\\tmp')).toBe(false)
    expect(parseMode('640')).toBe(0o640)
    expect(parseMode('4755')).toBe(0o4755)
    for (const bad of ['', '8', '77', 'rwx', '77777']) expect(parseMode(bad)).toBeNull()
  })

  it('encodes dropped bytes without overflowing the stack', () => {
    const bytes = new Uint8Array(200_000).map((_, i) => i % 256)
    expect(Buffer.from(toBase64(bytes), 'base64')).toEqual(Buffer.from(bytes))
  })
})

const file: Existing = { kind: 'file', size: 3, modifiedMs: 1000, linkTarget: null, canReplace: true }
const folder: Existing = { ...file, kind: 'directory' }

describe('conflict decisions', () => {
  const answers = (...list: (Answer | null)[]) => vi.fn(async () => list.shift() ?? null)

  it('queues new files without asking and remembers what the user saw', async () => {
    const ask = answers({ choice: 'overwrite', applyToAll: false })
    expect(await decide(['new', 'old'], [null, file], ask)).toEqual([
      { item: 'new', policy: 'ask' },
      { item: 'old', policy: 'overwrite', expected: { size: 3, modified_ms: 1000 } },
    ])
    expect(ask).toHaveBeenCalledTimes(1)
  })

  it('transfers nothing when the user cancels', async () => {
    const ask = answers({ choice: 'keepBoth', applyToAll: false }, null)
    expect(await decide(['new', 'a', 'b'], [null, file, file], ask)).toBeNull()
  })

  it('skips, and applies a choice to the rest only where it is possible', async () => {
    const skipped = answers({ choice: 'skip', applyToAll: true })
    expect(await decide(['a', 'b'], [file, file], skipped)).toEqual([])
    expect(skipped).toHaveBeenCalledTimes(1)

    const ask = answers({ choice: 'overwrite', applyToAll: true }, { choice: 'skip', applyToAll: false })
    const result = await decide(['a', 'dir', 'c'], [file, folder, file], ask)
    expect(result?.map((d) => [d.item, d.policy])).toEqual([['a', 'overwrite'], ['c', 'overwrite']])
    expect(ask).toHaveBeenCalledTimes(2)
  })

  it('never overwrites a folder or without atomic replacement', async () => {
    for (const found of [folder, { ...file, canReplace: false }]) {
      expect(await decide(['a'], [found], answers({ choice: 'overwrite', applyToAll: false }))).toBeNull()
    }
  })
})

function progress(id: string, status: TransferStatus, seq = 1, done = 0): TransferProgress {
  return { id, status, seq, bytes_transferred: done, total_bytes: 100, error: null, speed_bps: 0 }
}

describe('transfer queue', () => {
  it('ignores updates that arrive out of order', () => {
    let list = applyUpdate([], progress('a', 'Running', 2))
    list = applyUpdate(list, progress('a', 'Committed', 5))
    list = applyUpdate(list, progress('a', 'Running', 4))
    expect(list.map((t) => t.status)).toEqual(['Committed'])
    expect(reconcile(list, [progress('a', 'Running', 3)])[0].status).toBe('Committed')
    expect(reconcile(list, [])).toEqual([])
  })

  it('counts every transfer exactly once', () => {
    const list = [
      progress('1', 'Queued'),
      progress('2', 'Running', 1, 50),
      progress('3', 'Cancelling', 1, 10),
      progress('4', 'Committed', 1, 100),
      progress('5', 'Failed', 1, 30),
      progress('6', 'Cancelled'),
    ]
    const result = totals(list)
    expect(result).toMatchObject({ total: 6, active: 3, committed: 1, failed: 1, cancelled: 1, percent: 20 })
    expect(result.active + result.committed + result.failed + result.cancelled).toBe(result.total)
    expect(percent({ ...progress('e', 'Committed'), total_bytes: 0 })).toBe(100)
  })
})
