/**
 * Pure, immutable split tree for workspace tabs. Every operation returns a new
 * value, or the very same object when there is nothing to do.
 */

export type LeafKind = 'local' | 'ssh'
/** `row` places children side by side, `column` stacks them. */
export type SplitDirection = 'row' | 'column'
export type Side = 'left' | 'right' | 'top' | 'bottom'
export type Direction = 'left' | 'right' | 'up' | 'down'

export interface Leaf {
  type: 'leaf'
  id: string
  /** Stable identity of the terminal. Not a channel id: those live in runtime state. */
  terminalId: string
  kind: LeafKind
  /** Saved session id, `null` for local shells. */
  profileId: string | null
  title: string
  cwd?: string
}

export interface Split {
  type: 'split'
  id: string
  direction: SplitDirection
  /** Share of the space given to `first`. */
  ratio: number
  first: PaneNode
  second: PaneNode
}

export type PaneNode = Leaf | Split

export interface Tab {
  id: string
  title: string
  root: PaneNode
  focusedLeafId: string
  zoomedLeafId: string | null
}

export type LeafSpec = Pick<Leaf, 'kind' | 'profileId' | 'title' | 'cwd'>
export type IdFactory = () => string

export interface Rect {
  x: number
  y: number
  width: number
  height: number
}

export interface Size {
  width: number
  height: number
}

export interface Divider {
  splitId: string
  direction: SplitDirection
  rect: Rect
  ratio: number
  /** Area covered by the whole split, for turning a pointer position into a ratio. */
  area: Rect
  minRatio: number
  maxRatio: number
}

// Limits shared with the Rust `tab_state::workspace` module.
export const MAX_DEPTH = 16
export const MAX_LEAVES = 16
export const MAX_TABS = 64
export const MIN_RATIO = 0.05
export const MAX_RATIO = 0.95

export const MIN_PANE_WIDTH = 160
export const MIN_PANE_HEIGHT = 80
export const DIVIDER_SIZE = 4
export const RESIZE_STEP = 0.05
/** Used for geometry when the real viewport has not been measured. */
export const NOMINAL_SIZE: Size = { width: 1280, height: 800 }

export const newId: IdFactory = () => crypto.randomUUID()

const clamp = (value: number, min: number, max: number) => Math.min(max, Math.max(min, value))

export function createLeaf(spec: LeafSpec, ids: IdFactory = newId): Leaf {
  const leaf: Leaf = {
    type: 'leaf',
    id: ids(),
    terminalId: ids(),
    kind: spec.kind,
    profileId: spec.kind === 'ssh' ? spec.profileId : null,
    title: spec.title,
  }
  if (spec.cwd) leaf.cwd = spec.cwd
  return leaf
}

export function createTab(leaf: Leaf, title = leaf.title, ids: IdFactory = newId): Tab {
  return { id: ids(), title, root: leaf, focusedLeafId: leaf.id, zoomedLeafId: null }
}

export function leaves(node: PaneNode): Leaf[] {
  return node.type === 'leaf' ? [node] : [...leaves(node.first), ...leaves(node.second)]
}

export function findLeaf(node: PaneNode, leafId: string): Leaf | undefined {
  return leaves(node).find((leaf) => leaf.id === leafId)
}

export function depth(node: PaneNode): number {
  return node.type === 'leaf' ? 0 : 1 + Math.max(depth(node.first), depth(node.second))
}

function mapNode(node: PaneNode, id: string, change: (found: PaneNode) => PaneNode): PaneNode {
  if (node.id === id) return change(node)
  if (node.type === 'leaf') return node
  const first = mapNode(node.first, id, change)
  const second = mapNode(node.second, id, change)
  return first === node.first && second === node.second ? node : { ...node, first, second }
}

