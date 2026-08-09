import { describe, expect, it } from 'vitest'
import { physicalSpanStart, withPhysicalSpanLength, withPhysicalSpanStart } from './groupRange'
import type { GroupSpan, Strip } from './types'

const strip = (direction: Strip['direction']): Strip => ({
  id: 'strip', name: 'Fenster', controller_id: 'controller', output_index: 1,
  start_index: 300, length: 300, direction, points: [],
})
const span: GroupSpan = { strip_id: 'strip', start: 0, length: 300, reverse: false }

describe('physical group ranges', () => {
  it('accepts physical 300/300 for a forward strip', () => {
    const result = withPhysicalSpanStart(strip('forward'), span, 300)
    expect(result).toMatchObject({ start: 0, length: 300 })
    expect(physicalSpanStart(strip('forward'), result)).toBe(300)
  })

  it('accepts physical 300/300 for a reversed strip', () => {
    const result = withPhysicalSpanStart(strip('reverse'), span, 300)
    expect(result).toMatchObject({ start: 0, length: 300 })
    expect(physicalSpanStart(strip('reverse'), result)).toBe(300)
  })

  it('clamps a range to the selected strip', () => {
    const moved = withPhysicalSpanStart(strip('forward'), { ...span, length: 100 }, 550)
    expect(physicalSpanStart(strip('forward'), moved)).toBe(500)
    expect(withPhysicalSpanLength(strip('forward'), moved, 400).length).toBe(100)
  })
})
