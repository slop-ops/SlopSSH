/** Small per-session cache for tool panel results, bounded with LRU eviction. */
const cache = new Map<string, { data: unknown; timestamp: number }>()
const clearListeners = new Set<(sessionId: string) => void>()

const DEFAULT_TTL = 60_000
export const MAX_ENTRIES = 32

export function getCached<T>(key: string, ttl: number = DEFAULT_TTL): T | null {
  const entry = cache.get(key)
  if (!entry) return null
  if (Date.now() - entry.timestamp > ttl) {
    cache.delete(key)
    return null
  }
  // Map order is the eviction order, so a read moves the entry to the back.
  cache.delete(key)
  cache.set(key, entry)
  return entry.data as T
}

export function setCache(key: string, data: unknown): void {
  cache.delete(key)
  cache.set(key, { data, timestamp: Date.now() })
  while (cache.size > MAX_ENTRIES) {
    const oldest = cache.keys().next()
    if (oldest.done) break
    cache.delete(oldest.value)
  }
}

export function clearCache(key: string): void {
  cache.delete(key)
}

/** Drops everything known about a connection and tells its users to do the same. */
export function clearSessionCache(sessionId: string): void {
  const prefix = `${sessionId}:`
  for (const key of [...cache.keys()]) {
    if (key.startsWith(prefix)) {
      cache.delete(key)
    }
  }
  for (const listener of clearListeners) listener(sessionId)
}

export function onSessionCleared(listener: (sessionId: string) => void): () => void {
  clearListeners.add(listener)
  return () => clearListeners.delete(listener)
}
