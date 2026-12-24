<script lang="ts">
  import { getTransfers, startTransferStore } from '$lib/stores/transfers.svelte'
  import { totals } from '$lib/files/queue'
  import { t } from '$lib/utils/i18n'

  /** Keeps transfer progress visible whatever view is open. */
  startTransferStore()
  let summary = $derived(totals(getTransfers()))
</script>

<span class="transfer-status" role="status">
  {#if summary.active > 0}
    {t('fileOps.statusActive', { count: String(summary.active), percent: String(summary.percent) })}
  {/if}
  {#if summary.failed > 0}
    <span class="failed">{t('fileOps.statusFailed', { count: String(summary.failed) })}</span>
  {/if}
</span>

<style>
  .transfer-status {
    display: inline-flex;
    gap: 8px;
    font-size: 11px;
    white-space: nowrap;
  }

  .failed {
    color: var(--error);
  }
</style>
