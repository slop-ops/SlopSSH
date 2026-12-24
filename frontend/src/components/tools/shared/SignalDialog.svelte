<script lang="ts">
  import { t } from '$lib/utils/i18n'

  let {
    pid,
    processName,
    detail = '',
    hostLabel,
    verified,
    busy = false,
    onConfirm,
    onCancel,
  }: {
    pid: string
    processName: string
    detail?: string
    hostLabel: string
    /** The start time is known, so a reused PID will not be signalled. */
    verified: boolean
    busy?: boolean
    onConfirm: (signal: number) => void
    onCancel: () => void
  } = $props()

  let signal = $state(15)
  let cancelButton: HTMLButtonElement | undefined = $state()

  $effect(() => {
    cancelButton?.focus()
  })
</script>

<div class="backdrop" role="presentation" onclick={onCancel}>
  <!-- svelte-ignore a11y_click_events_have_key_events -->
  <div
    class="dialog"
    role="dialog"
    aria-modal="true"
    aria-labelledby="signal-title"
    tabindex="-1"
    onclick={(event) => event.stopPropagation()}
    onkeydown={(event) => {
      event.stopPropagation()
      if (event.key === 'Escape') onCancel()
    }}
  >
    <h3 id="signal-title">{t('remoteTools.signalTitle')}</h3>
    <p>{t('remoteTools.signalTarget', { pid, name: processName, host: hostLabel })}</p>
    {#if detail}
      <code>{detail}</code>
    {/if}
    {#if !verified}
      <p class="warning">{t('remoteTools.signalUnverified')}</p>
    {/if}
    <label>
      {t('remoteTools.signalLabel')}
      <select bind:value={signal}>
        <option value={15}>SIGTERM (15)</option>
        <option value={9}>SIGKILL (9)</option>
        <option value={1}>SIGHUP (1)</option>
        <option value={2}>SIGINT (2)</option>
      </select>
    </label>
    <div class="actions">
      <button type="button" bind:this={cancelButton} onclick={onCancel} disabled={busy}>
        {t('common.cancel')}
      </button>
      <button type="button" class="danger" onclick={() => onConfirm(signal)} disabled={busy}>
        {t('remoteTools.signalSend')}
      </button>
    </div>
  </div>
</div>

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    background: rgba(0, 0, 0, 0.65);
    display: flex;
    align-items: center;
    justify-content: center;
    z-index: 10000;
  }

  .dialog {
    display: flex;
    flex-direction: column;
    gap: 10px;
    width: 440px;
    max-width: 90vw;
    padding: 16px;
    background: var(--bg-secondary);
    border: 1px solid var(--border-primary);
    border-radius: 8px;
    color: var(--text-primary);
    font-size: 13px;
  }

  h3,
  p {
    margin: 0;
  }

  h3 {
    font-size: 14px;
  }

  code {
    max-height: 80px;
    overflow: auto;
    word-break: break-all;
    font-size: 11px;
  }

  .warning {
    color: var(--warning, #d97706);
  }

  select {
    margin-left: 6px;
    background: var(--bg-tertiary);
    color: var(--text-primary);
    border: 1px solid var(--border-primary);
  }

  .actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
  }

  button {
    border: 1px solid var(--border-primary);
    background: var(--bg-tertiary);
    color: var(--text-primary);
    border-radius: 5px;
    padding: 6px 14px;
    cursor: pointer;
  }

  button:focus-visible {
    outline: 2px solid var(--accent);
  }

  .danger {
    background: #b91c1c;
    color: #fff;
  }
</style>
