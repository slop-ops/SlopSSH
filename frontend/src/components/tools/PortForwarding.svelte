<script lang="ts">
  import { untrack } from 'svelte'
  import { onSessionState } from '$lib/api/tools'
  import { portForwardList, portForwardStart, portForwardStop, type ForwardInfo } from '$lib/api/routes'
  import { t } from '$lib/utils/i18n'
  import type { ForwardDirection } from '$lib/types'

  const REFRESH_MS = 5000

  let { sessionId, connected = true }: { sessionId: string; connected?: boolean } = $props()

  let forwards: ForwardInfo[] = $state([])
  let direction = $state<ForwardDirection>('local')
  let bindHost = $state('127.0.0.1')
  let bindPort = $state(8080)
  let targetHost = $state('')
  let targetPort = $state(80)
  let error = $state('')
  let status = $state('')
  let busy = $state(false)
  let confirming = $state(false)

  async function refresh(id = sessionId) {
    try {
      const listed = await portForwardList(id)
      if (id === sessionId) forwards = listed
    } catch (reason) {
      error = String(reason)
    }
  }

  // The list lives in the backend, so it survives this panel being remounted.
  $effect(() => {
    const id = sessionId
    untrack(() => {
      forwards = []
      void refresh(id)
    })
    const listening = onSessionState(id, () => void refresh(id))
    // Picks up errors of individual forwarded connections.
    const timer = setInterval(() => void refresh(id), REFRESH_MS)
    return () => {
      clearInterval(timer)
      void listening.then((unlisten) => unlisten())
    }
  })

  function isLoopback(host: string) {
    return /^(localhost|127(\.\d{1,3}){3}|\[?::1\]?)$/i.test(host.trim())
  }

  function validPort(port: number | null, minimum: number) {
    return typeof port === 'number' && Number.isInteger(port) && port >= minimum && port <= 65535
  }

  function address(host: string, port: number) {
    return host.includes(':') && !host.startsWith('[') ? `[${host}]:${port}` : `${host}:${port}`
  }

  function start(event: SubmitEvent) {
    event.preventDefault()
    error = ''
    status = ''
    if (!bindHost.trim() || !targetHost.trim()) {
      error = t('routes.hostsRequired')
    } else if (!validPort(bindPort, 0) || !validPort(targetPort, 1)) {
      error = t('routes.invalidPort')
    } else if (!isLoopback(bindHost)) {
      confirming = true
    } else {
      void open(false)
    }
  }

  async function open(allowRemoteAccess: boolean) {
    confirming = false
    busy = true
    try {
      const forward = await portForwardStart({
        sessionId,
        direction,
        bindHost: bindHost.trim(),
        bindPort,
        targetHost: targetHost.trim(),
        targetPort,
        allowRemoteAccess,
      })
      status = t('routes.listening', { address: address(forward.bind_host, forward.bind_port) })
    } catch (reason) {
      error = String(reason)
    }
    busy = false
    await refresh()
  }

  async function stop(id: string) {
    error = ''
    status = ''
    busy = true
    try {
      await portForwardStop(id)
    } catch (reason) {
      error = String(reason)
    }
    busy = false
    await refresh()
  }

  function modal(dialog: HTMLDialogElement) {
    dialog.showModal()
  }
</script>

