import { describe, it, expect } from 'vitest'
import { parseProcesses, MAX_COMMAND } from '$lib/tools/ps'
import { parsePorts, splitAddress } from '$lib/tools/ports'
import { formatKib, parentPath, parseFolderSizes, parsePartitions } from '$lib/tools/disk'
import { loadRates, parseLoadSample } from '$lib/tools/load'

// pid (comm) state, 18 numbers, then the start time.
const stat = (pid: number, comm: string, start: number) =>
  `${pid} (${comm}) S 1 ${pid} ${pid} 0 -1 4194560 10 0 0 0 1 2 0 0 20 -5 1 0 ${start} 1000 200`

const PROCPS = [
  '    PID    PPID USER                             %CPU %MEM    VSZ   RSS TT       STAT     TIME COMMAND',
  '      1       0 root                              0.0  0.0  21520 11124 ?        Ss   00:00:14 /sbin/init splash',
  '    200       1 jöhn                              12.5  1.5 500000 30000 pts/0    R+   01:02:03 /opt/My App/bin/ünï  --flag="a b"',
  '    201       1 root                                0    0      0     0 ?        S    00:00:00 echo __SLOPSSH_STAT__',
  '__SLOPSSH_STAT__',
  stat(1, 'systemd', 14),
  stat(200, 'ev) S 9 (il\nname', 987654),
  '',
].join('\n')

describe('parseProcesses', () => {
  it('reads procps columns, spaces, unicode and start times', () => {
    const [init, app, echo] = parseProcesses(PROCPS)
    expect(init).toMatchObject({ pid: '1', user: 'root', tty: '?', command: '/sbin/init splash', startTime: '14' })
    expect(app).toMatchObject({ user: 'jöhn', cpu: '12.5', command: '/opt/My App/bin/ünï  --flag="a b"', startTime: '987654' })
    expect(echo).toMatchObject({ command: 'echo __SLOPSSH_STAT__', startTime: null })
  })

  it('reads busybox columns without CPU and memory', () => {
    const rows = parseProcesses(
      'PID   PPID  USER     VSZ  RSS  TTY    STAT TIME  COMMAND\n    7     1 root      12m 1.2m 0,0    S     0:00 {weird name} sh -c x\n',
    )
    expect(rows).toEqual([
      expect.objectContaining({ pid: '7', vsz: '12m', cpu: '', command: '{weird name} sh -c x', startTime: null }),
    ])
  })

  it('reads the minimal busybox listing and bounds long commands', () => {
    const rows = parseProcesses(`PID   USER     TIME  COMMAND\n    1 root      0:01 ${'x'.repeat(5000)}\n`)
    expect(rows[0].command).toHaveLength(MAX_COMMAND)
    expect(rows[0].user).toBe('root')
  })

  it('returns nothing for an error message', () => {
    expect(parseProcesses('sh: ps: not found\n')).toEqual([])
  })
})

describe('parsePorts', () => {
  it('splits IPv6 and interface-scoped addresses at the last colon', () => {
    expect(splitAddress('[fe80::1%eth0]:546')).toEqual({ ip: '[fe80::1%eth0]', port: '546' })
    expect(splitAddress(':::22')).toEqual({ ip: '::', port: '22' })
    expect(splitAddress('*:*')).toEqual({ ip: '*', port: '*' })
  })

  it('reads ss output with names containing spaces and several owners', () => {
    const rows = parsePorts(
      [
        'Netid State  Recv-Q Send-Q Local Address:Port  Peer Address:Port Process',
        'tcp   LISTEN 0      511    [::]:80             [::]:*            users:(("nginx: master",pid=10,fd=6),("nginx: worker",pid=11,fd=6))',
        'udp   UNCONN 0      0      127.0.0.53%lo:53    0.0.0.0:*',
        '__SLOPSSH_STAT__',
        stat(10, 'nginx', 555),
      ].join('\n'),
    )
    expect(rows[0]).toMatchObject({ localIp: '[::]', port: '80', pid: '10', processName: 'nginx: master, nginx: worker', startTime: '555' })
    expect(rows[1]).toMatchObject({ proto: 'UDP', port: '53', processName: '-', pid: '', startTime: null })
  })

  it('reads netstat output, including UDP rows without a state', () => {
    const rows = parsePorts(
      [
        'Active Internet connections (servers and established)',
        'Proto Recv-Q Send-Q Local Address           Foreign Address         State       PID/Program name',
        'tcp        0      0 0.0.0.0:22              0.0.0.0:*               LISTEN      812/sshd: /usr/bin',
        'tcp6       0      0 ::1:631                 :::*                    LISTEN      -',
        'udp        0      0 0.0.0.0:68              0.0.0.0:*                           99/dhclient',
      ].join('\n'),
    )
    expect(rows.map((row) => [row.proto, row.state, row.localIp, row.port, row.pid, row.processName])).toEqual([
      ['TCP', 'LISTEN', '0.0.0.0', '22', '812', 'sshd: /usr/bin'],
      ['TCP6', 'LISTEN', '::1', '631', '', '-'],
      ['UDP', 'UNCONN', '0.0.0.0', '68', '99', 'dhclient'],
    ])
  })

  it('reads lsof output with escaped command names', () => {
    const rows = parsePorts(
      [
        'COMMAND   PID USER   FD   TYPE DEVICE SIZE/OFF NODE NAME',
        'My\\x20App 42 ann    3u  IPv6  12345      0t0  TCP [::1]:5000->[::1]:6000 (ESTABLISHED)',
      ].join('\n'),
    )
    expect(rows).toEqual([
      expect.objectContaining({ processName: 'My App', pid: '42', state: 'ESTABLISHED', port: '5000', peerPort: '6000' }),
    ])
  })
})

