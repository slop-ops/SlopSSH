import { describe, expect, it } from 'vitest'
import * as tree from '$lib/workspace/tree'
import type { Direction, Leaf, PaneNode, Side, Tab } from '$lib/workspace/tree'

function counter(prefix = 'n') {
  let n = 0
  return () => `${prefix}${n++}`
}

const ids = counter()
const local = (title: string): Leaf => tree.createLeaf({ kind: 'local', profileId: null, title }, ids)
const single = () => tree.createTab(local('a'), 'T', ids)
const titles = (tab: Tab) => tree.leaves(tab.root).map((leaf) => leaf.title)
const byTitle = (tab: Tab, title: string) => tree.leaves(tab.root).find((leaf) => leaf.title === title)!
const split = (tab: Tab, at: string, side: Side, title: string) =>
  tree.splitLeaf(tab, byTitle(tab, at).id, side, local(title), ids)
const focusedTitle = (tab: Tab) => tree.findLeaf(tab.root, tab.focusedLeafId)!.title

/** a | (b / c) */
const threePanes = () => split(split(single(), 'a', 'right', 'b'), 'b', 'bottom', 'c')
const SIZE = { width: 1000, height: 600 }

function checkInvariants(tabs: Tab[]) {
  const nodeIds = new Set<string>()
  const terminalIds = new Set<string>()
  const walk = (node: PaneNode) => {
    expect(nodeIds.has(node.id)).toBe(false)
    nodeIds.add(node.id)
    if (node.type === 'leaf') {
      expect(terminalIds.has(node.terminalId)).toBe(false)
      terminalIds.add(node.terminalId)
      return
    }
    expect(node.ratio).toBeGreaterThanOrEqual(tree.MIN_RATIO)
    expect(node.ratio).toBeLessThanOrEqual(tree.MAX_RATIO)
    walk(node.first)
    walk(node.second)
  }
  for (const tab of tabs) {
    walk(tab.root)
    expect(tree.findLeaf(tab.root, tab.focusedLeafId)).toBeDefined()
    if (tab.zoomedLeafId) expect(tree.findLeaf(tab.root, tab.zoomedLeafId)).toBeDefined()
    expect(tree.depth(tab.root)).toBeLessThanOrEqual(tree.MAX_DEPTH)
    expect(tree.leaves(tab.root).length).toBeLessThanOrEqual(tree.MAX_LEAVES)
  }
}

describe('split and close', () => {
  it('places the new pane on the requested side and focuses it', () => {
    expect(titles(split(single(), 'a', 'left', 'b'))).toEqual(['b', 'a'])
    const below = split(single(), 'a', 'bottom', 'b')
    expect(below.root).toMatchObject({ type: 'split', direction: 'column', ratio: 0.5 })
    expect(focusedTitle(below)).toBe('b')
  })

  it('collapses into the sibling and keeps the surviving leaf objects', () => {
    const tab = threePanes()
    const a = byTitle(tab, 'a')
    const next = tree.closeLeaf(tab, byTitle(tab, 'c').id)!
    expect(titles(next)).toEqual(['a', 'b'])
    expect(byTitle(next, 'a')).toBe(a)
    expect(focusedTitle(next)).toBe('b')
  })

  it('returns null for the last pane and ignores unknown ids', () => {
    const tab = single()
    expect(tree.closeLeaf(tab, tab.focusedLeafId)).toBeNull()
    expect(tree.closeLeaf(tab, 'missing')).toBe(tab)
    expect(tree.splitLeaf(tab, 'missing', 'right', local('x'), ids)).toBe(tab)
  })

  it('refuses to exceed the pane limit', () => {
    let tab = single()
    for (let i = 1; i < 40; i++) tab = tree.splitLeaf(tab, tab.focusedLeafId, 'right', local(`p${i}`), ids)
    expect(tree.leaves(tab.root)).toHaveLength(tree.MAX_LEAVES)
    checkInvariants([tab])
  })
})

describe('move', () => {
  it('relocates a leaf beside another without recreating it', () => {
    const tab = threePanes()
    const c = byTitle(tab, 'c')
    const next = tree.moveLeaf(tab, c.id, byTitle(tab, 'a').id, 'left', ids)
    expect(titles(next)).toEqual(['c', 'a', 'b'])
    expect(byTitle(next, 'c')).toBe(c)
    expect(tree.moveLeaf(tab, c.id, c.id, 'left', ids)).toBe(tab)
    expect(tree.moveLeaf(tab, c.id, 'missing', 'left', ids)).toBe(tab)
  })

  it('moves a leaf to another tab, emptying the source when it was alone', () => {
    const source = single()
    const target = tree.createTab(local('z'), 'Z', ids)
    const moved = tree.moveLeafToTab(source, target, source.focusedLeafId, 'right', ids)!
    expect(moved.source).toBeNull()
    expect(titles(moved.target)).toEqual(['z', 'a'])
    expect(tree.moveLeafToTab(target, target, target.focusedLeafId, 'right', ids)).toBeNull()
  })
})

