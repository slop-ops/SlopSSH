<script lang="ts">
  import { onDestroy, untrack } from 'svelte'
  import { searchRemoteFiles, toolCancel, type FoundEntry } from '$lib/api/tools'
  import { t } from '$lib/utils/i18n'
  import { parentPath } from '$lib/tools/disk'
  import { errorText } from '$lib/tools/errors'
  import { createRequestScope } from '$lib/tools/requests'
  import { getCached, setCache } from '$lib/utils/toolCache'
  import PanelStatus from './shared/PanelStatus.svelte'

  let {
    sessionId,
    isVisible = true,
    onViewLog,
    onOpenFile,
    onRevealInFiles,
    onOpenTerminal,
  }: {
    sessionId: string
    isVisible?: boolean
    onViewLog?: (path: string) => void
    onOpenFile?: (sessionId: string, path: string) => void
    onRevealInFiles?: (sessionId: string, dir: string) => void
    onOpenTerminal?: (sessionId: string, dir: string) => void
  } = $props()

  interface Cached {
    dir: string
    pattern: string
    content: string
    max: number
    results: FoundEntry[]
    notes: string[]
    sampledAt: number
  }

  const cacheKey = untrack(() => `${sessionId}:search`)
  const cached = getCached<Cached>(cacheKey, 10 * 60_000)

  let searchDir = $state(cached?.dir ?? '/')
  let pattern = $state(cached?.pattern ?? '')
  let contentFilter = $state(cached?.content ?? '')
  let maxResults = $state(cached?.max ?? 100)
  let results = $state.raw<FoundEntry[]>(cached?.results ?? [])
  let notes = $state.raw<string[]>(cached?.notes ?? [])
  let sampledAt = $state<number | null>(cached?.sampledAt ?? null)
  let loading = $state(false)
  let error = $state('')

  const scope = untrack(() => createRequestScope(sessionId, toolCancel))
  onDestroy(scope.dispose)

  $effect(() => {
    if (!isVisible) untrack(() => scope.cancelAll())
  })

  async function searchFiles() {
    if (!pattern.trim() || !sessionId || loading || !isVisible) return
    loading = true
    error = ''
    results = []
    notes = []
    sampledAt = null
    try {
      const result = await scope.run((requestId) =>
        searchRemoteFiles(sessionId, requestId, searchDir, pattern, contentFilter, maxResults),
      )
      if (!result) {
        notes = [t('remoteTools.searchCancelled')]
        return
      }
      results = result.entries
      sampledAt = Date.now()
      notes = [
        result.truncated ? t('remoteTools.resultsTruncated') : '',
        result.timedOut ? t('remoteTools.partial') : '',
        result.denied ? t('remoteTools.someDenied') : '',
      ]
      setCache(cacheKey, { dir: searchDir, pattern, content: contentFilter, max: maxResults, results, notes, sampledAt })
    } catch (e) {
      error = errorText(e)
    } finally {
      loading = false
    }
  }

  function searchByName() {
    contentFilter = ''
    searchFiles()
  }

  const directoryOf = (entry: FoundEntry) => (entry.isDir ? entry.path : parentPath(entry.path))
</script>