/** Removes a leaf; its sibling takes the parent's place. `null` if nothing is left. */
function without(node: PaneNode, leafId: string): PaneNode | null {
  if (node.type === 'leaf') return node.id === leafId ? null : node
  const first = without(node.first, leafId)
  const second = without(node.second, leafId)
  if (!first) return second
  if (!second) return first
  return first === node.first && second === node.second ? node : { ...node, first, second }
}

/** The leaf next to the one being removed: the near edge of its sibling subtree. */
function siblingLeaf(node: PaneNode, leafId: string): Leaf | undefined {
  if (node.type === 'leaf') return undefined
  if (node.first.id === leafId) return leaves(node.second)[0]
  if (node.second.id === leafId) return leaves(node.first).at(-1)
  return siblingLeaf(node.first, leafId) ?? siblingLeaf(node.second, leafId)
}

function fits(root: PaneNode): boolean {
  return depth(root) <= MAX_DEPTH && leaves(root).length <= MAX_LEAVES
}

function insert(root: PaneNode, targetId: string, leaf: Leaf, side: Side, splitId: string): PaneNode {
  const direction: SplitDirection = side === 'left' || side === 'right' ? 'row' : 'column'
  const before = side === 'left' || side === 'top'
  return mapNode(root, targetId, (target) => ({
    type: 'split',
    id: splitId,
    direction,
    ratio: 0.5,
    first: before ? leaf : target,
    second: before ? target : leaf,
  }))
}

/**
 * Places `leaf` on one side of `targetLeafId` and focuses it. Refused when the
 * target is missing, the leaf is already present or a size limit would be hit.
 */
export function splitLeaf(
  tab: Tab,
  targetLeafId: string,
  side: Side,
  leaf: Leaf,
  ids: IdFactory = newId,
): Tab {
  const present = leaves(tab.root)
  if (!present.some((l) => l.id === targetLeafId)) return tab
  if (present.some((l) => l.id === leaf.id || l.terminalId === leaf.terminalId)) return tab
  const root = insert(tab.root, targetLeafId, leaf, side, ids())
  if (!fits(root)) return tab
  return { ...tab, root, focusedLeafId: leaf.id, zoomedLeafId: null }
}

/** Same layout and panes under new ids, so that the copy gets its own terminals. */
export function cloneTab(tab: Tab, ids: IdFactory = newId): Tab {
  let focusedLeafId = ''
  const copy = (node: PaneNode): PaneNode => {
    if (node.type === 'split') return { ...node, id: ids(), first: copy(node.first), second: copy(node.second) }
    const leaf = { ...node, id: ids(), terminalId: ids() }
    if (node.id === tab.focusedLeafId) focusedLeafId = leaf.id
    return leaf
  }
  const root = copy(tab.root)
  return { id: ids(), title: tab.title, root, focusedLeafId, zoomedLeafId: null }
}

/** Closes a leaf into its sibling. Returns `null` when it was the last one. */
export function closeLeaf(tab: Tab, leafId: string): Tab | null {
  if (!findLeaf(tab.root, leafId)) return tab
  const root = without(tab.root, leafId)
  if (!root) return null
  const focusedLeafId =
    tab.focusedLeafId === leafId
      ? (siblingLeaf(tab.root, leafId)?.id ?? leaves(root)[0].id)
      : tab.focusedLeafId
  const zoomedLeafId = tab.zoomedLeafId === leafId ? null : tab.zoomedLeafId
  return { ...tab, root, focusedLeafId, zoomedLeafId }
}

/** Moves a leaf next to another leaf of the same tab. The leaf object is kept. */
export function moveLeaf(
  tab: Tab,
  leafId: string,
  targetLeafId: string,
  side: Side,
  ids: IdFactory = newId,
): Tab {
  const leaf = findLeaf(tab.root, leafId)
  if (!leaf || leafId === targetLeafId || !findLeaf(tab.root, targetLeafId)) return tab
  const rest = without(tab.root, leafId)
  if (!rest) return tab
  const root = insert(rest, targetLeafId, leaf, side, ids())
  if (!fits(root)) return tab
  return { ...tab, root, focusedLeafId: leafId, zoomedLeafId: null }
}

