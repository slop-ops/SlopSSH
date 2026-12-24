<script lang="ts">
  import {
    answerHostKeyPrompt,
    currentHostKeyPrompt,
    type HostKeyDecision,
  } from '$lib/stores/host-key.svelte'

  const prompt = $derived(currentHostKeyPrompt())
  let error = $state('')

  function modal(dialog: HTMLDialogElement) {
    const opener = document.activeElement as HTMLElement | null
    dialog.showModal()
    // Removing an open dialog drops the focus: give it back.
    return () => opener?.focus()
  }

  async function answer(id: string, decision: HostKeyDecision) {
    error = ''
    try {
      await answerHostKeyPrompt(id, decision)
    } catch (reason) {
      error = String(reason)
    }
  }
</script>

{#if prompt}
  {@const { id, question } = prompt}
  {#key id}
    <dialog
      {@attach modal}
      aria-labelledby="host-key-title"
      oncancel={(event) => {
        event.preventDefault()
        void answer(id, 'reject')
      }}
    >
      <h2 id="host-key-title">Verify SSH host key</h2>
      <p>Compare the fingerprint with a trusted source before connecting.</p>
      <dl>
        <dt>{question.hop ? `Jump host ${question.hop}` : 'Server'}</dt>
        <dd>{question.host} · port {question.port}</dd>
        <dt>Algorithm</dt>
        <dd>{question.algorithm}</dd>
        <dt>Fingerprint</dt>
        <dd><code>{question.fingerprint}</code></dd>
      </dl>
      <div class="actions">
        <button onclick={() => answer(id, 'reject')}>Reject</button>
        <button onclick={() => answer(id, 'trust_once')}>Trust once</button>
        <button onclick={() => answer(id, 'remember')}>Trust and remember</button>
      </div>
    </dialog>
  {/key}
{/if}
{#if error}<p class="decision-error" role="alert">{error}</p>{/if}

<style>
  dialog {
    max-width: min(32rem, 90vw);
    padding: 1.25rem;
    color: var(--text-primary);
    background: var(--bg-secondary);
    border: 1px solid var(--border-primary);
    border-radius: 0.75rem;
  }
  dialog::backdrop { background: rgb(0 0 0 / 65%); }
  dt { font-weight: 600; }
  dd { margin: 0 0 0.75rem; overflow-wrap: anywhere; }
  .actions { display: flex; flex-wrap: wrap; gap: 0.5rem; }
  .decision-error { position: fixed; bottom: 1rem; right: 1rem; z-index: 10000; }
</style>
