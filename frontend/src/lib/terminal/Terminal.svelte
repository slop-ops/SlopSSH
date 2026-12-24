<script lang="ts">
  import { onMount } from 'svelte'
  import { t } from '$lib/utils/i18n'
  import TerminalView from './TerminalView.svelte'
  import { getTerminal } from './active'

  let {
    sessionId,
    channelId = crypto.randomUUID(),
    isActive = true,
    targetLabel,
    onSendSnippet,
    onDisconnect,
    onFocus,
  }: {
    sessionId: string
    channelId?: string
    isActive?: boolean
    targetLabel?: string
    onSendSnippet?: (handler: (cmd: string) => void) => void
    onDisconnect?: () => void
    onFocus?: () => void
  } = $props()

  onMount(() => onSendSnippet?.((cmd) => getTerminal(channelId)?.sendSnippet(cmd)))
</script>

<TerminalView
  kind="ssh"
  {sessionId}
  {channelId}
  {isActive}
  {onFocus}
  targetLabel={targetLabel ?? t('toolbar.terminal')}
  onExit={(exit) => {
    // A shell ending is not a lost session.
    if (exit.reason === 'transport_lost') onDisconnect?.()
  }}
/>
