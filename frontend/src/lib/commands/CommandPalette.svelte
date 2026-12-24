<script lang="ts">
  import { tick } from 'svelte'
  import { t } from '$lib/utils/i18n'
  import { bindingsFor, formatBinding } from '$lib/utils/shortcuts'
  import { dispatch, isEnabled, listCommands } from './registry'
  import { filterCommands } from './palette'
  import { commandUi } from './ui.svelte'

  let query = $state('')
  let selected = $state(0)
  let dialog: HTMLDialogElement | undefined = $state()
  let opener: HTMLElement | null = null
  let available = $state.raw<{ id: string; title: string; binding: string }[]>([])
  let results = $derived(filterCommands(available, query))

  $effect.pre(() => {
    if (!commandUi.paletteOpen) return
    opener = document.activeElement instanceof HTMLElement ? document.activeElement : null
    query = ''
    selected = 0
    available = listCommands()
      .filter((command) => command.palette !== false && isEnabled(command))
      .map((command) => ({
        id: command.id,
        title: command.title ?? t(command.titleKey),
        binding: bindingsFor(command).slice(0, 1).map((binding) => formatBinding(binding)).join(''),
      }))
  })

  $effect(() => {
    if (dialog && !dialog.open) {
      dialog.showModal()
      dialog.querySelector('input')?.focus()
    }
  })

  async function close(commandId?: string) {
    commandUi.paletteOpen = false
    await tick()
    // Focus returns first so the command acts where the user was.
    opener?.focus()
    if (commandId) dispatch(commandId, 'palette')
  }

  async function move(step: number) {
    if (!results.length) return
    selected = (selected + step + results.length) % results.length
    await tick()
    dialog?.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: 'nearest' })
  }

  function onKeyDown(e: KeyboardEvent) {
    if (e.isComposing) return
    if (e.key === 'ArrowDown') void move(1)
    else if (e.key === 'ArrowUp') void move(-1)
    else if (e.key === 'Enter') {
      if (results[selected]) void close(results[selected].id)
    } else if (e.key === 'Tab') {
      // The list is driven by arrows; focus stays in the search box.
    } else return
    e.preventDefault()
  }
</script>

{#if commandUi.paletteOpen}
  <dialog
    bind:this={dialog}
    aria-label={t('keys.palette.title')}
    oncancel={(e) => { e.preventDefault(); void close() }}
    onclick={(e) => { if (e.target === dialog) void close() }}
  >
    <div class="palette">
      <input
        type="text"
        role="combobox"
        aria-expanded="true"
        aria-controls="command-list"
        aria-activedescendant={results[selected] ? `command-${results[selected].id}` : undefined}
        aria-label={t('keys.palette.search')}
        placeholder={t('keys.palette.search')}
        autocomplete="off"
        bind:value={query}
        oninput={() => (selected = 0)}
        onkeydown={onKeyDown}
      />
      <ul id="command-list" role="listbox" aria-label={t('keys.palette.title')}>
        {#each results as item, index (item.id)}
          <!-- svelte-ignore a11y_click_events_have_key_events -->
          <li
            id="command-{item.id}"
            role="option"
            aria-selected={index === selected}
            onclick={() => close(item.id)}
          >
            <span>{item.title}</span>
            {#if item.binding}<kbd>{item.binding}</kbd>{/if}
          </li>
        {/each}
      </ul>
      {#if !results.length}<p>{t('keys.palette.empty')}</p>{/if}
    </div>
  </dialog>
{/if}

{#if commandUi.chord}
  <div class="chord-hint" role="status">
    {t('keys.palette.chord', { keys: formatBinding(commandUi.chord) })}
  </div>
{/if}

<style>
  dialog {
    width: min(34rem, 90vw);
    margin-top: 12vh;
    padding: 0;
    color: var(--text-primary);
    background: var(--bg-secondary);
    border: 1px solid var(--border-primary);
    border-radius: 8px;
  }
  dialog::backdrop { background: rgb(0 0 0 / 45%); }
  input {
    box-sizing: border-box;
    width: 100%;
    padding: 10px 12px;
    font: inherit;
    color: var(--text-primary);
    background: var(--bg-primary);
    border: none;
    border-bottom: 1px solid var(--border-primary);
  }
  input:focus-visible { outline: 2px solid var(--accent); outline-offset: -2px; }
  ul { list-style: none; margin: 0; padding: 4px; max-height: 50vh; overflow-y: auto; }
  li {
    display: flex;
    justify-content: space-between;
    gap: 12px;
    padding: 6px 10px;
    border-radius: 4px;
    cursor: pointer;
    font-size: 13px;
  }
  li[aria-selected='true'] { background: var(--accent); color: #fff; }
  kbd { font-size: 11px; opacity: 0.8; white-space: nowrap; }
  p { margin: 0; padding: 10px 12px; color: var(--text-secondary); font-size: 13px; }
  .chord-hint {
    position: fixed;
    left: 50%;
    bottom: 40px;
    transform: translateX(-50%);
    z-index: 900;
    padding: 6px 12px;
    font-size: 12px;
    color: var(--text-primary);
    background: var(--bg-secondary);
    border: 1px solid var(--border-primary);
    border-radius: 6px;
  }
</style>
