<script lang="ts">
  import { storageNotices } from '$lib/stores/storage-notices.svelte'
  import Icon from '../common/Icon.svelte'
  import * as api from '$lib/api/invoke'
  import { t } from '$lib/utils/i18n'
  import type { Snippet } from '$lib/types'

  let {
    target,
    onSend,
    onclose,
  }: {
    /** The focused pane's host; input goes nowhere else. */
    target: string | null
    onSend: (command: string) => void
    onclose?: () => void
  } = $props()

  let snippets = $state<Snippet[]>([])
  let search = $state('')
  let showForm = $state(false)
  let editingId = $state<string | null>(null)
  let formName = $state('')
  let formCommand = $state('')
  let formDescription = $state('')
  let error = $state('')

  /** Lines shown in the list; the confirmation before sending shows them all. */
  const PREVIEW_LINES = 4
  const lines = (command: string) => command.split(/\r\n?|\n/)
  const preview = (command: string) => lines(command).slice(0, PREVIEW_LINES).join('\n')

  $effect(() => {
    loadSnippets()
  })

  async function loadSnippets() {
    try {
      const result = await api.listSnippets()
      snippets = Array.isArray(result) ? result : []
    } catch {
      snippets = []
    }
    // Reading them may have recovered the file.
    void storageNotices.refresh()
  }

  let filtered = $derived(
    snippets.filter(
      (s) =>
        !search ||
        s.name.toLowerCase().includes(search.toLowerCase()) ||
        s.command.toLowerCase().includes(search.toLowerCase()),
    ),
  )

  async function saveSnippet() {
    if (!formName.trim() || !formCommand.trim()) return
    try {
      if (editingId) {
        await api.updateSnippet({
          id: editingId,
          name: formName.trim(),
          command: formCommand.trim(),
          description: formDescription.trim() || null,
        })
      } else {
        await api.createSnippet({
          id: '',
          name: formName.trim(),
          command: formCommand.trim(),
          description: formDescription.trim() || null,
        })
      }
      error = ''
      resetForm()
      await loadSnippets()
    } catch (e) {
      error = String(e)
    }
  }

  async function deleteSnippet(id: string) {
    try {
      await api.deleteSnippet(id)
      await loadSnippets()
    } catch (e) {
      error = String(e)
    }
  }

  function editSnippet(snippet: Snippet) {
    editingId = snippet.id
    formName = snippet.name
    formCommand = snippet.command
    formDescription = snippet.description || ''
    showForm = true
  }

  function resetForm() {
    editingId = null
    formName = ''
    formCommand = ''
    formDescription = ''
    showForm = false
  }
</script>

