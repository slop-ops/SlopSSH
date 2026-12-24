<script lang="ts">
  import Icon from '../common/Icon.svelte'
  import { onDestroy, untrack } from 'svelte'
  import { signalRemoteProcess, toolCancel, toolSnapshot } from '$lib/api/tools'
  import { t } from '$lib/utils/i18n'
  import { errorText } from '$lib/tools/errors'
  import { parsePorts, type PortEntry } from '$lib/tools/ports'
  import { createRequestScope } from '$lib/tools/requests'
  import { createResource } from '$lib/tools/resource.svelte'
  import PanelStatus from './shared/PanelStatus.svelte'
  import SignalDialog from './shared/SignalDialog.svelte'

  const MAX_ROWS = 1000

  let { sessionId, hostLabel, isVisible = true }: { sessionId: string; hostLabel: string; isVisible?: boolean } = $props()

  let filter = $state('')
  let protoFilter = $state<'ALL' | 'TCP' | 'UDP'>('ALL')
  let stateFilter = $state<'ALL' | 'LISTEN' | 'ESTABLISHED'>('ALL')
  let autoRefreshSecs = $state<number>(0) // 0 = paused

  const scope = untrack(() => createRequestScope(sessionId, toolCancel))
  onDestroy(scope.dispose)

  const snapshot = createResource({
    scope,
    cacheKey: untrack(() => `${sessionId}:ports`),
    active: () => isVisible,
    refreshSecs: () => autoRefreshSecs,
    fetch: async (requestId) => {
      const result = await toolSnapshot(sessionId, requestId, 'ports')
      const rows = parsePorts(result.stdout)
      if (!rows.length && result.exitCode !== 0) throw result.stderr.trim() || t('remoteTools.noOutput')
      return { rows, truncated: result.truncated, timedOut: result.timedOut }
    },
  })

  let ports = $derived(snapshot.data?.rows ?? [])

  let target = $state.raw<PortEntry | null>(null)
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

  let filteredPorts = $derived(
    ports.filter((p) => {
      // Protocol filter
      if (protoFilter !== 'ALL' && !p.proto.includes(protoFilter)) return false

      // State filter
      if (stateFilter === 'LISTEN' && !p.state.includes('LISTEN')) return false
      if (stateFilter === 'ESTABLISHED' && !p.state.includes('ESTAB')) return false

      // Text search
      if (!filter) return true
      const q = filter.toLowerCase()
      return (
        p.port.includes(q) ||
        p.localIp.toLowerCase().includes(q) ||
        p.processName.toLowerCase().includes(q) ||
        p.pid.includes(q) ||
        p.proto.toLowerCase().includes(q)
      )
    }),
  )

  let visiblePorts = $derived(filteredPorts.slice(0, MAX_ROWS))
</script>

