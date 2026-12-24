<script lang="ts">
  import Icon from '../common/Icon.svelte'
  import { onDestroy, untrack } from 'svelte'
  import { analyzeRemoteDirectory, toolCancel, toolSnapshot } from '$lib/api/tools'
  import { t } from '$lib/utils/i18n'
  import { formatKib, parentPath, parseFolderSizes, parsePartitions, type FolderSize } from '$lib/tools/disk'
  import { errorText } from '$lib/tools/errors'
  import { createRequestScope } from '$lib/tools/requests'
  import { createResource } from '$lib/tools/resource.svelte'
  import PanelStatus from './shared/PanelStatus.svelte'

  const MAX_ROWS = 500

  let { sessionId, isVisible = true }: { sessionId: string; isVisible?: boolean } = $props()

  const partitionScope = untrack(() => createRequestScope(sessionId, toolCancel))
  const folderScope = untrack(() => createRequestScope(sessionId, toolCancel))
  onDestroy(() => {
    partitionScope.dispose()
    folderScope.dispose()
  })

  const partitionData = createResource({
    scope: partitionScope,
    cacheKey: untrack(() => `${sessionId}:partitions`),
    active: () => isVisible,
    fetch: async (requestId) => {
      const result = await toolSnapshot(sessionId, requestId, 'partitions')
      const rows = parsePartitions(result.stdout)
      if (!rows.length) throw result.stderr.trim() || t('remoteTools.noOutput')
      return rows
    },
  })

  let partitions = $derived(partitionData.data ?? [])
  let folderUsage = $state.raw<FolderSize[]>([])
  let folderNotes = $state.raw<string[]>([])
  let scannedAt = $state<number | null>(null)
  let loadingFolders = $state(false)
  let folderError = $state('')
  let selectedPath = $state('/')
  let activeTab = $state<'partitions' | 'folders'>('partitions')
  let pathFilter = $state('')

  let error = $derived(activeTab === 'folders' ? folderError : partitionData.error)

  function dismissError() {
    folderError = ''
    partitionData.error = ''
  }

  $effect(() => {
    if (!isVisible) untrack(() => folderScope.cancelAll())
  })

  async function analyzeFolder(path: string) {
    if (!path || loadingFolders || !isVisible) return
    selectedPath = path
    activeTab = 'folders'
    loadingFolders = true
    folderError = ''
    folderUsage = []
    folderNotes = []
    scannedAt = null
    try {
      const result = await folderScope.run((requestId) => analyzeRemoteDirectory(sessionId, requestId, path))
      if (!result) {
        folderNotes = [t('remoteTools.scanCancelled')]
        return
      }
      const rows = parseFolderSizes(result.stdout)
      folderUsage = rows.slice(0, MAX_ROWS)
      scannedAt = Date.now()
      folderNotes = [
        rows.length > MAX_ROWS ? t('remoteTools.rowsTruncated', { shown: String(MAX_ROWS), total: String(rows.length) }) : '',
        result.truncated ? t('remoteTools.outputTruncated') : '',
        result.timedOut ? t('remoteTools.partial') : '',
        result.denied ? t('remoteTools.someDenied') : '',
      ]
    } catch (e) {
      folderError = errorText(e)
    } finally {
      loadingFolders = false
    }
  }

  function folderBarWidth(size: number): string {
    // The first row is the scanned folder itself, the second its largest child.
    const largest = (folderUsage[1] ?? folderUsage[0])?.size ?? 0
    if (largest === 0) return '0%'
    return Math.min(100, Math.max(3, (size / largest) * 100)) + '%'
  }

  let filteredPartitions = $derived(
    partitions.filter(
      (p) =>
        !pathFilter ||
        p.mount.toLowerCase().includes(pathFilter.toLowerCase()) ||
        p.filesystem.toLowerCase().includes(pathFilter.toLowerCase()),
    ),
  )

  let filteredFolders = $derived(
    folderUsage.filter(
      (f) => !pathFilter || f.path.toLowerCase().includes(pathFilter.toLowerCase()),
    ),
  )
</script>

