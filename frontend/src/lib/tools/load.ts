export interface LoadSample {
  cpuIdle: number
  cpuTotal: number
  /** Kibibytes. */
  memTotal: number
  memUsed: number
  swapTotal: number
  swapUsed: number
  /** Cumulative bytes. */
  netRx: number
  netTx: number
  diskRead: number
  diskWrite: number
}

const VIRTUAL_INTERFACE = /^(lo|veth|docker|br-|virbr)/
const WHOLE_DISK = /^(?:[shv]d[a-z]+|xvd[a-z]+|nvme\d+n\d+|mmcblk\d+)$/

/** Parses the load snapshot: `/proc/stat`, `meminfo`, `net/dev` and `diskstats`. */
export function parseLoadSample(stdout: string): LoadSample {
  const sample: LoadSample = {
    cpuIdle: 0, cpuTotal: 0, memTotal: 0, memUsed: 0, swapTotal: 0, swapUsed: 0,
    netRx: 0, netTx: 0, diskRead: 0, diskWrite: 0,
  }
  const memory = new Map<string, number>()
  for (const line of stdout.split('\n')) {
    const parts = line.trim().split(/\s+/)
    if (parts[0] === 'cpu') {
      // Guest time is already counted in user time.
      const ticks = parts.slice(1, 9).map(Number)
      sample.cpuTotal = ticks.reduce((sum, value) => sum + value, 0)
      sample.cpuIdle = (ticks[3] || 0) + (ticks[4] || 0)
    } else if (/^\w+:$/.test(parts[0]) && parts[2] === 'kB') {
      memory.set(parts[0].slice(0, -1), Number(parts[1]))
    } else if (/^\s*[^\s:]+:\s*\d/.test(line)) {
      const colon = line.indexOf(':')
      if (VIRTUAL_INTERFACE.test(line.slice(0, colon).trim())) continue
      const counters = line.slice(colon + 1).trim().split(/\s+/).map(Number)
      if (counters.length < 9) continue
      sample.netRx += counters[0]
      sample.netTx += counters[8]
    } else if (parts.length >= 14 && WHOLE_DISK.test(parts[2])) {
      // Sector counts are always in 512 byte units.
      sample.diskRead += Number(parts[5]) * 512
      sample.diskWrite += Number(parts[9]) * 512
    }
  }
  const available =
    memory.get('MemAvailable') ??
    (memory.get('MemFree') ?? 0) + (memory.get('Buffers') ?? 0) + (memory.get('Cached') ?? 0)
  sample.memTotal = memory.get('MemTotal') ?? 0
  sample.memUsed = Math.max(0, sample.memTotal - available)
  sample.swapTotal = memory.get('SwapTotal') ?? 0
  sample.swapUsed = Math.max(0, sample.swapTotal - (memory.get('SwapFree') ?? 0))
  return sample
}

export function percent(used: number, total: number): number {
  return total > 0 ? Math.round((used / total) * 100) : 0
}

export interface LoadRates {
  cpu: number
  netRx: number
  netTx: number
  diskRead: number
  diskWrite: number
}

export function loadRates(previous: LoadSample, next: LoadSample, seconds: number): LoadRates {
  const total = next.cpuTotal - previous.cpuTotal
  const busy = total - (next.cpuIdle - previous.cpuIdle)
  const rate = (key: 'netRx' | 'netTx' | 'diskRead' | 'diskWrite') =>
    seconds > 0 ? Math.max(0, (next[key] - previous[key]) / seconds) : 0
  return {
    cpu: total > 0 ? Math.min(100, Math.max(0, percent(busy, total))) : 0,
    netRx: rate('netRx'),
    netTx: rate('netTx'),
    diskRead: rate('diskRead'),
    diskWrite: rate('diskWrite'),
  }
}

export function formatBytes(bytes: number): string {
  if (bytes < 1) return '0 B'
  const units = ['B', 'KB', 'MB', 'GB', 'TB']
  const index = Math.min(units.length - 1, Math.floor(Math.log(bytes) / Math.log(1024)))
  return `${(bytes / 1024 ** index).toFixed(1)} ${units[index]}`
}
