<script lang="ts">
  import { onDestroy, onMount } from 'svelte'

  // Stands in for a terminal: records its lifetime and holds DOM-only state.
  let { leafId }: { leafId: string } = $props()
  const log = ((window as unknown as { paneLog?: string[] }).paneLog ??= [])

  onMount(() => { log.push(`mount ${leafId}`) })
  onDestroy(() => { log.push(`unmount ${leafId}`) })
</script>

<textarea aria-label="scrollback {leafId}"></textarea>
