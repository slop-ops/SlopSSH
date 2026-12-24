export interface Series {
  data: number[]
  color: string
  fill?: string
}

const PAD = { left: 40, right: 10, top: 10, bottom: 20 }

/** Draws line series sharing one scale on a canvas. */
export function drawGraph(
  canvas: HTMLCanvasElement,
  series: Series[],
  maxValue: number,
  label: (value: number) => string,
  secondsPerSample: number,
) {
  const rect = canvas.getBoundingClientRect()
  const length = series[0]?.data.length ?? 0
  const context = canvas.getContext('2d')
  if (!context || rect.width <= 0 || rect.height <= 0 || length < 2) return

  const ratio = window.devicePixelRatio || 1
  canvas.width = rect.width * ratio
  canvas.height = rect.height * ratio
  context.scale(ratio, ratio)
  context.clearRect(0, 0, rect.width, rect.height)

  const width = rect.width - PAD.left - PAD.right
  const height = rect.height - PAD.top - PAD.bottom
  context.strokeStyle = 'rgba(128,128,128,0.15)'
  context.lineWidth = 1
  context.font = '10px monospace'
  context.textAlign = 'right'
  context.fillStyle = 'rgba(128,128,128,0.5)'
  for (let step = 0; step <= 4; step++) {
    const y = PAD.top + (height / 4) * step
    context.beginPath()
    context.moveTo(PAD.left, y)
    context.lineTo(PAD.left + width, y)
    context.stroke()
    context.fillText(label(Math.round(maxValue - (maxValue / 4) * step)), PAD.left - 4, y + 3)
  }

  const spacing = width / (length - 1)
  for (const { data, color, fill } of series) {
    context.beginPath()
    data.forEach((value, index) => {
      const x = PAD.left + index * spacing
      const y = PAD.top + height - (value / maxValue) * height
      if (index === 0) context.moveTo(x, y)
      else context.lineTo(x, y)
    })
    context.strokeStyle = color
    context.lineWidth = 1.5
    context.stroke()
    if (fill) {
      context.lineTo(PAD.left + width, PAD.top + height)
      context.lineTo(PAD.left, PAD.top + height)
      context.closePath()
      context.fillStyle = fill
      context.fill()
    }
  }

  context.fillStyle = 'rgba(128,128,128,0.4)'
  context.font = '9px monospace'
  context.textAlign = 'center'
  for (const index of [0, Math.floor(length / 2), length - 1]) {
    const ago = Math.round((length - 1 - index) * secondsPerSample)
    context.fillText(ago === 0 ? 'now' : `-${ago}s`, PAD.left + index * spacing, rect.height - 4)
  }
}

/** The sample under a horizontal mouse position, or `null` outside the plot. */
export function sampleIndex(x: number, canvasWidth: number, length: number): number | null {
  const width = canvasWidth - PAD.left - PAD.right
  const index = Math.round(((x - PAD.left) / width) * (length - 1))
  return index >= 0 && index < length ? index : null
}
