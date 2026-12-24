import { showToast } from '$lib/stores/toast.svelte'
import { t } from '$lib/utils/i18n'

/** Null, with a notice, when the webview refuses access. */
export async function readClipboard(): Promise<string | null> {
  try {
    return await navigator.clipboard.readText()
  } catch {
    showToast(t('keys.clipboard.readDenied'), 'error')
    return null
  }
}

export async function writeClipboard(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text)
    return true
  } catch {
    showToast(t('keys.clipboard.writeDenied'), 'error')
    return false
  }
}