describe('geometry', () => {
  it('moves focus to the pane that is visually adjacent', () => {
    let tab = threePanes()
    tab = tree.focusLeaf(tab, byTitle(tab, 'a').id)
    const go = (from: Tab, direction: Direction) => tree.focusDirection(from, direction, SIZE)
    expect(focusedTitle(go(tab, 'right'))).toBe('b')
    expect(focusedTitle(go(go(tab, 'right'), 'down'))).toBe('c')
    expect(focusedTitle(go(go(go(tab, 'right'), 'down'), 'left'))).toBe('a')
    expect(go(tab, 'left')).toBe(tab)
    expect(go(tab, 'up')).toBe(tab)
  })

  it('prefers the neighbour sharing the most edge', () => {
    let tab = threePanes()
    const inner = (tab.root as tree.Split).second as tree.Split
    tab = tree.setRatio(tab, inner.id, 0.25, SIZE)
    tab = tree.focusLeaf(tab, byTitle(tab, 'a').id)
    expect(focusedTitle(tree.focusDirection(tab, 'right', SIZE))).toBe('c')
  })

  it('resizes the nearest divider on the matching axis', () => {
    const tab = threePanes() // c focused
    const wider = tree.resizeFocused(tab, 'left', SIZE) as Tab
    expect((wider.root as tree.Split).ratio).toBeCloseTo(0.45, 2)
    const taller = tree.resizeFocused(tab, 'up', SIZE)
    expect(((taller.root as tree.Split).second as tree.Split).ratio).toBeCloseTo(0.45, 2)
    expect(tree.resizeFocused(single(), 'left', SIZE)).toMatchObject({ root: { type: 'leaf' } })
  })

  it('keeps panes at their minimum size', () => {
    const tab = threePanes()
    const root = tab.root as tree.Split
    for (const ratio of [0, 1]) {
      const rects = tree.computeLayout(tree.setRatio(tab, root.id, ratio, SIZE).root, { x: 0, y: 0, ...SIZE }).leaves
      for (const rect of rects.values()) expect(rect.width).toBeGreaterThanOrEqual(tree.MIN_PANE_WIDTH - 1)
    }
    expect(tree.setRatio(tab, root.id, Number.NaN, SIZE)).toBe(tab)
    expect(tree.setRatio(tab, 'missing', 0.3, SIZE)).toBe(tab)
  })

  it('never produces negative rectangles in a space that is too small', () => {
    const { leaves, dividers } = tree.computeLayout(threePanes().root, { x: 0, y: 0, width: 50, height: 30 })
    for (const rect of [...leaves.values(), ...dividers.map((d) => d.rect)]) {
      expect(rect.width).toBeGreaterThanOrEqual(0)
      expect(rect.height).toBeGreaterThanOrEqual(0)
    }
  })

  it('tiles the area exactly with leaves and dividers', () => {
    const { leaves, dividers } = tree.computeLayout(threePanes().root, { x: 0, y: 0, ...SIZE })
    const area = [...leaves.values(), ...dividers.map((d) => d.rect)].reduce((sum, r) => sum + r.width * r.height, 0)
    expect(area).toBe(SIZE.width * SIZE.height)
  })
})

describe('equalize and zoom', () => {
  it('gives three panes in a row a third each', () => {
    const tab = tree.equalize(split(split(single(), 'a', 'right', 'b'), 'b', 'right', 'c'))
    const widths = [...tree.computeLayout(tab.root, { x: 0, y: 0, width: 908, height: 500 }).leaves.values()]
    for (const rect of widths) expect(Math.abs(rect.width - 300)).toBeLessThanOrEqual(1)
  })

  it('toggles zoom, follows focus and clears when the pane goes away', () => {
    const tab = threePanes()
    const zoomed = tree.toggleZoom(tab)
    expect(zoomed.zoomedLeafId).toBe(tab.focusedLeafId)
    expect(tree.focusLeaf(zoomed, byTitle(tab, 'a').id).zoomedLeafId).toBe(byTitle(tab, 'a').id)
    expect(tree.toggleZoom(zoomed).zoomedLeafId).toBeNull()
    expect(tree.closeLeaf(zoomed, zoomed.focusedLeafId)!.zoomedLeafId).toBeNull()
    expect(tree.toggleZoom(single()).zoomedLeafId).toBeNull()
  })
})

