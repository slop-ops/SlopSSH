import type { Capabilities } from '$lib/api/tools'

export type ToolId =
  | 'processes'
  | 'logs'
  | 'disk'
  | 'search'
  | 'sysinfo'
  | 'load'
  | 'ports'
  | 'keys'
  | 'forwarding'

/** Each inner list is a set of alternatives of which one is required. */
const REQUIRED: Partial<Record<ToolId, string[][]>> = {
  processes: [['ps']],
  logs: [['stat'], ['tail'], ['head']],
  disk: [['df', 'du']],
  search: [['find']],
  sysinfo: [],
  load: [['procfs']],
  ports: [['ss', 'netstat', 'lsof']],
}

export type Missing = { kind: 'exec' } | { kind: 'utility'; names: string[] } | null

/** What keeps a panel from working on this connection, if anything. */
export function missingRequirement(tool: ToolId, capabilities: Capabilities): Missing {
  const required = REQUIRED[tool]
  if (!required) return null
  if (!capabilities.exec) return { kind: 'exec' }
  const names = required
    .filter((group) => !group.some((name) => capabilities.utilities.includes(name)))
    .map((group) => group.join(' / '))
  return names.length ? { kind: 'utility', names } : null
}

export function needsProbe(tool: ToolId): boolean {
  return tool in REQUIRED || tool === 'keys'
}

export function canSearchLogs(capabilities: Capabilities): boolean {
  return ['grep-offsets', 'cut'].every((name) => capabilities.utilities.includes(name))
}

/** Names the target of a state-changing action. */
export function targetLabel(name: string, capabilities: Capabilities | null): string {
  if (!capabilities?.host) return name
  const remote = `${capabilities.user}@${capabilities.host}`
  return name ? `${name} (${remote})` : remote
}
