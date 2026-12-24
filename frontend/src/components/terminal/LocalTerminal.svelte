<script lang="ts">
  import TerminalView from '$lib/terminal/TerminalView.svelte'
  import { t } from '$lib/utils/i18n'

  let {
    channelId = crypto.randomUUID(),
    isActive = true,
    targetLabel,
    onFocus,
  }: {
    channelId?: string
    isActive?: boolean
    targetLabel?: string
    onFocus?: () => void
  } = $props()
</script>

<TerminalView
  kind="local"
  {channelId}
  {isActive}
  {onFocus}
  targetLabel={targetLabel ?? t('keys.terminal.localShell')}
/>
