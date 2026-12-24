<script lang="ts">
  import Modal from '../files/Modal.svelte'
  import { t } from '$lib/utils/i18n'
  import type { QuitRisk } from '$lib/workspace/quit.svelte'

  let {
    risk,
    hostName,
    onkeep,
    onquit,
  }: {
    risk: QuitRisk
    hostName: (sessionId: string) => string
    onkeep: () => void
    onquit: () => void
  } = $props()

  let keep = $derived(t(risk.files.length ? 'shell.quit.keepEditing' : 'shell.quit.keepOpen'))
</script>

<Modal label={t('shell.quit.title')} onclose={onkeep}>
  <h3>{t('shell.quit.title')}</h3>
  {#if risk.files.length}
    <p>{t('shell.quit.files')}</p>
    <ul>
      {#each risk.files as file (file.sessionId + file.path)}
        <li>{t('shell.quit.file', { host: hostName(file.sessionId), path: file.path })}</li>
      {/each}
    </ul>
  {/if}
  {#if risk.transfers}
    <p>{t('shell.quit.transfers', { count: String(risk.transfers) })}</p>
  {/if}
  <div class="actions">
    <button type="button" data-autofocus onclick={onkeep}>{keep}</button>
    <button type="button" class="danger" onclick={onquit}>
      {t(risk.files.length ? 'shell.quit.discard' : 'shell.quit.anyway')}
    </button>
  </div>
</Modal>

<style>
  ul {
    max-height: 40vh;
    overflow: auto;
    margin: var(--space-2) 0;
    padding-left: var(--space-4);
  }
</style>
