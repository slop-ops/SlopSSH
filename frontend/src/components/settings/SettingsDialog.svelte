<script lang="ts">
  import Icon from '../common/Icon.svelte'
  import { trapFocus } from '../common/focusTrap'
  import CredentialSettings from './CredentialSettings.svelte'
  import LocalShellSettings from './LocalShellSettings.svelte'
  import ShortcutSettings from './ShortcutSettings.svelte'
  import { applyInputSettings } from '$lib/commands/boot'
  import { onDestroy } from 'svelte'
  import * as api from '$lib/api/invoke'
  import {
    setTheme,
    persistTheme,
    BUILTIN_THEMES,
    getCustomPalette,
    setCustomPalette,
    DEFAULT_CUSTOM_PALETTE,
    type CustomPalette,
  } from '$lib/stores/theme.svelte'
  import { loadLocale, t } from '$lib/utils/i18n'
  import type { Settings, EditorInfo, PluginInfo } from '$lib/types'

  let { open = $bindable() }: { open: boolean } = $props()

  let settings = $state<Settings | null>(null)
  let palette = $state<CustomPalette>({ ...getCustomPalette() })
  let loading = $state(false)
  let saving = $state(false)
  let shellError = $state('')
  let error = $state('')
  let success = $state('')
  let activeTab = $state('general')
  let successTimer: ReturnType<typeof setTimeout> | undefined

  const tabs = [
    { id: 'general', get label() { return t('settings.general') } },
    { id: 'terminal', get label() { return t('settings.terminal') } },
    { id: 'shortcuts', get label() { return t('keys.editor.tab') } },
    { id: 'files', get label() { return t('settings.fileBrowser') } },
    { id: 'connection', get label() { return t('settings.connection') } },
    { id: 'editor', get label() { return t('settings.editor') } },
    { id: 'plugins', get label() { return t('settings.plugins') } },
  ]

  let detectedEditors: EditorInfo[] = $state([])
  let plugins: PluginInfo[] = $state([])
  let pluginLoading = $state(false)
  let selectedPluginId = $state<string | null>(null)
  let pluginSettingsMap = $state<Record<string, Record<string, string>>>({})
  let newSettingKey = $state('')
  let newSettingValue = $state('')
  let availableFonts = $state<string[]>([])
  let defaultSystemFont = $state('monospace')
  let isCustomFont = $state(false)

  $effect(() => {
    if (open) {
      loadSettings()
      loadEditors()
      loadPlugins()
      loadFonts()
    }
  })

  async function loadFonts() {
    try {
      const res = await api.listSystemFonts()
      availableFonts = res.fonts || []
      defaultSystemFont = res.default_font || 'monospace'
      if (settings) {
        if (!settings.font_family || settings.font_family.trim() === '') {
          settings.font_family = defaultSystemFont
        }
        isCustomFont = !availableFonts.some((f) => f.toLowerCase() === settings?.font_family?.toLowerCase())
      }
    } catch {
      availableFonts = [
        'Ubuntu Mono',
        'DejaVu Sans Mono',
        'Liberation Mono',
        'Cascadia Code',
        'Consolas',
        'Menlo',
        'Courier New',
        'monospace',
      ]
    }
  }

  async function loadEditors() {
    try {
      detectedEditors = await api.detectEditors()
    } catch (e) {
      error = String(e)
    }
  }

  async function loadPlugins() {
    pluginLoading = true
    try {
      await api.pluginDiscover()
      plugins = await api.pluginList()
    } catch (e) {
      error = String(e)
    } finally {
      pluginLoading = false
    }
  }

  async function togglePlugin(pluginId: string, enabled: boolean) {
    try {
      await api.pluginSetEnabled(pluginId, enabled)
      plugins = await api.pluginList()
    } catch (e) {
      error = String(e)
    }
  }

  async function removePlugin(pluginId: string) {
    try {
      await api.pluginRemove(pluginId)
      if (selectedPluginId === pluginId) selectedPluginId = null
      plugins = await api.pluginList()
    } catch (e) {
      error = String(e)
    }
  }

  async function selectPlugin(pluginId: string) {
    selectedPluginId = pluginId
    try {
      pluginSettingsMap[pluginId] = await api.pluginGetAllSettings(pluginId)
      pluginSettingsMap = { ...pluginSettingsMap }
    } catch (e) {
      error = String(e)
    }
  }

  async function savePluginSetting() {
    if (!selectedPluginId || !newSettingKey.trim()) return
    try {
      await api.pluginSetSetting(selectedPluginId, newSettingKey.trim(), newSettingValue)
      newSettingKey = ''
      newSettingValue = ''
      await selectPlugin(selectedPluginId)
    } catch (e) {
      error = String(e)
    }
  }

  async function deletePluginSetting(key: string) {
    if (!selectedPluginId) return
    try {
      await api.pluginSetSetting(selectedPluginId, key, '')
      await selectPlugin(selectedPluginId)
    } catch (e) {
      error = String(e)
    }
  }

  async function loadSettings() {
    loading = true
    try {
      settings = await api.getSettings()
      shellError = ''
      settings.terminal_paste_warning ??= true
      settings.keyboard_shortcuts ??= ''
      settings.local_shell ??= { choice: 'system', executable: '', args: [], directory: '', environment: {} }
      await loadFonts()
    } catch (e) {
      error = String(e)
    } finally {
      loading = false
    }
  }

  async function save() {
    if (!settings) return
    if (shellError) {
      error = shellError
      activeTab = 'terminal'
      return
    }
    saving = true
    error = ''
    success = ''
    try {
      await api.saveSettings($state.snapshot(settings))
      if (settings.theme) {
        setTheme(settings.theme)
        persistTheme(settings.theme)
      }
      if (settings.language) {
        await loadLocale(settings.language)
      }
      applyInputSettings(settings)
      success = t('settings.saved')
      if (successTimer) clearTimeout(successTimer)
      successTimer = setTimeout(() => (success = ''), 2000)
    } catch (e) {
      error = String(e)
    } finally {
      saving = false
    }
  }

  onDestroy(() => {
    if (successTimer) clearTimeout(successTimer)
  })
