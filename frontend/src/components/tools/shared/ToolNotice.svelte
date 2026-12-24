<script lang="ts">
  import { t } from '$lib/utils/i18n'

  let { title, message = '', onRetry }: { title: string; message?: string; onRetry?: () => void } = $props()
</script>

<div class="tool-notice" role="status">
  <strong>{title}</strong>
  {#if message}
    <p>{message}</p>
  {/if}
  {#if onRetry}
    <button type="button" onclick={onRetry}>{t('remoteTools.retry')}</button>
  {/if}
</div>

<style>
  .tool-notice {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 8px;
    padding: 36px 24px;
    text-align: center;
    color: var(--text-primary);
    font-size: 13px;
  }

  p {
    margin: 0;
    color: var(--text-secondary);
    max-width: 480px;
  }

  button {
    background: transparent;
    border: 1px solid var(--border-primary);
    color: var(--text-primary);
    border-radius: 4px;
    padding: 4px 14px;
    cursor: pointer;
  }

  button:focus-visible {
    outline: 2px solid var(--accent);
  }
</style>
