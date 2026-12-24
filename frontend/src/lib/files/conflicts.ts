/** Decides, before anything is transferred, what happens to existing destinations. */
import type { Existing, Policy, Stamp } from '$lib/api/files'

export type Choice = 'overwrite' | 'keepBoth' | 'skip'

export interface Answer {
  choice: Choice
  applyToAll: boolean
}

export interface Decision<T> {
  item: T
  policy: Policy
  expected?: Stamp
}

/** A folder, special file or a server without atomic rename cannot be overwritten. */
export function canOverwrite(existing: Existing): boolean {
  return existing.kind === 'file' && existing.canReplace
}

/**
 * Returns the transfers to queue. Skipped items are left out. Returns `null`
 * when the user cancels, in which case nothing at all should be transferred.
 */
export async function decide<T>(
  items: T[],
  existing: (Existing | null)[],
  ask: (item: T, existing: Existing, remaining: number) => Promise<Answer | null>,
): Promise<Decision<T>[] | null> {
  const decisions: Decision<T>[] = []
  let remembered: Choice | null = null
  for (let index = 0; index < items.length; index++) {
    const item = items[index]
    const found = existing[index]
    if (!found) {
      decisions.push({ item, policy: 'ask' })
      continue
    }
    let choice: Choice | null = remembered
    if (!choice || (choice === 'overwrite' && !canOverwrite(found))) {
      const remaining = existing.slice(index + 1).filter(Boolean).length
      const answer = await ask(item, found, remaining)
      if (!answer) return null
      choice = answer.choice
      if (choice === 'overwrite' && !canOverwrite(found)) return null
      if (answer.applyToAll) remembered = choice
    }
    if (choice === 'skip') continue
    decisions.push(
      choice === 'overwrite'
        ? { item, policy: 'overwrite', expected: { size: found.size, modified_ms: found.modifiedMs } }
        : { item, policy: 'keepBoth' },
    )
  }
  return decisions
}
