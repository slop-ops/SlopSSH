<script lang="ts">
  import { tick } from 'svelte'
  import type { LogLine } from '$lib/api/tools'
  import { t } from '$lib/utils/i18n'

  let {
    lines,
    selected = null,
    follow = false,
  }: {
    lines: LogLine[]
    /** Byte offset of the line to highlight and scroll to. */
    selected?: number | null
    follow?: boolean
  } = $props()

  let container: HTMLElement | undefined = $state()

  $effect(() => {
    const target = selected
    const tail = follow
    if (!lines.length) return
    tick().then(() => {
      if (!container) return
      if (tail) container.scrollTop = container.scrollHeight
      else if (target !== null) {
        container.querySelector(`[data-offset="${target}"]`)?.scrollIntoView({ block: 'center' })
      }
    })
  })
</script>

<!-- svelte-ignore a11y_no_noninteractive_tabindex -->
<div class="log-content" bind:this={container} tabindex="0" role="log" aria-live="off" aria-label={t('remoteTools.logContent')}>
  {#each lines as line (line.offset)}
    <div class="log-line" class:selected={line.offset === selected} data-offset={line.offset}>
      <span class="offset" title={t('remoteTools.byteOffset')}>{line.offset}</span>
      <span class="text">{#if line.continued}<em>{t('remoteTools.lineContinued')} </em>{/if}{line.text}{#if line.truncated}<em> {t('remoteTools.lineTruncated')}</em>{/if}</span>
    </div>
  {/each}
</div>

<style>
  .log-content {
    flex: 1;
    min-width: 0;
    overflow: auto;
    font-family: 'JetBrains Mono', monospace;
    font-size: 12px;
    background: var(--bg-primary);
  }

  .log-line {
    display: flex;
    gap: 12px;
    padding: 1px 12px;
    line-height: 1.5;
    content-visibility: auto;
    contain-intrinsic-size: auto 18px;
  }

  .log-line:hover {
    background: var(--bg-hover);
  }

  .log-line.selected {
    background: var(--accent-bg);
  }

  .offset {
    color: var(--text-tertiary);
    user-select: none;
    min-width: 72px;
    text-align: right;
    flex-shrink: 0;
    font-size: 11px;
  }

  .text {
    color: var(--text-primary);
    white-space: pre-wrap;
    word-break: break-all;
  }

  em {
    color: var(--text-tertiary);
  }
</style>
