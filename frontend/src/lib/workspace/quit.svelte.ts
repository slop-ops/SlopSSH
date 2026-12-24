// Quitting ends shells, transfers and editor buffers. This asks first when
// something would be lost, and saves the layout on the way out.

export interface UnsavedFile {
  sessionId: string
  path: string
}

export interface QuitRisk {
  files: UnsavedFile[]
  /** Transfers that have not finished, committing ones included. */
  transfers: number
}

export interface QuitDeps {
  answer(prompting: boolean): Promise<void>
  confirm(): Promise<void>
  unsaved(): UnsavedFile[]
  activeTransfers(): Promise<number>
  /** Writes the workspace layout. */
  flush(): Promise<void>
  /** Longest wait for the queue or the disk before going on without them. */
  patience?: number
}

export function createQuitGuard(deps: QuitDeps) {
  const patience = deps.patience ?? 2000
  let risk = $state.raw<QuitRisk | null>(null)

  /** A step that hangs or fails must not stop the user from quitting. */
  function bounded<T>(work: Promise<T>, fallback: T): Promise<T> {
    return new Promise((resolve) => {
      const timer = setTimeout(() => resolve(fallback), patience)
      work.then(resolve, () => resolve(fallback)).finally(() => clearTimeout(timer))
    })
  }

  const flush = () => bounded(deps.flush(), undefined)

  async function proceed() {
    risk = null
    await flush()
    await deps.confirm()
  }

  return {
    get risk() {
      return risk
    },
    flush,
    proceed,
    cancel() {
      risk = null
    },
    async requested() {
      const transfers = await bounded(deps.activeTransfers(), 0)
      const files = deps.unsaved()
      const found = files.length || transfers ? { files, transfers } : null
      risk = found
      // Unanswered, the backend quits on its own after a few seconds.
      await bounded(deps.answer(found !== null), undefined)
      if (!found) await proceed()
    },
  }
}

export type QuitGuard = ReturnType<typeof createQuitGuard>
