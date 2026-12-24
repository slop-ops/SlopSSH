import { describe, it, expect } from 'vitest'
import { getNextTerminalTitle } from '$lib/utils/tabs'

describe('getNextTerminalTitle', () => {
  it('returns Terminal 1 when tabs list is empty', () => {
    expect(getNextTerminalTitle([])).toBe('Terminal 1')
  })

  it('increments sequentially from existing tabs', () => {
    expect(getNextTerminalTitle([{ title: 'Terminal 1' }])).toBe('Terminal 2')
    expect(getNextTerminalTitle([{ title: 'Terminal 1' }, { title: 'Terminal 2' }])).toBe('Terminal 3')
  })

  it('handles gaps and unordered tabs by finding maximum', () => {
    expect(getNextTerminalTitle([{ title: 'Terminal 3' }, { title: 'Terminal 1' }])).toBe('Terminal 4')
  })

  it('ignores unrelated tab titles', () => {
    expect(getNextTerminalTitle([{ title: 'Custom Tab' }, { title: 'Local' }])).toBe('Terminal 1')
  })

  it('supports custom prefixes like Local Terminal', () => {
    expect(getNextTerminalTitle([], 'Local Terminal')).toBe('Local Terminal 1')
    expect(getNextTerminalTitle([{ title: 'Local Terminal 1' }], 'Local Terminal')).toBe('Local Terminal 2')
  })
})
