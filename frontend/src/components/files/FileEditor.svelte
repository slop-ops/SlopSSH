<script lang="ts">
  import Icon from '../common/Icon.svelte'
  import { tick } from 'svelte'
  import Modal from './Modal.svelte'
  import { closeBuffer, getBuffer, isDirty, load, save } from '$lib/stores/editors.svelte'
  import { baseName } from '$lib/files/paths'
  import { t } from '$lib/utils/i18n'

  /**
   * Covers the file browser rather than the whole window, so that reconnecting
   * stays possible while there are unsaved changes.
   */
  let { sessionId, onclose }: { sessionId: string; onclose: () => void } = $props()

  let buffer = $derived(getBuffer(sessionId))
  let dirty = $derived(buffer ? isDirty(buffer) : false)
  let textarea = $state<HTMLTextAreaElement>()
  let confirm = $state<'close' | 'reload' | null>(null)

  $effect(() => {
    if (textarea) tick().then(() => textarea?.focus())
  })

  function close() {
    closeBuffer(sessionId)
    onclose()
  }

  function requestClose() {
    if (dirty) confirm = 'close'
    else close()
  }

  function requestReload() {
    if (dirty) confirm = 'reload'
    else load(sessionId)
  }

  function discard() {
    const action = confirm
    confirm = null
    if (action === 'close') close()
    else load(sessionId)
  }

  function handleKeydown(event: KeyboardEvent) {
    if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 's') {
      event.preventDefault()
      if (dirty) save(sessionId, 'check')
    }
  }
</script>

{#if buffer}
  <section class="editor-panel" aria-label={t('fileOps.editorLabel', { name: baseName(buffer.path, false) })}>
    <header>
      <span class="path" title={buffer.path}>{buffer.path}</span>
      {#if buffer.document?.linkTarget}
        <span class="note"><Icon name="arrow-right" size={12} /> {buffer.document.linkTarget}</span>
      {/if}
      {#if buffer.document}
        <span class="note">
          {buffer.document.format.encoding} · {buffer.document.format.lineEnding}
        </span>
      {/if}
      {#if dirty}
        <span class="dirty">{t('files.modified')}</span>
      {/if}
      <span class="spacer"></span>
      {#if buffer.document}
        <button type="button" class="primary" disabled={!dirty || buffer.saving} onclick={() => save(sessionId, 'check')}>
          {buffer.saving ? t('files.saving') : t('files.saveCtrl')}
        </button>
      {/if}
      <button type="button" disabled={buffer.loading} onclick={requestReload}>{t('fileOps.reload')}</button>
      <button type="button" onclick={requestClose}>{t('common.close')}</button>
    </header>

    {#if buffer.error}
      <div class="banner error" role="alert">{buffer.error}</div>
    {/if}
    {#if buffer.conflict}
      <div class="banner conflict" role="alert">
        <span>{buffer.conflict.current ? t('fileOps.conflictChanged') : t('fileOps.conflictDeleted')}</span>
        {#if buffer.conflict.current}
          <button type="button" onclick={requestReload}>{t('fileOps.reload')}</button>
        {/if}
        <button type="button" disabled={buffer.saving} onclick={() => save(sessionId, 'overwrite')}>
          {t('fileOps.overwrite')}
        </button>
        <button type="button" disabled={buffer.saving} onclick={() => save(sessionId, 'copy')}>
          {t('fileOps.saveCopy')}
        </button>
      </div>
    {/if}

    {#if buffer.loading}
      <div class="loading">{t('files.loadFile')}</div>
    {:else if buffer.document}
      <textarea
        bind:this={textarea}
        bind:value={buffer.text}
        onkeydown={handleKeydown}
        aria-label={t('fileOps.editorContent')}
        spellcheck="false"
        wrap="off"
      ></textarea>
    {/if}
  </section>
{/if}

{#if confirm}
  <Modal label={t('fileOps.discardTitle')} onclose={() => (confirm = null)}>
    <h3>{t('fileOps.discardTitle')}</h3>
    <p>{t('fileOps.discardMessage', { name: buffer?.path ?? '' })}</p>
    <div class="actions">
      <button type="button" data-autofocus onclick={() => (confirm = null)}>{t('fileOps.keepEditing')}</button>
      <button type="button" class="danger" onclick={discard}>{t('fileOps.discard')}</button>
    </div>
  </Modal>
{/if}

<style>
  .editor-panel {
    position: absolute;
    inset: 0;
    z-index: 20;
    display: flex;
    flex-direction: column;
    background: var(--bg-tertiary);
  }

  header,
  .banner {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 6px 10px;
    border-bottom: 1px solid var(--border-primary);
    font-size: 12px;
  }

  .path {
    font-family: monospace;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .note {
    color: var(--text-tertiary);
    white-space: nowrap;
  }

  .dirty {
    color: var(--warning);
  }

  .spacer {
    flex: 1;
  }

  button {
    padding: 4px 10px;
    border-radius: 4px;
    border: 1px solid var(--border-primary);
    background: var(--bg-secondary);
    color: var(--text-primary);
    cursor: pointer;
    font: inherit;
    white-space: nowrap;
  }

  button.primary {
    background: var(--accent);
    color: var(--text-inverse);
  }

  button:disabled {
    opacity: 0.5;
    cursor: default;
  }

  button:focus-visible,
  textarea:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: -2px;
  }

  .banner.error {
    color: var(--error);
    background: var(--error-bg);
  }

  .banner.conflict {
    color: var(--warning);
    flex-wrap: wrap;
  }

  textarea {
    flex: 1;
    border: none;
    resize: none;
    padding: 12px;
    background: var(--bg-primary);
    color: var(--text-primary);
    font-family: 'JetBrains Mono', monospace;
    font-size: 13px;
    line-height: 1.5;
    tab-size: 4;
  }

  .loading {
    padding: 24px;
    color: var(--text-tertiary);
    text-align: center;
  }
</style>
