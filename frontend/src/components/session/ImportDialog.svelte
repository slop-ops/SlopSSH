<script lang="ts">
  import Icon from '../common/Icon.svelte'
  import {
    exportSessions,
    importApply,
    importPreview,
    type ImportPreview,
    type ImportSource,
  } from '$lib/api/routes'
  import { t } from '$lib/utils/i18n'

  let { onClose }: { onClose: () => void } = $props()

  let source = $state<ImportSource>('ssh_config')
  let path = $state('')
  let preview = $state<ImportPreview | null>(null)
  let choices = $state<Record<string, { selected: boolean; name: string }>>({})
  let exportPath = $state('')
  let busy = $state(false)
  let error = $state('')
  let status = $state('')

  const selected = $derived((preview?.entries ?? []).filter((entry) => choices[entry.key]?.selected))
  const canImport = $derived(
    selected.length > 0 || (preview?.snippets.length ?? 0) > 0 || (preview?.folders.length ?? 0) > 0,
  )

  function reset() {
    preview = null
    error = ''
    status = ''
  }

  async function run(action: () => Promise<void>) {
    busy = true
    error = ''
    status = ''
    try {
      await action()
    } catch (reason) {
      error = String(reason)
    }
    busy = false
  }

  function showPreview(event: SubmitEvent) {
    event.preventDefault()
    preview = null
    if (source === 'export' && !path.trim()) {
      error = t('routes.pathRequired')
      return
    }
    void run(async () => {
      const found = await importPreview(source, path.trim())
      // Duplicates are skipped unless picked, and then arrive under a new name.
      choices = Object.fromEntries(
        found.entries.map((entry) => [
          entry.key,
          {
            selected: !entry.duplicate && !entry.incomplete,
            name: entry.duplicate ? `${entry.session.name} (2)` : entry.session.name,
          },
        ]),
      )
      preview = found
    })
  }

  function apply() {
    const shown = preview
    if (!shown) return
    void run(async () => {
      const added = await importApply(
        source,
        path.trim(),
        shown.digest,
        selected.map((entry) => ({ key: entry.key, name: choices[entry.key].name })),
      )
      preview = null
      status = t('routes.imported', { count: String(added) })
    })
  }

  function exportFile(event: SubmitEvent) {
    event.preventDefault()
    if (!exportPath.trim()) {
      error = t('routes.pathRequired')
      return
    }
    void run(async () => {
      const count = await exportSessions(exportPath.trim())
      status = t('routes.exported', { count: String(count) })
    })
  }

  function modal(dialog: HTMLDialogElement) {
    dialog.showModal()
  }
</script>

<dialog
  {@attach modal}
  aria-labelledby="import-title"
  oncancel={(event) => {
    event.preventDefault()
    onClose()
  }}
