<script lang="ts">
  import Icon from '../common/Icon.svelte'
  import { onDestroy, untrack } from 'svelte'
  import { toolCancel, toolSnapshot } from '$lib/api/tools'
  import { t } from '$lib/utils/i18n'
  import { errorText } from '$lib/tools/errors'
  import { drawGraph, sampleIndex } from '$lib/tools/graph'
  import { formatBytes, loadRates, parseLoadSample, percent, type LoadSample } from '$lib/tools/load'
  import { createRequestScope } from '$lib/tools/requests'
  import PanelStatus from './shared/PanelStatus.svelte'

  const INTERVAL_MS = 2000
  const HISTORY = 60

  let { sessionId, isVisible = true }: { sessionId: string; isVisible?: boolean } = $props()

  let cpuHistory = $state<number[]>([])
  let memHistory = $state<number[]>([])
  let swapHistory = $state<number[]>([])
  let netRxHistory = $state<number[]>([])
  let netTxHistory = $state<number[]>([])
  let diskReadHistory = $state<number[]>([])
  let diskWriteHistory = $state<number[]>([])

  let cpu = $state(0)
  let mem = $state(0)
  let swap = $state(0)
  let memTotal = $state('')
  let memUsed = $state('')
  let netRx = $state(0)
  let netTx = $state(0)
  let diskRead = $state(0)
  let diskWrite = $state(0)

  let error = $state('')
  let running = $state(false)
  let sampledAt = $state<number | null>(null)
  let previous: { sample: LoadSample; at: number } | null = null

  let tooltipX = $state(0)
  let tooltipY = $state(0)
  let tooltipValue = $state('')
  let tooltipVisible = $state(false)
  let tooltipMetric = $state('')

  let cpuCanvas: HTMLCanvasElement | undefined = $state()
  let memCanvas: HTMLCanvasElement | undefined = $state()
  let netCanvas: HTMLCanvasElement | undefined = $state()
  let diskCanvas: HTMLCanvasElement | undefined = $state()

  const scope = untrack(() => createRequestScope(sessionId, toolCancel))
  onDestroy(scope.dispose)

  async function sample() {
    if (scope.pending() > 0) return
    try {
      const result = await scope.run((requestId) => toolSnapshot(sessionId, requestId, 'load'))
      if (!result) return
      record(parseLoadSample(result.stdout))
      error = ''
    } catch (e) {
      // Stop rather than repeat a failing command every two seconds.
      error = errorText(e)
      running = false
    }
  }

  // Polls only while monitoring is on and the panel is visible.
  $effect(() => {
    if (!running || !isVisible) return
    untrack(sample)
    const timer = setInterval(sample, INTERVAL_MS)
    return () => {
      clearInterval(timer)
      scope.cancelAll()
    }
  })

  function record(next: LoadSample) {
    const at = Date.now()
    sampledAt = at
    mem = percent(next.memUsed, next.memTotal)
    memTotal = formatBytes(next.memTotal * 1024)
    memUsed = formatBytes(next.memUsed * 1024)
    swap = percent(next.swapUsed, next.swapTotal)
    if (previous) {
      const rates = loadRates(previous.sample, next, (at - previous.at) / 1000)
      cpu = rates.cpu
      netRx = rates.netRx
      netTx = rates.netTx
      diskRead = rates.diskRead
      diskWrite = rates.diskWrite
      cpuHistory = [...cpuHistory, cpu].slice(-HISTORY)
      memHistory = [...memHistory, mem].slice(-HISTORY)
      swapHistory = [...swapHistory, swap].slice(-HISTORY)
      netRxHistory = [...netRxHistory, netRx].slice(-HISTORY)
      netTxHistory = [...netTxHistory, netTx].slice(-HISTORY)
      diskReadHistory = [...diskReadHistory, diskRead].slice(-HISTORY)
      diskWriteHistory = [...diskWriteHistory, diskWrite].slice(-HISTORY)
    }
    previous = { sample: next, at }
  }

  const formatRate = (bytesPerSecond: number) => `${formatBytes(bytesPerSecond)}/s`
  const formatPercent = (value: number) => `${value}%`

  function getStats(data: number[]): { min: number; max: number; avg: number } {
    if (data.length === 0) return { min: 0, max: 0, avg: 0 }
    const min = Math.min(...data)
    const max = Math.max(...data)
    const avg = Math.round(data.reduce((s, v) => s + v, 0) / data.length)
    return { min, max, avg }
  }

  // Redraws whenever a history or a canvas changes.
  $effect(() => {
    const seconds = INTERVAL_MS / 1000
    if (cpuCanvas) {
      drawGraph(cpuCanvas, [{ data: cpuHistory, color: '#61afef', fill: 'rgba(97,175,239,0.1)' }], 100, formatPercent, seconds)
    }
    if (memCanvas) {
      drawGraph(memCanvas, [{ data: memHistory, color: '#98c379', fill: 'rgba(152,195,121,0.1)' }], 100, formatPercent, seconds)
    }
    if (netCanvas) {
      drawGraph(
        netCanvas,
        [
          { data: netRxHistory, color: '#61afef', fill: 'rgba(97,175,239,0.1)' },
          { data: netTxHistory, color: '#e5c07b' },
        ],
        Math.max(...netRxHistory, ...netTxHistory, 1024),
        formatRate,
        seconds,
      )
    }
    if (diskCanvas) {
      drawGraph(
        diskCanvas,
        [
          { data: diskReadHistory, color: '#98c379', fill: 'rgba(152,195,121,0.1)' },
          { data: diskWriteHistory, color: '#e06c75' },
        ],
        Math.max(...diskReadHistory, ...diskWriteHistory, 1024),
        formatRate,
        seconds,
      )
    }
  })

  function handleGraphHover(
    e: MouseEvent,
    data: number[],
    maxVal: number,
    metric: string,
    isRate: boolean,
  ) {
    const rect = (e.currentTarget as HTMLCanvasElement).getBoundingClientRect()
    const index = sampleIndex(e.clientX - rect.left, rect.width, data.length)
    if (index === null) {
      tooltipVisible = false
      return
    }
    tooltipX = e.clientX - rect.left
    tooltipY = e.clientY - rect.top - 30
    tooltipValue = isRate ? formatRate(data[index]) : formatPercent(data[index])
    tooltipVisible = true
    tooltipMetric = metric
  }

  function hideTooltip() {
    tooltipVisible = false
  }

  function start() {
    error = ''
    previous = null
    running = true
  }

  function stop() {
    running = false
    scope.cancelAll()
  }

  function resetHistory() {
    cpuHistory = []
    memHistory = []
    swapHistory = []
    netRxHistory = []
    netTxHistory = []
    diskReadHistory = []
    diskWriteHistory = []
    previous = null
  }
