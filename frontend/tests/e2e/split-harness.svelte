<script lang="ts">
  import SplitView from '../../src/components/workspace/SplitView.svelte'
  import { createWorkspaceStore } from '../../src/lib/workspace/store.svelte'
  import Probe from './split-probe.svelte'

  const store = createWorkspaceStore({
    persistence: {
      load: async () => ({ state: { version: 2, tabs: [], activeTabId: null }, notice: null }),
      save: async () => {},
    },
  })
  void store.load()
  store.newTab({ kind: 'local', profileId: null, title: 'first' })
  ;(window as unknown as { workspace: typeof store }).workspace = store
</script>

<div style="width: 900px; height: 600px">
  <SplitView {store}>
    {#snippet content(pane)}
      <Probe leafId={pane.leaf.id} />
    {/snippet}
  </SplitView>
</div>
