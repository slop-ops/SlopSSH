import type { LogLine, LogPage } from '$lib/api/tools'

/** The contiguous window of a file currently held by the viewer. */
export interface LogBuffer {
  device: string
  inode: string
  size: number
  start: number
  end: number
  lines: LogLine[]
}

export const MAX_BUFFER_LINES = 2000

export function fromPage(page: LogPage): LogBuffer {
  const { device, inode, size, start, end, lines } = page
  return { device, inode, size, start, end, lines }
}

/** Whether the file was replaced or cut short since the buffer was read. */
export function fileChange(buffer: LogBuffer, page: LogPage): 'rotated' | 'truncated' | null {
  if (page.device !== buffer.device || page.inode !== buffer.inode) return 'rotated'
  return page.size < buffer.size ? 'truncated' : null
}

export function atStart(buffer: LogBuffer): boolean {
  return buffer.start === 0
}

export function atEnd(buffer: LogBuffer): boolean {
  return buffer.end >= buffer.size || (buffer.lines.at(-1)?.partial ?? false)
}

/** Adds the page that starts at `buffer.end`, dropping the oldest lines. */
export function appendPage(buffer: LogBuffer, page: LogPage): LogBuffer {
  // A re-read unterminated line replaces its earlier copy.
  const lines = [...buffer.lines.filter((line) => line.offset < page.start), ...page.lines]
  const excess = Math.max(0, lines.length - MAX_BUFFER_LINES)
  const kept = lines.slice(excess)
  return {
    ...fromPage(page),
    start: excess ? kept[0].offset : buffer.start,
    lines: kept,
  }
}

/** Adds the page that ends at `buffer.start`, dropping the newest lines. */
export function prependPage(buffer: LogBuffer, page: LogPage): LogBuffer {
  const lines = [...page.lines, ...buffer.lines.filter((line) => line.offset >= page.end)]
  const kept = lines.slice(0, MAX_BUFFER_LINES)
  return {
    ...fromPage(page),
    end: lines.length > kept.length ? lines[kept.length].offset : buffer.end,
    lines: kept,
  }
}
