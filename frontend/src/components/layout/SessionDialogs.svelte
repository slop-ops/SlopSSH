<script lang="ts">
  import { trapFocus } from '../common/focusTrap'
  import NewSessionDialog from '../session/NewSessionDialog.svelte'
  import ImportDialog from '../session/ImportDialog.svelte'
  import type { Profiles } from '$lib/workspace/profiles.svelte'
  import type { SessionInfo } from '$lib/types'

  /** Hosts the session dialogs and gives each a focus trap. */
  let {
    profiles,
    newSession = $bindable(),
    showImport = $bindable(),
  }: {
    profiles: Profiles
    /** Open for a new session, or to edit `session`. */
    newSession: { folderId: string | null; session?: SessionInfo } | null
    showImport: boolean
  } = $props()
</script>

{#if newSession}
  <div use:trapFocus>
    <NewSessionDialog
      initialFolderId={newSession.folderId}
      session={newSession.session}
      onclose={() => {
        newSession = null
        void profiles.load()
      }}
    />
  </div>
{/if}

{#if showImport}
  <div use:trapFocus>
    <ImportDialog
      onClose={() => {
        showImport = false
        void profiles.load()
      }}
    />
  </div>
{/if}

<style>
  div {
    display: contents;
  }
</style>
