// The session editor's data: what is on screen, what gets written to
// sessions.json, and which credential entries to write. Secrets are only ever
// in the second half.

import type { AuthType, ProxyType, SessionInfo } from '$lib/types'

export const MAX_JUMP_HOSTS = 8

export interface JumpForm {
  /** Identifies the row while editing. */
  row: string
  host: string
  port: number | null
  username: string
  auth_type: AuthType
  private_key_path: string
  /** The credential entry of this jump host, once it has one. */
  password_key: string | null
  password: string
  removePassword: boolean
  saved: boolean
}

export interface SessionForm {
  name: string
  folderId: string
  host: string
  port: number | null
  username: string
  authType: AuthType
  keyPath: string
  password: string
  removePassword: boolean
  x11Forwarding: boolean
  proxyType: ProxyType
  proxyHost: string
  proxyPort: number | null
  proxyUser: string
  proxyPassword: string
  removeProxyPassword: boolean
  jumps: JumpForm[]
}

export interface SecretWrite {
  id: string
  field: 'password' | 'proxy_password'
  /** Empty removes the saved one. */
  value: string
}

interface StoredJump {
  host: string
  port: number
  username: string
  auth_type: AuthType
  password_key: string | null
  private_key_path: string | null
}

const newId = () => crypto.randomUUID()

export function newJump(): JumpForm {
  return {
    row: newId(),
    host: '',
    port: 22,
    username: '',
    auth_type: 'password',
    private_key_path: '',
    password_key: null,
    password: '',
    removePassword: false,
    saved: false,
  }
}

function storedJump(text: string): JumpForm {
  let jump: Partial<StoredJump> = {}
  try {
    jump = JSON.parse(text) as StoredJump
  } catch {
    // An unreadable entry is shown empty, so that it can be fixed or removed.
  }
  return {
    ...newJump(),
    host: jump.host ?? '',
    port: jump.port ?? 22,
    username: jump.username ?? '',
    auth_type: jump.auth_type ?? 'password',
    private_key_path: jump.private_key_path ?? '',
    password_key: jump.password_key ?? null,
  }
}

export function formFrom(session: SessionInfo | null, folderId: string): SessionForm {
  return {
    name: session?.name ?? '',
    folderId,
    host: session?.host ?? '',
    port: session?.port ?? 22,
    username: session?.username ?? '',
    authType: session?.auth_type ?? 'password',
    keyPath: session?.private_key_path ?? '',
    password: '',
    removePassword: false,
    x11Forwarding: session?.x11_forwarding ?? false,
    proxyType: session?.proxy_type ?? 'none',
    proxyHost: session?.proxy_host ?? '',
    proxyPort: session?.proxy_port ?? null,
    proxyUser: session?.proxy_user ?? '',
    proxyPassword: '',
    removeProxyPassword: false,
    jumps: (session?.jump_hosts ?? []).map(storedJump),
  }
}

interface Address {
  host: string
  port: number | null
  username: string
}

/** Whether a password saved for `a` may still be used for `b`. */
export function sameAddress(a: Address, b: Address): boolean {
  return (
    a.host.trim().toLowerCase() === b.host.trim().toLowerCase() &&
    a.port === b.port &&
    a.username.trim() === b.username.trim()
  )
}

const validPort = (port: number | null) => port !== null && Number.isInteger(port) && port >= 1 && port <= 65535
const validHost = (host: string) => host.trim() !== '' && !/\s/.test(host.trim())

/** The first problem as a translation key and its parameters, or null. */
export function problem(form: SessionForm): { key: string; params?: Record<string, string> } | null {
  if (!form.host.trim() || !form.username.trim()) return { key: 'session.hostRequired' }
  if (!validHost(form.host)) return { key: 'sessionForm.badHost' }
  if (!validPort(form.port)) return { key: 'sessionForm.badPort' }
  if (form.authType === 'public_key' && !form.keyPath.trim()) return { key: 'sessionForm.keyRequired' }
  if (form.proxyType !== 'none') {
    if (form.jumps.length) return { key: 'sessionForm.proxyAndJumps' }
    if (!validHost(form.proxyHost) || !validPort(form.proxyPort)) return { key: 'sessionForm.proxyRequired' }
    if (form.proxyPassword && !form.proxyUser.trim()) return { key: 'sessionForm.proxyUserRequired' }
  }
  if (form.jumps.length > MAX_JUMP_HOSTS) return { key: 'sessionForm.tooManyJumps' }
  for (const [index, jump] of form.jumps.entries()) {
    const params = { number: String(index + 1) }
    if (!validHost(jump.host) || !validPort(jump.port) || !jump.username.trim()) {
      return { key: 'sessionForm.jumpIncomplete', params }
    }
    if (jump.auth_type === 'public_key' && !jump.private_key_path.trim()) {
      return { key: 'sessionForm.jumpKeyRequired', params }
    }
  }
  return null
}

/**
 * What to write for a form that has no problem. `original` is the session being
 * edited; fields the editor does not show are kept from it. `id` is only used
 * to address secrets, so a new session's secrets are planned once it has one.
 */
export function plan(form: SessionForm, original: SessionInfo | null) {
  const proxy = form.proxyType !== 'none'
  const proxyUser = proxy ? form.proxyUser.trim() || null : null

  const jumpWrites: SecretWrite[] = []
  const jumpHosts = form.jumps.map((jump) => {
    const password = jump.auth_type === 'password'
    let key = password ? jump.password_key : null
    if (password && jump.password) {
      key ??= `jump-${newId()}`
      jumpWrites.push({ id: key, field: 'password', value: jump.password })
    } else if (key && jump.removePassword) {
      jumpWrites.push({ id: key, field: 'password', value: '' })
      key = null
    }
    const stored: StoredJump = {
      host: jump.host.trim(),
      port: jump.port!,
      username: jump.username.trim(),
      auth_type: jump.auth_type,
      password_key: key,
      private_key_path: jump.auth_type === 'public_key' ? jump.private_key_path.trim() : null,
    }
    return JSON.stringify(stored)
  })

  const session: Partial<SessionInfo> = {
    ...original,
    name: form.name.trim() || form.host.trim(),
    folder_id: form.folderId || null,
    host: form.host.trim(),
    port: form.port!,
    username: form.username.trim(),
    auth_type: form.authType,
    private_key_path: form.authType === 'public_key' ? form.keyPath.trim() : null,
    x11_forwarding: form.x11Forwarding,
    proxy_type: form.proxyType,
    proxy_host: proxy ? form.proxyHost.trim() : null,
    proxy_port: proxy ? form.proxyPort : null,
    proxy_user: proxyUser,
    jump_hosts: jumpHosts,
  }

  function secrets(id: string): SecretWrite[] {
    const writes = [...jumpWrites]
    if (form.authType === 'password') {
      if (form.password) writes.push({ id, field: 'password', value: form.password })
      else if (form.removePassword) writes.push({ id, field: 'password', value: '' })
    }
    if (proxyUser) {
      const key = original?.proxy_password_key ?? id
      if (form.proxyPassword) writes.push({ id: key, field: 'proxy_password', value: form.proxyPassword })
      else if (form.removeProxyPassword) writes.push({ id: key, field: 'proxy_password', value: '' })
    }
    return writes
  }

  return { session, secrets }
}
