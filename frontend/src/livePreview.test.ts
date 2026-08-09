import { describe, expect, it } from 'vitest'
import { stripPixelIndices } from './livePreview'
import type { Strip } from './types'

const strip = (direction: Strip['direction']): Strip => ({
  id: 'strip',
  name: 'Test',
  controller_id: 'controller',
  output_index: 0,
  start_index: 10,
  length: 5,
  direction,
  points: [],
})

describe('stripPixelIndices', () => {
  it('uses the configured forward order', () => {
    expect(stripPixelIndices(strip('forward'))).toEqual([10, 11, 12, 13, 14])
  })

  it('uses the configured reverse order', () => {
    expect(stripPixelIndices(strip('reverse'))).toEqual([14, 13, 12, 11, 10])
  })

  it('keeps both endpoints when downsampling long strips', () => {
    expect(stripPixelIndices({ ...strip('forward'), length: 300 }, 3)).toEqual([10, 160, 309])
  })
})
