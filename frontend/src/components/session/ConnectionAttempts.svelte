<script lang="ts">
  import { listSessions } from '$lib/api/invoke'
  import { sshCancelConnect } from '$lib/api/routes'
  import { pendingAttempts } from '$lib/stores/connection-attempts.svelte'
  import { t } from '$lib/utils/i18n'
  import type { SessionFolder } from '$lib/types'

  /** `covered` are the hosts whose pane or status bar already offers Cancel. */
  let { covered }: { covered: ReadonlySet<string> } = $props()

  const attempts = $derived(pendingAttempts().filter((attempt) => !covered.has(attempt.sessionId)))
  let names = $state<Record<string, string>>({})

  function collect(folder: SessionFolder, found: Record<string, string>) {
    for (const item of folder.items ?? []) found[item.id] = item.name || item.host
    for (const sub of folder.folders ?? []) collect(sub, found)
    return found
  }

  $effect(() => {
    if (attempts.length === 0) return
    listSessions()
      .then((root) => { names = collect(root, {}) })
      .catch(() => {})
  })
</script>

{#if attempts.length > 0}
  <ul class="attempts" aria-label={t('routes.pendingConnections')}>
    {#each attempts as attempt (attempt.attemptId)}
      <li>
        <span role="status">{t('routes.connectingTo', { name: names[attempt.sessionId] ?? '…' })}</span>
        <button type="button" class="btn" onclick={() => sshCancelConnect(attempt.sessionId)}>{t('routes.cancelConnection')}</button>
      </li>
    {/each}
  </ul>
{/if}

<style>
  .attempts {
    position: fixed;
    right: 1rem;
    bottom: 2.5rem;
    z-index: 900;
    margin: 0;
    padding: 0;
    list-style: none;
    display: flex;
    flex-direction: column;
    gap: 0.5rem;
  }
  li {
    display: flex;
    align-items: center;
    gap: 0.75rem;
    padding: 0.5rem 0.75rem;
    color: var(--text-primary);
    background: var(--bg-secondary);
    border: 1px solid var(--border-primary);
    border-radius: 0.5rem;
    /* Quick connections never show it. */
    visibility: hidden;
    animation: appear 0s 0.8s forwards;
  }
  @keyframes appear { to { visibility: visible; } }
</style>
