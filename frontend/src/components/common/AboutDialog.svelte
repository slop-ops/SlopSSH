<script lang="ts">
  import { onMount } from 'svelte'
  import Modal from '../files/Modal.svelte'
  import * as api from '$lib/api/invoke'
  import { t } from '$lib/utils/i18n'

  let { onclose, checkNow = false }: { onclose: () => void; checkNow?: boolean } = $props()

  let version = $state('')
  let status = $state('')

  async function check() {
    status = t('about.checking')
    try {
      const result = await api.checkForUpdates()
      status = result?.has_update
        ? t('about.updateAvailable', { version: result.version ?? '' })
        : t('about.upToDate')
    } catch {
      status = t('about.updateFailed')
    }
  }

  onMount(() => {
    api.getAppVersion().then(
      (value) => (version = value ?? ''),
      () => {},
    )
    if (checkNow) void check()
  })
</script>

<Modal label={t('about.title')} {onclose}>
  <h3>{t('about.title')}</h3>
  <p>{t('about.version')}: {version}</p>
  <p>{t('about.description')}</p>
  <p role="status">{status}</p>
  <div class="actions">
    <button type="button" onclick={check}>{t('about.checkUpdates')}</button>
    <button type="button" data-autofocus onclick={onclose}>{t('common.close')}</button>
  </div>
</Modal>
