<script lang="ts">
  import Modal from './Modal.svelte'
  import type { Existing } from '$lib/api/files'
  import { canOverwrite, type Answer, type Choice } from '$lib/files/conflicts'
  import { formatSize } from '$lib/files/paths'
  import { t } from '$lib/utils/i18n'

  interface Question {
    name: string
    existing: Existing
    remaining: number
    resolve: (answer: Answer | null) => void
  }

  let question = $state<Question | null>(null)
  let applyToAll = $state(false)
  let previous: Promise<unknown> = Promise.resolve()

  /** Asks about one existing destination; `null` means cancel everything. */
  export function ask(name: string, existing: Existing, remaining: number): Promise<Answer | null> {
    const next = previous.then(
      () =>
        new Promise<Answer | null>((resolve) => {
          applyToAll = false
          question = { name, existing, remaining, resolve }
        }),
    )
    previous = next
    return next
  }

  function answer(choice: Choice | null) {
    const current = question
    question = null
    current?.resolve(choice ? { choice, applyToAll } : null)
  }
</script>

{#if question}
  {@const existing = question.existing}
  <Modal label={t('fileOps.existsTitle')} onclose={() => answer(null)}>
    <h3>{t('fileOps.existsTitle')}</h3>
    <p>{t('fileOps.existsMessage', { name: question.name })}</p>
    {#if existing.kind === 'file'}
      <p class="detail">
        {formatSize(existing.size)} · {new Date(existing.modifiedMs).toLocaleString()}
      </p>
    {/if}
    {#if existing.linkTarget}
      <p class="detail">{t('fileOps.existsLink', { target: existing.linkTarget })}</p>
    {/if}
    {#if existing.kind !== 'file'}
      <p class="detail">{t('fileOps.existsNotFile')}</p>
    {:else if !existing.canReplace}
      <p class="detail">{t('fileOps.noAtomicReplace')}</p>
    {/if}
    {#if question.remaining > 0}
      <label class="all">
        <input type="checkbox" bind:checked={applyToAll} />
        {t('fileOps.applyToAll', { count: String(question.remaining) })}
      </label>
    {/if}
    <div class="actions">
      <button type="button" onclick={() => answer(null)}>{t('common.cancel')}</button>
      <button type="button" onclick={() => answer('skip')}>{t('fileOps.skip')}</button>
      <button type="button" class="primary" data-autofocus onclick={() => answer('keepBoth')}>
        {t('fileOps.keepBoth')}
      </button>
      <button type="button" class="danger" disabled={!canOverwrite(existing)} onclick={() => answer('overwrite')}>
        {t('fileOps.overwrite')}
      </button>
    </div>
  </Modal>
{/if}

<style>
  p {
    margin: 4px 0;
  }

  .detail {
    color: var(--text-tertiary);
    font-size: 12px;
  }

  .all {
    display: flex;
    gap: 6px;
    align-items: center;
    margin-top: 8px;
  }
</style>
