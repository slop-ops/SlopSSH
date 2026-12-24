<script lang="ts">
  import { untrack } from 'svelte'
  import type { MenuRow } from '$lib/commands/menu-items'

  let {
    items,
    x,
    y,
    label = 'Context menu',
    onaction,
    onclose,
  }: {
    items: MenuRow[]
    x: number
    y: number
    label?: string
    onaction: (action: string) => void
    onclose: () => void
  } = $props()

  let menuEl: HTMLDivElement | undefined = $state()
  let position = $state.raw(untrack(() => ({ x, y })))

  const rows = () => [...(menuEl?.querySelectorAll<HTMLButtonElement>('button:not(:disabled)') ?? [])]

  $effect(() => {
    const menu = menuEl
    if (!menu) return
    const opener = document.activeElement
    const rect = menu.getBoundingClientRect()
    position = untrack(() => ({
      x: Math.max(4, Math.min(x, window.innerWidth - rect.width - 4)),
      y: Math.max(4, Math.min(y, window.innerHeight - rect.height - 4)),
    }))
    rows()[0]?.focus({ preventScroll: true })
    return () => {
      // Only if nothing else has taken focus in the meantime.
      const active = document.activeElement
      if ((!active || active === document.body || menu.contains(active)) && opener instanceof HTMLElement) {
        opener.focus()
      }
    }
  })

  $effect(() => {
    function outside(e: MouseEvent) {
      if (menuEl && !menuEl.contains(e.target as Node)) onclose()
    }
    // Deferred so the click that opened the menu does not close it.
    const timer = setTimeout(() => document.addEventListener('mousedown', outside))
    return () => {
      clearTimeout(timer)
      document.removeEventListener('mousedown', outside)
    }
  })

  function onKeyDown(e: KeyboardEvent) {
    const list = rows()
    const index = list.indexOf(document.activeElement as HTMLButtonElement)
    const next: Record<string, number> = {
      ArrowDown: (index + 1) % list.length,
      ArrowUp: (index - 1 + list.length) % list.length,
      Home: 0,
      End: list.length - 1,
    }
    if (e.key in next) list[next[e.key]]?.focus()
    else if (e.key === 'Escape' || e.key === 'Tab') onclose()
    else {
      // Shortcuts must not act on the workspace behind an open menu.
      if (e.key !== 'Enter' && e.key !== ' ') e.stopPropagation()
      return
    }
    e.preventDefault()
    e.stopPropagation()
  }

  function choose(action: string) {
    // Closing first returns focus, so the action runs from where the user was.
    const run = onaction
    onclose()
    queueMicrotask(() => run(action))
  }
</script>

<div
  class="context-menu"
  role="menu"
  aria-label={label}
  tabindex="-1"
  bind:this={menuEl}
  style="left: {position.x}px; top: {position.y}px"
  onkeydown={onKeyDown}
>
  {#each items as item, index (index)}
    {#if item.separator}
      <div class="separator" role="separator"></div>
    {:else}
      <button
        class="menu-item"
        role="menuitem"
        tabindex="-1"
        disabled={item.disabled}
        onclick={() => item.action && choose(item.action)}
      >
        <span class="label">{item.label}</span>
        {#if item.hint}<kbd>{item.hint}</kbd>{/if}
      </button>
    {/if}
  {/each}
</div>

<style>
  .context-menu {
    position: fixed;
    z-index: 1100;
    background: var(--bg-elevated);
    border: 1px solid var(--border-primary);
    border-radius: var(--radius-m);
    padding: var(--space-1) 0;
    /* Sized by its content, not by the room left of the edge it opened near. */
    width: max-content;
    min-width: 180px;
    max-width: min(360px, calc(100vw - 8px));
    max-height: calc(100vh - 8px);
    overflow-y: auto;
    box-shadow: var(--shadow-lg);
  }

  .menu-item {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: var(--space-4);
    width: 100%;
    text-align: left;
    background: none;
    border: none;
    color: var(--text-primary);
    padding: var(--space-1) var(--space-4);
    font-size: var(--font-size-m);
    font-family: inherit;
    cursor: pointer;
  }

  .menu-item:focus-visible {
    outline-offset: -2px;
  }

  .label {
    overflow-wrap: anywhere;
  }

  kbd {
    color: var(--text-secondary);
    font-size: var(--font-size-xs);
    white-space: nowrap;
  }

  .menu-item:hover:not(:disabled),
  .menu-item:focus-visible {
    background: var(--bg-hover);
  }

  /* The row highlight is too light for the secondary color. */
  .menu-item:hover:not(:disabled) kbd,
  .menu-item:focus-visible kbd {
    color: var(--text-primary);
  }

  .menu-item:disabled {
    color: var(--text-tertiary);
    cursor: default;
  }

  .separator {
    height: 1px;
    background: var(--border-primary);
    margin: var(--space-1) var(--space-2);
  }
</style>
