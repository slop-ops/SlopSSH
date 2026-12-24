<script lang="ts">
  import { trapFocus } from './focusTrap'

  const uid = $props.id()
  let {
    open = $bindable(false),
    title = 'Confirm Action',
    message = 'Are you sure you want to proceed?',
    confirmLabel = 'Confirm',
    cancelLabel = 'Cancel',
    isDanger = false,
    onconfirm,
    oncancel,
  }: {
    open?: boolean
    title?: string
    message?: string
    confirmLabel?: string
    cancelLabel?: string
    isDanger?: boolean
    onconfirm: () => void
    oncancel?: () => void
  } = $props()

  function handleConfirm() {
    open = false
    onconfirm()
  }

  function handleCancel() {
    open = false
    oncancel?.()
  }
</script>

{#if open}
  <!-- Clicking outside cancels; Escape and the buttons do so from the keyboard. -->
  <div class="modal-backdrop" onclick={(e) => e.target === e.currentTarget && handleCancel()} role="presentation">
    <div
      class="modal-card"
      role="alertdialog"
      aria-modal="true"
      aria-labelledby="{uid}-title"
      aria-describedby="{uid}-message"
      tabindex="-1"
      use:trapFocus
      onkeydown={(e) => {
        if (e.key !== 'Escape') return
        e.stopPropagation()
        handleCancel()
      }}
    >
      <div class="modal-body">
        <h3 id="{uid}-title" class:danger-title={isDanger}>{title}</h3>
        <p id="{uid}-message">{message}</p>
      </div>

      <div class="modal-footer">
        <button type="button" class="btn" data-autofocus onclick={handleCancel}>{cancelLabel}</button>
        <button type="button" class="btn" class:danger={isDanger} class:primary={!isDanger} onclick={handleConfirm}>
          {confirmLabel}
        </button>
      </div>
    </div>
  </div>
{/if}

<style>
  .modal-backdrop {
    position: fixed;
    inset: 0;
    background: rgb(0 0 0 / 55%);
    display: flex;
    align-items: center;
    justify-content: center;
    padding: var(--space-3);
    z-index: 10000;
  }

  .modal-card {
    display: flex;
    flex-direction: column;
    background: var(--bg-elevated);
    border: 1px solid var(--border-primary);
    border-radius: var(--radius-m);
    width: 400px;
    max-width: 100%;
    max-height: 100%;
    overflow: auto;
    box-shadow: var(--shadow-lg);
  }

  .modal-body {
    padding: var(--space-4);
    color: var(--text-primary);
    line-height: 1.5;
    overflow-wrap: anywhere;
  }

  h3 {
    margin: 0 0 var(--space-2);
    font-size: var(--font-size-l);
  }

  .danger-title {
    color: var(--error);
  }

  p {
    margin: 0;
  }

  .modal-footer {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: var(--space-2);
    padding: 0 var(--space-4) var(--space-4);
  }
</style>
