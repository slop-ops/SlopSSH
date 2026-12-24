import type { Side } from './tree'

/** The edge of `box` nearest to the pointer: where a dragged pane goes. */
export function dropSide(
  box: { left: number; top: number; width: number; height: number },
  x: number,
  y: number,
): Side {
  const horizontal = (x - box.left) / box.width - 0.5
  const vertical = (y - box.top) / box.height - 0.5
  if (Math.abs(horizontal) > Math.abs(vertical)) return horizontal < 0 ? 'left' : 'right'
  return vertical < 0 ? 'top' : 'bottom'
}