describe('repair', () => {
  it('leaves a valid layout unchanged', () => {
    const tabs = [threePanes()]
    expect(tree.repairTabs(tabs, ids)).toEqual(tabs)
  })

  it('survives hostile input', () => {
    let deep: unknown = { type: 'leaf', id: 'x', terminalId: 'x', kind: 'local' }
    for (let i = 0; i < 100_000; i++) deep = { type: 'split', id: 's', first: deep, second: null }
    const cycle: Record<string, unknown> = { type: 'split', id: 'c' }
    cycle.first = cycle.second = cycle
    expect(tree.repairTabs([{ root: deep }, { root: cycle }, null, 3, { root: 'no' }], ids)).toEqual([])
    expect(tree.repairTabs('nonsense', ids)).toEqual([])
  })

  it('replaces duplicate ids, clamps ratios and fixes focus', () => {
    const leaf = { type: 'leaf', id: 'dup', terminalId: 'dup', kind: 'local', profileId: 'x', title: 'a\u0000b' }
    const [tab] = tree.repairTabs(
      [{ id: 'bad id', focusedLeafId: 'gone', zoomedLeafId: 'gone',
         root: { type: 'split', id: 'dup', direction: 'row', ratio: 40, first: leaf,
                 second: { ...leaf } } }],
      ids,
    )
    checkInvariants([tab])
    expect((tab.root as tree.Split).ratio).toBe(tree.MAX_RATIO)
    expect(tree.leaves(tab.root)[0]).toMatchObject({ profileId: null, title: 'ab' })
  })

  it('drops an SSH pane that has no saved profile', () => {
    const [tab] = tree.repairTabs(
      [{ root: { type: 'split', first: { type: 'leaf', kind: 'local' }, second: { type: 'leaf', kind: 'ssh' } } }],
      ids,
    )
    expect(tab.root.type).toBe('leaf')
  })
})

describe('random operation sequences', () => {
  // Small seeded generator so that a failure is reproducible.
  function random(seed: number) {
    return () => {
      seed = (seed * 1664525 + 1013904223) % 4294967296
      return seed / 4294967296
    }
  }
  const sides: Side[] = ['left', 'right', 'top', 'bottom']
  const directions: Direction[] = ['left', 'right', 'up', 'down']

  it.each([1, 2, 3, 4, 5, 6, 7, 8])('preserves invariants (seed %i)', (seed) => {
    const next = random(seed)
    const pick = <T>(items: T[]) => items[Math.floor(next() * items.length)]
    let tabs: Tab[] = [single(), single()]
    for (let step = 0; step < 600; step++) {
      const tab = pick(tabs)
      const leaf = pick(tree.leaves(tab.root))
      const other = pick(tree.leaves(tab.root))
      const put = (value: Tab | null) => {
        tabs = tabs.flatMap((t) => (t === tab ? (value ? [value] : []) : [t]))
      }
      switch (Math.floor(next() * 11)) {
        case 0:
        case 1: put(tree.splitLeaf(tab, leaf.id, pick(sides), local(`s${step}`), ids)); break
        case 2: put(tree.closeLeaf(tab, leaf.id)); break
        case 3: put(tree.moveLeaf(tab, leaf.id, other.id, pick(sides), ids)); break
        case 4: {
          const target = pick(tabs)
          const moved = tree.moveLeafToTab(tab, target, leaf.id, pick(sides), ids)
          if (moved) {
            tabs = tabs.flatMap((t) =>
              t === tab ? (moved.source ? [moved.source] : []) : [t === target ? moved.target : t])
          }
          break
        }
        case 5: put(tree.focusDirection(tab, pick(directions), SIZE)); break
        case 6: put(tree.resizeFocused(tab, pick(directions), SIZE)); break
        case 7: put(tree.equalize(tab)); break
        case 8: put(tree.toggleZoom(tab, leaf.id)); break
        case 9: {
          const divider = pick(tree.computeLayout(tab.root, { x: 0, y: 0, ...SIZE }).dividers)
          if (divider) put(tree.setRatio(tab, divider.splitId, next() * 2 - 0.5, SIZE))
          break
        }
        default: if (tabs.length < 4) tabs = [...tabs, single()]
      }
      if (tabs.length === 0) tabs = [single()]
      checkInvariants(tabs)
    }
  })
})