>
  <header>
    <h2 id="import-title">{t('routes.importExport')}</h2>
    <button class="close" onclick={onClose} aria-label={t('common.close')}><Icon name="close" size={14} /></button>
  </header>

  {#if error}<p class="error" role="alert">{error}</p>{/if}
  <p class="status" role="status">{status}</p>

  <section aria-labelledby="import-heading">
    <h3 id="import-heading">{t('routes.import')}</h3>
    <p class="hint">{t('routes.importHint')}</p>
    <form onsubmit={showPreview}>
      <label>
        <span>{t('routes.source')}</span>
        <select bind:value={source} onchange={reset}>
          <option value="ssh_config">{t('routes.sourceSshConfig')}</option>
          <option value="export">{t('routes.sourceExport')}</option>
        </select>
      </label>
      <label class="path">
        <span>{t('routes.filePath')}</span>
        <input
          type="text"
          bind:value={path}
          oninput={reset}
          placeholder={source === 'ssh_config' ? '~/.ssh/config' : '~/slopssh-sessions.json'}
          spellcheck="false"
        />
      </label>
      <button type="submit" disabled={busy}>{t('routes.preview')}</button>
    </form>

    {#if preview}
      {#each preview.warnings as warning}<p class="warning">{warning}</p>{/each}
      {#if preview.entries.length === 0}
        <p class="hint">{t('routes.noEntries')}</p>
      {:else}
        <ul class="entries" aria-label={t('routes.previewList')}>
          {#each preview.entries as entry (entry.key)}
            <li>
              <div class="entry-head">
                <input
                  type="checkbox"
                  bind:checked={choices[entry.key].selected}
                  aria-label={t('routes.importEntry', { name: entry.session.name })}
                />
                <input
                  type="text"
                  bind:value={choices[entry.key].name}
                  aria-label={t('routes.importAs', { name: entry.session.name })}
                />
                {#if entry.duplicate}<span class="badge">{t('routes.duplicate')}</span>{/if}
                {#if entry.incomplete}<span class="badge">{t('routes.incomplete')}</span>{/if}
              </div>
              <code>{entry.session.username}@{entry.session.host}:{entry.session.port}</code>
              <span class="hint">
                {t(`routes.auth_${entry.session.auth_type}`)}
                {#if entry.session.private_key_path}· {entry.session.private_key_path}{/if}
                {#if entry.folder.length}· {entry.folder.join(' / ')}{/if}
              </span>
              {#if entry.jumps.length}<span class="hint">{t('routes.via', { jumps: entry.jumps.join(' → ') })}</span>{/if}
              {#each entry.warnings as warning}<span class="warning">{warning}</span>{/each}
              {#if entry.unsupported.length}
                <details>
                  <summary>{t('routes.notImported', { count: String(entry.unsupported.length) })}</summary>
                  <ul>{#each entry.unsupported as line}<li><code>{line}</code></li>{/each}</ul>
                </details>
              {/if}
            </li>
          {/each}
        </ul>
      {/if}
      {#if preview.snippets.length}
        <h4>{t('routes.snippets', { count: String(preview.snippets.length) })}</h4>
        <ul class="snippets">
          {#each preview.snippets as snippet}
            <li><span>{snippet.name}</span> <code>{snippet.command}</code></li>
          {/each}
        </ul>
      {/if}
      <div class="actions">
        <button onclick={reset}>{t('common.cancel')}</button>
        <button class="primary" onclick={apply} disabled={busy || !canImport}>
          {t('routes.importCount', { count: String(selected.length) })}
        </button>
      </div>
    {/if}
  </section>

  <section aria-labelledby="export-heading">
    <h3 id="export-heading">{t('routes.export')}</h3>
    <p class="hint">{t('routes.exportHint')}</p>
    <form onsubmit={exportFile}>
      <label class="path">
        <span>{t('routes.exportPath')}</span>
        <input type="text" bind:value={exportPath} placeholder="~/slopssh-sessions.json" spellcheck="false" />
      </label>
      <button type="submit" disabled={busy}>{t('routes.exportButton')}</button>
    </form>
  </section>
</dialog>

<style>
  dialog {
    width: min(36rem, 92vw);
    max-height: 85vh;
    padding: 1.25rem;
    color: var(--text-primary);
    background: var(--bg-primary);
    border: 1px solid var(--border-primary);
    border-radius: 0.5rem;
  }
  dialog::backdrop { background: rgb(0 0 0 / 55%); }
  header { display: flex; justify-content: space-between; align-items: center; }
  h2 { margin: 0; font-size: 16px; }
  h3 { margin: 1rem 0 0.25rem; font-size: 14px; }
  h4 { margin: 0.75rem 0 0.25rem; font-size: 13px; }
  p { margin: 0.25rem 0; }
  form { display: flex; flex-wrap: wrap; align-items: end; gap: 0.5rem; margin: 0.5rem 0; }
  label { display: flex; flex-direction: column; gap: 0.25rem; font-size: 12px; color: var(--text-secondary); }
  .path { flex: 1; min-width: 12rem; }
  input[type='text'], select {
    padding: 6px 8px;
    color: var(--text-primary);
    background: var(--bg-secondary);
    border: 1px solid var(--border-primary);
    border-radius: 4px;
  }
  button {
    padding: 6px 12px;
    color: var(--text-primary);
    background: var(--bg-secondary);
    border: 1px solid var(--border-primary);
    border-radius: 4px;
    cursor: pointer;
  }
  button.primary { color: white; background: color-mix(in srgb, var(--accent) 85%, black); border-color: var(--accent); }
  button:disabled { opacity: 0.6; cursor: default; }
  input:focus-visible, select:focus-visible, button:focus-visible, summary:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 1px;
  }
  .close { font-size: 18px; border: none; background: none; }
  ul { margin: 0.25rem 0; padding: 0; list-style: none; }
  .entries { max-height: 18rem; overflow-y: auto; }
  .entries > li {
    display: flex;
    flex-direction: column;
    gap: 2px;
    padding: 0.5rem 0;
    border-bottom: 1px solid var(--border-primary);
  }
  .entry-head { display: flex; align-items: center; gap: 0.5rem; }
  .entry-head input[type='text'] { flex: 1; min-width: 0; }
  code, .hint, .warning { font-size: 12px; overflow-wrap: anywhere; }
  .hint { color: var(--text-secondary); }
  .warning { color: var(--warning, var(--error)); }
  .badge { font-size: 11px; padding: 2px 8px; border-radius: 10px; background: var(--bg-secondary); }
  .actions { display: flex; justify-content: flex-end; gap: 0.5rem; margin-top: 0.5rem; }
  .error { color: var(--error); }
  .status { color: var(--success); }
  .status:empty { margin: 0; }
</style>
