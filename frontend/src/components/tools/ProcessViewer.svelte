<script lang="ts">
  import Icon from '../common/Icon.svelte'
  import { onDestroy, untrack } from 'svelte'
  import { signalRemoteProcess, toolCancel, toolSnapshot } from '$lib/api/tools'
  import { t } from '$lib/utils/i18n'
  import { errorText } from '$lib/tools/errors'
  import { parseProcesses, type ProcessEntry } from '$lib/tools/ps'
  import { createRequestScope } from '$lib/tools/requests'
  import { createResource } from '$lib/tools/resource.svelte'
  import PanelStatus from './shared/PanelStatus.svelte'
  import SignalDialog from './shared/SignalDialog.svelte'

  const MAX_ROWS = 1000

  type SortKey = Exclude<keyof ProcessEntry, 'startTime'>

  let { sessionId, hostLabel, isVisible = true }: { sessionId: string; hostLabel: string; isVisible?: boolean } = $props()

  let filter = $state('')
  let sortBy = $state<SortKey>('cpu')
  let sortDir = $state<'asc' | 'desc'>('desc')
  let refreshRate = $state<number>(0) // 0 = paused

  const scope = untrack(() => createRequestScope(sessionId, toolCancel))
  onDestroy(scope.dispose)

  const snapshot = createResource({
    scope,
    cacheKey: untrack(() => `${sessionId}:processes`),
    active: () => isVisible,
    refreshSecs: () => refreshRate,
    fetch: async (requestId) => {
      const result = await toolSnapshot(sessionId, requestId, 'processes')
      const rows = parseProcesses(result.stdout)
      if (!rows.length) throw result.stderr.trim() || t('remoteTools.noOutput')
      return { rows, truncated: result.truncated, timedOut: result.timedOut }
    },
  })

  let processes = $derived(snapshot.data?.rows ?? [])

  let target = $state.raw<ProcessEntry | null>(null)
  let killing = $state(false)

  async function sendSignal(signal: number) {
    if (!target) return
    killing = true
    try {
      await signalRemoteProcess(sessionId, Number(target.pid), signal, target.startTime)
      target = null
      await snapshot.load()
    } catch (e) {
      target = null
      snapshot.error = errorText(e)
    } finally {
      killing = false
    }
  }

  let filtered = $derived(
    processes.filter((p) => {
      if (!filter) return true
      const q = filter.toLowerCase()
      return (
        p.command.toLowerCase().includes(q) ||
        p.pid.includes(q) ||
        p.user.toLowerCase().includes(q)
      )
    }),
  )

  let sorted = $derived.by(() => {
    const list = [...filtered]
    const numericCols: SortKey[] = ['pid', 'ppid', 'cpu', 'mem', 'vsz', 'rss']
    const isNum = numericCols.includes(sortBy)

    list.sort((a, b) => {
      const av = a[sortBy] ?? ''
      const bv = b[sortBy] ?? ''
      if (isNum) {
        const an = parseFloat(av) || 0
        const bn = parseFloat(bv) || 0
        return sortDir === 'asc' ? an - bn : bn - an
      }
      const cmp = String(av).localeCompare(String(bv))
      return sortDir === 'asc' ? cmp : -cmp
    })
    return list
  })

  let visible = $derived(sorted.slice(0, MAX_ROWS))

  function toggleSort(col: SortKey) {
    if (sortBy === col) {
      sortDir = sortDir === 'asc' ? 'desc' : 'asc'
    } else {
      sortBy = col
      sortDir = ['cpu', 'mem', 'rss'].includes(col) ? 'desc' : 'asc'
    }
  }
</script>

