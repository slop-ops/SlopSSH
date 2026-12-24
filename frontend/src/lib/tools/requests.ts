import { onSessionCleared } from '$lib/utils/toolCache'

/** The outstanding tool requests of one panel. */
export interface RequestScope {
  /**
   * Runs a cancellable request. Resolves to `null`, never rejects, when the
   * request was cancelled or belongs to a connection that has since been reset.
   */
  run<T>(start: (requestId: string) => Promise<T>): Promise<T | null>
  cancelAll(): void
  dispose(): void
  pending(): number
}

export function createRequestScope(
  sessionId: string,
  cancel: (requestId: string) => Promise<void>,
): RequestScope {
  const active = new Map<string, () => void>()

  function cancelAll() {
    for (const [requestId, abandon] of [...active]) {
      active.delete(requestId)
      abandon()
      cancel(requestId).catch(() => {})
    }
  }

  const unsubscribe = onSessionCleared((cleared) => {
    if (cleared === sessionId) cancelAll()
  })

  return {
    async run<T>(start: (requestId: string) => Promise<T>): Promise<T | null> {
      const requestId = crypto.randomUUID()
      const abandoned = new Promise<null>((resolve) => active.set(requestId, () => resolve(null)))
      try {
        const value = await Promise.race([start(requestId), abandoned])
        return active.has(requestId) ? value : null
      } catch (error) {
        if (active.has(requestId)) throw error
        return null
      } finally {
        active.delete(requestId)
      }
    },
    cancelAll,
    dispose() {
      cancelAll()
      unsubscribe()
    },
    pending: () => active.size,
  }
}