<div class="search-panel" role="region" aria-label="File search">
  <div class="toolbar">
    <div class="search-fields">
      <div class="field-row">
        <label for="search-directory">{t('tools.directory')}</label>
        <input
          id="search-directory"
          type="text"
          bind:value={searchDir}
          class="input"
          onkeydown={(e) => { if (e.key === 'Enter') searchByName() }}
        />
      </div>
      <div class="field-row">
        <label for="search-namePattern">{t('tools.namePattern')}</label>
        <input
          id="search-namePattern"
          type="text"
          bind:value={pattern}
          placeholder={t('tools.namePlaceholder')}
          class="input"
          onkeydown={(e) => { if (e.key === 'Enter') searchByName() }}
        />
      </div>
      <div class="field-row">
        <label for="search-contentPattern">{t('tools.contentPattern')}</label>
        <input
          id="search-contentPattern"
          type="text"
          bind:value={contentFilter}
          placeholder={t('tools.contentPlaceholder')}
          class="input"
          onkeydown={(e) => { if (e.key === 'Enter') searchFiles() }}
        />
      </div>
    </div>
    <div class="search-actions">
      <button class="action-btn primary" onclick={searchFiles} disabled={loading || !pattern.trim()}>
        {loading ? '...' : t('tools.searchInFiles')}
      </button>
      {#if loading}
        <button type="button" class="action-btn" onclick={scope.cancelAll}>{t('common.cancel')}</button>
      {/if}
    </div>
  </div>

  {#if error}
    <div class="error" role="alert">{error}</div>
  {/if}

  <div class="results-header">
    <span class="results-count">{t('tools.resultsCount', { count: String(results.length) })}</span>
    <select bind:value={maxResults} class="limit-select">
      <option value={50}>50</option>
      <option value={100}>100</option>
      <option value={500}>500</option>
      <option value={1000}>1000</option>
    </select>
  </div>

  <PanelStatus {sampledAt} failed={!!error} {isVisible} staleAfterMs={5 * 60_000} {notes} />

  <div class="results">
    {#each results as entry, i (i)}
      <div class="result-item">
        <span class="result-num">{i + 1}</span>
        <span class="result-path" title={entry.path}>{entry.path}{entry.isDir ? '/' : ''}</span>
        <span class="result-actions">
          {#if !entry.isDir && onViewLog}
            <button type="button" onclick={() => onViewLog(entry.path)}>{t('remoteTools.viewInLogs')}</button>
          {/if}
          {#if !entry.isDir && onOpenFile}
            <button type="button" onclick={() => onOpenFile(sessionId, entry.path)}>{t('remoteTools.openFile')}</button>
          {/if}
          {#if onRevealInFiles}
            <button type="button" onclick={() => onRevealInFiles(sessionId, directoryOf(entry))}>{t('remoteTools.revealInFiles')}</button>
          {/if}
          {#if onOpenTerminal}
            <button type="button" onclick={() => onOpenTerminal(sessionId, directoryOf(entry))}>{t('remoteTools.openTerminalHere')}</button>
          {/if}
        </span>
      </div>
    {/each}

    {#if results.length === 0 && !loading && !error}
      <div class="empty">{sampledAt === null ? t('tools.enterPattern') : t('tools.noResults')}</div>
    {/if}
  </div>
</div>

<style>
  .search-panel {
    display: flex;
    flex-direction: column;
    height: 100%;
    background: var(--bg-tertiary);
  }

  .toolbar {
    display: flex;
    gap: 12px;
    padding: 8px 12px;
    border-bottom: 1px solid var(--border-primary);
    align-items: flex-end;
  }

  .search-fields {
    flex: 1;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .field-row {
    display: flex;
    align-items: center;
    gap: 8px;
  }

  .field-row label {
    font-size: 11px;
    color: var(--text-tertiary);
    min-width: 50px;
    text-transform: uppercase;
    letter-spacing: 0.5px;
  }

  .input {
    flex: 1;
    background: var(--bg-secondary);
    border: 1px solid var(--border-primary);
    border-radius: 4px;
    padding: 4px 8px;
    color: var(--text-primary);
    font-size: 12px;
    font-family: 'JetBrains Mono', monospace;
    outline: none;
  }

  .input:focus {
    border-color: var(--border-active);
  }

  .search-actions {
    flex-shrink: 0;
  }

  .action-btn {
    background: transparent;
    border: 1px solid var(--border-primary);
    color: var(--text-secondary);
    padding: 5px 16px;
    border-radius: 4px;
    cursor: pointer;
    font-size: 12px;
    white-space: nowrap;
  }

  .action-btn:hover {
    background: var(--bg-hover);
    color: var(--text-primary);
  }

  .action-btn.primary {
    background: var(--accent-bg);
    border-color: var(--border-active);
    color: var(--accent);
  }

  .action-btn.primary:hover {
    background: var(--accent-bg);
  }

  .action-btn:disabled {
    opacity: 0.5;
    cursor: not-allowed;
  }

  .error {
    background: var(--error-bg);
    color: var(--error);
    padding: 6px 12px;
    font-size: 12px;
  }

  .results-header {
    display: flex;
    justify-content: space-between;
    align-items: center;
    padding: 4px 12px;
    border-bottom: 1px solid var(--border-primary);
  }

  .results-count {
    font-size: 11px;
    color: var(--text-tertiary);
  }

  .limit-select {
    background: var(--bg-secondary);
    border: 1px solid var(--border-primary);
    border-radius: 3px;
    color: var(--text-secondary);
    font-size: 11px;
    padding: 2px 4px;
  }

  .results {
    flex: 1;
    overflow-y: auto;
  }

  .result-item {
    display: flex;
    gap: 8px;
    padding: 3px 12px;
    align-items: center;
  }

  .result-item:hover {
    background: var(--bg-hover);
  }

  .result-num {
    color: var(--text-tertiary);
    font-size: 10px;
    min-width: 30px;
    text-align: right;
  }

  .result-path {
    color: var(--text-primary);
    font-size: 12px;
    font-family: 'JetBrains Mono', monospace;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .result-actions {
    margin-left: auto;
    display: flex;
    gap: 4px;
    flex-shrink: 0;
  }

  .result-actions button {
    background: transparent;
    border: 1px solid var(--border-primary);
    border-radius: 3px;
    color: var(--text-secondary);
    font-size: 10px;
    padding: 1px 6px;
    cursor: pointer;
  }

  .result-actions button:focus-visible {
    outline: 2px solid var(--accent);
  }

  .empty {
    text-align: center;
    color: var(--text-tertiary);
    padding: 24px;
    font-size: 13px;
  }
</style>