<div class="port-viewer" role="region" aria-label="Port viewer">
  <!-- Toolbar -->
  <div class="toolbar">
    <div class="filter-group">
      <span class="label">Proto:</span>
      <div class="btn-toggle-group">
        <button
          type="button"
          class="toggle-btn"
          class:active={protoFilter === 'ALL'}
          onclick={() => (protoFilter = 'ALL')}
        >
          All
        </button>
        <button
          type="button"
          class="toggle-btn"
          class:active={protoFilter === 'TCP'}
          onclick={() => (protoFilter = 'TCP')}
        >
          TCP
        </button>
        <button
          type="button"
          class="toggle-btn"
          class:active={protoFilter === 'UDP'}
          onclick={() => (protoFilter = 'UDP')}
        >
          UDP
        </button>
      </div>
    </div>

    <div class="filter-group">
      <span class="label">State:</span>
      <div class="btn-toggle-group">
        <button
          type="button"
          class="toggle-btn"
          class:active={stateFilter === 'ALL'}
          onclick={() => (stateFilter = 'ALL')}
        >
          All
        </button>
        <button
          type="button"
          class="toggle-btn"
          class:active={stateFilter === 'LISTEN'}
          onclick={() => (stateFilter = 'LISTEN')}
        >
          Listen
        </button>
        <button
          type="button"
          class="toggle-btn"
          class:active={stateFilter === 'ESTABLISHED'}
          onclick={() => (stateFilter = 'ESTABLISHED')}
        >
          Estab
        </button>
      </div>
    </div>

    <div class="search-wrap">
      <span class="search-icon"><Icon name="search" size={12} /></span>
      <input
        type="text"
        bind:value={filter}
        placeholder="Filter port, IP, process..."
        class="search-input"
      />
      {#if filter}
        <button class="clear-btn" onclick={() => (filter = '')}><Icon name="close" size={12} /></button>
      {/if}
    </div>

    <div class="auto-refresh-wrap">
      <span class="label">Auto:</span>
      <select bind:value={autoRefreshSecs} class="auto-select">
        <option value={0}>Paused</option>
        <option value={5}>5s</option>
        <option value={10}>10s</option>
      </select>
    </div>

    <button
      type="button"
      class="action-btn"
      onclick={snapshot.load}
      disabled={snapshot.loading}
      title="Refresh listening ports"
    >
      {#if snapshot.loading}
        <span class="spin"><Icon name="refresh" size={12} /></span>
      {:else}
        <Icon name="refresh" size={12} /> Refresh
      {/if}
    </button>

    <div class="count-badge">
      <span>{filteredPorts.length}</span> ports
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
      filteredPorts.length > MAX_ROWS && t('remoteTools.rowsTruncated', { shown: String(MAX_ROWS), total: String(filteredPorts.length) }),
      snapshot.data?.truncated && t('remoteTools.outputTruncated'),
      snapshot.data?.timedOut && t('remoteTools.partial'),
      ports.some((p) => !p.pid) && t('remoteTools.portOwnersHidden'),
    ]}
  />

  <!-- Data Table -->
  <div class="table-container">
    <table class="port-table">
      <thead>
        <tr>
          <th class="col-proto">Proto</th>
          <th class="col-port">Port</th>
          <th class="col-ip">Local Address</th>
          <th class="col-peer">Foreign Address</th>
          <th class="col-state">State</th>
          <th class="col-proc">Process</th>
          <th class="col-pid">PID</th>
          <th class="col-action"></th>
        </tr>
      </thead>
      <tbody>
        {#each visiblePorts as p, index (index)}
          <tr>
            <td>
              <span class="proto-tag" class:tcp={p.proto.includes('TCP')} class:udp={p.proto.includes('UDP')}>
                {p.proto}
              </span>
            </td>
            <td class="mono port-cell">
              <strong>{p.port || '-'}</strong>
            </td>
            <td class="mono ip-cell">{p.localIp}:{p.port}</td>
            <td class="mono peer-cell text-muted">{p.peerIp}:{p.peerPort}</td>
            <td>
              <span
                class="state-tag"
                class:state-listen={p.state.includes('LISTEN')}
                class:state-estab={p.state.includes('ESTAB')}
              >
                {p.state}
              </span>
            </td>
            <td class="proc-cell" title={p.processName}>
              <strong>{p.processName}</strong>
            </td>
            <td class="mono text-muted">{p.pid || '-'}</td>
            <td class="action-cell">
              {#if p.pid}
                <button
                  type="button"
                  class="kill-btn"
                  onclick={() => (target = p)}
                  title={`Stop process ${p.processName} (PID ${p.pid})`}
                >
                  Kill
                </button>
              {/if}
            </td>
          </tr>
        {/each}
      </tbody>
    </table>

    {#if filteredPorts.length === 0 && !snapshot.loading}
      <div class="empty-state">
        <p>{ports.length === 0 ? 'No open or listening ports found' : 'No ports match your current filter'}</p>
      </div>
    {/if}
  </div>
</div>

{#if target}
  <SignalDialog
    pid={target.pid}
    processName={target.processName}
    detail={`${target.proto} ${target.localIp}:${target.port}`}
    {hostLabel}
    verified={target.startTime !== null}
    busy={killing}
    onConfirm={sendSignal}
    onCancel={() => (target = null)}
  />
{/if}

<style>
  .port-viewer {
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
    gap: 10px;
    padding: 8px 12px;
    background: var(--bg-secondary, #1a1e27);
    border-bottom: 1px solid var(--border-primary, rgba(255, 255, 255, 0.08));
    flex-shrink: 0;
  }

  .filter-group {
    display: flex;
    align-items: center;
    gap: 4px;
    font-size: 11px;
  }

  .label {
    color: var(--text-secondary, #94a3b8);
  }

  .btn-toggle-group {
    display: flex;
    background: var(--bg-primary, #0f1218);
    border: 1px solid var(--border-primary, rgba(255, 255, 255, 0.1));
    border-radius: 5px;
    padding: 2px;
    gap: 2px;
  }

  .toggle-btn {
    background: transparent;
    border: none;
    color: var(--text-secondary, #94a3b8);
    padding: 2px 7px;
    border-radius: 3px;
    font-size: 10px;
    font-weight: 500;
    cursor: pointer;
    transition: all 0.15s ease;
  }

  .toggle-btn:hover {
    color: #ffffff;
  }

  .toggle-btn.active {
    background: var(--accent-primary, #6366f1);
    color: #ffffff;
  }

  .search-wrap {
    flex: 1;
    display: flex;
    align-items: center;
    background: var(--bg-primary, #0f1218);
    border: 1px solid var(--border-primary, rgba(255, 255, 255, 0.1));
    border-radius: 5px;
    padding: 0 8px;
    height: 26px;
  }

  .search-icon {
    font-size: 11px;
    color: var(--text-muted, #64748b);
    margin-right: 6px;
  }

  .search-input {
    flex: 1;
    background: transparent;
    border: none;
    color: var(--text-primary, #e2e8f0);
    font-size: 11px;
    outline: none;
  }

  .clear-btn {
    background: none;
    border: none;
    color: var(--text-muted, #64748b);
    cursor: pointer;
    font-size: 10px;
  }

  .auto-refresh-wrap {
    display: flex;
    align-items: center;
    gap: 4px;
    font-size: 11px;
  }

  .auto-select {
    background: var(--bg-primary, #0f1218);
    border: 1px solid var(--border-primary, rgba(255, 255, 255, 0.1));
    color: var(--text-primary, #e2e8f0);
    border-radius: 4px;
    padding: 2px 6px;
    font-size: 11px;
    outline: none;
  }

  .action-btn {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    background: var(--bg-primary, #0f1218);
    border: 1px solid var(--border-primary, rgba(255, 255, 255, 0.12));
    color: var(--text-primary, #e2e8f0);
    padding: 3px 9px;
    border-radius: 5px;
    cursor: pointer;
    font-size: 11px;
    height: 26px;
  }

  .action-btn:hover:not(:disabled) {
    background: var(--bg-hover, #232834);
    border-color: var(--accent-primary, #6366f1);
  }

  .count-badge {
    font-size: 11px;
    color: var(--text-muted, #64748b);
    white-space: nowrap;
  }

  .count-badge span {
    color: var(--text-secondary, #94a3b8);
    font-weight: 600;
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

  .table-container {
    flex: 1;
    overflow: auto;
  }

  .port-table {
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
    user-select: none;
    white-space: nowrap;
  }

  td {
    padding: 5px 10px;
    border-bottom: 1px solid var(--border-primary, rgba(255, 255, 255, 0.05));
    white-space: nowrap;
  }

  tr:hover td {
    background: var(--bg-hover, rgba(255, 255, 255, 0.04));
  }

  .mono {
    font-family: 'JetBrains Mono', monospace;
    font-size: 11px;
  }

  .col-proto { width: 60px; }
  .col-port { width: 75px; }
  .col-ip { width: 180px; }
  .col-peer { width: 160px; }
  .col-state { width: 90px; }
  .col-proc { max-width: 180px; }
  .col-pid { width: 70px; }
  .col-action { width: 60px; text-align: right; }

  .proto-tag {
    font-size: 10px;
    font-weight: 600;
    padding: 1px 5px;
    border-radius: 3px;
    background: rgba(255, 255, 255, 0.08);
  }

  .proto-tag.tcp {
    background: rgba(99, 102, 241, 0.2);
    color: #818cf8;
  }

  .proto-tag.udp {
    background: rgba(245, 158, 11, 0.2);
    color: #fbbf24;
  }

  .port-cell {
    color: #38bdf8;
  }

  .text-muted {
    color: var(--text-muted, #64748b);
  }

  .state-tag {
    font-size: 10px;
    padding: 1px 5px;
    border-radius: 3px;
    background: rgba(255, 255, 255, 0.06);
    color: var(--text-secondary, #94a3b8);
  }

  .state-tag.state-listen {
    background: rgba(16, 185, 129, 0.15);
    color: #34d399;
    font-weight: 600;
  }

  .state-tag.state-estab {
    background: rgba(59, 130, 246, 0.15);
    color: #60a5fa;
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
    padding: 36px;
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

  /* Modal */
</style>
