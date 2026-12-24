<script lang="ts">
  import { trapFocus } from '../common/focusTrap'
  import NewSessionDialog from '../session/NewSessionDialog.svelte'
  import ImportDialog from '../session/ImportDialog.svelte'
  import PasswordDialog from '../session/PasswordDialog.svelte'
  import type { createPasswordPrompt } from '$lib/workspace/password.svelte'
  import type { Profiles } from '$lib/workspace/profiles.svelte'
  import type { Workspace } from '$lib/workspace/workspace.svelte'

  /** Hosts the session dialogs and gives each a focus trap. */
  let {
    workspace,
    profiles,
    password,
    newSession = $bindable(),
    showImport = $bindable(),
  }: {
    workspace: Workspace
    profiles: Profiles
    password: ReturnType<typeof createPasswordPrompt>
    newSession: { folderId: string | null } | null
    showImport: boolean
  } = $props()
</script>

{#if newSession}
  <div use:trapFocus>
    <NewSessionDialog
      initialFolderId={newSession.folderId}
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

{#if password.request}
  {#key password.request}
    <div use:trapFocus>
      <PasswordDialog
        sessionName={workspace.nameOf(password.request.id)}
        onsubmit={(secret, save) => password.request?.answer({ password: secret, save })}
        oncancel={() => password.request?.answer(null)}
      />
    </div>
  {/key}
{/if}

<style>
  div {
    display: contents;
  }
</style>
