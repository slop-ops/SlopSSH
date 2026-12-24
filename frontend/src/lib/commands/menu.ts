// Native menu items. Each maps to a command; copy, paste and select all go to a
// focused text field first.

import { dispatch } from './registry'

export const MENU_COMMANDS: Record<string, string> = {
  new_session: 'app.newSession',
  import_sessions: 'app.import',
  close_tab: 'tab.close',
  quit: 'app.quit',
  copy: 'terminal.copy',
  paste: 'terminal.paste',
  select_all: 'terminal.selectAll',
  settings: 'app.settings',
  toggle_sidebar: 'view.toggleSidebar',
  local_terminal: 'tab.newLocal',
  zoom_in: 'terminal.zoomIn',
  zoom_out: 'terminal.zoomOut',
  zoom_reset: 'terminal.zoomReset',
  fullscreen: 'app.fullscreen',
  file_browser: 'view.files',
  process_viewer: 'view.tools',
  log_viewer: 'view.tools',
  disk_analyzer: 'view.tools',
  search: 'view.tools',
  port_forwarding: 'view.tools',
  port_viewer: 'view.tools',
  key_manager: 'view.tools',
  about: 'app.about',
  check_updates: 'app.checkUpdates',
}

export interface FieldActions {
  /** The focused text field, if any. */
  field(): Element | null
  modalOpen(): boolean
  edit(action: 'copy' | 'paste' | 'select_all', field: Element): void
}

export function handleMenuEvent(item: string, actions: FieldActions) {
  if (item === 'copy' || item === 'paste' || item === 'select_all') {
    const field = actions.field()
    if (field) return actions.edit(item, field)
  }
  // A dialog owns input until it closes.
  if (actions.modalOpen() && item !== 'quit') return
  const id = MENU_COMMANDS[item]
  if (id) dispatch(id, 'menu')
}
