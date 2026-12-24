<script lang="ts">
  import { t } from '$lib/utils/i18n'

  let {
    sampledAt = null,
    failed = false,
    notes = [],
    isVisible = true,
    staleAfterMs = 30_000,
  }: {
    sampledAt?: number | null
    failed?: boolean
    notes?: (string | false | null | undefined)[]
    isVisible?: boolean
    staleAfterMs?: number
  } = $props()

  let now = $state(Date.now())

  $effect(() => {
    if (!isVisible) return
    now = Date.now()
    const timer = setInterval(() => (now = Date.now()), 5000)
    return () => clearInterval(timer)
  })

  let stale = $derived(sampledAt !== null && (failed || now - sampledAt > staleAfterMs))
  let shown = $derived(notes.filter(Boolean) as string[])
</script>

{#if sampledAt !== null || shown.length}
  <div class="panel-status" role="status">
    {#if sampledAt !== null}
      <span>{t('remoteTools.sampledAt', { time: new Date(sampledAt).toLocaleTimeString() })}</span>
      {#if stale}
        <span class="stale">{t('remoteTools.stale')}</span>
      {/if}
    {/if}
    {#each shown as note}
      <span class="note">{note}</span>
    {/each}
  </div>
{/if}

<style>
  .panel-status {
    display: flex;
    flex-wrap: wrap;
    gap: 10px;
    padding: 3px 12px;
    font-size: 11px;
    color: var(--text-secondary);
    border-bottom: 1px solid var(--border-primary);
    flex-shrink: 0;
  }

  .stale,
  .note {
    color: var(--warning, #d97706);
  }
</style>
