<script lang="ts">
  import type { Snippet } from 'svelte'

  /**
   * A native modal dialog: it traps focus, closes on Escape and returns focus
   * afterwards. Global shortcuts ignore keys pressed inside it.
   */
  let {
    label,
    onclose,
    position,
    children,
  }: {
    label: string
    onclose: () => void
    /** Places the dialog at a point, as a context menu. */
    position?: { x: number; y: number }
    children: Snippet
  } = $props()

  let dialog = $state<HTMLDialogElement>()

  $effect(() => {
    const element = dialog
    if (!element) return
    const previous = document.activeElement as HTMLElement | null
    element.showModal()
    element.querySelector<HTMLElement>('[data-autofocus]')?.focus()
    if (position) {
      const box = element.getBoundingClientRect()
      element.style.left = `${Math.max(0, Math.min(position.x, window.innerWidth - box.width - 4))}px`
      element.style.top = `${Math.max(0, Math.min(position.y, window.innerHeight - box.height - 4))}px`
    }
    return () => {
      element.close()
      previous?.focus()
    }
  })
</script>

<!-- svelte-ignore a11y_click_events_have_key_events -->
<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<dialog
  bind:this={dialog}
  class:menu={position}
  aria-label={label}
  oncancel={(event) => { event.preventDefault(); onclose() }}
  onclick={(event) => { if (event.target === dialog) onclose() }}
>
  <div class="body">
    {@render children()}
  </div>
</dialog>

<style>
  dialog {
    padding: 0;
    border: 1px solid var(--border-primary);
    border-radius: 8px;
    background: var(--bg-tertiary);
    color: var(--text-primary);
    box-shadow: var(--shadow-lg);
    max-width: min(480px, 92vw);
  }

  dialog::backdrop {
    background: rgba(0, 0, 0, 0.5);
  }

  .body {
    padding: 16px;
    font-size: 13px;
    overflow-wrap: anywhere;
  }

  dialog.menu {
    position: fixed;
    margin: 0;
  }

  dialog.menu::backdrop {
    background: transparent;
  }

  dialog.menu .body {
    padding: 4px;
    min-width: 170px;
  }

  dialog :global(h3) {
    margin: 0 0 8px;
    font-size: 14px;
  }

  dialog :global(.actions) {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: 8px;
    margin-top: 14px;
  }

  dialog :global(.actions button) {
    padding: 5px 12px;
    border-radius: 4px;
    border: 1px solid var(--border-primary);
    background: var(--bg-secondary);
    color: var(--text-primary);
    cursor: pointer;
    font: inherit;
  }

  dialog :global(.actions button.primary) {
    background: var(--accent);
    color: var(--text-inverse);
  }

  dialog :global(.actions button.danger) {
    color: var(--error);
    border-color: var(--error);
  }

  dialog :global(.actions button:disabled) {
    opacity: 0.5;
    cursor: default;
  }

  dialog :global(button:focus-visible),
  dialog :global(input:focus-visible) {
    outline: 2px solid var(--accent);
    outline-offset: 1px;
  }

  dialog :global(input[type='text']) {
    width: 100%;
    box-sizing: border-box;
    padding: 6px 8px;
    background: var(--bg-input);
    color: var(--text-primary);
    border: 1px solid var(--border-primary);
    border-radius: 4px;
    font: inherit;
  }
</style>