<div class="snippet-panel" role="region" aria-label={t('terminal.snippets')}>
  <div class="panel-header">
    <h2>{t('terminal.snippets')}</h2>
    <button type="button" class="icon-button" onclick={() => { resetForm(); showForm = true }} title={t('shell.snippets.add')} aria-label={t('shell.snippets.add')}>
      <Icon name="plus" />
    </button>
    {#if onclose}
      <button type="button" class="icon-button" onclick={onclose} title={t('shell.snippets.close')} aria-label={t('shell.snippets.close')}>
        <Icon name="close" size={12} />
      </button>
    {/if}
  </div>

  <p class="target" role="status">
    {target ? t('shell.snippets.sendTo', { host: target }) : t('shell.snippets.noTarget')}
  </p>

  <div class="search-bar">
    <input type="search" bind:value={search} placeholder={t('terminal.search')} aria-label={t('terminal.search')} />
  </div>

  {#if error}
    <p class="error" role="alert">{t('shell.snippets.failed', { error })}</p>
  {/if}

  {#if showForm}
    <div class="form">
      <input type="text" bind:value={formName} placeholder={t('terminal.snippetName')} aria-label={t('terminal.snippetName')} />
      <textarea bind:value={formCommand} placeholder={t('terminal.snippetCommand')} aria-label={t('terminal.snippetCommand')} rows="3"></textarea>
      <input type="text" bind:value={formDescription} placeholder={t('terminal.snippetDescription')} aria-label={t('terminal.snippetDescription')} />
      <div class="form-actions">
        <button type="button" class="btn primary" onclick={saveSnippet}>
          {editingId ? t('terminal.update') : t('terminal.save')}
        </button>
        <button type="button" class="btn" onclick={resetForm}>{t('session.cancel')}</button>
      </div>
    </div>
  {/if}

  <ul class="snippet-list">
    {#each filtered as snippet (snippet.id)}
      <li class="snippet-item">
        <button type="button" class="snippet-info" onclick={() => onSend(snippet.command)}>
          <span class="snippet-name" id="snippet-{snippet.id}">{snippet.name}</span>
          <span class="snippet-cmd">{preview(snippet.command)}</span>
          {#if lines(snippet.command).length > PREVIEW_LINES}
            <span class="more">{t('shell.snippets.moreLines', { count: String(lines(snippet.command).length - PREVIEW_LINES) })}</span>
          {/if}
        </button>
        <button type="button" class="icon-button" onclick={() => editSnippet(snippet)} aria-label={t('shell.snippets.edit')} aria-describedby="snippet-{snippet.id}" title={t('shell.snippets.edit')}>
          <Icon name="edit" size={12} />
        </button>
        <button type="button" class="icon-button" onclick={() => deleteSnippet(snippet.id)} aria-label={t('shell.snippets.remove')} aria-describedby="snippet-{snippet.id}" title={t('shell.snippets.remove')}>
          <Icon name="trash" size={12} />
        </button>
      </li>
    {:else}
      <li class="empty">{search ? t('terminal.noMatches') : t('terminal.noSnippets')}</li>
    {/each}
  </ul>
</div>

<style>
  .snippet-panel {
    display: flex;
    flex-direction: column;
    flex: none;
    width: 240px;
    max-width: 100%;
    min-height: 0;
    height: 100%;
    overflow-y: auto;
    background: var(--bg-secondary);
    border-left: 1px solid var(--border-primary);
  }

  .panel-header {
    display: flex;
    align-items: center;
    gap: var(--space-1);
    padding: var(--space-1) var(--space-2) var(--space-1) var(--space-3);
    border-bottom: 1px solid var(--border-primary);
  }

  h2 {
    flex: 1;
    margin: 0;
    font-size: var(--font-size-s);
    color: var(--text-secondary);
  }

  .target,
  .error {
    margin: 0;
    padding: var(--space-2) var(--space-3) 0;
    font-size: var(--font-size-xs);
    overflow-wrap: anywhere;
  }

  .error {
    color: var(--error);
  }

  .search-bar {
    padding: var(--space-2) var(--space-3);
  }

  input,
  textarea {
    width: 100%;
    box-sizing: border-box;
    padding: var(--space-1) var(--space-2);
    background: var(--bg-primary);
    border: 1px solid var(--border-primary);
    border-radius: var(--radius-s);
    color: var(--text-primary);
    font: inherit;
    font-size: var(--font-size-s);
  }

  .form {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    padding: 0 var(--space-3) var(--space-2);
    border-bottom: 1px solid var(--border-primary);
  }

  textarea {
    font-family: var(--font-mono);
    resize: vertical;
  }

  .form-actions {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
  }

  .snippet-list {
    list-style: none;
    margin: 0;
    padding: var(--space-1) 0;
  }

  .snippet-item {
    display: flex;
    align-items: center;
    padding-right: var(--space-1);
  }

  .snippet-item:hover {
    background: var(--bg-hover);
  }

  .snippet-info {
    display: flex;
    flex: 1;
    flex-direction: column;
    min-width: 0;
    padding: var(--space-1) var(--space-3);
    border: 0;
    background: transparent;
    color: var(--text-primary);
    font: inherit;
    font-size: var(--font-size-s);
    text-align: left;
    cursor: pointer;
  }

  .snippet-info:focus-visible {
    outline-offset: -2px;
  }

  .snippet-cmd {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: pre;
    color: var(--text-secondary);
    font-family: var(--font-mono);
    font-size: var(--font-size-xs);
  }

  .more {
    color: var(--text-secondary);
    font-size: var(--font-size-xs);
  }

  .empty {
    padding: var(--space-4);
    color: var(--text-secondary);
    font-size: var(--font-size-s);
    text-align: center;
  }
</style>
