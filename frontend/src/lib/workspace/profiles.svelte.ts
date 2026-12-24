// The saved hosts, shared by the session rail and the workspace labels.

import { listSessions } from '$lib/api/invoke'
import type { SessionFolder, SessionInfo } from '$lib/types'

export function flattenProfiles(folder: SessionFolder): SessionInfo[] {
  return [...(folder.items ?? []), ...(folder.folders ?? []).flatMap(flattenProfiles)]
}

export function createProfiles(list: () => Promise<SessionFolder> = listSessions) {
  let tree = $state.raw<SessionFolder | null>(null)
  let error = $state.raw('')
  const byId = $derived(new Map((tree ? flattenProfiles(tree) : []).map((item) => [item.id, item])))

  return {
    get tree() {
      return tree
    },
    get error() {
      return error
    },
    get count() {
      return byId.size
    },
    find: (id: string): SessionInfo | undefined => byId.get(id),
    async load() {
      try {
        tree = await list()
        error = ''
      } catch (reason) {
        error = String(reason)
      }
    },
  }
}

export type Profiles = ReturnType<typeof createProfiles>
