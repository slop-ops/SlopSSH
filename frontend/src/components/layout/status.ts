import type { HostStatus } from '$lib/workspace/connections.svelte'

/** Icon shown beside each connection state's words. */
export const STATUS_ICONS: Record<HostStatus, string> = {
  offline: 'offline',
  connecting: 'loader',
  connected: 'check',
  lost: 'alert',
  failed: 'error',
}
