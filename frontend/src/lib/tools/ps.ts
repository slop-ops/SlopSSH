import { splitStartTimes } from './procStat'

export interface ProcessEntry {
  pid: string
  ppid: string
  user: string
  cpu: string
  mem: string
  vsz: string
  rss: string
  tty: string
  stat: string
  time: string
  command: string
  /** Identifies this process even if its PID is reused. */
  startTime: string | null
}

export const MAX_COMMAND = 1000

const COLUMNS: Record<string, keyof ProcessEntry> = {
  PID: 'pid',
  PPID: 'ppid',
  USER: 'user',
  '%CPU': 'cpu',
  '%MEM': 'mem',
  VSZ: 'vsz',
  RSS: 'rss',
  TT: 'tty',
  TTY: 'tty',
  STAT: 'stat',
  TIME: 'time',
  COMMAND: 'command',
  CMD: 'command',
  ARGS: 'command',
}

/**
 * Parses `ps` output from procps or busybox. Columns are read from the header;
 * only the last one, the command, may contain spaces.
 */
export function parseProcesses(stdout: string): ProcessEntry[] {
  const { output, startTimes } = splitStartTimes(stdout)
  const lines = output.split('\n')
  const headerIndex = lines.findIndex((line) => /(^|\s)PID(\s|$)/.test(line))
  if (headerIndex === -1) return []
  const header = lines[headerIndex].trim().split(/\s+/)
  const row = new RegExp(`^\\s*${'(\\S+)\\s+'.repeat(header.length - 1)}(.*)$`)

  const processes: ProcessEntry[] = []
  for (const line of lines.slice(headerIndex + 1)) {
    const match = row.exec(line)
    if (!match) continue
    const entry: ProcessEntry = {
      pid: '', ppid: '', user: '', cpu: '', mem: '', vsz: '', rss: '',
      tty: '', stat: '', time: '', command: '', startTime: null,
    }
    header.forEach((name, index) => {
      const key = COLUMNS[name]
      if (key) entry[key] = match[index + 1]
    })
    if (!/^\d+$/.test(entry.pid)) continue
    entry.command = entry.command.trim().slice(0, MAX_COMMAND)
    entry.startTime = startTimes.get(entry.pid) ?? null
    processes.push(entry)
  }
  return processes
}
