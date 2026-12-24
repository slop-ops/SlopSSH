// The password dialog as a promise. Hosts that need one at the same time wait
// their turn instead of replacing each other's dialog.

import type { Credentials } from './connections.svelte'

export function createPasswordPrompt() {
  let request = $state.raw<{ id: string; answer: (credentials: Credentials | null) => void } | null>(null)
  let previous: Promise<unknown> = Promise.resolve()

  return {
    get request() {
      return request
    },
    ask(id: string): Promise<Credentials | null> {
      const next = previous.then(
        () =>
          new Promise<Credentials | null>((resolve) => {
            request = {
              id,
              answer: (credentials) => {
                request = null
                resolve(credentials)
              },
            }
          }),
      )
      previous = next
      return next
    },
  }
}
