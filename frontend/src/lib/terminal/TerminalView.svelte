<script lang="ts">
  import { onMount, onDestroy } from 'svelte'
  import { Terminal } from '@xterm/xterm'
  import { FitAddon } from '@xterm/addon-fit'
  import { WebglAddon } from '@xterm/addon-webgl'
  import { SearchAddon } from '@xterm/addon-search'
  import '@xterm/xterm/css/xterm.css'
  import { getTheme, getTerminalSettings, getActiveXtermTheme } from '$lib/stores/theme.svelte'
  import { showToast } from '$lib/stores/toast.svelte'
  import { buildTerminalFontFamily } from '$lib/utils/fonts'
  import { t } from '$lib/utils/i18n'
  import { isModalOpen } from '$lib/commands/keyboard'
  import { commandUi } from '$lib/commands/ui.svelte'
  import { bindingsFor, formatBinding } from '$lib/utils/shortcuts'
  import { listCommands } from '$lib/commands/registry'
  import { localAdapter, sshAdapter } from './adapters'
  import { createTerminalController, type TerminalController, type TerminalExit, type TerminalState } from './controller'
  import { registerTerminal } from './active'
  import { readClipboard, writeClipboard } from './clipboard'
  import { describeExit, restartLabel } from './exit'
  import { pasteText, type PasteTarget } from './paste'
  import { requestPasteConfirmation } from './paste-request.svelte'

  let {
    kind,
    sessionId = '',
    channelId,
    isActive = true,
    targetLabel,
    onExit,
    onFocus,
  }: {
    kind: 'local' | 'ssh'
    sessionId?: string
    channelId: string
    isActive?: boolean
    targetLabel: string
    onExit?: (exit: TerminalExit) => void
    onFocus?: () => void
  } = $props()

  let terminalEl: HTMLDivElement | undefined = $state()
  let terminal: Terminal | undefined = $state.raw()
  let view = $state.raw<TerminalState>({ phase: 'idle' })
  let controller: TerminalController | undefined
  let fitAddon: FitAddon | undefined
  let searchAddon: SearchAddon | undefined
  const cleanup: (() => void)[] = []

  let showSearch = $state(false)
  let searchInput: HTMLInputElement | undefined = $state()
  let searchQuery = $state('')
  let searchMatchCase = $state(false)
  let searchRegex = $state(false)

  const target: PasteTarget = {
    get label() {
      return targetLabel
    },
    isAlive: () => controller?.state.phase === 'running',
    paste: (text) => terminal?.paste(text),
    send: (data) => controller?.send(data),
  }

  async function send(text: string, execute = false) {
    if (!target.isAlive()) {
      showToast(t('keys.terminal.notRunning', { target: targetLabel }), 'warning')
      return
    }
    await pasteText(target, text, {
      warnMultiline: getTerminalSettings().terminal_paste_warning,
      confirm: requestPasteConfirmation,
      execute,
    })
    terminal?.focus()
  }

  async function pasteClipboard() {
    const text = await readClipboard()
    if (text) await send(text)
  }

  function copySelection() {
    if (terminal?.hasSelection()) void writeClipboard(terminal.getSelection())
  }

  function fit() {
    if (terminalEl && terminalEl.offsetParent !== null) fitAddon?.fit()
  }

  function zoom(step: 1 | -1 | 0) {
    if (!terminal) return
    const current = terminal.options.fontSize ?? 14
    terminal.options.fontSize = step
      ? Math.max(9, Math.min(32, current + step))
      : getTerminalSettings().font_size || 14
    fit()
  }

  function openSearch() {
    showSearch = true
    requestAnimationFrame(() => searchInput?.focus())
  }

  function closeSearch() {
    showSearch = false
    searchQuery = ''
    searchAddon?.clearDecorations()
    terminal?.focus()
  }

  function find(forward: boolean) {
    if (!searchQuery) return
    const options = { caseSensitive: searchMatchCase, regex: searchRegex }
    if (forward) searchAddon?.findNext(searchQuery, options)
    else searchAddon?.findPrevious(searchQuery, options)
  }

  function restart(useSystemShell = false) {
    void controller?.restart({ useSystemShell }).then(() => terminal?.focus())
  }

  function shortcutHint(id: string, _version = commandUi.bindingsVersion): string {
    const command = listCommands().find((item) => item.id === id)
    const binding = command && bindingsFor(command)[0]
    return binding ? ` (${formatBinding(binding)})` : ''
  }

  function listenOn<K extends keyof HTMLElementEventMap>(
    element: HTMLElement,
    type: K,
    handler: (event: HTMLElementEventMap[K]) => void,
    capture = false,
  ) {
    element.addEventListener(type, handler, capture)
    cleanup.push(() => element.removeEventListener(type, handler, capture))
  }

  /** Watches the pixel ratio; each query only reports leaving the current one. */
  function watchPixelRatio() {
    let query: MediaQueryList
    const changed = () => {
      watch()
      fit()
    }
    function watch() {
      query?.removeEventListener('change', changed)
      query = window.matchMedia(`(resolution: ${window.devicePixelRatio}dppx)`)
      query.addEventListener('change', changed)
    }
    watch()
    cleanup.push(() => query.removeEventListener('change', changed))
  }

  onMount(() => {
    const element = terminalEl
    if (!element) return

    const settings = getTerminalSettings()
    const xterm = new Terminal({
      theme: getActiveXtermTheme(),
      fontFamily: buildTerminalFontFamily(settings.font_family),
      fontSize: settings.font_size || 14,
      cursorBlink: true,
      scrollback: settings.terminal_scrollback || 10000,
    })
    fitAddon = new FitAddon()
    xterm.loadAddon(fitAddon)
    searchAddon = new SearchAddon()
    xterm.loadAddon(searchAddon)
    try {
      const webgl = new WebglAddon()
      // Disposing the addon makes xterm fall back to its DOM renderer.
      webgl.onContextLoss(() => webgl.dispose())
      xterm.loadAddon(webgl)
    } catch {
      console.warn('WebGL addon failed, falling back to DOM renderer')
    }

    xterm.attachCustomKeyEventHandler((event) => {
      // Once the shell is gone, Tab must be able to reach the restart button.
      const phase = controller?.state.phase
      if (event.key === 'Tab' && (phase === 'exited' || phase === 'failed')) return false
      if (!event.ctrlKey || event.altKey || event.metaKey || event.isComposing) return true
      // Ctrl+Backspace deletes the previous word, Ctrl+Delete the next one.
      const sequence = event.key === 'Backspace' ? '\x17' : event.key === 'Delete' ? '\x1b[3;5~' : null
      if (!sequence) return true
      if (event.type === 'keydown') {
        event.preventDefault()
        controller?.send(sequence)
      }
      return false
    })

    xterm.open(element)
    terminal = xterm
    fit()

    controller = createTerminalController(
      kind === 'ssh' ? sshAdapter(sessionId, channelId) : localAdapter(channelId),
      {
        terminal: xterm,
        onState: (state) => (view = state),
        onExit: (exit) => onExit?.(exit),
        onInputError: (error) =>
          showToast(t('keys.terminal.inputFailed', { target: targetLabel, error }), 'error'),
        describeExit,
      },
    )

    cleanup.push(
      registerTerminal({
        channelId,
        isActive: () => isActive,
        copy: copySelection,
        paste: () => void pasteClipboard(),
        selectAll: () => xterm.selectAll(),
        search: openSearch,
        clear: () => xterm.clear(),
        zoom,
        sendSnippet: (command) => void send(command, true),
      }),
    )

    let copyFailed = false
    const selection = xterm.onSelectionChange(() => {
      if (!xterm.hasSelection() || !getTerminalSettings().terminal_copy_on_select || copyFailed) return
      // Report a refusal once rather than on every step of a drag.
      void writeClipboard(xterm.getSelection()).then((copied) => (copyFailed = !copied))
    })
    cleanup.push(() => selection.dispose())

    // Every native paste (Shift+Insert, middle click, browser menu) goes through send().
    listenOn(element, 'paste', (event) => {
      event.preventDefault()
      event.stopPropagation()
      const text = event.clipboardData?.getData('text/plain')
      if (text) void send(text)
    }, true)
    listenOn(element, 'contextmenu', (event) => {
      event.preventDefault()
      void pasteClipboard()
    })
    listenOn(element, 'focusin', () => onFocus?.())

    const observer = new ResizeObserver(fit)
    observer.observe(element)
    cleanup.push(() => observer.disconnect())
    const onVisibility = () => {
      if (document.visibilityState === 'visible') fit()
    }
    document.addEventListener('visibilitychange', onVisibility)
    cleanup.push(() => document.removeEventListener('visibilitychange', onVisibility))
    watchPixelRatio()

    void controller.open()
  })

  onDestroy(() => {
    for (const stop of cleanup.splice(0)) stop()
    controller?.dispose()
  })

  $effect(() => {
    if (!isActive || !terminal) return
    const frame = requestAnimationFrame(() => {
      if (!terminalEl || terminalEl.offsetParent === null) return
      fit()
      if (!isModalOpen()) terminal?.focus()
      controller?.syncSize()
    })
    return () => cancelAnimationFrame(frame)
  })

  $effect(() => {
    getTheme()
    if (terminal) terminal.options.theme = getActiveXtermTheme()
  })

  $effect(() => {
    const s = getTerminalSettings()
    if (!terminal) return
    const family = buildTerminalFontFamily(s.font_family)
    const size = s.font_size || 14
    if (terminal.options.fontFamily !== family || terminal.options.fontSize !== size) {
      terminal.options.fontFamily = family
      terminal.options.fontSize = size
      fit()
    }
  })