/**
 * Moves a leaf to another tab, beside that tab's focused leaf. `source` is
 * `null` when the leaf was its last one. Returns `null` when the move is refused.
 */
export function moveLeafToTab(
  source: Tab,
  target: Tab,
  leafId: string,
  side: Side = 'right',
  ids: IdFactory = newId,
): { source: Tab | null; target: Tab } | null {
  const leaf = findLeaf(source.root, leafId)
  if (!leaf || source.id === target.id) return null
  const next = splitLeaf(target, target.focusedLeafId, side, leaf, ids)
  if (next === target) return null
  return { source: closeLeaf(source, leafId), target: next }
}

export function focusLeaf(tab: Tab, leafId: string): Tab {
  if (tab.focusedLeafId === leafId || !findLeaf(tab.root, leafId)) return tab
  // Focusing a hidden pane while zoomed moves the zoom with it.
  const zoomedLeafId = tab.zoomedLeafId ? leafId : null
  return { ...tab, focusedLeafId: leafId, zoomedLeafId }
}

export function toggleZoom(tab: Tab, leafId: string = tab.focusedLeafId): Tab {
  if (tab.zoomedLeafId === leafId) return { ...tab, zoomedLeafId: null }
  if (tab.root.type === 'leaf' || !findLeaf(tab.root, leafId)) return tab
  return { ...tab, focusedLeafId: leafId, zoomedLeafId: leafId }
}

/** Smallest pixel extent of a subtree along the axis of `direction`. */
export function minExtent(node: PaneNode, direction: SplitDirection): number {
  if (node.type === 'leaf') return direction === 'row' ? MIN_PANE_WIDTH : MIN_PANE_HEIGHT
  const first = minExtent(node.first, direction)
  const second = minExtent(node.second, direction)
  return node.direction === direction ? first + second + DIVIDER_SIZE : Math.max(first, second)
}

/** Ratios allowed for a split that has `extent` pixels along its axis. */
function ratioRange(split: Split, extent: number): [number, number] {
  const available = extent - DIVIDER_SIZE
  if (available <= 0) return [split.ratio, split.ratio]
  const min = Math.max(MIN_RATIO, minExtent(split.first, split.direction) / available)
  const max = Math.min(MAX_RATIO, 1 - minExtent(split.second, split.direction) / available)
  if (min <= max) return [min, max]
  // Too small for both minimums: leave the divider where it is.
  return [split.ratio, split.ratio]
}

/** Pixel rectangles for every leaf and divider, ignoring zoom. */
export function computeLayout(
  root: PaneNode,
  bounds: Rect,
): { leaves: Map<string, Rect>; dividers: Divider[] } {
  const rects = new Map<string, Rect>()
  const dividers: Divider[] = []
  const place = (node: PaneNode, area: Rect) => {
    if (node.type === 'leaf') {
      rects.set(node.id, area)
      return
    }
    const row = node.direction === 'row'
    const extent = row ? area.width : area.height
    const available = Math.max(0, extent - DIVIDER_SIZE)
    const minFirst = minExtent(node.first, node.direction)
    const minSecond = minExtent(node.second, node.direction)
    let size = available * node.ratio
    if (minFirst + minSecond <= available) size = clamp(size, minFirst, available - minSecond)
    size = Math.round(size)
    const gap = extent - available
    const rest = available - size
    const piece = (offset: number, length: number): Rect =>
      row
        ? { x: area.x + offset, y: area.y, width: length, height: area.height }
        : { x: area.x, y: area.y + offset, width: area.width, height: length }
    const [minRatio, maxRatio] = ratioRange(node, extent)
    dividers.push({
      splitId: node.id,
      direction: node.direction,
      rect: piece(size, gap),
      ratio: available > 0 ? size / available : node.ratio,
      area,
      minRatio,
      maxRatio,
    })
    place(node.first, piece(0, size))
    place(node.second, piece(size + gap, rest))
  }
  place(root, bounds)
  return { leaves: rects, dividers }
}