</script>

<div class="system-load" role="region" aria-label="System load monitoring">
  <div class="toolbar">
    {#if running}
      <button class="action-btn active" onclick={stop}>{t('tools.stop')}</button>
    {:else}
      <button class="action-btn primary" onclick={start}>{t('tools.startMonitoring')}</button>
    {/if}
    <button class="action-btn" onclick={resetHistory}>{t('tools.reset')}</button>
  </div>

  {#if error}
    <div class="error" role="alert">{error}</div>
  {/if}

  <PanelStatus {sampledAt} failed={!!error} {isVisible} staleAfterMs={10_000} />

  <div class="gauges">
    <div class="gauge">
      <div class="gauge-header">
        <span class="gauge-label">{t('tools.cpu')}</span>
        <span class="gauge-value">{cpu}%</span>
      </div>
      <div class="gauge-bar-container">
        <div class="gauge-bar cpu" style:width="{cpu}%"></div>
      </div>
      {#if cpuHistory.length > 1}
        <div class="graph-container">
          <canvas
            bind:this={cpuCanvas}
            class="graph-canvas"
            onmousemove={(e) => handleGraphHover(e, cpuHistory, 100, 'CPU', false)}
            onmouseleave={hideTooltip}
          ></canvas>
          {#if tooltipVisible && tooltipMetric === 'CPU'}
            <div class="tooltip" style:left="{tooltipX}px" style:top="{tooltipY}px">
              {tooltipValue}
            </div>
          {/if}
        </div>
      {/if}
      {#if cpuHistory.length > 0}
        {@const s = getStats(cpuHistory)}
        <div class="stats">
          <span>min: {s.min}%</span>
          <span>avg: {s.avg}%</span>
          <span>max: {s.max}%</span>
        </div>
      {/if}
    </div>

    <div class="gauge">
      <div class="gauge-header">
        <span class="gauge-label">{t('tools.memory')}</span>
        <span class="gauge-value">{mem}% ({memUsed} / {memTotal})</span>
      </div>
      <div class="gauge-bar-container">
        <div class="gauge-bar mem" style:width="{mem}%"></div>
      </div>
      {#if memHistory.length > 1}
        <div class="graph-container">
          <canvas
            bind:this={memCanvas}
            class="graph-canvas"
            onmousemove={(e) => handleGraphHover(e, memHistory, 100, 'Memory', false)}
            onmouseleave={hideTooltip}
          ></canvas>
          {#if tooltipVisible && tooltipMetric === 'Memory'}
            <div class="tooltip" style:left="{tooltipX}px" style:top="{tooltipY}px">
              {tooltipValue}
            </div>
          {/if}
        </div>
      {/if}
      {#if memHistory.length > 0}
        {@const s = getStats(memHistory)}
        <div class="stats">
          <span>min: {s.min}%</span>
          <span>avg: {s.avg}%</span>
          <span>max: {s.max}%</span>
        </div>
      {/if}
    </div>

    <div class="gauge">
      <div class="gauge-header">
        <span class="gauge-label">{t('tools.swap')}</span>
        <span class="gauge-value">{swap}%</span>
      </div>
      <div class="gauge-bar-container">
        <div class="gauge-bar swap" style:width="{swap}%"></div>
      </div>
    </div>

    <div class="gauge">
      <div class="gauge-header">
        <span class="gauge-label">{t('tools.networkIO')}</span>
        <span class="gauge-value">
          <span class="net-rx"><Icon name="arrow-down" size={12} /> {formatRate(netRx)}</span>
          <span class="net-tx"><Icon name="arrow-up" size={12} /> {formatRate(netTx)}</span>
        </span>
      </div>
      {#if netRxHistory.length > 1}
        <div class="graph-container">
          <canvas
            bind:this={netCanvas}
            class="graph-canvas"
            onmousemove={(e) => handleGraphHover(e, netRxHistory, Math.max(...netRxHistory, ...netTxHistory, 1024), 'Net RX', true)}
            onmouseleave={hideTooltip}
          ></canvas>
          {#if tooltipVisible && tooltipMetric === 'Net RX'}
            <div class="tooltip" style:left="{tooltipX}px" style:top="{tooltipY}px">
              {tooltipValue}
            </div>
          {/if}
        </div>
      {/if}
      {#if netRxHistory.length > 0}
        {@const s = getStats(netRxHistory)}
        <div class="stats">
          <span>min: {formatRate(s.min)}</span>
          <span>avg: {formatRate(s.avg)}</span>
          <span>max: {formatRate(s.max)}</span>
        </div>
      {/if}
    </div>

    <div class="gauge">
      <div class="gauge-header">
        <span class="gauge-label">{t('tools.diskIO')}</span>
        <span class="gauge-value">
          <span class="disk-read">R: {formatRate(diskRead)}</span>
          <span class="disk-write">W: {formatRate(diskWrite)}</span>
        </span>
      </div>
      {#if diskReadHistory.length > 1}
        <div class="graph-container">
          <canvas
            bind:this={diskCanvas}
            class="graph-canvas"
            onmousemove={(e) => handleGraphHover(e, diskReadHistory, Math.max(...diskReadHistory, ...diskWriteHistory, 1024), 'Disk Read', true)}
            onmouseleave={hideTooltip}
          ></canvas>
          {#if tooltipVisible && tooltipMetric === 'Disk Read'}
            <div class="tooltip" style:left="{tooltipX}px" style:top="{tooltipY}px">
              {tooltipValue}
            </div>
          {/if}
        </div>
      {/if}
      {#if diskReadHistory.length > 0}
        {@const s = getStats(diskReadHistory)}
        <div class="stats">
          <span>min: {formatRate(s.min)}</span>
          <span>avg: {formatRate(s.avg)}</span>
          <span>max: {formatRate(s.max)}</span>
        </div>
      {/if}
    </div>
  </div>

  {#if !running && cpuHistory.length === 0}
    <div class="empty">{t('tools.clickStart')}</div>
  {/if}
</div>

<style>
  .system-load {
    display: flex;
    flex-direction: column;
    height: 100%;
    background: var(--bg-tertiary);
    overflow-y: auto;
  }

  .toolbar {
    display: flex;
    gap: 8px;
    padding: 8px 12px;
    border-bottom: 1px solid var(--border-primary);
  }

  .action-btn {
    background: transparent;
    border: 1px solid var(--border-primary);
    color: var(--text-secondary);
    padding: 5px 12px;
    border-radius: 4px;
    cursor: pointer;
    font-size: 12px;
  }

  .action-btn:hover {
    background: var(--bg-hover);
    color: var(--text-primary);
  }

  .action-btn.primary {
    background: var(--accent-bg);
    border-color: var(--border-active);
    color: var(--accent);
  }

  .action-btn.primary:hover {
    background: var(--accent-bg);
  }

  .action-btn.active {
    background: var(--error-bg);
    border-color: var(--error);
    color: var(--error);
  }

  .error {
    background: var(--error-bg);
    color: var(--error);
    padding: 6px 12px;
    font-size: 12px;
  }

  .gauges {
    padding: 12px;
    display: flex;
    flex-direction: column;
    gap: 16px;
  }

  .gauge {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .gauge-header {
    display: flex;
    justify-content: space-between;
    align-items: center;
  }

  .gauge-label {
    font-size: 11px;
    color: var(--text-secondary);
    text-transform: uppercase;
    letter-spacing: 0.5px;
    font-weight: 600;
  }

  .gauge-value {
    font-size: 12px;
    color: var(--text-primary);
    font-family: 'JetBrains Mono', monospace;
    display: flex;
    gap: 12px;
  }

  .net-rx {
    color: #61afef;
  }

  .net-tx {
    color: #e5c07b;
  }

  .disk-read {
    color: #98c379;
  }

  .disk-write {
    color: #e06c75;
  }

  .gauge-bar-container {
    height: 6px;
    background: var(--bg-hover);
    border-radius: 3px;
    overflow: hidden;
  }

  .gauge-bar {
    height: 100%;
    border-radius: 3px;
    transition: width 0.5s ease;
  }

  .gauge-bar.cpu {
    background: linear-gradient(90deg, var(--info), var(--accent));
  }

  .gauge-bar.mem {
    background: linear-gradient(90deg, var(--success), var(--success));
  }

  .gauge-bar.swap {
    background: linear-gradient(90deg, var(--warning), var(--warning));
  }

  .graph-container {
    position: relative;
    width: 100%;
    height: 80px;
    margin-top: 4px;
  }

  .graph-canvas {
    width: 100%;
    height: 100%;
    background: var(--bg-secondary);
    border-radius: 4px;
    cursor: crosshair;
  }

  .tooltip {
    position: absolute;
    background: var(--bg-primary);
    border: 1px solid var(--border-primary);
    border-radius: 4px;
    padding: 2px 6px;
    font-size: 11px;
    font-family: 'JetBrains Mono', monospace;
    color: var(--text-primary);
    pointer-events: none;
    transform: translateX(-50%);
    white-space: nowrap;
    z-index: 10;
  }

  .stats {
    display: flex;
    justify-content: space-between;
    font-size: 10px;
    color: var(--text-tertiary);
    font-family: 'JetBrains Mono', monospace;
    padding: 0 4px;
  }

  .empty {
    text-align: center;
    color: var(--text-tertiary);
    padding: 24px;
    font-size: 13px;
    flex: 1;
    display: flex;
    align-items: center;
    justify-content: center;
  }
</style>
