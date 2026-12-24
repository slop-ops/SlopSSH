<script lang="ts">
  import AppShell from './components/layout/AppShell.svelte'
  import HostKeyDialog from './components/session/HostKeyDialog.svelte'
  import AuthDialog from './components/session/AuthDialog.svelte'
  import ConnectionAttempts from './components/session/ConnectionAttempts.svelte'
  import CommandPalette from '$lib/commands/CommandPalette.svelte'
  import PasteDialog from '$lib/terminal/PasteDialog.svelte'
</script>

<AppShell />
<HostKeyDialog />
<AuthDialog />
<ConnectionAttempts />
<CommandPalette />
<PasteDialog />