const fullRect = (size: Size): Rect => ({ x: 0, y: 0, width: size.width, height: size.height })

/** The closest pane in a direction, judged by the rectangles on screen. */
export function neighborLeaf(
  root: PaneNode,
  leafId: string,
  direction: Direction,
  size: Size = NOMINAL_SIZE,
): string | null {
  const rects = computeLayout(root, fullRect(size)).leaves
  const from = rects.get(leafId)
  if (!from) return null
  const horizontal = direction === 'left' || direction === 'right'
  const sign = direction === 'left' || direction === 'up' ? -1 : 1
  const along = (r: Rect) => (horizontal ? [r.x, r.x + r.width] : [r.y, r.y + r.height])
  const across = (r: Rect) => (horizontal ? [r.y, r.y + r.height] : [r.x, r.x + r.width])

  let best: { id: string; distance: number; overlap: number } | null = null
  for (const [id, rect] of rects) {
    if (id === leafId) continue
    const [fromStart, fromEnd] = along(from)
    const [start, end] = along(rect)
    const distance = sign > 0 ? start - fromEnd : fromStart - end
    const [a0, a1] = across(from)
    const [b0, b1] = across(rect)
    const overlap = Math.min(a1, b1) - Math.max(a0, b0)
    if (distance < 0 || overlap <= 0) continue
    if (!best || distance < best.distance || (distance === best.distance && overlap > best.overlap)) {
      best = { id, distance, overlap }
    }
  }
  return best?.id ?? null
}

export function focusDirection(tab: Tab, direction: Direction, size: Size = NOMINAL_SIZE): Tab {
  const next = neighborLeaf(tab.root, tab.focusedLeafId, direction, size)
  return next ? focusLeaf(tab, next) : tab
}

/** Sets a split's ratio, keeping every pane at its minimum size. */
export function setRatio(tab: Tab, splitId: string, ratio: number, size: Size = NOMINAL_SIZE): Tab {
  if (!Number.isFinite(ratio)) return tab
  const divider = computeLayout(tab.root, fullRect(size)).dividers.find((d) => d.splitId === splitId)
  if (!divider) return tab
  const next = clamp(ratio, divider.minRatio, divider.maxRatio)
  const root = mapNode(tab.root, splitId, (node) =>
    node.type === 'split' && node.ratio !== next ? { ...node, ratio: next } : node,
  )
  return root === tab.root ? tab : { ...tab, root }
}

/**
 * Moves the divider nearest to the focused pane on that axis one step in the
 * given direction.
 */
export function resizeFocused(tab: Tab, direction: Direction, size: Size = NOMINAL_SIZE): Tab {
  const axis: SplitDirection = direction === 'left' || direction === 'right' ? 'row' : 'column'
  const delta = direction === 'left' || direction === 'up' ? -RESIZE_STEP : RESIZE_STEP
  let found: Split | undefined
  const contains = (node: PaneNode): boolean => {
    if (node.type === 'leaf') return node.id === tab.focusedLeafId
    const inside = contains(node.first) || contains(node.second)
    // Unwinding from the leaf, so the first match is the nearest ancestor.
    if (inside && !found && node.direction === axis) found = node
    return inside
  }
  contains(tab.root)
  if (!found) return tab
  const divider = computeLayout(tab.root, fullRect(size)).dividers.find((d) => d.splitId === found!.id)
  return divider ? setRatio(tab, found.id, divider.ratio + delta, size) : tab
}

