export interface Partition {
  filesystem: string
  size: number
  used: number
  avail: number
  usePercent: number
  mount: string
}

export interface FolderSize {
  /** Kibibytes. */
  size: number
  path: string
}

/** Parses `df -kP`. Both the source and the mount point may contain spaces. */
export function parsePartitions(stdout: string): Partition[] {
  return stdout.split('\n').flatMap((line) => {
    const match = /^(.+?)\s+(\d+)\s+(\d+)\s+(\d+)\s+(\d+%|-)\s+(\/.*)$/.exec(line)
    if (!match) return []
    return [
      {
        filesystem: match[1],
        size: Number(match[2]),
        used: Number(match[3]),
        avail: Number(match[4]),
        usePercent: parseInt(match[5], 10) || 0,
        mount: match[6],
      },
    ]
  })
}

/**
 * Parses `du -k -d 1`, largest first. A line that does not start a record
 * belongs to a directory name containing a newline.
 */
export function parseFolderSizes(stdout: string): FolderSize[] {
  const entries: FolderSize[] = []
  for (const line of stdout.replace(/\n$/, '').split('\n')) {
    const match = /^(\d+)\t(.*)$/.exec(line)
    if (match) entries.push({ size: Number(match[1]), path: match[2] })
    else if (entries.length) entries[entries.length - 1].path += `\n${line}`
  }
  return entries.sort((a, b) => b.size - a.size)
}

export function formatKib(kib: number): string {
  const units = ['KiB', 'MiB', 'GiB', 'TiB', 'PiB']
  let value = kib
  let unit = 0
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024
    unit += 1
  }
  return `${unit === 0 ? value : value.toFixed(1)} ${units[unit]}`
}

export function parentPath(path: string): string {
  const trimmed = path.replace(/\/+$/, '')
  const slash = trimmed.lastIndexOf('/')
  if (slash === -1) return trimmed && trimmed !== '.' ? '.' : path || '/'
  return trimmed.slice(0, slash) || '/'
}
