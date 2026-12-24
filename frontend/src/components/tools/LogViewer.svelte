<script lang="ts">
  import { onDestroy, untrack } from 'svelte'
  import { toolCancel, toolLogPage, toolLogSearch, type LogMatch, type LogPage, type PageMode } from '$lib/api/tools'
  import { t } from '$lib/utils/i18n'
  import { errorText } from '$lib/tools/errors'
  import { appendPage, atEnd, atStart, fileChange, fromPage, prependPage, type LogBuffer } from '$lib/tools/logPager'
  import { createRequestScope } from '$lib/tools/requests'
  import { getCached, setCache } from '$lib/utils/toolCache'
  import LogLines from './LogLines.svelte'
  import PanelStatus from './shared/PanelStatus.svelte'

  const FOLLOW_MS = 2000
  const MAX_MATCHES = 1000

  let {
    sessionId,
    isVisible = true,
    canSearch = true,
    requestedPath = null,
  }: {
    sessionId: string
    isVisible?: boolean
    canSearch?: boolean
    /** A file another panel asked to open. */
    requestedPath?: string | null
  } = $props()

  const PRESETS = [
    { label: 'System Log', path: '/var/log/syslog' },
    { label: 'Messages', path: '/var/log/messages' },
    { label: 'Auth / Security', path: '/var/log/auth.log' },
    { label: 'Kernel (dmesg)', path: '/var/log/dmesg' },
    { label: 'Nginx Access', path: '/var/log/nginx/access.log' },
    { label: 'Nginx Error', path: '/var/log/nginx/error.log' },
    { label: 'Apache Error', path: '/var/log/apache2/error.log' },
  ]

  const cacheKey = untrack(() => `${sessionId}:log`)
  const cached = getCached<{ path: string; buffer: LogBuffer; sampledAt: number }>(cacheKey, 10 * 60_000)
  const reuse = untrack(() => !requestedPath || requestedPath === cached?.path) ? cached : null

  let logPath = $state(untrack(() => requestedPath) ?? cached?.path ?? '/var/log/syslog')
  /** The file the buffer belongs to; the input may have been edited since. */
  let openPath = $state(reuse?.path ?? '')
  let buffer = $state.raw<LogBuffer | null>(reuse?.buffer ?? null)
  let sampledAt = $state<number | null>(reuse?.sampledAt ?? null)
  let error = $state('')
  let notice = $state('')
  let loading = $state(false)
  let follow = $state(false)
  let selected = $state<number | null>(null)

  let query = $state('')
  let searchedQuery = $state('')
  let matches = $state.raw<LogMatch[]>([])
  let nextOffset = $state<number | null>(null)
  let searching = $state(false)
  let searched = $state(false)
  let searchNote = $state('')

  // Separate scopes so that a follow poll never cancels a running search.
  const pageScope = untrack(() => createRequestScope(sessionId, toolCancel))
  const searchScope = untrack(() => createRequestScope(sessionId, toolCancel))
  onDestroy(() => {
    pageScope.dispose()
    searchScope.dispose()
  })

  function commit(path: string, next: LogBuffer) {
    openPath = path
    buffer = next
    sampledAt = Date.now()
    error = ''
    setCache(cacheKey, { path, buffer: next, sampledAt })
  }

  async function page(
    path: string,
    mode: PageMode,
    offset: number,
    apply: (page: LogPage) => void | Promise<void>,
  ) {
    if (!isVisible) return
    loading = true
    try {
      const result = await pageScope.run((requestId) => toolLogPage(sessionId, requestId, path, mode, offset))
      if (result) await apply(result)
    } catch (e) {
      error = errorText(e)
      follow = false
    } finally {
      loading = pageScope.pending() > 0
    }
  }

  function show(mode: 'tail' | 'around', offset = 0, path = openPath) {
    pageScope.cancelAll()
    notice = ''
    error = ''
    selected = mode === 'around' ? offset : null
    if (mode === 'around') follow = false
    return page(path, mode, offset, (result) => commit(path, fromPage(result)))
  }

  function open() {
    const path = logPath.trim() ? logPath : ''
    if (!path) return
    if (path !== openPath) {
      searchScope.cancelAll()
      resetSearch()
      buffer = null
      sampledAt = null
      openPath = path
    }
    show('tail', 0, path)
  }

  function older() {
    if (!buffer) return
    follow = false
    const current = buffer
    page(openPath, 'before', current.start, (result) => {
      if (fileChange(current, result)) return reload('remoteTools.logChanged')
      commit(openPath, prependPage(current, result))
    })
  }

  function newer() {
    if (!buffer) return
    const current = buffer
    page(openPath, 'after', current.end, (result) => {
      if (fileChange(current, result)) return reload('remoteTools.logChanged')
      commit(openPath, appendPage(current, result))
    })
  }

  async function reload(message: string) {
    const stillFollowing = follow
    // Match offsets stay valid unless the file itself was replaced or cut.
    if (message !== 'remoteTools.logSkipped') resetSearch()
    await show('tail')
    notice = t(message)
    follow = stillFollowing
  }

  async function poll() {
    if (loading) return
    if (!buffer) return show('tail')
    const current = buffer
    await page(openPath, 'after', current.end, (result) => {
      const change = fileChange(current, result)
      if (change) return reload(change === 'rotated' ? 'remoteTools.logRotated' : 'remoteTools.logTruncated')
      const next = appendPage(current, result)
      // Following shows the newest lines, so skip ahead after a large burst.
      if (!atEnd(next)) return reload('remoteTools.logSkipped')
      commit(openPath, next)
    })
  }

  function toggleFollow() {
    follow = !follow
    if (follow) {
      selected = null
      show('tail')
    }
  }

  $effect(() => {
    if (!follow || !isVisible) return
    const timer = setInterval(poll, FOLLOW_MS)
    return () => clearInterval(timer)
  })

  // Loads on first display, and cancels everything outstanding when hidden.
  $effect(() => {
    const active = isVisible
    const requested = requestedPath
    untrack(() => {
      if (!active) {
        pageScope.cancelAll()
        searchScope.cancelAll()
      } else if (requested && requested !== openPath) {
        logPath = requested
        open()
      } else if (!buffer && !error && logPath.trim()) {
        open()
      }
    })
  })

  function resetSearch() {
    matches = []
    nextOffset = null
    searched = false
    searchNote = ''
  }

  async function search(from = 0) {
    if (!query || !openPath || searching || !isVisible) return
    searching = true
    searchNote = ''
    if (from === 0) {
      resetSearch()
      searchedQuery = query
    }
    const path = openPath
    try {
      const result = await searchScope.run((requestId) => toolLogSearch(sessionId, requestId, path, searchedQuery, from))
      if (!result) {
        searchNote = t('remoteTools.searchCancelled')
        return
      }
      matches = [...matches, ...result.matches].slice(-MAX_MATCHES)
      nextOffset = result.nextOffset
      searched = true
      if (result.timedOut) searchNote = t('remoteTools.partial')
    } catch (e) {
      searchNote = errorText(e)
    } finally {
      searching = false
    }
  }

  function applyPreset(event: Event) {
    const value = (event.target as HTMLSelectElement).value
    if (value) {
      logPath = value
      open()
    }
  }
