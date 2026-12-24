import { invoke } from '@tauri-apps/api/core'

/** Whether a secret is saved; its value never reaches the webview. */
export function credentialExists(sessionId: string, field: 'password' | 'proxy_password'): Promise<boolean> {
  return invoke('credential_exists', { sessionId, field })
}
