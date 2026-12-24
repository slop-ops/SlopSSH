<script lang="ts">
  import Icon from '../common/Icon.svelte'
  import ConflictDialog from './ConflictDialog.svelte'
  import * as files from '$lib/api/files'
  import { decide } from '$lib/files/conflicts'
  import { baseName, formatSize, parentPath } from '$lib/files/paths'
  import { isFinal, percent, totals } from '$lib/files/queue'
  import {
    getPartials,
    getTransfers,
    refreshPartials,
    refreshTransfers,
    startTransferStore,
  } from '$lib/stores/transfers.svelte'
  import { showToast } from '$lib/stores/toast.svelte'
  import type { TransferProgress } from '$lib/types'
  import { t } from '$lib/utils/i18n'

  let { onRevealInFiles }: { onRevealInFiles?: (sessionId: string, dir: string) => void } = $props()

  let expanded = $state(true)
  let conflicts = $state<ConflictDialog>()

  startTransferStore()

  let transfers = $derived(getTransfers())
  let partials = $derived(getPartials())
  let summary = $derived(totals(transfers))

  function name(item: TransferProgress): string {
    const path = item.dest_path ?? ''
    return baseName(path, item.direction === 'Download') || item.id
  }

  async function run(action: () => Promise<unknown>) {
    try {
      await action()
    } catch (error) {
      showToast(String(error), 'error')
    }
  }

  async function retry(item: TransferProgress) {
    if (item.error_kind !== 'exists' && item.error_kind !== 'changed') {
      await files.transferRetry(item.id)
      return
    }
    // The destination is not what the user last saw, so ask again.
    const direction = item.direction === 'Download' ? 'download' : 'upload'
    const local = direction === 'download'
    const dest = item.dest_path ?? ''
    const fileName = baseName(dest, local)
    const existing = await files.transferInspect(item.session_id ?? '', direction, parentPath(dest, local), [fileName])
    const decisions = await decide([item], existing, async (_, found, remaining) =>
      (await conflicts?.ask(fileName, found, remaining)) ?? null,
    )
    const decision = decisions?.[0]
    if (decision) await files.transferRetry(item.id, decision.policy, decision.expected)
  }

  async function clearFinished() {
    await files.transferClearCompleted()
    await refreshTransfers()
  }

  async function partial(action: (id: string) => Promise<void>, id: string) {
    await run(() => action(id))
    await refreshPartials()
  }
</script>

{#if transfers.length > 0 || partials.length > 0}
  <section class="transfer-queue" aria-label={t('files.transfers')}>
    <div class="header">
      <button type="button" class="toggle" aria-expanded={expanded} onclick={() => (expanded = !expanded)}>
        <Icon name={expanded ? 'chevron-down' : 'chevron-right'} size={12} /> {t('files.transfers')}
      </button>
      <span class="totals">
        {t('fileOps.totals', {
          active: String(summary.active),
          committed: String(summary.committed),
          failed: String(summary.failed),
          cancelled: String(summary.cancelled),
        })}
      </span>
      {#if summary.total > summary.active}
        <button type="button" onclick={() => run(clearFinished)}>{t('fileOps.clearFinished')}</button>
      {/if}
    </div>

    {#if expanded}
      <ul>
        {#each transfers as item (item.id)}
          <li>
            <div class="line">
              <Icon name={item.direction === 'Download' ? 'arrow-down' : 'arrow-up'} size={12} />
              <span class="name" title={item.dest_path}>{name(item)}</span>
              <span class="state" class:success={item.status === 'Committed'} class:failed={item.status === 'Failed'}>
                {t(`fileOps.state${item.status}`)}
              </span>
              <span class="size">
                {formatSize(item.bytes_transferred)} / {formatSize(item.total_bytes)}
                {#if item.status === 'Running' && item.speed_bps > 0}
                  · {formatSize(item.speed_bps)}/s
                {/if}
              </span>
              {#if item.status === 'Queued' || item.status === 'Running'}
                <button type="button" aria-label={t('fileOps.cancelItem', { name: name(item) })} onclick={() => run(() => files.transferCancel(item.id))}>
                  {t('common.cancel')}
                </button>
              {:else if item.status === 'Failed' || item.status === 'Cancelled'}
                <button type="button" aria-label={t('fileOps.retryItem', { name: name(item) })} onclick={() => run(() => retry(item))}>
                  {t('fileOps.retry')}
                </button>
                {#if item.direction === 'Download' && item.error_kind === 'sourceChanged'}
                  <button type="button" title={t('fileOps.snapshotHint')} onclick={() => run(() => files.transferRetrySnapshot(item.id))}>
                    {t('fileOps.snapshot')}
                  </button>
                {/if}
              {:else if item.status === 'Committed' && item.direction === 'Upload' && onRevealInFiles}
                <button type="button" onclick={() => onRevealInFiles(item.session_id ?? '', parentPath(item.dest_path ?? '/', false))}>
                  {t('fileOps.reveal')}
                </button>
              {/if}
            </div>
            {#if !isFinal(item.status)}
              <progress max="100" value={percent(item)} aria-label={name(item)}></progress>
            {/if}
            {#if item.error}
              <div class="failed" role="alert">{item.error}</div>
            {/if}
          </li>
        {/each}
      </ul>

      {#if partials.length > 0}
        <div class="partials">
          <strong>{t('fileOps.partialsTitle', { count: String(partials.length) })}</strong>
          <ul>
            {#each partials as entry (entry.id)}
              <li class="line">
                <span class="name" title={entry.path}>{entry.local ? t('fileOps.thisComputer') : entry.host}: {entry.path}</span>
                <button type="button" onclick={() => partial(files.transferPartialDelete, entry.id)}>
                  {t('common.delete')}
                </button>
                <button type="button" onclick={() => partial(files.transferPartialForget, entry.id)}>
                  {t('fileOps.keepFile')}
                </button>
              </li>
            {/each}
          </ul>
        </div>
      {/if}
    {/if}
  </section>
{/if}

<ConflictDialog bind:this={conflicts} />

<style>
  .transfer-queue {
    border-top: 1px solid var(--border-primary);
    background: var(--bg-secondary);
    max-height: 220px;
    overflow-y: auto;
    flex-shrink: 0;
    font-size: 11px;
  }

  .header,
  .line {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 3px 12px;
  }

  .header {
    position: sticky;
    top: 0;
    background: var(--bg-secondary);
    border-bottom: 1px solid var(--border-primary);
  }

  .totals {
    flex: 1;
    color: var(--text-tertiary);
  }

  button {
    background: none;
    border: 1px solid var(--border-primary);
    border-radius: 3px;
    color: var(--text-secondary);
    cursor: pointer;
    font: inherit;
    padding: 1px 6px;
  }

  button:hover {
    color: var(--text-primary);
    background: var(--bg-hover);
  }

  button:focus-visible {
    outline: 2px solid var(--accent);
  }

  .toggle {
    border: none;
    text-transform: uppercase;
  }

  ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }

  .name {
    flex: 1;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .size,
  .state {
    color: var(--text-tertiary);
    white-space: nowrap;
  }

  .state.success {
    color: var(--success);
  }

  .failed,
  .state.failed {
    color: var(--error);
  }

  li > .failed {
    padding: 0 12px 2px 28px;
  }

  progress {
    display: block;
    width: calc(100% - 24px);
    height: 4px;
    margin: 0 12px;
    accent-color: var(--accent);
  }

  .partials {
    border-top: 1px solid var(--border-primary);
    padding-top: 4px;
  }

  .partials strong {
    padding: 0 12px;
  }
</style>