<div class="port-forward-panel">
  <h3>{t('tools.portForwarding')}</h3>

  {#if error}<p class="error" role="alert">{error}</p>{/if}
  <p class="success" role="status">{status}</p>

  {#if connected}
    <form class="forward-form" onsubmit={start} novalidate>
      <label>
        <span>{t('routes.direction')}</span>
        <select bind:value={direction}>
          <option value="local">{t('routes.localForward')}</option>
          <option value="remote">{t('routes.remoteForward')}</option>
        </select>
      </label>
      <p class="hint">{direction === 'local' ? t('routes.localHint') : t('routes.remoteHint')}</p>
      <div class="form-row">
        <label>
          <span>{t('routes.listenAddress')}</span>
          <input type="text" bind:value={bindHost} spellcheck="false" />
        </label>
        <label>
          <span>{t('routes.listenPort')}</span>
          <input type="number" bind:value={bindPort} min="0" max="65535" />
        </label>
      </div>
      <div class="form-row">
        <label>
          <span>{t('routes.targetHost')}</span>
          <input type="text" bind:value={targetHost} placeholder="localhost" spellcheck="false" />
        </label>
        <label>
          <span>{t('routes.targetPort')}</span>
          <input type="number" bind:value={targetPort} min="1" max="65535" />
        </label>
      </div>
      <button type="submit" class="primary" disabled={busy}>{t('routes.startForward')}</button>
    </form>
  {:else}
    <p class="hint">{t('routes.notConnected')}</p>
  {/if}

  <h4>{t('routes.forwards')}</h4>
  <p class="hint">{t('routes.stopHint')}</p>
  {#if forwards.length === 0}
    <p class="hint">{t('routes.noForwards')}</p>
  {:else}
    <ul>
      {#each forwards as forward (forward.id)}
        <li class={forward.state}>
          <div class="details">
            <code>
              {forward.direction === 'local' ? '-L' : '-R'}
              {address(forward.bind_host, forward.bind_port)} → {address(forward.target_host, forward.target_port)}
            </code>
            <span class="state">{t(`routes.state_${forward.state}`)}</span>
            {#if forward.error}<span class="forward-error">{forward.error}</span>{/if}
          </div>
          <button
            disabled={busy}
            aria-label="{t(forward.state === 'ended' ? 'routes.dismiss' : 'routes.stop')} {address(forward.bind_host, forward.bind_port)}"
            onclick={() => stop(forward.id)}
          >
            {#if forward.state === 'ended'}{t('routes.dismiss')}
            {:else if forward.state === 'stop_failed'}{t('routes.retryStop')}
            {:else}{t('routes.stop')}{/if}
          </button>
        </li>
      {/each}
    </ul>
  {/if}
</div>

{#if confirming}
  <dialog
    {@attach modal}
    aria-labelledby="expose-title"
    aria-describedby="expose-text"
    oncancel={() => (confirming = false)}
  >
    <h3 id="expose-title">{t('routes.exposeTitle')}</h3>
    <p id="expose-text">
      {t(direction === 'local' ? 'routes.exposeLocal' : 'routes.exposeRemote', {
        address: address(bindHost.trim(), bindPort),
      })}
    </p>
    <div class="actions">
      <button onclick={() => (confirming = false)}>{t('common.cancel')}</button>
      <button class="primary" onclick={() => open(true)}>{t('routes.exposeConfirm')}</button>
    </div>
  </dialog>
{/if}

<style>
  .port-forward-panel { padding: 12px; overflow: auto; }
  h3, h4 { margin: 0 0 8px; color: var(--text-primary); }
  .forward-form {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 12px;
    background: var(--bg-secondary);
    border-radius: 6px;
    margin-bottom: 16px;
  }
  .form-row { display: flex; gap: 12px; }
  label {
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: 12px;
    color: var(--text-secondary);
    flex: 1;
    min-width: 0;
  }
  input, select {
    padding: 6px 8px;
    border: 1px solid var(--border-primary);
    border-radius: 4px;
    background: var(--bg-primary);
    color: var(--text-primary);
    font-size: 13px;
  }
  input:focus-visible, select:focus-visible, button:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 1px;
  }
  .hint { margin: 0 0 8px; color: var(--text-secondary); font-size: 12px; }
  button {
    padding: 6px 12px;
    border: 1px solid var(--border-primary);
    border-radius: 4px;
    background: var(--bg-primary);
    color: var(--text-primary);
    cursor: pointer;
  }
  button.primary { background: color-mix(in srgb, var(--accent) 85%, black); border-color: var(--accent); color: white; }
  button:disabled { opacity: 0.6; cursor: default; }
  ul { margin: 0; padding: 0; list-style: none; }
  li {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 8px;
    padding: 6px 8px;
    margin-bottom: 4px;
    background: var(--bg-secondary);
    border-radius: 4px;
  }
  .details { display: flex; flex-direction: column; gap: 2px; min-width: 0; overflow-wrap: anywhere; }
  code { color: var(--text-primary); }
  .state { font-size: 11px; color: var(--text-secondary); }
  li.ended code { color: var(--text-secondary); }
  .forward-error, li.stop_failed .state, .error { color: var(--error); font-size: 12px; }
  .success { margin: 0 0 8px; color: var(--success); font-size: 13px; }
  .success:empty { margin: 0; }
  dialog {
    max-width: min(28rem, 90vw);
    padding: 1.25rem;
    color: var(--text-primary);
    background: var(--bg-secondary);
    border: 1px solid var(--border-primary);
    border-radius: 0.75rem;
  }
  dialog::backdrop { background: rgb(0 0 0 / 65%); }
  .actions { display: flex; justify-content: flex-end; gap: 8px; }
</style>