</script>

<div class="terminal-wrapper" role="group" aria-label={targetLabel}>
  {#if view.phase === 'failed'}
    <div class="notice failed">
      <p role="alert">{view.error}</p>
      <button onclick={() => restart()}>{t('keys.terminal.retry')}</button>
      {#if kind === 'local'}
        <button onclick={() => restart(true)}>{t('keys.terminal.systemShell')}</button>
      {/if}
    </div>
  {/if}

  <!-- Floating controls are positioned inside the screen so they never cover a notice. -->
  <div class="screen">
    <div class="terminal-container" bind:this={terminalEl}></div>

    {#if showSearch}
      <div class="terminal-search-bar" role="search">
        <input
          type="text"
          class="search-input"
          placeholder={t('keys.terminal.find')}
          aria-label={t('keys.terminal.find')}
          bind:this={searchInput}
          bind:value={searchQuery}
          oninput={() => find(true)}
          onkeydown={(e) => {
            if (e.isComposing) return
            if (e.key === 'Enter') find(!e.shiftKey)
            else if (e.key === 'Escape') closeSearch()
          }}
        />
        <button class="search-btn" onclick={() => find(false)} title={t('keys.terminal.findPrevious')} aria-label={t('keys.terminal.findPrevious')}>&#x25B2;</button>
        <button class="search-btn" onclick={() => find(true)} title={t('keys.terminal.findNext')} aria-label={t('keys.terminal.findNext')}>&#x25BC;</button>
        <button
          class="search-btn toggle-btn"
          class:active={searchMatchCase}
          aria-pressed={searchMatchCase}
          onclick={() => { searchMatchCase = !searchMatchCase; find(true) }}
          title={t('keys.terminal.matchCase')}
          aria-label={t('keys.terminal.matchCase')}
        >Aa</button>
        <button
          class="search-btn toggle-btn"
          class:active={searchRegex}
          aria-pressed={searchRegex}
          onclick={() => { searchRegex = !searchRegex; find(true) }}
          title={t('keys.terminal.regex')}
          aria-label={t('keys.terminal.regex')}
        >.*</button>
        <button class="search-btn close-search" onclick={closeSearch} title={t('common.close')} aria-label={t('common.close')}>&times;</button>
      </div>
    {/if}

    <div class="terminal-quick-actions">
      <button class="quick-btn" onclick={() => (showSearch ? closeSearch() : openSearch())} title={t('keys.commands.terminalSearch') + shortcutHint('terminal.search')} aria-label={t('keys.commands.terminalSearch')}>&#x1F50D;</button>
      <button class="quick-btn" onclick={() => zoom(1)} title={t('keys.commands.terminalZoomIn') + shortcutHint('terminal.zoomIn')} aria-label={t('keys.commands.terminalZoomIn')}>+</button>
      <button class="quick-btn" onclick={() => zoom(-1)} title={t('keys.commands.terminalZoomOut') + shortcutHint('terminal.zoomOut')} aria-label={t('keys.commands.terminalZoomOut')}>-</button>
      <button class="quick-btn" onclick={() => terminal?.clear()} title={t('keys.commands.terminalClear') + shortcutHint('terminal.clear')} aria-label={t('keys.commands.terminalClear')}>&#x232B;</button>
    </div>
  </div>

  {#if view.phase === 'exited' && view.exit}
    <div class="notice {view.exit.reason}" role="status">
      <p>
        {describeExit(view.exit)}
        {#if view.exit.message}<span class="detail">{view.exit.message}</span>{/if}
      </p>
      <button onclick={() => restart()}>{restartLabel(kind, view.exit)}</button>
    </div>
  {/if}
</div>

<style>
  .terminal-wrapper {
    position: relative;
    width: 100%;
    height: 100%;
    display: flex;
    flex-direction: column;
    overflow: hidden;
  }

  .screen {
    position: relative;
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
  }

  .terminal-container {
    flex: 1;
    min-height: 0;
    overflow: hidden;
  }

  .notice {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
    padding: 6px 12px;
    background: var(--bg-secondary);
    border-top: 1px solid var(--border-primary);
    border-left: 3px solid var(--accent);
    color: var(--text-primary);
    font-size: 12px;
  }

  .notice.signal,
  .notice.transport_lost,
  .notice.failed {
    border-left-color: var(--error);
  }

  .notice p {
    margin: 0;
    flex: 1;
    overflow-wrap: anywhere;
  }

  .detail {
    color: var(--text-secondary);
    margin-left: 6px;
  }

  .notice button {
    background: var(--bg-hover);
    border: 1px solid var(--border-primary);
    color: var(--text-primary);
    padding: 4px 12px;
    border-radius: 4px;
    cursor: pointer;
    font: inherit;
  }

  .terminal-search-bar {
    position: absolute;
    top: 8px;
    right: 8px;
    z-index: 20;
    display: flex;
    align-items: center;
    gap: 4px;
    background: var(--bg-secondary, #1e222b);
    border: 1px solid var(--border-primary, rgba(255, 255, 255, 0.15));
    border-radius: 6px;
    padding: 4px 6px;
    box-shadow: 0 4px 16px rgba(0, 0, 0, 0.4);
  }

  .search-input {
    background: var(--bg-primary, #14171d);
    border: 1px solid var(--border-primary, rgba(255, 255, 255, 0.1));
    color: var(--text-primary, #ffffff);
    padding: 4px 8px;
    border-radius: 4px;
    font-size: 12px;
    width: 160px;
  }

  .search-input:focus {
    border-color: var(--accent-primary, #6366f1);
  }

  .search-btn {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    background: transparent;
    border: 1px solid transparent;
    color: var(--text-secondary, #94a3b8);
    cursor: pointer;
    border-radius: 4px;
    width: 24px;
    height: 24px;
    font-size: 11px;
    padding: 0;
  }

  .search-btn:hover {
    background: var(--bg-primary, rgba(255, 255, 255, 0.1));
    color: var(--text-primary, #ffffff);
  }

  .search-btn.toggle-btn.active {
    background: var(--accent-primary, #6366f1);
    color: #ffffff;
  }

  .search-btn.close-search {
    font-size: 16px;
  }

  .terminal-quick-actions {
    position: absolute;
    top: 8px;
    right: 8px;
    z-index: 5;
    display: flex;
    align-items: center;
    gap: 3px;
    background: var(--bg-secondary, rgba(20, 24, 33, 0.85));
    border: 1px solid var(--border-primary, rgba(255, 255, 255, 0.08));
    border-radius: 6px;
    padding: 2px 4px;
    opacity: 0.25;
  }

  .terminal-quick-actions:hover,
  .terminal-quick-actions:focus-within {
    opacity: 1;
  }

  .quick-btn {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    background: transparent;
    border: none;
    color: var(--text-secondary, #94a3b8);
    cursor: pointer;
    border-radius: 4px;
    width: 22px;
    height: 22px;
    font-size: 12px;
  }

  .quick-btn:hover {
    background: var(--bg-primary, rgba(255, 255, 255, 0.12));
    color: var(--text-primary, #ffffff);
  }
</style>
