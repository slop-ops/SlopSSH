<script lang="ts">
  import { onMount } from 'svelte'
  import {
    pluginGrant,
    pluginList,
    pluginRemove,
    pluginRevoke,
    pluginRunCommand,
    pluginSetEnabled,
    type PluginListing,
    type PluginPermission,
    type PluginStatus,
  } from '$lib/api/plugins'
  import { syncPluginCommands } from '$lib/commands/plugins'
  import type { CustomPalette } from '$lib/terminal/themes'
  import { t } from '$lib/utils/i18n'

  let { onApplyTheme }: { onApplyTheme: (colors: CustomPalette) => void } = $props()

  let listing = $state<PluginListing>()
  let busy = $state(false)
  let error = $state('')
  let message = $state('')
  let confirmingRemoval = $state('')

  const permissionKeys: Record<PluginPermission, string> = {
    notifications: 'pluginPreview.permissionNotifications',
    'connection-events': 'pluginPreview.permissionConnectionEvents',
  }
  const statusKeys: Record<PluginStatus, string> = {
    needs_consent: 'pluginPreview.statusNeedsConsent',
    enabled: 'pluginPreview.statusEnabled',
    disabled: 'pluginPreview.statusDisabled',
    faulted: 'pluginPreview.statusFaulted',
  }

  async function refresh() {
    try {
      listing = await pluginList()
    } catch (reason) {
      error = String(reason)
    }
  }

  async function act(action: () => Promise<void>, done = '') {
    busy = true
    error = ''
    message = ''
    try {
      await action()
      message = done
    } catch (reason) {
      error = String(reason)
    }
    // A failed action can still have changed state, such as a fault.
    await refresh()
    await syncPluginCommands().catch((reason) => (error = String(reason)))
    confirmingRemoval = ''
    busy = false
  }

  onMount(() => { void refresh() })
</script>

<section class="plugins" aria-labelledby="plugin-preview-title">
  <h4 id="plugin-preview-title">{t('pluginPreview.title')}</h4>
  <p class="hint">{t('pluginPreview.intro')}</p>
  {#if listing}
    {#if listing.safeMode}
      <p class="warning" role="status">{t('pluginPreview.safeMode')}</p>
    {/if}
    <p class="hint">{t('pluginPreview.directory', { path: listing.directory })}</p>

    {#if listing.plugins.length === 0}
      <p>{t('pluginPreview.empty')}</p>
    {/if}
    <ul>
      {#each listing.plugins as plugin (plugin.id)}
        <li aria-label={plugin.name}>
          <div class="heading">
            <strong>{plugin.name}</strong>
            <span class="hint">{plugin.version}</span>
            <span class="status">{t(statusKeys[plugin.status])}</span>
          </div>
          {#if plugin.description}<p>{plugin.description}</p>{/if}
          {#if plugin.changed}<p class="warning">{t('pluginPreview.changed')}</p>{/if}
          {#if plugin.fault}<p class="warning">{t('pluginPreview.fault', { reason: plugin.fault })}</p>{/if}

          {#if plugin.permissions.length > 0}
            <p class="hint">{t('pluginPreview.asks')}</p>
            <ul class="permissions">
              {#each plugin.permissions as permission}
                <li>{t(permissionKeys[permission])}</li>
              {/each}
            </ul>
          {:else}
            <p class="hint">{t('pluginPreview.asksNothing')}</p>
          {/if}

          <div class="actions">
            {#if plugin.status === 'needs_consent'}
              <button
                disabled={busy || listing.safeMode}
                onclick={() => act(() => pluginGrant(plugin.id, plugin.contentHash))}
              >{t('pluginPreview.allow')}</button>
            {:else}
              {#if plugin.status === 'enabled'}
                <button disabled={busy} onclick={() => act(() => pluginSetEnabled(plugin.id, false))}>
                  {t('pluginPreview.disable')}
                </button>
              {:else}
                <button
                  disabled={busy || listing.safeMode}
                  onclick={() => act(() => pluginSetEnabled(plugin.id, true))}
                >{t('pluginPreview.enable')}</button>
              {/if}
              <button disabled={busy} onclick={() => act(() => pluginRevoke(plugin.id))}>
                {t('pluginPreview.revoke')}
              </button>
            {/if}

            {#if plugin.status === 'enabled' && !listing.safeMode}
              {#each plugin.commands as command (command.id)}
                <button
                  disabled={busy}
                  onclick={() => act(() => pluginRunCommand(plugin.id, command.id))}
                >{command.title}</button>
              {/each}
            {/if}
            {#if plugin.status === 'enabled'}
              {#each plugin.themes as theme (theme.id)}
                <button
                  disabled={busy}
                  onclick={() => {
                    onApplyTheme(theme.colors)
                    message = t('pluginPreview.themeApplied', { name: theme.name })
                  }}
                >{t('pluginPreview.applyTheme', { name: theme.name })}</button>
              {/each}
            {/if}

            {#if confirmingRemoval === plugin.id}
              <button class="danger" disabled={busy} onclick={() => act(() => pluginRemove(plugin.id))}>
                {t('pluginPreview.confirmUninstall')}
              </button>
              <button disabled={busy} onclick={() => (confirmingRemoval = '')}>
                {t('pluginPreview.keep')}
              </button>
            {:else}
              <button disabled={busy} onclick={() => (confirmingRemoval = plugin.id)}>
                {t('pluginPreview.uninstall')}
              </button>
            {/if}
          </div>
        </li>
      {/each}
    </ul>

    {#if listing.problems.length > 0}
      <p class="warning">{t('pluginPreview.problems')}</p>
      <ul class="permissions">
        {#each listing.problems as problem}
          <li>{problem.location}: {problem.message}</li>
        {/each}
      </ul>
    {/if}
  {:else if !error}
    <p role="status">{t('pluginPreview.loading')}</p>
  {/if}

  <button class="rescan" disabled={busy} onclick={() => act(async () => {})}>
    {t('pluginPreview.rescan')}
  </button>
  {#if message}<p role="status">{message}</p>{/if}
  {#if error}<p class="warning" role="alert">{error}</p>{/if}
</section>

<style>
  .plugins {
    display: flex;
    flex-direction: column;
    gap: 8px;
    font-size: 12px;
    color: var(--text-primary);
  }

  h4,
  p {
    margin: 0;
  }

  .plugins > ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .plugins > ul > li {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 8px;
    border: 1px solid var(--border-primary);
    border-radius: 6px;
  }

  .permissions {
    margin: 0;
    padding-left: 18px;
    overflow-wrap: anywhere;
  }

  .heading,
  .actions {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;
  }

  .status {
    margin-left: auto;
    color: var(--text-secondary);
  }

  .hint {
    color: var(--text-secondary);
    overflow-wrap: anywhere;
  }

  .warning {
    color: var(--warning);
    overflow-wrap: anywhere;
  }

  button {
    padding: 4px 10px;
    background: var(--bg-input);
    color: var(--text-primary);
    border: 1px solid var(--border-primary);
    border-radius: 4px;
    cursor: pointer;
  }

  button:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 1px;
  }

  button:disabled {
    opacity: 0.5;
    cursor: default;
  }

  .danger {
    border-color: var(--error);
    color: var(--error);
  }

  .rescan {
    align-self: flex-start;
  }
</style>
