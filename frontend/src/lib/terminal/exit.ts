import { t } from '$lib/utils/i18n'
import type { TerminalExit } from './controller'

export function describeExit(exit: TerminalExit): string {
  switch (exit.reason) {
    case 'exited':
      return exit.status === null
        ? t('keys.terminal.exited')
        : t('keys.terminal.exitedStatus', { status: String(exit.status) })
    case 'signal':
      return t('keys.terminal.signalled', { signal: exit.signal ?? '?' })
    case 'closed':
      return t('keys.terminal.closed')
    case 'transport_lost':
      return t('keys.terminal.transportLost')
  }
}

export function restartLabel(kind: 'local' | 'ssh', exit: TerminalExit): string {
  if (kind === 'local') return t('keys.terminal.restart')
  return exit.reason === 'transport_lost' ? t('keys.terminal.reconnect') : t('keys.terminal.reopen')
}
