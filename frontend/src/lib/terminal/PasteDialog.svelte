<script lang="ts">
  import { t } from '$lib/utils/i18n'
  import { answerPaste, pendingPaste } from './paste-request.svelte'

  const PREVIEW_LIMIT = 4000

  const request = $derived(pendingPaste())
  const lines = $derived(request ? request.text.replace(/\r\n?/g, '\n').split('\n').length : 0)
  let dialog: HTMLDialogElement | undefined = $state()

  $effect(() => {
    if (request && dialog && !dialog.open) {
      dialog.showModal()
      // Cancel is the default: Enter must not send by accident.
      dialog.querySelector('button')?.focus()
    }
  })

  function answer(confirmed: boolean) {
    // Closing first hands focus back to where it was before the dialog.
    dialog?.close()
    answerPaste(confirmed)
  }
</script>

{#if request}
  <dialog
    bind:this={dialog}
    aria-labelledby="paste-title"
    oncancel={(e) => { e.preventDefault(); answer(false) }}
  >
    <h2 id="paste-title">{t('keys.paste.title')}</h2>
    <p>{t('keys.paste.destination', { target: request.label })}</p>
    <p>{t('keys.paste.lines', { count: String(lines) })}</p>
    <pre>{request.text.slice(0, PREVIEW_LIMIT)}</pre>
    {#if request.text.length > PREVIEW_LIMIT}
      <p>{t('keys.paste.truncated', { count: String(request.text.length) })}</p>
    {/if}
    <div class="actions">
      <button onclick={() => answer(false)}>{t('common.cancel')}</button>
      <button onclick={() => answer(true)}>{t('keys.paste.confirm')}</button>
    </div>
  </dialog>
{/if}

<style>
  dialog {
    width: min(36rem, 90vw);
    padding: 1.25rem;
    color: var(--text-primary);
    background: var(--bg-secondary);
    border: 1px solid var(--border-primary);
    border-radius: 0.75rem;
  }
  dialog::backdrop { background: rgb(0 0 0 / 65%); }
  h2 { margin: 0 0 0.5rem; font-size: 1rem; }
  p { margin: 0 0 0.5rem; font-size: 13px; overflow-wrap: anywhere; }
  pre {
    max-height: 40vh;
    overflow: auto;
    padding: 8px;
    background: var(--bg-primary);
    border: 1px solid var(--border-primary);
    border-radius: 4px;
    font-size: 12px;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .actions { display: flex; justify-content: flex-end; gap: 0.5rem; }
  button {
    padding: 6px 14px;
    color: var(--text-primary);
    background: var(--bg-hover);
    border: 1px solid var(--border-primary);
    border-radius: 4px;
    cursor: pointer;
    font: inherit;
  }
</style>
