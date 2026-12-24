<script lang="ts">
  import Icon from '../common/Icon.svelte'
  import { t } from '$lib/utils/i18n'

  let { onLocal, onConnect, onImport }: { onLocal: () => void; onConnect: () => void; onImport: () => void } = $props()
</script>

<div class="empty">
  <Icon name="terminal" size={40} />
  <h1>{t('shell.empty.title')}</h1>
  <p>{t('shell.empty.hint')}</p>
  <div class="actions">
    <button type="button" class="btn primary" onclick={onLocal}>
      <Icon name="terminal" size={14} />{t('shell.empty.local')}
    </button>
    <button type="button" class="btn" onclick={onConnect}>
      <Icon name="server" size={14} />{t('shell.empty.connect')}
    </button>
    <button type="button" class="btn" onclick={onImport}>
      <Icon name="download" size={14} />{t('shell.empty.import')}
    </button>
  </div>
</div>

<style>
  .empty {
    position: absolute;
    inset: 0;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: safe center;
    gap: var(--space-3);
    padding: var(--space-4);
    overflow: auto;
    background: var(--bg-primary);
    color: var(--text-secondary);
    text-align: center;
  }

  h1 {
    margin: 0;
    color: var(--text-primary);
    font-size: var(--font-size-l);
  }

  p {
    margin: 0;
    max-width: 40ch;
  }

  .actions {
    display: flex;
    flex-wrap: wrap;
    justify-content: center;
    gap: var(--space-2);
  }
</style>
