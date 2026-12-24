<script lang="ts">
  import { onMount, onDestroy, untrack } from 'svelte'
  import Icon from '../../components/common/Icon.svelte'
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
    restartToken = 0,
    recovery = null,
    onRestart,
    onState,
    onExit,
    onFocus,
  }: {
    kind: 'local' | 'ssh'
    sessionId?: string
    channelId: string
    isActive?: boolean
    targetLabel: string
    /** A later value than at mount starts a new shell in this same terminal. */
    restartToken?: number
    /** Replaces the exit notice, e.g. while the host connection is gone. */
    recovery?: {
      message: string
      detail?: string
      action: string
      busy?: boolean
      run: () => void
      cancel?: () => void
    } | null
    /** Asked instead of restarting here, for shells that need a connection first. */
    onRestart?: () => void
    onState?: (phase: TerminalState['phase']) => void
    onExit?: (exit: TerminalExit) => void
    onFocus?: () => void
  } = $props()

  let restartedFor = untrack(() => restartToken)

  let terminalEl: HTMLDivElement | undefined = $state()
  let wrapperEl = $state<HTMLElement>()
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
    void controller?.restart({ useSystemShell }).then(() => {
      // A reconnect restarts every shell of the host, perhaps while the user is
      // typing elsewhere: only the active pane may take the keyboard, and not
      // from another field.
      const holder = document.activeElement
      const free = !holder || holder === document.body || wrapperEl?.contains(holder)
      if (isActive && free && !isModalOpen()) terminal?.focus()
    })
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
      cursorBlink: !window.matchMedia('(prefers-reduced-motion: reduce)').matches,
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
        onState: (state) => {
          view = state
          onState?.(state.phase)
        },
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

  // Compared by value: the parent recomputes every pane when one of them changes,
  // and that must not take the keyboard from a field in use.
  let active = $derived(isActive)

  $effect(() => {
    if (!active || !terminal) return
    // Focus moves now, not with the next frame: a key pressed right behind the
    // shortcut that switched panes must not reach the previous shell.
    if (terminalEl?.offsetParent && !isModalOpen()) untrack(() => terminal?.focus())
    const frame = requestAnimationFrame(() => {
      if (!terminalEl || terminalEl.offsetParent === null) return
      fit()
      if (!isModalOpen()) terminal?.focus()
      controller?.syncSize()
    })
    return () => cancelAnimationFrame(frame)
  })

  // A restart asked for before the old shell reported its end waits for it.
  $effect(() => {
    if (restartToken <= restartedFor || (view.phase !== 'exited' && view.phase !== 'failed')) return
    restartedFor = restartToken
    untrack(() => restart())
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

<div class="terminal-wrapper" role="group" aria-label={targetLabel} bind:this={wrapperEl}>
  {#if view.phase === 'failed' && !recovery}
    <div class="notice failed">
      <Icon name="alert" />
      <p role="alert">{view.error}</p>
      <button class="btn" onclick={() => (onRestart ?? restart)()}>{t('keys.terminal.retry')}</button>
      {#if kind === 'local'}
        <button class="btn" onclick={() => restart(true)}>{t('keys.terminal.systemShell')}</button>
      {/if}
    </div>
  {/if}

  <!-- The search bar floats inside the screen so it never covers a notice. -->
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
        <button class="search-btn" onclick={() => find(false)} title={t('keys.terminal.findPrevious')} aria-label={t('keys.terminal.findPrevious')}><Icon name="chevron-up" /></button>
        <button class="search-btn" onclick={() => find(true)} title={t('keys.terminal.findNext')} aria-label={t('keys.terminal.findNext')}><Icon name="chevron-down" /></button>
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
        <button class="search-btn" onclick={closeSearch} title={t('common.close')} aria-label={t('common.close')}><Icon name="close" /></button>
      </div>
    {/if}
  </div>

  {#if recovery}
    <div class="notice transport_lost" role="status">
      <Icon name={recovery.busy ? 'loader' : 'alert'} />
      <p>
        {recovery.message}
        {#if recovery.detail}<span class="detail">{recovery.detail}</span>{/if}
      </p>
      <button class="btn" onclick={recovery.run} disabled={recovery.busy}>{recovery.action}</button>
      {#if recovery.cancel}
        <button class="btn" onclick={recovery.cancel}>{t('shell.actions.cancel')}</button>
      {/if}
    </div>
  {:else if view.phase === 'exited' && view.exit}
    <div class="notice {view.exit.reason}" role="status">
      <Icon name={view.exit.reason === 'exited' ? 'info' : 'alert'} />
      <p>
        {describeExit(view.exit)}
        {#if view.exit.message}<span class="detail">{view.exit.message}</span>{/if}
      </p>
      <button class="btn" onclick={() => (onRestart ?? restart)()}>{restartLabel(kind, view.exit)}</button>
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
    gap: var(--space-2);
    padding: var(--space-2) var(--space-3);
    background: var(--bg-secondary);
    border-top: 1px solid var(--border-primary);
    border-left: 3px solid var(--accent);
    color: var(--text-primary);
    font-size: var(--font-size-s);
    max-height: 100%;
    overflow: auto;
  }

  .notice.signal,
  .notice.transport_lost,
  .notice.failed {
    border-left-color: var(--error);
  }

  .notice p {
    margin: 0;
    flex: 1 1 8rem;
    overflow-wrap: anywhere;
  }

  .detail {
    color: var(--text-secondary);
    margin-left: var(--space-2);
  }

  .terminal-search-bar {
    position: absolute;
    top: var(--space-2);
    right: var(--space-2);
    max-width: calc(100% - 2 * var(--space-2));
    z-index: 20;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-1);
    background: var(--bg-elevated);
    border: 1px solid var(--border-primary);
    border-radius: var(--radius-m);
    padding: var(--space-1) var(--space-2);
    box-shadow: var(--shadow-lg);
  }

  .search-input {
    background: var(--bg-input);
    border: 1px solid var(--border-primary);
    color: var(--text-primary);
    padding: var(--space-1) var(--space-2);
    border-radius: var(--radius-s);
    font: inherit;
    font-size: var(--font-size-s);
    width: 160px;
    min-width: 0;
  }

  .search-btn {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    background: transparent;
    border: 1px solid transparent;
    color: var(--text-secondary);
    cursor: pointer;
    border-radius: var(--radius-s);
    width: 24px;
    height: 24px;
    font-size: var(--font-size-xs);
    padding: 0;
  }

  .search-btn:hover {
    background: var(--bg-hover);
    color: var(--text-primary);
  }

  .search-btn.toggle-btn.active {
    background: var(--accent-solid);
    color: var(--on-accent);
  }
</style>