/** Gives panes that line up along one axis equal space. */
export function equalize(tab: Tab): Tab {
  const weight = (node: PaneNode, direction: SplitDirection): number =>
    node.type === 'split' && node.direction === direction
      ? weight(node.first, direction) + weight(node.second, direction)
      : 1
  const walk = (node: PaneNode): PaneNode => {
    if (node.type === 'leaf') return node
    const first = weight(node.first, node.direction)
    const ratio = clamp(first / (first + weight(node.second, node.direction)), MIN_RATIO, MAX_RATIO)
    return { ...node, ratio, first: walk(node.first), second: walk(node.second) }
  }
  return tab.root.type === 'leaf' ? tab : { ...tab, root: walk(tab.root) }
}

// ---------------------------------------------------------------------------
// Validation and repair of untrusted data
// ---------------------------------------------------------------------------

const ID_PATTERN = /^[A-Za-z0-9_-]{1,128}$/

const isObject = (value: unknown): value is Record<string, unknown> =>
  typeof value === 'object' && value !== null && !Array.isArray(value)

const cleanTitle = (value: unknown): string =>
  // eslint-disable-next-line no-control-regex
  typeof value === 'string' ? value.replace(/[\u0000-\u001f\u007f-\u009f]/g, '').slice(0, 256) : ''

/**
 * Builds a valid tab list from any input: invalid or repeated ids are replaced,
 * ratios clamped, and anything beyond the depth and size limits dropped.
 * Recursion never goes deeper than `MAX_DEPTH`.
 */
export function repairTabs(input: unknown, ids: IdFactory = newId): Tab[] {
  if (!Array.isArray(input)) return []
  const nodeIds = new Set<string>()
  const terminalIds = new Set<string>()
  const tabIds = new Set<string>()
  const unique = (value: unknown, seen: Set<string>): string => {
    let id = typeof value === 'string' && ID_PATTERN.test(value) && !seen.has(value) ? value : ids()
    while (seen.has(id)) id = ids()
    seen.add(id)
    return id
  }
  let leafCount = 0

  const repair = (node: unknown, level: number): PaneNode | null => {
    if (!isObject(node) || leafCount >= MAX_LEAVES) return null
    if (node.type === 'leaf') {
      const kind = node.kind === 'local' || node.kind === 'ssh' ? node.kind : null
      const profileId = typeof node.profileId === 'string' ? node.profileId : ''
      if (!kind || (kind === 'ssh' && !profileId)) return null
      leafCount += 1
      const leaf: Leaf = {
        type: 'leaf',
        id: unique(node.id, nodeIds),
        terminalId: unique(node.terminalId, terminalIds),
        kind,
        profileId: kind === 'ssh' ? profileId : null,
        title: cleanTitle(node.title),
      }
      if (typeof node.cwd === 'string' && node.cwd && !node.cwd.includes('\0')) leaf.cwd = node.cwd
      return leaf
    }
    if (node.type !== 'split' || level >= MAX_DEPTH) return null
    const first = repair(node.first, level + 1)
    const second = repair(node.second, level + 1)
    if (!first || !second) return first ?? second
    const ratio =
      typeof node.ratio === 'number' && Number.isFinite(node.ratio)
        ? clamp(node.ratio, MIN_RATIO, MAX_RATIO)
        : 0.5
    const direction = node.direction === 'column' ? 'column' : 'row'
    return { type: 'split', id: unique(node.id, nodeIds), direction, ratio, first, second }
  }

  const tabs: Tab[] = []
  for (const raw of input) {
    if (tabs.length >= MAX_TABS) break
    if (!isObject(raw)) continue
    leafCount = 0
    const root = repair(raw.root, 0)
    if (!root) continue
    const present = leaves(root).map((leaf) => leaf.id)
    const focused = raw.focusedLeafId
    const zoomed = raw.zoomedLeafId
    tabs.push({
      id: unique(raw.id, tabIds),
      title: cleanTitle(raw.title),
      root,
      focusedLeafId: typeof focused === 'string' && present.includes(focused) ? focused : present[0],
      zoomedLeafId: typeof zoomed === 'string' && present.includes(zoomed) ? zoomed : null,
    })
  }
  return tabs
}
