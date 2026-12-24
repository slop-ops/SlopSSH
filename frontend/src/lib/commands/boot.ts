// Applies the persisted settings the terminals and key handling need at startup.

import * as api from '$lib/api/invoke'
import { filePrefs } from '$lib/files/prefs.svelte'
import { getTerminalSettings, setTerminalSettings } from '$lib/stores/theme.svelte'
import { applyOverrides } from '$lib/utils/shortcuts'
import type { Settings } from '$lib/types'
import { commandUi } from './ui.svelte'

export function applyInputSettings(settings: Partial<Settings>) {
  filePrefs.showHidden = settings.show_hidden_files ?? filePrefs.showHidden
  applyOverrides(settings.keyboard_shortcuts)
  commandUi.bindingsChanged()
  const current = getTerminalSettings()
  setTerminalSettings({
    font_family: settings.font_family ?? current.font_family,
    font_size: settings.font_size ?? current.font_size,
    terminal_scrollback: settings.terminal_scrollback ?? current.terminal_scrollback,
    terminal_copy_on_select: settings.terminal_copy_on_select ?? current.terminal_copy_on_select,
    terminal_paste_warning: settings.terminal_paste_warning ?? true,
  })
}

export async function loadInputSettings() {
  try {
    applyInputSettings(await api.getSettings())
  } catch {
    // The defaults stay in effect.
  }
}
