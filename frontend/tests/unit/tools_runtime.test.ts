import { describe, it, expect, vi } from 'vitest'
import type { Capabilities, LogPage } from '$lib/api/tools'
import { canSearchLogs, missingRequirement, targetLabel } from '$lib/tools/capabilities'
import { appendPage, atEnd, fileChange, fromPage, MAX_BUFFER_LINES, prependPage } from '$lib/tools/logPager'
import { createRequestScope } from '$lib/tools/requests'
import { clearSessionCache, getCached, MAX_ENTRIES, setCache } from '$lib/utils/toolCache'

function deferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (error: unknown) => void
  const promise = new Promise<T>((a, b) => {
    resolve = a
    reject = b
  })
  return { promise, resolve, reject }
}

describe('request scope', () => {
  it('returns results for the current connection', async () => {
    const scope = createRequestScope('s1', async () => {})
    await expect(scope.run(async () => 5)).resolves.toBe(5)
    expect(scope.pending()).toBe(0)
  })

  it('cancels the backend request and discards its late answer', async () => {
    const cancel = vi.fn(async () => {})
    const scope = createRequestScope('s1', cancel)
    const reply = deferred<string>()
    let id = ''
    const result = scope.run((requestId) => {
      id = requestId
      return reply.promise
    })
    scope.cancelAll()
    await expect(result).resolves.toBeNull()
    expect(cancel).toHaveBeenCalledWith(id)
    reply.resolve('late')
  })

  it('discards answers and errors after the session is reset', async () => {
    const cancel = vi.fn(async () => {})
    const scope = createRequestScope('s2', cancel)
    const other = createRequestScope('s3', cancel)
    const reply = deferred<string>()
    const result = scope.run(() => reply.promise)
    const unaffected = other.run(async () => 'kept')
    clearSessionCache('s2')
    reply.reject(new Error('old connection'))
    await expect(result).resolves.toBeNull()
    await expect(unaffected).resolves.toBe('kept')
    expect(cancel).toHaveBeenCalledTimes(1)
  })

  it('reports failures of live requests', async () => {
    const scope = createRequestScope('s1', async () => {})
    await expect(scope.run(() => Promise.reject(new Error('boom')))).rejects.toThrow('boom')
  })
})

describe('tool cache', () => {
  it('evicts the least recently used entry at capacity', () => {
    for (let index = 0; index < MAX_ENTRIES; index++) setCache(`c:${index}`, index)
    expect(getCached('c:0')).toBe(0)
    setCache('c:extra', true)
    expect(getCached('c:1')).toBeNull()
    expect(getCached('c:0')).toBe(0)
    expect(getCached('c:extra')).toBe(true)
  })

  it('drops only the cleared session', () => {
    setCache('one:x', 1)
    setCache('two:x', 2)
    clearSessionCache('one')
    expect(getCached('one:x')).toBeNull()
    expect(getCached('two:x')).toBe(2)
  })
})

const CAPS: Capabilities = {
  exec: true,
  sftp: true,
  utilities: ['ps', 'netstat', 'stat', 'tail', 'head', 'du'],
  system: 'Linux',
  user: 'ann',
  host: 'web1',
}

describe('capabilities', () => {
  it('accepts any alternative and names what is missing', () => {
    expect(missingRequirement('ports', CAPS)).toBeNull()
    expect(missingRequirement('disk', CAPS)).toBeNull()
    expect(missingRequirement('search', CAPS)).toEqual({ kind: 'utility', names: ['find'] })
    expect(canSearchLogs(CAPS)).toBe(false)
  })

  it('degrades SFTP-only accounts but keeps keys and forwarding', () => {
    const restricted = { ...CAPS, exec: false, utilities: [] }
    expect(missingRequirement('processes', restricted)).toEqual({ kind: 'exec' })
    expect(missingRequirement('sysinfo', restricted)).toEqual({ kind: 'exec' })
    expect(missingRequirement('keys', restricted)).toBeNull()
    expect(missingRequirement('forwarding', restricted)).toBeNull()
  })

  it('names the target host for confirmations', () => {
    expect(targetLabel('Prod', CAPS)).toBe('Prod (ann@web1)')
    expect(targetLabel('Prod', null)).toBe('Prod')
  })
})

function page(start: number, texts: string[], extra: Partial<LogPage> = {}): LogPage {
  let offset = start
  const lines = texts.map((text) => {
    const line = { offset, text, truncated: false, continued: false, partial: false }
    offset += text.length + 1
    return line
  })
  return { device: 'd', inode: '1', size: offset, start, end: offset, lines, transferred: 0, ...extra }
}

describe('log pager', () => {
  it('joins pages in both directions', () => {
    let buffer = fromPage(page(10, ['cc', 'dd']))
    buffer = prependPage(buffer, page(4, ['aa', 'bb'], { size: 16 }))
    buffer = appendPage(buffer, page(16, ['ee']))
    expect(buffer.lines.map((line) => line.text)).toEqual(['aa', 'bb', 'cc', 'dd', 'ee'])
    expect([buffer.start, buffer.end, atEnd(buffer)]).toEqual([4, 19, true])
  })

  it('replaces a partial last line when it is completed', () => {
    const first = page(0, ['done', 'half'])
    first.lines[1].partial = true
    first.end = 5
    const buffer = appendPage(fromPage(first), page(5, ['halfway', 'next']))
    expect(buffer.lines.map((line) => line.text)).toEqual(['done', 'halfway', 'next'])
  })

  it('bounds the buffer and keeps its edges consistent', () => {
    const many = Array.from({ length: MAX_BUFFER_LINES }, () => 'x')
    const full = fromPage(page(10, many))
    const appended = appendPage(full, page(full.end, ['y']))
    expect(appended.lines).toHaveLength(MAX_BUFFER_LINES)
    expect(appended.start).toBe(appended.lines[0].offset)
    const prepended = prependPage(full, page(0, ['aaaa', 'bbbb'], { size: full.size }))
    expect(prepended.lines).toHaveLength(MAX_BUFFER_LINES)
    expect(prepended.end).toBeLessThan(full.end)
    expect(atEnd(prepended)).toBe(false)
  })

  it('detects rotation and truncation', () => {
    const buffer = fromPage(page(0, ['one']))
    expect(fileChange(buffer, page(4, ['two']))).toBeNull()
    expect(fileChange(buffer, page(4, [], { inode: '2' }))).toBe('rotated')
    expect(fileChange(buffer, page(0, [], { size: 1 }))).toBe('truncated')
  })
})
