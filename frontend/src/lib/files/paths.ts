/**
 * Path handling for the two sides of a transfer. Remote paths are always POSIX.
 * Local paths may be Windows paths, where both separators are accepted.
 */

export interface Crumb {
  name: string
  path: string
}

function isWindowsPath(path: string): boolean {
  return /^[A-Za-z]:([\\/]|$)/.test(path) || path.startsWith('\\\\')
}

export function remoteJoin(dir: string, name: string): string {
  return `${dir.replace(/\/+$/, '')}/${name}`
}

export function joinPath(dir: string, name: string, local: boolean): string {
  if (local && isWindowsPath(dir)) return `${dir.replace(/[\\/]+$/, '')}\\${name}`
  return remoteJoin(dir, name)
}

/** Breadcrumbs from the root to `path`. */
export function crumbs(path: string, local: boolean): Crumb[] {
  if (!path) return []
  if (local && isWindowsPath(path)) {
    const unc = path.startsWith('\\\\')
    const parts = path.split(/[\\/]+/).filter(Boolean)
    // A UNC root is the server and share together; a drive root keeps its separator.
    const root = unc ? `\\\\${parts.slice(0, 2).join('\\')}` : `${parts[0]}\\`
    const result = [{ name: root, path: root }]
    for (const part of parts.slice(unc ? 2 : 1)) {
      result.push({ name: part, path: joinPath(result[result.length - 1].path, part, true) })
    }
    return result
  }
  const result = [{ name: '/', path: '/' }]
  for (const part of path.split('/').filter(Boolean)) {
    result.push({ name: part, path: remoteJoin(result[result.length - 1].path, part) })
  }
  return result
}

/** The containing directory; a root is its own parent. */
export function parentPath(path: string, local: boolean): string {
  const trail = crumbs(path, local)
  return trail[Math.max(0, trail.length - 2)]?.path ?? path
}

export function baseName(path: string, local: boolean): string {
  const trail = crumbs(path, local)
  return trail.length > 1 ? trail[trail.length - 1].name : ''
}

/** A single new file or folder name, never a path. */
export function isValidName(name: string, local: boolean, dir = ''): boolean {
  if (!name || name === '.' || name === '..' || /[/\0]/.test(name)) return false
  if (local && isWindowsPath(dir) && /[\\:*?"<>|]/.test(name)) return false
  return true
}

export function formatMode(mode: number): string {
  return mode.toString(8).padStart(3, '0')
}

/** Parses three or four octal digits. */
export function parseMode(text: string): number | null {
  return /^[0-7]{3,4}$/.test(text.trim()) ? parseInt(text.trim(), 8) : null
}

export function isArchive(name: string): boolean {
  return /\.(tar|tar\.gz|tgz|tar\.bz2|tbz2|tar\.xz|txz|zip)$/i.test(name)
}

export function formatSize(bytes: number): string {
  const units = ['B', 'KB', 'MB', 'GB', 'TB']
  let size = bytes
  let unit = 0
  while (size >= 1024 && unit < units.length - 1) {
    size /= 1024
    unit++
  }
  return `${size.toFixed(unit === 0 ? 0 : 1)} ${units[unit]}`
}