describe('disk parsing', () => {
  it('keeps spaces in sources and mount points', () => {
    const rows = parsePartitions(
      'Filesystem     1024-blocks  Used Available Capacity Mounted on\n//nas/My Share   1000   400       600      40% /mnt/my share\nnone 0 0 0 - /proc\n',
    )
    expect(rows[0]).toEqual({ filesystem: '//nas/My Share', size: 1000, used: 400, avail: 600, usePercent: 40, mount: '/mnt/my share' })
    expect(rows[1].usePercent).toBe(0)
  })

  it('sorts folder sizes and rejoins names containing newlines', () => {
    const rows = parseFolderSizes('4\t/srv/a\nnewline\n900\t/srv/big dir\n910\t/srv\n')
    expect(rows.map((row) => row.path)).toEqual(['/srv', '/srv/big dir', '/srv/a\nnewline'])
    expect(formatKib(910)).toBe('910 KiB')
    expect(formatKib(3 * 1024 * 1024)).toBe('3.0 GiB')
  })

  it('walks up absolute and relative paths', () => {
    expect([parentPath('/a/b'), parentPath('/a'), parentPath('/'), parentPath('./x'), parentPath('logs')]).toEqual(['/a', '/', '/', '.', '.'])
  })
})

describe('load sampling', () => {
  const sample = (idle: number, rx: number, sectors: number) =>
    parseLoadSample(
      [
        `cpu  100 0 100 ${idle} 0 0 0 0 0 0`,
        'MemTotal:        1000 kB',
        'MemAvailable:     250 kB',
        'SwapTotal:          0 kB',
        'SwapFree:           0 kB',
        'Inter-|   Receive                |  Transmit',
        ' face |bytes    packets errs drop fifo frame compressed multicast|bytes packets',
        `    lo: 999999 1 0 0 0 0 0 0 999999 1 0 0 0 0 0 0`,
        `  eth0:${rx} 1 0 0 0 0 0 0 ${rx * 2} 1 0 0 0 0 0 0`,
        ` 259 0 nvme0n1 1 0 ${sectors} 0 1 0 ${sectors} 0 0 0 0`,
        ` 259 1 nvme0n1p1 1 0 ${sectors} 0 1 0 ${sectors} 0 0 0 0`,
      ].join('\n'),
    )

  it('reads memory, skips loopback and partitions, and computes rates over real time', () => {
    const first = sample(800, 1000, 10)
    expect(first).toMatchObject({ memTotal: 1000, memUsed: 750, swapUsed: 0, netRx: 1000, diskRead: 5120 })
    const rates = loadRates(first, sample(900, 9000, 30), 4)
    expect(rates).toEqual({ cpu: 0, netRx: 2000, netTx: 4000, diskRead: 2560, diskWrite: 2560 })
  })

  it('never reports negative rates after counters reset', () => {
    expect(loadRates(sample(900, 9000, 30), sample(800, 1, 1), 2)).toMatchObject({ netRx: 0, diskRead: 0 })
  })
})
