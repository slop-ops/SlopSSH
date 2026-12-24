import { t } from '$lib/utils/i18n'

const EXPLAINED = new Set([
  'timeout',
  'exec_refused',
  'permission_denied',
  'not_found',
  'not_a_file',
  'disconnected',
])

/** Turns an IPC rejection into a message for the panel. */
export function errorText(error: unknown): string {
  if (typeof error === 'object' && error !== null && 'code' in error) {
    const { code, message } = error as { code: string; message?: string }
    return EXPLAINED.has(code) ? t(`remoteTools.error_${code}`) : (message ?? code)
  }
  return String(error)
}
