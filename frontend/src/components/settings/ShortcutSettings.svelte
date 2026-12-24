<script lang="ts">
  import { onDestroy } from 'svelte'
  import { t } from '$lib/utils/i18n'
  import { listCommands, type Command } from '$lib/commands/registry'
  import { filterCommands } from '$lib/commands/palette'
  import {
    CHORD_TIMEOUT_MS,
    bindingsFor,
    findCollisions,
    formatBinding,
    isRecordable,
    parseOverrides,
    serializeOverrides,
    strokeFromEvent,
    takesShellKey,
    type Overrides,
  } from '$lib/utils/shortcuts'

  /** The persisted `keyboard_shortcuts` string; applied when settings are saved. */
  let { value = $bindable('') }: { value: string } = $props()

  const commands = listCommands()
  let query = $state('')
  let overrides = $derived<Overrides>(parseOverrides(value))
  let recording = $state('')
  let first = $state('')
  let message = $state('')
  let timer: ReturnType<typeof setTimeout> | undefined

  let rows = $derived(
    filterCommands(
      commands.map((command) => {
        const bindings = bindingsFor(command, overrides)
        return {
          command,
          id: command.id,
          title: command.title ?? t(command.titleKey),
          bindings,
          binding: bindings.map((item) => formatBinding(item)).join(', '),
        }
      }),
      query,
    ),
  )

  function write(next: Overrides) {
    value = serializeOverrides(next)
  }

  function set(command: Command, bindings: string[]) {
    const next = { ...overrides, [command.id]: bindings }
    if (bindings.join('\n') === bindingsFor(command, {}).join('\n')) delete next[command.id]
    write(next)
  }

  function reset(id: string) {
    const next = { ...overrides }
    delete next[id]
    write(next)
  }

  function stop() {
    clearTimeout(timer)
    recording = ''
    first = ''
  }

  function commit(command: Command, binding: string) {
    stop()
    set(command, [binding])
  }

  function record(command: Command) {
    stop()
    message = ''
    recording = command.id
  }

  function capture(event: KeyboardEvent, command: Command) {
    if (recording !== command.id) return
    // Nothing typed while recording may reach the dialog (Escape would close it).
    event.preventDefault()
    event.stopPropagation()
    const stroke = strokeFromEvent(event)
    if (!stroke || event.repeat) return
    if (stroke === 'Escape') return stop()
    if (!first) {
      // Plain Tab keeps moving focus so the recorder cannot trap the keyboard.
      if (stroke === 'Tab' || stroke === 'Shift+Tab') return stop()
      if (!isRecordable(stroke)) {
        message = t('keys.editor.needsModifier')
        return
      }
      message = ''
      first = stroke
      timer = setTimeout(() => commit(command, stroke), CHORD_TIMEOUT_MS)
      return
    }
    commit(command, `${first} ${stroke}`)
  }

  function leave(command: Command) {
    if (recording !== command.id) return
    if (first) commit(command, first)
    else stop()
  }

  function collisions(command: Command, bindings: string[]): string {
    const names = bindings.flatMap((binding) =>
      findCollisions(command, binding, commands, overrides).map((other) => other.title ?? t(other.titleKey)))
    return [...new Set(names)].join(', ')
  }

  function stealsShellKey(command: Command, bindings: string[]): boolean {
    const inTerminal = command.contexts.includes('global') || command.contexts.includes('terminal')
    return inTerminal && bindings.some(takesShellKey)
  }

  onDestroy(() => clearTimeout(timer))
</script>

<div class="shortcuts">
  <div class="head">
    <input type="search" bind:value={query} placeholder={t('keys.editor.search')} aria-label={t('keys.editor.search')} />
    <button type="button" onclick={() => { stop(); write({}) }}>{t('keys.editor.resetAll')}</button>
  </div>
  <p class="hint">{t('keys.editor.hint')}</p>
  {#if message}<p class="warning" role="alert">{message}</p>{/if}

  <ul>
    {#each rows as row (row.id)}
      {@const conflict = collisions(row.command, row.bindings)}
      <li data-command={row.id}>
        <span class="title">{row.title}</span>
        <span class="binding">
          {#if recording === row.id}
            {first ? t('keys.editor.second', { keys: formatBinding(first) }) : t('keys.editor.recording')}
          {:else if row.bindings.length}
            <kbd>{row.binding}</kbd>
          {:else}
            {t('keys.editor.unbound')}
          {/if}
        </span>
        <span class="actions">
          <button
            type="button"
            aria-label={t('keys.editor.recordFor', { command: row.title })}
            aria-pressed={recording === row.id}
            onclick={() => record(row.command)}
            onkeydown={(event) => capture(event, row.command)}
            onblur={() => leave(row.command)}
          >{t('keys.editor.record')}</button>
          <button
            type="button"
            aria-label={t('keys.editor.unbindFor', { command: row.title })}
            disabled={!row.bindings.length}
            onclick={() => set(row.command, [])}
          >{t('keys.editor.unbind')}</button>
          <button
            type="button"
            aria-label={t('keys.editor.resetFor', { command: row.title })}
            disabled={!(row.id in overrides)}
            onclick={() => reset(row.id)}
          >{t('keys.editor.reset')}</button>
        </span>
        {#if conflict}
          <span class="warning">{t('keys.editor.conflicts', { commands: conflict })}</span>
        {/if}
        {#if stealsShellKey(row.command, row.bindings)}
          <span class="warning">{t('keys.editor.shellKey')}</span>
        {/if}
      </li>
    {/each}
  </ul>
  {#if !rows.length}<p class="hint">{t('keys.palette.empty')}</p>{/if}
</div>

<style>
  .shortcuts { font-size: 12px; color: var(--text-primary); }
  .head { display: flex; gap: 8px; }
  .head input {
    flex: 1;
    padding: 6px 8px;
    font: inherit;
    color: var(--text-primary);
    background: var(--bg-primary);
    border: 1px solid var(--border-primary);
    border-radius: 4px;
  }
  .hint { color: var(--text-secondary); }
  .warning { grid-column: 1 / -1; margin: 0; color: var(--warning, #f59e0b); }
  ul { list-style: none; margin: 0; padding: 0; }
  li {
    display: grid;
    grid-template-columns: 1fr minmax(7rem, auto) auto;
    align-items: center;
    gap: 4px 8px;
    padding: 6px 0;
    border-bottom: 1px solid var(--border-primary);
  }
  .actions { display: flex; gap: 4px; }
  button {
    padding: 3px 8px;
    color: var(--text-primary);
    background: var(--bg-hover);
    border: 1px solid var(--border-primary);
    border-radius: 4px;
    cursor: pointer;
    font: inherit;
  }
  button:disabled { opacity: 0.4; cursor: default; }
  button[aria-pressed='true'] { border-color: var(--accent); }
  button:focus-visible, input:focus-visible { outline: 2px solid var(--accent); }
</style>
