import { splitStartTimes } from './procStat'

export interface PortEntry {
  proto: string
  state: string
  localIp: string
  port: string
  peerIp: string
  peerPort: string
  processName: string
  pid: string
  startTime: string | null
}

type Socket = Omit<PortEntry, 'startTime'>

/** Splits at the last colon so IPv6 addresses stay whole. */
export function splitAddress(address: string): { ip: string; port: string } {
  if (!address || address === '*') return { ip: '*', port: '*' }
  const colon = address.lastIndexOf(':')
  if (colon === -1) return { ip: address, port: '' }
  return { ip: address.slice(0, colon) || '*', port: address.slice(colon + 1) }
}

function socket(proto: string, state: string, local: string, peer: string, owner: { processName: string; pid: string }): Socket {
  const near = splitAddress(local)
  const far = splitAddress(peer)
  return { proto, state, localIp: near.ip, port: near.port, peerIp: far.ip, peerPort: far.port, ...owner }
}

function ssOwner(raw: string): { processName: string; pid: string } {
  const owners = [...raw.matchAll(/\("((?:[^"\\]|\\.)*)",pid=(\d+)/g)]
  if (!owners.length) return { processName: '-', pid: '' }
  return { processName: [...new Set(owners.map((owner) => owner[1]))].join(', '), pid: owners[0][2] }
}

function parseSs(lines: string[]): Socket[] {
  return lines.flatMap((line) => {
    const match = /^(tcp|udp)\S*\s+(\S+)\s+\d+\s+\d+\s+(\S+)\s+(\S+)\s*(.*)$/.exec(line.trim())
    if (!match) return []
    const [, proto, state, local, peer, rest] = match
    return [socket(proto.toUpperCase(), state, local, peer, ssOwner(rest))]
  })
}

function parseNetstat(lines: string[]): Socket[] {
  return lines.flatMap((line) => {
    const match = /^(tcp6?|udp6?)\s+\d+\s+\d+\s+(\S+)\s+(\S+)\s*(.*)$/.exec(line.trim())
    if (!match) return []
    const [, proto, local, peer, rest] = match
    // UDP rows usually have no state column.
    const state = /^([A-Z][A-Z0-9_]+)(?:\s+|$)/.exec(rest)
    const program = state ? rest.slice(state[0].length) : rest
    const owner = /^(\d+)\/(.+)$/.exec(program.trim())
    return [
      socket(proto.toUpperCase(), state?.[1] ?? 'UNCONN', local, peer, {
        processName: owner ? owner[2].trim() : '-',
        pid: owner ? owner[1] : '',
      }),
    ]
  })
}

function parseLsof(lines: string[]): Socket[] {
  return lines.flatMap((line) => {
    const parts = line.trim().split(/\s+/)
    const node = parts.findIndex((part, index) => index > 2 && (part === 'TCP' || part === 'UDP'))
    if (node === -1 || !parts[node + 1]) return []
    const [local, peer = '*'] = parts[node + 1].split('->')
    const state = /\(([A-Z0-9_]+)\)/.exec(line)?.[1] ?? (parts[node] === 'UDP' ? 'UNCONN' : '')
    const processName = parts[0].replace(/\\x([0-9a-f]{2})/gi, (_, hex) => String.fromCharCode(parseInt(hex, 16)))
    return [socket(parts[node], state, local, peer, { processName, pid: parts[1] })]
  })
}

/** Parses `ss -tunap`, `netstat -tunap` or `lsof -i -P -n` output. */
export function parsePorts(stdout: string): PortEntry[] {
  const { output, startTimes } = splitStartTimes(stdout)
  const lines = output.split('\n').filter((line) => line.trim())
  const header = lines[0]?.trim() ?? ''
  const parse = header.startsWith('COMMAND')
    ? parseLsof
    : header.startsWith('Netid')
      ? parseSs
      : parseNetstat
  return parse(lines).map((entry) => ({ ...entry, startTime: startTimes.get(entry.pid) ?? null }))
}