{#snippet sortMark(column: typeof sortBy)}
  {#if sortBy === column}<Icon name={sortDir === 'asc' ? 'chevron-up' : 'chevron-down'} size={10} />{/if}
{/snippet}

<div class="process-viewer" role="region" aria-label="Process viewer">
  <div class="toolbar">
    <div class="search-wrap">
      <span class="search-icon"><Icon name="search" size={12} /></span>
      <input
        type="text"
        bind:value={filter}
        placeholder={t('tools.filterProcesses') || 'Filter by name, PID, or user...'}
        class="filter-input"
      />
      {#if filter}
        <button class="clear-btn" onclick={() => (filter = '')} title="Clear search"><Icon name="close" size={12} /></button>
      {/if}
    </div>

    <div class="auto-refresh-group">
      <span class="refresh-label">Auto:</span>
      <select bind:value={refreshRate} class="refresh-select" title="Auto-refresh interval">
        <option value={0}>Paused</option>
        <option value={3}>3s</option>
        <option value={5}>5s</option>
        <option value={10}>10s</option>
      </select>
    </div>

    <button class="action-btn" onclick={snapshot.load} disabled={snapshot.loading} title="Refresh process table">
      {#if snapshot.loading}
        <span class="spin"><Icon name="refresh" size={12} /></span> Loading...
      {:else}
        <Icon name="refresh" size={12} /> {t('tools.refresh') || 'Refresh'}
      {/if}
    </button>

    <div class="stats-badge">
      <span>{sorted.length}</span> / <span>{processes.length}</span> procs
    </div>
  </div>

  {#if snapshot.error}
    <div class="error-banner" role="alert">
      <span><Icon name="alert" size={12} /> {snapshot.error}</span>
      <button class="dismiss-btn" onclick={() => (snapshot.error = '')} aria-label={t('remoteTools.dismiss')}><Icon name="close" size={12} /></button>
    </div>
  {/if}

  <PanelStatus
    sampledAt={snapshot.sampledAt}
    failed={!!snapshot.error}
    {isVisible}
    notes={[
      sorted.length > MAX_ROWS && t('remoteTools.rowsTruncated', { shown: String(MAX_ROWS), total: String(sorted.length) }),
      snapshot.data?.truncated && t('remoteTools.outputTruncated'),
      snapshot.data?.timedOut && t('remoteTools.partial'),
    ]}
  />

  <div class="table-container">
    <table>
      <thead>
        <tr>
          <th class="sortable col-pid" aria-sort={sortBy === 'pid' ? (sortDir === 'asc' ? 'ascending' : 'descending') : undefined} onclick={() => toggleSort('pid')}>
            PID {@render sortMark('pid')}
          </th>
          <th class="sortable col-user" aria-sort={sortBy === 'user' ? (sortDir === 'asc' ? 'ascending' : 'descending') : undefined} onclick={() => toggleSort('user')}>
            USER {@render sortMark('user')}
          </th>
          <th class="sortable col-cpu" aria-sort={sortBy === 'cpu' ? (sortDir === 'asc' ? 'ascending' : 'descending') : undefined} onclick={() => toggleSort('cpu')}>
            CPU% {@render sortMark('cpu')}
          </th>
          <th class="sortable col-mem" aria-sort={sortBy === 'mem' ? (sortDir === 'asc' ? 'ascending' : 'descending') : undefined} onclick={() => toggleSort('mem')}>
            MEM% {@render sortMark('mem')}
          </th>
          <th class="sortable col-rss" aria-sort={sortBy === 'rss' ? (sortDir === 'asc' ? 'ascending' : 'descending') : undefined} onclick={() => toggleSort('rss')}>
            RSS {@render sortMark('rss')}
          </th>
          <th class="sortable col-stat" aria-sort={sortBy === 'stat' ? (sortDir === 'asc' ? 'ascending' : 'descending') : undefined} onclick={() => toggleSort('stat')}>
            STAT {@render sortMark('stat')}
          </th>
          <th class="sortable col-time" aria-sort={sortBy === 'time' ? (sortDir === 'asc' ? 'ascending' : 'descending') : undefined} onclick={() => toggleSort('time')}>
            TIME {@render sortMark('time')}
          </th>
          <th class="sortable col-cmd" aria-sort={sortBy === 'command' ? (sortDir === 'asc' ? 'ascending' : 'descending') : undefined} onclick={() => toggleSort('command')}>
            COMMAND {@render sortMark('command')}
          </th>
          <th class="col-action"></th>
        </tr>
      </thead>
      <tbody>
        {#each visible as p (p.pid)}
          <tr>
            <td class="mono pid-cell">{p.pid}</td>
            <td class="user-cell">{p.user}</td>
            <td class="mono num-cell" class:highlight-high={parseFloat(p.cpu) > 50}>{p.cpu}%</td>
            <td class="mono num-cell" class:highlight-high={parseFloat(p.mem) > 50}>{p.mem}%</td>
            <td class="mono num-cell text-muted">{p.rss}</td>
            <td><span class="stat-badge">{p.stat}</span></td>
            <td class="mono text-muted">{p.time}</td>
            <td class="cmd-cell" title={p.command}>{p.command}</td>
            <td class="action-cell">
              <button
                type="button"
                class="kill-btn"
                onclick={() => (target = p)}
                title={`Terminate PID ${p.pid}`}
              >
                Kill
              </button>
            </td>
          </tr>
        {/each}
      </tbody>
    </table>

    {#if sorted.length === 0 && !snapshot.loading}
      <div class="empty-state">
        <p>{processes.length === 0 ? 'No process data available' : 'No processes match your filter'}</p>
      </div>
    {/if}
  </div>
</div>

{#if target}
  <SignalDialog
    pid={target.pid}
    processName={target.command.split(' ')[0]}
    detail={target.command}
    {hostLabel}
    verified={target.startTime !== null}
    busy={killing}
    onConfirm={sendSignal}
    onCancel={() => (target = null)}
  />
{/if}

<style>
  .process-viewer {
    display: flex;
    flex-direction: column;
    height: 100%;
    background: var(--bg-tertiary, #15181e);
    color: var(--text-primary, #e2e8f0);
    overflow: hidden;
  }

  .toolbar {
    display: flex;
    gap: 10px;
    padding: 8px 12px;
    border-bottom: 1px solid var(--border-primary, rgba(255, 255, 255, 0.08));
    align-items: center;
    background: var(--bg-secondary, #1a1e27);
    flex-shrink: 0;
  }

  .search-wrap {
    flex: 1;
    display: flex;
    align-items: center;
    background: var(--bg-primary, #0f1218);
    border: 1px solid var(--border-primary, rgba(255, 255, 255, 0.1));
    border-radius: 6px;
    padding: 0 8px;
    height: 28px;
  }

  .search-icon {
    font-size: 11px;
    color: var(--text-muted, #64748b);
    margin-right: 6px;
  }

  .filter-input {
    flex: 1;
    background: transparent;
    border: none;
    color: var(--text-primary, #e2e8f0);
    font-size: 12px;
    outline: none;
  }

  .clear-btn {
    background: none;
    border: none;
    color: var(--text-muted, #64748b);
    cursor: pointer;
    font-size: 10px;
    padding: 2px 4px;
  }

  .auto-refresh-group {
    display: flex;
    align-items: center;
    gap: 4px;
    font-size: 11px;
    color: var(--text-secondary, #94a3b8);
  }

  .refresh-select {
    background: var(--bg-primary, #0f1218);
    border: 1px solid var(--border-primary, rgba(255, 255, 255, 0.1));
    color: var(--text-primary, #e2e8f0);
    border-radius: 4px;
    padding: 3px 6px;
    font-size: 11px;
    outline: none;
  }

  .action-btn {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    background: var(--bg-primary, #0f1218);
    border: 1px solid var(--border-primary, rgba(255, 255, 255, 0.12));
    color: var(--text-primary, #e2e8f0);
    padding: 4px 10px;
    border-radius: 5px;
    cursor: pointer;
    font-size: 11px;
    font-weight: 500;
    transition: all 0.15s ease;
    height: 28px;
  }

  .action-btn:hover:not(:disabled) {
    background: var(--bg-hover, #232834);
    border-color: var(--accent-primary, #6366f1);
  }

  .action-btn:disabled {
    opacity: 0.5;
    cursor: not-allowed;
  }

  .stats-badge {
    font-size: 11px;
    color: var(--text-muted, #64748b);
    white-space: nowrap;
  }

  .stats-badge span {
    font-weight: 600;
    color: var(--text-secondary, #94a3b8);
  }

  .error-banner {
    display: flex;
    align-items: center;
    justify-content: space-between;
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

  .table-container {
    flex: 1;
    overflow: auto;
  }

  table {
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
    letter-spacing: 0.5px;
    position: sticky;
    top: 0;
    z-index: 2;
    border-bottom: 1px solid var(--border-primary, rgba(255, 255, 255, 0.08));
    user-select: none;
    white-space: nowrap;
  }

  th.sortable {
    cursor: pointer;
  }

  th.sortable:hover {
    color: var(--text-primary, #ffffff);
  }

  td {
    padding: 4px 10px;
    border-bottom: 1px solid var(--border-primary, rgba(255, 255, 255, 0.05));
    white-space: nowrap;
  }

  tr:hover td {
    background: var(--bg-hover, rgba(255, 255, 255, 0.04));
  }

  .mono {
    font-family: 'JetBrains Mono', 'Fira Code', monospace;
    font-size: 11px;
  }

  .pid-cell {
    font-weight: 600;
    color: var(--accent-text);
    width: 70px;
  }

  .user-cell {
    width: 90px;
  }

  .num-cell {
    width: 60px;
    text-align: right;
  }

  .text-muted {
    color: var(--text-muted, #64748b);
  }

  .highlight-high {
    color: #f87171;
    font-weight: 600;
  }

  .stat-badge {
    font-size: 10px;
    padding: 1px 5px;
    border-radius: 3px;
    background: rgba(255, 255, 255, 0.08);
    color: var(--text-secondary, #cbd5e1);
  }

  .cmd-cell {
    max-width: 400px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-family: 'JetBrains Mono', monospace;
    font-size: 11px;
    color: var(--text-primary, #e2e8f0);
  }

  .action-cell {
    width: 60px;
    text-align: right;
  }

  .kill-btn {
    background: transparent;
    border: 1px solid rgba(239, 68, 68, 0.4);
    color: #f87171;
    padding: 2px 7px;
    border-radius: 4px;
    cursor: pointer;
    font-size: 10px;
    font-weight: 600;
    opacity: 0;
    transition: all 0.15s ease;
  }

  tr:hover .kill-btn {
    opacity: 1;
  }

  .kill-btn:hover {
    background: rgba(239, 68, 68, 0.2);
    border-color: #ef4444;
  }

  .empty-state {
    text-align: center;
    color: var(--text-muted, #64748b);
    padding: 32px;
    font-size: 13px;
  }

  .spin {
    display: inline-block;
    animation: spin 1s linear infinite;
  }

  @keyframes spin {
    from { transform: rotate(0deg); }
    to { transform: rotate(360deg); }
  }

  /* Modal Dialog */
</style>