<div class="disk-analyzer" role="region" aria-label="Disk analyzer">
  <!-- Top Navigation & Actions -->
  <div class="toolbar">
    <div class="tab-toggle-group">
      <button
        type="button"
        class="tab-btn"
        class:active={activeTab === 'partitions'}
        onclick={() => (activeTab = 'partitions')}
      >
        <span><Icon name="drive" size={12} /> Partitions ({partitions.length})</span>
      </button>
      <button
        type="button"
        class="tab-btn"
        class:active={activeTab === 'folders'}
        onclick={() => {
          activeTab = 'folders'
          if (folderUsage.length === 0) analyzeFolder(selectedPath)
        }}
      >
        <span><Icon name="folder" size={12} /> Folder Drilldown</span>
      </button>
    </div>

    {#if activeTab === 'folders'}
      <div class="folder-nav-group">
        <button
          type="button"
          class="nav-btn"
          onclick={() => analyzeFolder(parentPath(selectedPath))}
          disabled={selectedPath === '/' || loadingFolders}
          title="Go Up"
        >
          <Icon name="arrow-up" size={12} /> Up
        </button>
        <input
          type="text"
          bind:value={selectedPath}
          class="path-input"
          onkeydown={(e) => { if (e.key === 'Enter') analyzeFolder(selectedPath) }}
          placeholder="/path/to/analyze"
        />
        <button
          type="button"
          class="nav-btn primary"
          onclick={() => analyzeFolder(selectedPath)}
          disabled={loadingFolders}
        >
          {loadingFolders ? t('remoteTools.scanning') : t('tools.scan')}
        </button>
        {#if loadingFolders}
          <button type="button" class="nav-btn" onclick={folderScope.cancelAll}>{t('common.cancel')}</button>
        {/if}
      </div>
    {/if}

    <div class="spacer"></div>

    <input
      type="text"
      bind:value={pathFilter}
      placeholder="Filter..."
      class="filter-input"
    />

    <button
      type="button"
      class="action-btn"
      onclick={() => (activeTab === 'partitions' ? partitionData.load() : analyzeFolder(selectedPath))}
      disabled={partitionData.loading || loadingFolders}
      title="Refresh"
      aria-label="Refresh"
    >
      <Icon name="refresh" size={12} />
    </button>
  </div>

  {#if error}
    <div class="error-banner">
      <span><Icon name="alert" size={12} /> {error}</span>
      <button class="dismiss-btn" onclick={dismissError} aria-label={t('remoteTools.dismiss')}><Icon name="close" size={12} /></button>
    </div>
  {/if}

  <PanelStatus
    sampledAt={activeTab === 'folders' ? scannedAt : partitionData.sampledAt}
    failed={!!error}
    notes={activeTab === 'folders' ? folderNotes : []}
    {isVisible}
  />

  <div class="content-container">
    {#if activeTab === 'partitions'}
      <!-- Partitions Table (df -hP) -->
      <table class="data-table">
        <thead>
          <tr>
            <th>Mount Point</th>
            <th>Filesystem</th>
            <th class="num-col">Total</th>
            <th class="num-col">Used</th>
            <th class="num-col">Avail</th>
            <th class="bar-col">Usage</th>
            <th class="action-col">Action</th>
          </tr>
        </thead>
        <tbody>
          {#each filteredPartitions as p, index (index)}
            <tr>
              <td class="mount-cell">
                <span class="mount-icon"><Icon name="drive" size={12} /></span>
                <strong>{p.mount}</strong>
              </td>
              <td class="fs-cell text-muted mono">{p.filesystem}</td>
              <td class="mono num-col">{formatKib(p.size)}</td>
              <td class="mono num-col">{formatKib(p.used)}</td>
              <td class="mono num-col text-avail">{formatKib(p.avail)}</td>
              <td class="bar-col">
                <div class="usage-bar-track">
                  <div
                    class="usage-bar-fill"
                    class:level-high={p.usePercent > 85}
                    class:level-med={p.usePercent >= 70 && p.usePercent <= 85}
                    class:level-low={p.usePercent < 70}
                    style:width="{p.usePercent}%"
                  ></div>
                </div>
                <span class="pct-label mono">{p.usePercent}%</span>
              </td>
              <td class="action-col">
                <button
                  type="button"
                  class="drill-btn"
                  onclick={() => analyzeFolder(p.mount)}
                  title={`Inspect folder usage in ${p.mount}`}
                >
                  Drilldown
                </button>
              </td>
            </tr>
          {/each}
        </tbody>
      </table>

      {#if filteredPartitions.length === 0 && !partitionData.loading}
        <div class="empty-state">No partitions match your filter</div>
      {/if}
    {:else}
      <!-- Folder Drilldown Table (du -h --max-depth=1) -->
      <div class="drilldown-header">
        <span class="drilldown-title">Folder: <code>{selectedPath}</code></span>
        {#if loadingFolders}
          <span class="loading-tag"><Icon name="loader" size={12} /> {t('remoteTools.scanning')}</span>
        {/if}
      </div>

      <table class="data-table">
        <thead>
          <tr>
            <th class="size-col">Size</th>
            <th class="folder-col">Path</th>
            <th class="bar-col">Relative Size</th>
          </tr>
        </thead>
        <tbody>
          {#each filteredFolders as f, index (index)}
            <tr
              class="clickable-row"
              class:is-root={f.path === selectedPath}
              onclick={() => f.path !== selectedPath && analyzeFolder(f.path)}
              tabindex="0"
              onkeydown={(e) => e.key === 'Enter' && f.path !== selectedPath && analyzeFolder(f.path)}
            >
              <td class="mono size-col font-bold">{formatKib(f.size)}</td>
              <td class="folder-col">
                <span class="folder-icon"><Icon name={f.path === selectedPath ? 'folder-open' : 'folder'} size={12} /></span>
                <span class="folder-path mono">{f.path}</span>
              </td>
              <td class="bar-col">
                <div class="usage-bar-track">
                  <div
                    class="usage-bar-fill level-folder"
                    style:width={folderBarWidth(f.size)}
                  ></div>
                </div>
              </td>
            </tr>
          {/each}
        </tbody>
      </table>

      {#if filteredFolders.length === 0 && !loadingFolders}
        <div class="empty-state">
          <p>No folder usage data. Click "Scan" above to analyze <code>{selectedPath}</code>.</p>
        </div>
      {/if}
    {/if}
  </div>
</div>

<style>
  .disk-analyzer {
    display: flex;
    flex-direction: column;
    height: 100%;
    background: var(--bg-tertiary, #15181e);
    color: var(--text-primary, #e2e8f0);
    overflow: hidden;
  }

  .toolbar {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 8px 12px;
    background: var(--bg-secondary, #1a1e27);
    border-bottom: 1px solid var(--border-primary, rgba(255, 255, 255, 0.08));
    flex-shrink: 0;
  }

  .tab-toggle-group {
    display: flex;
    background: var(--bg-primary, #0f1218);
    border: 1px solid var(--border-primary, rgba(255, 255, 255, 0.1));
    border-radius: 6px;
    padding: 2px;
    gap: 2px;
  }

  .tab-btn {
    background: transparent;
    border: none;
    color: var(--text-secondary, #94a3b8);
    padding: 4px 10px;
    border-radius: 4px;
    cursor: pointer;
    font-size: 11px;
    font-weight: 500;
    transition: all 0.15s ease;
  }

  .tab-btn:hover {
    color: #ffffff;
  }

  .tab-btn.active {
    background: var(--accent-primary, #6366f1);
    color: #ffffff;
  }

  .folder-nav-group {
    display: flex;
    align-items: center;
    gap: 6px;
    flex: 1;
    max-width: 500px;
  }

  .nav-btn {
    background: var(--bg-primary, #0f1218);
    border: 1px solid var(--border-primary, rgba(255, 255, 255, 0.1));
    color: var(--text-primary, #e2e8f0);
    padding: 4px 8px;
    border-radius: 4px;
    font-size: 11px;
    cursor: pointer;
    white-space: nowrap;
  }

  .nav-btn.primary {
    background: var(--accent-primary, #6366f1);
    border-color: var(--accent-primary, #6366f1);
    color: #ffffff;
    font-weight: 500;
  }

  .nav-btn:disabled {
    opacity: 0.5;
    cursor: not-allowed;
  }

  .path-input {
    flex: 1;
    background: var(--bg-primary, #0f1218);
    border: 1px solid var(--border-primary, rgba(255, 255, 255, 0.1));
    color: var(--text-primary, #e2e8f0);
    padding: 4px 8px;
    border-radius: 4px;
    font-size: 11px;
    font-family: 'JetBrains Mono', monospace;
    outline: none;
  }

  .spacer {
    flex: 1;
  }

  .filter-input {
    width: 140px;
    background: var(--bg-primary, #0f1218);
    border: 1px solid var(--border-primary, rgba(255, 255, 255, 0.1));
    color: var(--text-primary, #e2e8f0);
    padding: 4px 8px;
    border-radius: 4px;
    font-size: 11px;
    outline: none;
  }

  .action-btn {
    background: var(--bg-primary, #0f1218);
    border: 1px solid var(--border-primary, rgba(255, 255, 255, 0.1));
    color: var(--text-primary, #e2e8f0);
    width: 28px;
    height: 28px;
    border-radius: 4px;
    cursor: pointer;
    display: flex;
    align-items: center;
    justify-content: center;
    font-size: 13px;
  }

  .error-banner {
    display: flex;
    justify-content: space-between;
    align-items: center;
    background: rgba(239, 68, 68, 0.15);
    border-bottom: 1px solid rgba(239, 68, 68, 0.3);
    color: #fca5a5;
    padding: 6px 12px;
    font-size: 12px;
  }

  .dismiss-btn {
    background: none;
    border: none;
    color: #fca5a5;
    cursor: pointer;
  }

  .content-container {
    flex: 1;
    overflow: auto;
  }

  .drilldown-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 6px 12px;
    background: var(--bg-secondary, #1a1e27);
    border-bottom: 1px solid var(--border-primary, rgba(255, 255, 255, 0.05));
    font-size: 12px;
  }

  .drilldown-title code {
    color: #93c5fd;
    font-family: 'JetBrains Mono', monospace;
  }

  .loading-tag {
    color: #fbbf24;
    font-size: 11px;
  }

  .data-table {
    width: 100%;
    border-collapse: collapse;
    font-size: 12px;
    text-align: left;
  }

  th {
    padding: 7px 10px;
    background: var(--bg-secondary, #1a1e27);
    color: var(--text-secondary, #94a3b8);
    font-weight: 600;
    font-size: 11px;
    position: sticky;
    top: 0;
    z-index: 2;
    border-bottom: 1px solid var(--border-primary, rgba(255, 255, 255, 0.08));
  }

  td {
    padding: 6px 10px;
    border-bottom: 1px solid var(--border-primary, rgba(255, 255, 255, 0.05));
  }

  .clickable-row {
    cursor: pointer;
  }

  .clickable-row:hover td {
    background: var(--bg-hover, rgba(255, 255, 255, 0.04));
  }

  .clickable-row.is-root td {
    background: rgba(99, 102, 241, 0.06);
  }

  .mount-cell {
    display: flex;
    align-items: center;
    gap: 6px;
  }

  .mount-icon {
    font-size: 13px;
  }

  .mono {
    font-family: 'JetBrains Mono', monospace;
    font-size: 11px;
  }

  .font-bold {
    font-weight: 600;
  }

  .text-muted {
    color: var(--text-muted, #64748b);
  }

  .text-avail {
    color: #34d399;
  }

  .num-col {
    width: 75px;
    text-align: right;
  }

  .size-col {
    width: 85px;
    text-align: right;
  }

  .bar-col {
    width: 180px;
  }

  .usage-bar-track {
    background: rgba(255, 255, 255, 0.08);
    height: 8px;
    border-radius: 4px;
    overflow: hidden;
    display: inline-block;
    width: 120px;
    vertical-align: middle;
    margin-right: 8px;
  }

  .usage-bar-fill {
    height: 100%;
    border-radius: 4px;
    transition: width 0.3s ease;
  }

  .level-low {
    background: #10b981;
  }

  .level-med {
    background: #f59e0b;
  }

  .level-high {
    background: #ef4444;
  }

  .level-folder {
    background: #6366f1;
  }

  .pct-label {
    font-size: 11px;
    color: var(--text-secondary, #94a3b8);
  }

  .action-col {
    width: 80px;
    text-align: right;
  }

  .drill-btn {
    background: transparent;
    border: 1px solid rgba(99, 102, 241, 0.4);
    color: #818cf8;
    padding: 2px 8px;
    border-radius: 4px;
    font-size: 10px;
    cursor: pointer;
  }

  .drill-btn:hover {
    background: rgba(99, 102, 241, 0.15);
    border-color: #6366f1;
  }

  .folder-col {
    display: flex;
    align-items: center;
    gap: 6px;
  }

  .folder-icon {
    font-size: 12px;
  }

  .folder-path {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .empty-state {
    text-align: center;
    color: var(--text-muted, #64748b);
    padding: 36px;
    font-size: 13px;
  }
</style>
