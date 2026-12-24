<script lang="ts">
  import { onDestroy, untrack } from 'svelte'
  import { toolCancel, toolSnapshot } from '$lib/api/tools'
  import { t } from '$lib/utils/i18n'
  import { createRequestScope } from '$lib/tools/requests'
  import { createResource } from '$lib/tools/resource.svelte'
  import PanelStatus from './shared/PanelStatus.svelte'

  let { sessionId, isVisible = true }: { sessionId: string; isVisible?: boolean } = $props()

  const scope = untrack(() => createRequestScope(sessionId, toolCancel))
  onDestroy(scope.dispose)

  const snapshot = createResource({
    scope,
    cacheKey: untrack(() => `${sessionId}:sysinfo`),
    active: () => isVisible,
    fetch: (requestId) => toolSnapshot(sessionId, requestId, 'sysinfo'),
  })

  let sysInfo = $derived(snapshot.data?.stdout ?? '')
</script>

<div class="sysinfo-panel" role="region" aria-label="System information">
  <div class="toolbar">
    <button class="action-btn" onclick={snapshot.load} disabled={snapshot.loading}>
      {snapshot.loading ? t('common.loading') : t('tools.refresh')}
    </button>
  </div>

  {#if snapshot.error}
    <div class="error" role="alert">{snapshot.error}</div>
  {/if}

  <PanelStatus
    sampledAt={snapshot.sampledAt}
    failed={!!snapshot.error}
    {isVisible}
    staleAfterMs={5 * 60_000}
    notes={[
      snapshot.data?.truncated && t('remoteTools.outputTruncated'),
      snapshot.data?.timedOut && t('remoteTools.partial'),
    ]}
  />

  <div class="info-content">
    {#each sysInfo.split('\n') as line, i}
      <div class="info-line" class:header={line.startsWith('===') && line.endsWith('===')}>
        {#if line.startsWith('===') && line.endsWith('===')}
          <span class="section-title">{line.replace(/===/g, '').trim()}</span>
        {:else}
          <span class="line-text">{line}</span>
        {/if}
      </div>
    {/each}

    {#if !sysInfo && !snapshot.loading && !snapshot.error}
      <div class="empty">{t('tools.clickRefresh')}</div>
    {/if}
  </div>
</div>

<style>
  .sysinfo-panel {
    display: flex;
    flex-direction: column;
    height: 100%;
    background: var(--bg-tertiary);
  }

  .toolbar {
    display: flex;
    padding: 8px 12px;
    border-bottom: 1px solid var(--border-primary);
  }

  .action-btn {
    background: transparent;
    border: 1px solid var(--border-primary);
    color: var(--text-secondary);
    padding: 5px 12px;
    border-radius: 4px;
    cursor: pointer;
    font-size: 12px;
  }

  .action-btn:hover {
    background: var(--bg-hover);
    color: var(--text-primary);
  }

  .action-btn:disabled {
    opacity: 0.5;
  }

  .error {
    background: var(--error-bg);
    color: var(--error);
    padding: 6px 12px;
    font-size: 12px;
  }

  .info-content {
    flex: 1;
    overflow: auto;
    padding: 8px 0;
    font-family: 'JetBrains Mono', monospace;
    font-size: 12px;
  }

  .info-line {
    padding: 1px 12px;
  }

  .info-line:hover {
    background: var(--bg-hover);
  }

  .info-line.header {
    padding: 8px 12px 4px;
  }

  .section-title {
    color: var(--accent);
    font-weight: 600;
    font-size: 12px;
    text-transform: uppercase;
    letter-spacing: 0.5px;
  }

  .line-text {
    color: var(--text-primary);
    white-space: pre;
  }

  .empty {
    text-align: center;
    color: var(--text-tertiary);
    padding: 24px;
    font-size: 13px;
  }
</style>
