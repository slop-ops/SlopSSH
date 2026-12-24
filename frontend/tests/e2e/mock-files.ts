/** Desktop commands for the file browser flows; enabled by `window.__filesFixture`. */
import { emit } from '@tauri-apps/api/event'

interface Spec {
  id: string
  sessionId: string
  direction: string
  sourcePath: string
  destDir: string
  name: string
  policy: string
}

export interface FilesFixture {
  enqueued: Spec[]
  removed: string[]
  /** What `transfer_list` reports at startup. */
  transfers?: unknown[]
  snapshots?: string[]
}

declare global {
  interface Window {
    __filesFixture?: FilesFixture
  }
}

const entry = (dir: string, name: string, size = 12) => ({
  name,
  path: `${dir}/${name}`,
  isDir: false,
  isFile: true,
  isSymlink: false,
  size,
  modified: 1000,
  permissions: 0o644,
})

/** Returns `undefined` for commands this fixture does not handle. */
export async function filesCommand(command: string, args: unknown): Promise<{ value: unknown } | undefined> {
  const fixture = window.__filesFixture
  if (!fixture) {
    // Every page asks for these, whatever the test is about.
    if (command === 'transfer_list' || command === 'transfer_partials') return { value: [] }
    return
  }
  const input = args as Record<string, unknown>
  switch (command) {
    case 'ssh_connect':
      return { value: { session_id: 'test-host', host_key_status: 'known', host_key_fingerprint: null } }
    case 'ssh_open_shell':
    case 'ssh_write_shell':
    case 'ssh_resize_shell':
    case 'ssh_close_shell':
    case 'sftp_connect':
      return { value: null }
    case 'sftp_home':
      return { value: '/srv/remote' }
    case 'sftp_list_dir':
      return { value: [entry('/srv/remote', 'report.txt'), entry('/srv/remote', 'second.txt')] }
    case 'local_get_home':
      return { value: '/home/me' }
    case 'local_get_drives':
      return { value: [] }
    case 'local_list_dir':
      return { value: [entry('/home/me', 'report.txt', 20)] }
    case 'transfer_list':
      return { value: fixture.transfers ?? [] }
    case 'transfer_partials':
      return { value: [] }
    case 'transfer_retry_snapshot':
      fixture.snapshots = [...(fixture.snapshots ?? []), input.transferId as string]
      return { value: null }
    case 'transfer_inspect':
      return {
        value: (input.names as string[]).map(() => ({
          kind: 'file',
          size: 12,
          modifiedMs: 1000,
          linkTarget: null,
          canReplace: true,
        })),
      }
    case 'transfer_enqueue': {
      const spec = input.spec as Spec
      fixture.enqueued.push(spec)
      await emit('transfer-update', {
        id: spec.id,
        session_id: spec.sessionId,
        direction: 'Upload',
        source_path: spec.sourcePath,
        dest_path: `${spec.destDir}/${spec.name}`,
        status: 'Committed',
        bytes_transferred: 20,
        total_bytes: 20,
        speed_bps: 0,
        error: null,
        seq: 1,
      })
      return { value: null }
    }
    case 'sftp_remove':
      fixture.removed.push(input.path as string)
      return { value: null }
    case 'editor_open':
      return {
        value: {
          text: 'first line\n',
          format: { encoding: 'utf-8', lineEnding: 'lf' },
          version: { size: 11, modifiedMs: 1000, sha256: 'a' },
          linkTarget: null,
        },
      }
    case 'editor_save':
      return { value: { status: 'conflict', current: { size: 9, modifiedMs: 2000, sha256: 'b' } } }
  }
}