</script>

<div class="log-viewer" role="region" aria-label={t('tools.logs')}>
  <div class="toolbar">
    <select onchange={applyPreset} aria-label={t('remoteTools.presets')}>
      <option value="">{t('remoteTools.presets')}</option>
      {#each PRESETS as preset}
        <option value={preset.path}>{preset.label} ({preset.path})</option>
      {/each}
    </select>
    <input
      type="text"
      class="grow"
      bind:value={logPath}
      aria-label={t('tools.logPath')}
      onkeydown={(e) => { if (e.key === 'Enter') open() }}
    />
    <button type="button" onclick={open} disabled={!logPath.trim()}>{t('remoteTools.load')}</button>
    <button type="button" onclick={older} disabled={!buffer || loading || atStart(buffer)}>{t('remoteTools.older')}</button>
    <button type="button" onclick={newer} disabled={!buffer || loading || atEnd(buffer)}>{t('remoteTools.newer')}</button>
    <button type="button" onclick={() => show('tail')} disabled={!openPath}>{t('remoteTools.latest')}</button>
    <button type="button" class:active={follow} aria-pressed={follow} onclick={toggleFollow} disabled={!openPath}>
      {t('remoteTools.follow')}
    </button>
  </div>

  <div class="toolbar">
    {#if canSearch}
      <input
        type="search"
        class="grow"
        bind:value={query}
        placeholder={t('remoteTools.searchWholeFile')}
        aria-label={t('remoteTools.searchWholeFile')}
        onkeydown={(e) => { if (e.key === 'Enter') search() }}
      />
      {#if searching}
        <button type="button" onclick={searchScope.cancelAll}>{t('remoteTools.cancelSearch')}</button>
      {:else}
        <button type="button" onclick={() => search()} disabled={!query || !openPath}>{t('tools.searchInFiles')}</button>
      {/if}
    {:else}
      <span class="hint">{t('remoteTools.searchUnsupported')}</span>
    {/if}
  </div>

  {#if error}
    <div class="error-banner" role="alert">{error}</div>
  {/if}

  <PanelStatus
    {sampledAt}
    failed={!!error}
    {isVisible}
    notes={[notice, buffer && t('remoteTools.fileSize', { bytes: buffer.size.toLocaleString() })]}
  />

  <div class="body">
    {#if searched || searching || searchNote}
      <div class="matches" aria-label={t('remoteTools.searchResults')}>
        <div class="matches-status" role="status">
          {searching ? t('remoteTools.searching') : t('tools.matches', { count: String(matches.length) })}
          {#if searchNote}<div>{searchNote}</div>{/if}
        </div>
        {#each matches as match (match.offset)}
          <button
            type="button"
            class="match"
            class:active={selected === match.offset}
            onclick={() => show('around', match.offset)}
          >
            {match.text}{match.truncated ? '…' : ''}
          </button>
        {/each}
        {#if nextOffset !== null}
          <button type="button" onclick={() => search(nextOffset!)} disabled={searching}>{t('remoteTools.moreMatches')}</button>
        {/if}
      </div>
    {/if}

    <LogLines lines={buffer?.lines ?? []} {selected} {follow} />
  </div>

  {#if buffer && !buffer.lines.length}
    <div class="empty-state">{t('remoteTools.emptyFile')}</div>
  {/if}
</div>

<style>
  .log-viewer {
    display: flex;
    flex-direction: column;
    height: 100%;
    background: var(--bg-tertiary);
    color: var(--text-primary);
    overflow: hidden;
  }

  .toolbar {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    padding: 6px 12px;
    align-items: center;
    background: var(--bg-secondary);
    border-bottom: 1px solid var(--border-primary);
    flex-shrink: 0;
  }

  input,
  select,
  button {
    background: var(--bg-primary);
    border: 1px solid var(--border-primary);
    border-radius: 4px;
    color: var(--text-primary);
    padding: 4px 8px;
    font-size: 11px;
  }

  select {
    max-width: 140px;
  }

  .grow {
    flex: 1;
    min-width: 160px;
    font-family: 'JetBrains Mono', monospace;
  }

  button {
    cursor: pointer;
    white-space: nowrap;
  }

  button.active {
    background: var(--accent-bg);
    border-color: var(--border-active);
  }

  button:disabled {
    opacity: 0.5;
    cursor: not-allowed;
  }

  input:focus-visible,
  select:focus-visible,
  button:focus-visible {
    outline: 2px solid var(--accent);
  }

  .hint {
    font-size: 11px;
    color: var(--text-secondary);
  }

  .error-banner {
    background: var(--error-bg);
    color: var(--error);
    padding: 6px 12px;
    font-size: 12px;
  }

  .body {
    flex: 1;
    display: flex;
    min-height: 0;
  }

  .matches {
    width: 280px;
    flex-shrink: 0;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    border-right: 1px solid var(--border-primary);
  }

  .matches-status {
    padding: 4px 8px;
    font-size: 11px;
    color: var(--text-secondary);
  }

  .match {
    flex-shrink: 0;
    text-align: left;
    border-width: 0 0 1px;
    border-radius: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    font-family: 'JetBrains Mono', monospace;
  }

  .empty-state {
    text-align: center;
    color: var(--text-tertiary);
    padding: 24px;
    font-size: 13px;
  }
</style>
