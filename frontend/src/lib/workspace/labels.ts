// How hosts and panes are named, and the one place remote paths become shell text.

import type { SessionInfo } from '$lib/types'

/** `user@host`, with the port when it is not the usual one. */
export function hostAddress(profile: Pick<SessionInfo, 'host'> & Partial<SessionInfo>): string {
  const where = profile.port && profile.port !== 22 ? `${profile.host}:${profile.port}` : profile.host
  return profile.username ? `${profile.username}@${where}` : where
}

export function profileName(profile: Partial<SessionInfo> | undefined, fallback = 'SSH'): string {
  return profile?.name || profile?.host || fallback
}

/** The first of `base`, `base 2`, `base 3`… that is not taken. */
export function uniqueTitle(base: string, taken: Iterable<string>): string {
  const used = new Set(taken)
  let title = base
  for (let n = 2; used.has(title); n++) title = `${base} ${n}`
  return title
}

/**
 * A `cd` line for an interactive shell (POSIX or fish), or `null` when the path
 * cannot be typed safely: the terminal acts on control characters before the
 * shell reads any quoting, so a name holding Ctrl+C would cut the line short.
 */
export function cdCommand(directory: string): string | null {
  // eslint-disable-next-line no-control-regex
  if (!directory || /[\u0000-\u001f\u007f-\u009f]/.test(directory)) return null
  // Quotes and backslashes go outside the quoted runs, where both shells agree on them.
  const quoted = `'${directory.replace(/['\\]/g, (char) => `'\\${char}'`)}'`
  return `cd -- ${quoted}`
}
