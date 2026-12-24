<script lang="ts">
  import { onMount } from 'svelte'
  import { credentialStatus, migrateLegacyCredentials } from '$lib/api/invoke'

  let storage = $state<Awaited<ReturnType<typeof credentialStatus>>>()
  let message = $state('')
  let error = $state('')
  let migrating = $state(false)
  let removeSource = $state(false)

  async function refresh() {
    try {
      storage = await credentialStatus()
    } catch (reason) {
      error = String(reason)
    }
  }

  onMount(() => { void refresh() })

  async function migrate() {
    migrating = true
    error = ''
    message = ''
    try {
      const count = await migrateLegacyCredentials(removeSource)
      message = `Verified ${count} credential entries in the system keyring.`
      await refresh()
    } catch (reason) {
      error = String(reason)
    } finally {
      migrating = false
    }
  }
</script>

<section aria-label="Credential storage">
  {#if storage}
    <p>Credential storage · {storage.mode === 'keyring' ? 'System keyring' : 'This app session'}</p>
    {#if storage.legacy_file}
      <p>Copy credentials from an older SlopSSH profile into the system keyring.</p>
      <label>
        <input type="checkbox" bind:checked={removeSource} />
        Remove the legacy file after every entry is verified
      </label>
      <button onclick={migrate} disabled={migrating}>Migrate legacy credentials</button>
    {/if}
  {/if}
  {#if message}<p role="status">{message}</p>{/if}
  {#if error}<p role="alert">{error}</p>{/if}
</section>