</script>

{#if open && settings}
  <div class="backdrop" use:trapFocus onclick={(e) => { if (e.target === e.currentTarget) open = false }} onkeydown={(e) => { if (e.key === 'Escape') open = false }} role="dialog" aria-modal="true" aria-label={t('settings.title')} tabindex={-1}>
    <div class="dialog" role="document">
      <div class="dialog-header">
        <h3>{t('settings.title')}</h3>
        <button type="button" class="close-btn" onclick={() => (open = false)} aria-label={t('shell.closeSettings')}>
          <Icon name="close" size={14} />
        </button>
      </div>

      <div class="dialog-body">
        <div class="tabs" role="tablist">
          {#each tabs as tab}
            <button
              class="tab"
              class:active={activeTab === tab.id}
              onclick={() => (activeTab = tab.id)}
              role="tab"
              aria-selected={activeTab === tab.id}
              aria-controls="tabpanel-{tab.id}"
            >
              {tab.label}
            </button>
          {/each}
        </div>

        <div class="content" role="tabpanel" id="tabpanel-{activeTab}">
          {#if activeTab === 'general'}
            <div class="field">
              <label for="settings-language">{t('settings.language')}</label>
              <select id="settings-language" bind:value={settings.language}>
                <option value="en">English</option>
                <option value="es">Spanish</option>
                <option value="ru">Russian</option>
                <option value="fr">French</option>
                <option value="de">German</option>
                <option value="pt">Portuguese</option>
                <option value="cn">Chinese</option>
              </select>
            </div>
            <div class="field">
              <label for="settings-theme-select">{t('settings.theme') || 'Color Theme'}</label>
              <select id="settings-theme-select" bind:value={settings.theme} onchange={() => {
                if (settings?.theme) {
                  setTheme(settings.theme)
                }
              }}>
                {#each BUILTIN_THEMES as bt}
                  <option value={bt.id}>{bt.name}</option>
                {/each}
              </select>
            </div>

            {#if settings.theme === 'custom'}
              <div class="custom-palette-section">
                <div class="palette-header">
                  <span class="palette-title">Custom Palette Tuning</span>
                  <button type="button" class="reset-palette-btn" onclick={() => {
                    palette = { ...DEFAULT_CUSTOM_PALETTE }
                    setCustomPalette(palette)
                  }}>
                    Reset Defaults
                  </button>
                </div>
                <div class="palette-grid">
                  <div class="color-picker-item">
                    <label for="color-bg-primary">Canvas Background</label>
                    <div class="color-input-wrap">
                      <input id="color-bg-primary" type="color" bind:value={palette.bgPrimary} oninput={() => setCustomPalette(palette)} />
                      <input type="text" class="color-text-input" bind:value={palette.bgPrimary} oninput={() => setCustomPalette(palette)} />
                    </div>
                  </div>
                  <div class="color-picker-item">
                    <label for="color-bg-secondary">Sidebar / Header</label>
                    <div class="color-input-wrap">
                      <input id="color-bg-secondary" type="color" bind:value={palette.bgSecondary} oninput={() => setCustomPalette(palette)} />
                      <input type="text" class="color-text-input" bind:value={palette.bgSecondary} oninput={() => setCustomPalette(palette)} />
                    </div>
                  </div>
                  <div class="color-picker-item">
                    <label for="color-bg-tertiary">Panels & Surfaces</label>
                    <div class="color-input-wrap">
                      <input id="color-bg-tertiary" type="color" bind:value={palette.bgTertiary} oninput={() => setCustomPalette(palette)} />
                      <input type="text" class="color-text-input" bind:value={palette.bgTertiary} oninput={() => setCustomPalette(palette)} />
                    </div>
                  </div>
                  <div class="color-picker-item">
                    <label for="color-accent">Accent Color</label>
                    <div class="color-input-wrap">
                      <input id="color-accent" type="color" bind:value={palette.accent} oninput={() => setCustomPalette(palette)} />
                      <input type="text" class="color-text-input" bind:value={palette.accent} oninput={() => setCustomPalette(palette)} />
                    </div>
                  </div>
                  <div class="color-picker-item">
                    <label for="color-text-primary">Text Primary</label>
                    <div class="color-input-wrap">
                      <input id="color-text-primary" type="color" bind:value={palette.textPrimary} oninput={() => setCustomPalette(palette)} />
                      <input type="text" class="color-text-input" bind:value={palette.textPrimary} oninput={() => setCustomPalette(palette)} />
                    </div>
                  </div>
                  <div class="color-picker-item">
                    <label for="color-text-secondary">Text Muted</label>
                    <div class="color-input-wrap">
                      <input id="color-text-secondary" type="color" bind:value={palette.textSecondary} oninput={() => setCustomPalette(palette)} />
                      <input type="text" class="color-text-input" bind:value={palette.textSecondary} oninput={() => setCustomPalette(palette)} />
                    </div>
                  </div>
                  <div class="color-picker-item">
                    <label for="color-border">Borders</label>
                    <div class="color-input-wrap">
                      <input id="color-border" type="color" bind:value={palette.border} oninput={() => setCustomPalette(palette)} />
                      <input type="text" class="color-text-input" bind:value={palette.border} oninput={() => setCustomPalette(palette)} />
                    </div>
                  </div>
                </div>
              </div>
            {/if}
            <div class="field">
              <label for="settings-log-level">{t('settings.logLevel')}</label>
              <select id="settings-log-level" bind:value={settings.log_level}>
                <option value="trace">Trace</option>
                <option value="debug">Debug</option>
                <option value="info">Info</option>
                <option value="warn">Warning</option>
                <option value="error">Error</option>
              </select>
            </div>
          {/if}

          {#if activeTab === 'terminal'}
            <LocalShellSettings bind:profile={settings.local_shell} bind:error={shellError} />
            <div class="field">
              <label for="font-family-select">{t('settings.fontFamily')}</label>
              <div class="font-select-row">
                <select
                  id="font-family-select"
                  class="font-select"
                  value={isCustomFont ? '__custom__' : settings.font_family}
                  onchange={(e) => {
                    const val = (e.target as HTMLSelectElement).value
                    if (val === '__custom__') {
                      isCustomFont = true
                    } else if (settings) {
                      isCustomFont = false
                      settings.font_family = val
                    }
                  }}
                >
                  {#if availableFonts.length > 0}
                    <optgroup label="Installed Monospace Fonts">
                      {#each availableFonts as font}
                        <option value={font}>
                          {font} {font === defaultSystemFont ? '(System Default)' : ''}
                        </option>
                      {/each}
                    </optgroup>
                  {/if}
                  <option value="__custom__">Custom / Other...</option>
                </select>
              </div>

              {#if isCustomFont}
                <div class="custom-font-input">
                  <input
                    type="text"
                    bind:value={settings.font_family}
                    placeholder="e.g. Fira Code, Source Code Pro, monospace"
                    aria-label={t('settings.fontFamily')}
                  />
                </div>
              {/if}

              <div
                class="font-preview"
                style="font-family: {settings.font_family || 'monospace'}, monospace; font-size: {settings.font_size || 14}px;"
              >
                <div class="font-preview-label">Live Preview:</div>
                <div class="font-preview-text">
                  abcdefghijklmnopqrstuvwxyz ABCDEFGHIJKLMNOPQRSTUVWXYZ
                  0123456789 ()[]&#123;&#125; &lt;= &gt;= != == /* */ && ||
                </div>
              </div>
            </div>
            <div class="field">
              <label for="settings-font-size">{t('settings.fontSize')}</label>
              <input id="settings-font-size" type="number" bind:value={settings.font_size} min="8" max="32" />
            </div>
            <div class="field">
              <label for="settings-scrollback">{t('settings.scrollback')}</label>
              <input id="settings-scrollback" type="number" bind:value={settings.terminal_scrollback} min="100" max="100000" />
            </div>
            <div class="field">
              <label class="checkbox-label">
                <input type="checkbox" bind:checked={settings.terminal_copy_on_select} />
                {t('settings.copyOnSelect')}
              </label>
            </div>
            <div class="field">
              <label class="checkbox-label">
                <input type="checkbox" bind:checked={settings.terminal_paste_warning} />
                {t('keys.paste.warning')}
              </label>
            </div>
          {/if}

          {#if activeTab === 'shortcuts'}
            <ShortcutSettings bind:value={settings.keyboard_shortcuts} />
          {/if}

          {#if activeTab === 'files'}
            <div class="field">
              <label class="checkbox-label">
                <input type="checkbox" bind:checked={settings.show_hidden_files} />
                {t('settings.showHidden')}
              </label>
            </div>
            <div class="field">
              <label class="checkbox-label">
                <input type="checkbox" bind:checked={settings.confirm_before_delete} />
                {t('settings.confirmDelete')}
              </label>
            </div>
            <div class="field">
              <label class="checkbox-label">
                <input type="checkbox" bind:checked={settings.confirm_before_overwrite} />
                {t('settings.confirmOverwrite')}
              </label>
            </div>
            <div class="field">
              <label for="settings-default-editor">{t('settings.defaultEditor')}</label>
              <input id="settings-default-editor" type="text" bind:value={settings.default_edit_command} />
            </div>
            <div class="field">
              <label for="settings-parallel">{t('settings.parallelTransfers')}</label>
              <input id="settings-parallel" type="number" bind:value={settings.transfer_parallel_count} min="1" max="16" />
            </div>
          {/if}

          {#if activeTab === 'connection'}
            <CredentialSettings />
            <div class="field">
              <label for="settings-timeout">{t('settings.timeout')}</label>
              <input id="settings-timeout" type="number" bind:value={settings.connection_timeout_secs} min="5" max="300" />
            </div>
            <div class="field">
              <label for="settings-keep-alive">{t('settings.keepAlive')}</label>
              <input id="settings-keep-alive" type="number" bind:value={settings.keep_alive_interval_secs} min="0" max="600" />
            </div>
          {/if}

          {#if activeTab === 'editor'}
            <div class="field">
              <label for="settings-external-editor">{t('settings.externalEditor')}</label>
              <input id="settings-external-editor" type="text" bind:value={settings.external_editor} placeholder={t('settings.autoDetected')} />
              <span class="hint">Leave empty for auto-detection. Enter command name or full path.</span>
            </div>
            {#if detectedEditors.length > 0}
              <div class="field">
                <span class="group-label" id="settings-detected">{t('settings.detectedEditors')}</span>
                <div class="editor-list" role="group" aria-labelledby="settings-detected">
                  {#each detectedEditors as editor}
                    <button
                      class="editor-item"
                      class:selected={settings.external_editor === editor.command}
                      onclick={() => { if (settings) settings.external_editor = editor.command }}
                    >
                      <span class="editor-name">{editor.name}</span>
                      <span class="editor-path">{editor.path || editor.command}</span>
                    </button>
                  {/each}
                </div>
              </div>
            {:else}
              <div class="field">
                <span class="hint">{t('settings.noEditors')}</span>
              </div>
            {/if}
          {/if}

          {#if activeTab === 'plugins'}
            <div class="plugin-container">
              {#if pluginLoading}
                <div class="hint">{t('settings.loadingPlugins')}</div>
              {:else if plugins.length === 0}
                <div class="field">
                  <span class="hint">{t('settings.noPlugins')}</span>
                </div>
                <button class="cancel-btn" onclick={loadPlugins}>{t('settings.rescan')}</button>
              {:else}
                <div class="plugin-layout">
                  <div class="plugin-sidebar">
                    {#each plugins as plugin}
                      <button
                        class="plugin-item"
                        class:selected={selectedPluginId === plugin.id}
                        onclick={() => selectPlugin(plugin.id)}
                      >
                        <div class="plugin-item-header">
                          <span class="plugin-name">{plugin.name}</span>
                          <label class="toggle-label">
                            <input
                              type="checkbox"
                              aria-label={plugin.name}
                              checked={plugin.enabled}
                              onchange={() => togglePlugin(plugin.id, !plugin.enabled)}
                            />
                          </label>
                        </div>
                        <span class="plugin-version">v{plugin.version}</span>
                      </button>
                    {/each}
                    <button class="cancel-btn" style="margin-top: 8px; width: 100%;" onclick={loadPlugins}>{t('settings.rescan')}</button>
                  </div>
                  <div class="plugin-detail">
                    {#if selectedPluginId}
                      {@const selected = plugins.find((p) => p.id === selectedPluginId)}
                      {#if selected}
                        <div class="plugin-detail-header">
                          <div>
                            <h4 class="plugin-detail-name">{selected.name}</h4>
                            <span class="hint">{t('settings.by', { author: selected.author || 'Unknown' })} &middot; v{selected.version}</span>
                          </div>
                          <button class="danger-btn" onclick={() => removePlugin(selected.id)}>{t('settings.remove')}</button>
                        </div>
                        {#if selected.description}
                          <p class="plugin-desc">{selected.description}</p>
                        {/if}
                        <div class="plugin-capabilities">
                          <span class="group-label">{t('settings.capabilities')}</span>
                          <div class="cap-list">
                            {#each (selected.capabilities || []) as cap}
                              <span class="cap-badge">{cap}</span>
                            {/each}
                          </div>
                        </div>
                        <div class="plugin-settings-section">
                          <span class="group-label">{t('settings.pluginSettings')}</span>
                          {#if pluginSettingsMap[selectedPluginId]}
                            {#each Object.entries(pluginSettingsMap[selectedPluginId]) as [key, value]}
                              {#if value}
                                <div class="plugin-setting-row">
                                  <span class="setting-key">{key}</span>
                                  <span class="setting-value">{value}</span>
                                  <button class="icon-btn" onclick={() => deletePluginSetting(key)} aria-label="{t('settings.remove')} {key}">
                                    <Icon name="close" size={12} />
                                  </button>
                                </div>
                              {/if}
                            {/each}
                          {:else}
                            <span class="hint">{t('settings.noSettings')}</span>
                          {/if}
                          <div class="add-setting-row">
                            <input
                              type="text"
                              placeholder={t('settings.key')}
                              aria-label={t('settings.key')}
                              bind:value={newSettingKey}
                            />
                            <input
                              type="text"
                              placeholder={t('settings.value')}
                              aria-label={t('settings.value')}
                              bind:value={newSettingValue}
                            />
                            <button class="save-btn" onclick={savePluginSetting} disabled={!newSettingKey.trim()}>{t('settings.add')}</button>
                          </div>
                        </div>
                      {/if}
                    {:else}
                      <div class="hint">{t('settings.selectPlugin')}</div>
                    {/if}
                  </div>
                </div>
              {/if}
            </div>
          {/if}
        </div>

        {#if error}
          <div class="error">{error}</div>
        {/if}
        {#if success}
          <div class="success">{success}</div>
        {/if}

        <div class="actions">
          <button class="save-btn" onclick={save} disabled={saving}>
            {saving ? t('settings.saving') : t('settings.save')}
          </button>
          <button class="cancel-btn" onclick={() => (open = false)}>{t('settings.close')}</button>
        </div>
      </div>
    </div>
  </div>
{/if}

<style>

  .backdrop {
    position: fixed;
    inset: 0;
    background: rgba(0, 0, 0, 0.6);
    display: flex;
    align-items: center;
    justify-content: center;
    z-index: 1000;
  }

  .dialog {
    background: var(--bg-tertiary);
    border: 1px solid var(--border-primary);
    border-radius: 8px;
    width: min(520px, calc(100vw - 16px));
    /* Tall enough to reach every control at 200% scaling. */
    max-height: min(720px, calc(100vh - 32px));
    display: flex;
    flex-direction: column;
    box-shadow: var(--shadow-lg);
  }

  .dialog-header {
    display: flex;
    justify-content: space-between;
    align-items: center;
    padding: 12px 16px;
    border-bottom: 1px solid var(--border-primary);
  }

  .dialog-header h3 {
    margin: 0;
    font-size: 14px;
    color: var(--text-primary);
  }

  .close-btn {
    background: none;
    border: none;
    color: var(--text-tertiary);
    cursor: pointer;
    font-size: 14px;
    padding: 4px 8px;
    border-radius: 4px;
  }

  .close-btn:hover {
    background: var(--bg-hover);
    color: var(--text-primary);
  }

  .dialog-body {
    padding: 16px;
    overflow-y: auto;
  }

  .tabs {
    flex-wrap: wrap;
    display: flex;
    gap: 2px;
    margin-bottom: 16px;
    border-bottom: 1px solid var(--border-primary);
  }

  .tab {
    background: transparent;
    border: none;
    color: var(--text-secondary);
    padding: 8px 16px;
    cursor: pointer;
    font-size: 12px;
    border-bottom: 2px solid transparent;
    transition: color 0.15s, border-color 0.15s;
  }

  .tab:hover {
    color: var(--text-primary);
  }

  .tab.active {
    color: var(--accent-text);
    border-bottom-color: var(--accent);
  }

  .content {
    display: flex;
    flex-direction: column;
    gap: 12px;
  }

  .field {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .field label,
  .field .group-label {
    font-size: 11px;
    color: var(--text-secondary);
    text-transform: uppercase;
    letter-spacing: 0.5px;
  }

  .field input[type="text"],
  .field input[type="number"],
  .field select {
    background: var(--bg-input);
    border: 1px solid var(--border-primary);
    border-radius: 4px;
    padding: 6px 10px;
    color: var(--text-primary);
    font-size: 13px;
    font-family: inherit;
  }

  .field select {
    padding-right: 28px;
    background-image: url("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='12' height='12' viewBox='0 0 24 24' fill='none' stroke='%239da0a8' stroke-width='2' stroke-linecap='round' stroke-linejoin='round'%3E%3Cpath d='m6 9 6 6 6-6'/%3E%3C/svg%3E");
    background-repeat: no-repeat;
    background-position: right 8px center;
    appearance: none;
    -webkit-appearance: none;
    cursor: pointer;
  }

  .field select option {
    background-color: var(--bg-secondary);
    color: var(--text-primary);
  }

  .field input:focus,
  .field select:focus {
    border-color: var(--border-active);
  }

  .checkbox-label {
    display: flex !important;
    flex-direction: row !important;
    align-items: center;
    gap: 8px;
    text-transform: none !important;
    font-size: 13px !important;
    color: var(--text-primary) !important;
    cursor: pointer;
  }

  .checkbox-label input[type="checkbox"] {
    accent-color: var(--accent);
  }

  .error {
    background: var(--error-bg);
    color: var(--error);
    padding: 8px 12px;
    border-radius: 4px;
    font-size: 12px;
    margin-top: 8px;
  }

  .success {
    background: var(--success-bg);
    color: var(--success);
    padding: 8px 12px;
    border-radius: 4px;
    font-size: 12px;
    margin-top: 8px;
  }

  .actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    margin-top: 16px;
  }

  .save-btn {
    background: var(--accent-solid);
    border: none;
    color: var(--on-accent);
    padding: 6px 20px;
    border-radius: 4px;
    cursor: pointer;
    font-size: 12px;
  }

  .save-btn:hover {
    background: var(--accent-solid-hover);
  }

  .save-btn:disabled {
    opacity: 0.5;
    cursor: not-allowed;
  }

  .cancel-btn {
    background: transparent;
    border: 1px solid var(--border-primary);
    color: var(--text-secondary);
    padding: 6px 20px;
    border-radius: 4px;
    cursor: pointer;
    font-size: 12px;
  }

  .cancel-btn:hover {
    background: var(--bg-hover);
    color: var(--text-primary);
  }

  .hint {
    font-size: 11px;
    color: var(--text-tertiary);
  }

  .editor-list {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .editor-item {
    display: flex;
    justify-content: space-between;
    align-items: center;
    background: var(--bg-input);
    border: 1px solid var(--border-primary);
    border-radius: 4px;
    padding: 6px 10px;
    cursor: pointer;
    color: var(--text-primary);
    font-size: 12px;
    font-family: inherit;
    text-align: left;
    transition: border-color 0.15s;
  }

  .editor-item:hover {
    border-color: var(--border-active);
  }

  .editor-item.selected {
    border-color: var(--accent);
    background: var(--accent-bg);
  }

  .editor-name {
    font-weight: 500;
  }

  .editor-path {
    font-size: 10px;
    color: var(--text-tertiary);
  }

  .plugin-container {
    min-height: 300px;
  }

  .plugin-layout {
    display: flex;
    gap: 16px;
  }

  .plugin-sidebar {
    width: 180px;
    display: flex;
    flex-direction: column;
    gap: 4px;
    flex-shrink: 0;
  }

  .plugin-item {
    background: var(--bg-input);
    border: 1px solid var(--border-primary);
    border-radius: 4px;
    padding: 8px;
    cursor: pointer;
    color: var(--text-primary);
    font-family: inherit;
    text-align: left;
    transition: border-color 0.15s;
  }

  .plugin-item:hover {
    border-color: var(--border-active);
  }

  .plugin-item.selected {
    border-color: var(--accent);
    background: var(--accent-bg);
  }

  .plugin-item-header {
    display: flex;
    justify-content: space-between;
    align-items: center;
  }

  .plugin-name {
    font-size: 12px;
    font-weight: 500;
  }

  .plugin-version {
    font-size: 10px;
    color: var(--text-tertiary);
  }

  .toggle-label {
    cursor: pointer;
  }

  .plugin-detail {
    flex: 1;
    display: flex;
    flex-direction: column;
    gap: 12px;
  }

  .plugin-detail-header {
    display: flex;
    justify-content: space-between;
    align-items: flex-start;
  }

  .plugin-detail-name {
    margin: 0;
    font-size: 14px;
    color: var(--text-primary);
  }

  .plugin-desc {
    font-size: 12px;
    color: var(--text-secondary);
    margin: 0;
  }

  .plugin-capabilities {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .plugin-capabilities .group-label {
    font-size: 11px;
    color: var(--text-secondary);
    text-transform: uppercase;
    letter-spacing: 0.5px;
  }

  .cap-list {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
  }

  .cap-badge {
    font-size: 10px;
    padding: 2px 8px;
    border-radius: 3px;
    background: var(--bg-hover);
    color: var(--text-secondary);
  }

  .plugin-settings-section {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .plugin-settings-section .group-label {
    font-size: 11px;
    color: var(--text-secondary);
    text-transform: uppercase;
    letter-spacing: 0.5px;
  }

  .plugin-setting-row {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 4px 8px;
    background: var(--bg-input);
    border-radius: 4px;
  }

  .setting-key {
    font-size: 12px;
    font-weight: 500;
    color: var(--text-primary);
    min-width: 80px;
  }

  .setting-value {
    font-size: 12px;
    color: var(--text-secondary);
    flex: 1;
  }

  .icon-btn {
    background: none;
    border: none;
    color: var(--text-tertiary);
    cursor: pointer;
    padding: 2px 6px;
    border-radius: 3px;
    font-size: 12px;
  }

  .icon-btn:hover {
    background: var(--bg-hover);
    color: var(--error);
  }

  .add-setting-row {
    display: flex;
    gap: 4px;
    margin-top: 4px;
  }

  .add-setting-row input {
    background: var(--bg-input);
    border: 1px solid var(--border-primary);
    border-radius: 4px;
    padding: 4px 8px;
    color: var(--text-primary);
    font-size: 12px;
    flex: 1;
  }

  .add-setting-row input:focus {
    border-color: var(--border-active);
  }

  .danger-btn {
    background: transparent;
    border: 1px solid var(--error);
    color: var(--error);
    padding: 4px 12px;
    border-radius: 4px;
    cursor: pointer;
    font-size: 11px;
  }

  .danger-btn:hover {
    background: var(--error-bg);
  }

  .custom-palette-section {
    margin-top: 12px;
    padding: 12px;
    background: var(--bg-tertiary);
    border: 1px solid var(--border-primary);
    border-radius: 6px;
  }

  .palette-header {
    display: flex;
    justify-content: space-between;
    align-items: center;
    margin-bottom: 12px;
  }

  .palette-title {
    font-size: 12px;
    font-weight: 600;
    color: var(--text-primary);
  }

  .reset-palette-btn {
    background: transparent;
    border: 1px solid var(--border-primary);
    color: var(--text-secondary);
    padding: 2px 8px;
    border-radius: 4px;
    font-size: 11px;
    cursor: pointer;
  }

  .reset-palette-btn:hover {
    color: var(--text-primary);
    background: var(--bg-hover);
  }

  .palette-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(180px, 1fr));
    gap: 10px;
  }

  .color-picker-item {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .color-picker-item label {
    font-size: 11px;
    color: var(--text-secondary);
  }

  .color-input-wrap {
    display: flex;
    align-items: center;
    gap: 6px;
  }

  .color-input-wrap input[type='color'] {
    width: 28px;
    height: 28px;
    padding: 0;
    border: 1px solid var(--border-primary);
    border-radius: 4px;
    cursor: pointer;
    background: transparent;
  }

  .color-text-input {
    flex: 1;
    background: var(--bg-primary);
    border: 1px solid var(--border-primary);
    border-radius: 4px;
    padding: 3px 6px;
    color: var(--text-primary);
    font-family: 'JetBrains Mono', monospace;
    font-size: 11px;
  }

  .font-select-row {
    display: flex;
    gap: 8px;
    margin-bottom: 6px;
  }

  .font-select {
    width: 100%;
    background: var(--bg-input);
    border: 1px solid var(--border-primary);
    border-radius: 4px;
    padding: 6px 10px;
    color: var(--text-primary);
    font-size: 13px;
  }

  .custom-font-input {
    margin-top: 6px;
  }

  .font-preview {
    margin-top: 10px;
    padding: 10px 12px;
    background: var(--bg-primary);
    border: 1px solid var(--border-primary);
    border-radius: 4px;
    color: var(--text-primary);
    overflow-x: auto;
  }

  .font-preview-label {
    font-size: 10px;
    font-weight: 600;
    text-transform: uppercase;
    letter-spacing: 0.5px;
    color: var(--text-tertiary);
    margin-bottom: 6px;
    font-family: sans-serif;
  }

  .font-preview-text {
    line-height: 1.5;
    white-space: pre-wrap;
    word-break: break-all;
  }
</style>
