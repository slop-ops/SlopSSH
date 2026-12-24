<script lang="ts">
  import { t } from '$lib/utils/i18n'

  /** A secret that may already be saved. It is never shown: blank keeps it. */
  let {
    label,
    removeLabel,
    saved,
    value = $bindable(),
    remove = $bindable(),
  }: {
    label: string
    removeLabel: string
    saved: boolean
    value: string
    remove: boolean
  } = $props()
</script>

<label>
  <span>{label}</span>
  <input
    type="password"
    bind:value
    disabled={remove}
    autocomplete="new-password"
    placeholder={saved ? t('sessionForm.keepSaved') : t('sessionForm.askedIfBlank')}
  />
</label>
{#if saved}
  <label class="check">
    <input type="checkbox" bind:checked={remove} onchange={() => (value = '')} />
    <span>{removeLabel}</span>
  </label>
{/if}
