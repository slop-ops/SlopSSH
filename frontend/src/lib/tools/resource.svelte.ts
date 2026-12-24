import { untrack } from 'svelte'
import { getCached, setCache } from '$lib/utils/toolCache'
import { errorText } from './errors'
import type { RequestScope } from './requests'

/** Cached results are shown with a stale label rather than thrown away. */
const CACHE_TTL = 10 * 60_000

/**
 * One sampled remote value. It loads when its panel first becomes visible,
 * polls only while visible, and stops polling after a failure.
 */
export function createResource<T>(options: {
  scope: RequestScope
  cacheKey: string
  fetch: (requestId: string) => Promise<T>
  active: () => boolean
  refreshSecs?: () => number
}) {
  const cached = getCached<{ data: T; sampledAt: number }>(options.cacheKey, CACHE_TTL)
  let data = $state.raw<T | null>(cached?.data ?? null)
  let sampledAt = $state<number | null>(cached?.sampledAt ?? null)
  let loading = $state(false)
  let error = $state('')

  async function load() {
    if (loading || !options.active()) return
    loading = true
    error = ''
    try {
      const result = await options.scope.run(options.fetch)
      if (result !== null) {
        data = result
        sampledAt = Date.now()
        setCache(options.cacheKey, { data, sampledAt })
      }
    } catch (failure) {
      error = errorText(failure)
    } finally {
      loading = false
    }
  }

  $effect(() => {
    const active = options.active()
    untrack(() => {
      if (!active) options.scope.cancelAll()
      else if (sampledAt === null && !error) load()
    })
  })

  $effect(() => {
    const seconds = options.refreshSecs?.() ?? 0
    if (!options.active() || seconds <= 0 || error) return
    const timer = setInterval(load, seconds * 1000)
    return () => clearInterval(timer)
  })

  return {
    get data() { return data },
    get sampledAt() { return sampledAt },
    get loading() { return loading },
    get error() { return error },
    set error(value: string) { error = value },
    load,
  }
}
