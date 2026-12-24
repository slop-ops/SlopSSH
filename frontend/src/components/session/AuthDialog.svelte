<script lang="ts">
  import { answerAuthPrompt, currentAuthPrompt, type AuthChallenge } from '$lib/stores/auth-challenge.svelte'
  import { t } from '$lib/utils/i18n'

  const prompt = $derived(currentAuthPrompt())
  let error = $state('')

  /** Opens as a modal and puts the focus on the first field. */
  function modal(dialog: HTMLDialogElement) {
    const opener = document.activeElement as HTMLElement | null
    dialog.showModal()
    dialog.querySelector<HTMLElement>('input:not([type="checkbox"]), button.primary')?.focus()
    // Removing an open dialog drops the focus: give it back.
    return () => opener?.focus()
  }

  async function answer(id: string, answers: string[] | null, save = false) {
    error = ''
    try {
      await answerAuthPrompt(id, answers, save)
    } catch (reason) {
      error = String(reason)
    }
  }

  function submit(event: SubmitEvent, id: string) {
    event.preventDefault()
    const form = event.currentTarget as HTMLFormElement
    const fields = form.querySelectorAll<HTMLInputElement>('input[data-answer]')
    const save = form.querySelector<HTMLInputElement>('input[type="checkbox"]')?.checked ?? false
    void answer(id, Array.from(fields, (field) => field.value), save)
  }

  function title(challenge: AuthChallenge) {
    return t(`routes.authTitle_${challenge.kind}`)
  }

  function promptLabel(challenge: AuthChallenge, text: string) {
    if (challenge.kind === 'password' || challenge.kind === 'proxy_password') return t('routes.password')
    if (challenge.kind === 'passphrase') return t('routes.passphrase')
    return text || t('routes.response')
  }
</script>

{#if prompt}
  {@const { id, challenge } = prompt}
  {#key id}
    <dialog
      {@attach modal}
      aria-labelledby="auth-title"
      oncancel={(event) => {
        event.preventDefault()
        void answer(id, null)
      }}
    >
      <form onsubmit={(event) => submit(event, id)}>
        <h2 id="auth-title">{title(challenge)}</h2>
        <p class="target">
          <strong>{challenge.username}@{challenge.host}</strong> · {t('routes.port', { port: String(challenge.port) })}
          · {#if challenge.kind === 'proxy_password'}{t('routes.proxyServer')}{:else}{challenge.hop ? t('routes.jumpHop', { hop: String(challenge.hop) }) : t('routes.destination')}{/if}
        </p>
        {#if challenge.key_path}<p class="target">{t('routes.keyFile', { path: challenge.key_path })}</p>{/if}
        {#if challenge.retry}<p class="retry" role="alert">{t(`routes.authRetry_${challenge.kind}`)}</p>{/if}
        {#if challenge.name || challenge.instructions}
          <div class="server-message">
            <p class="server-label">{t('routes.serverMessage')}</p>
            {#if challenge.name}<p>{challenge.name}</p>{/if}
            {#if challenge.instructions}<p>{challenge.instructions}</p>{/if}
          </div>
        {/if}
        {#each challenge.prompts as field, index (index)}
          <label>
            <span>{promptLabel(challenge, field.text)}</span>
            <input data-answer type={field.echo ? 'text' : 'password'} autocomplete="off" spellcheck="false" />
          </label>
        {/each}
        {#if (challenge.kind === 'password' && challenge.hop === null) || challenge.kind === 'proxy_password'}
          <label class="save"><input type="checkbox" /> <span>{t('routes.savePassword')}</span></label>
        {/if}
        <div class="actions">
          <button type="button" onclick={() => answer(id, null)}>{t('common.cancel')}</button>
          <button type="submit" class="primary">{t('routes.continue')}</button>
        </div>
      </form>
    </dialog>
  {/key}
{/if}
{#if error}<p class="answer-error" role="alert">{error}</p>{/if}

<style>
  dialog {
    width: min(28rem, 90vw);
    padding: 1.25rem;
    color: var(--text-primary);
    background: var(--bg-secondary);
    border: 1px solid var(--border-primary);
    border-radius: 0.75rem;
  }
  dialog::backdrop { background: rgb(0 0 0 / 65%); }
  form { display: flex; flex-direction: column; gap: 0.75rem; }
  h2, p { margin: 0; overflow-wrap: anywhere; }
  .target { color: var(--text-secondary); }
  .retry { color: var(--error); }
  .server-message {
    padding: 0.5rem 0.75rem;
    border-left: 3px solid var(--border-primary);
    white-space: pre-wrap;
    max-height: 10rem;
    overflow: auto;
  }
  .server-label { font-size: 0.8em; color: var(--text-secondary); }
  label { display: flex; flex-direction: column; gap: 0.25rem; }
  label span { white-space: pre-wrap; overflow-wrap: anywhere; }
  label.save { flex-direction: row; align-items: center; }
  input:not([type='checkbox']) {
    padding: 0.5rem;
    color: var(--text-primary);
    background: var(--bg-primary);
    border: 1px solid var(--border-primary);
    border-radius: 0.375rem;
  }
  input:focus-visible, button:focus-visible { outline: 2px solid var(--accent); outline-offset: 1px; }
  .actions { display: flex; justify-content: flex-end; gap: 0.5rem; }
  .answer-error { position: fixed; bottom: 1rem; right: 1rem; z-index: 10000; }
</style>
