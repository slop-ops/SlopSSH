import { invoke } from '@tauri-apps/api/core'

/** Replies to `quit-requested`; `prompting` brings the window forward. */
export const quitAnswer = (prompting: boolean): Promise<void> => invoke('quit_answer', { prompting })

/** Closes connections and exits. */
export const quitConfirm = (): Promise<void> => invoke('quit_confirm')
