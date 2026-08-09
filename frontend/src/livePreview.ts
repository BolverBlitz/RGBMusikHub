import type { Strip } from './types'

export function stripPixelIndices(strip: Strip, maximum = 120): number[] {
  const length = Math.max(0, Math.floor(strip.length))
  const count = Math.min(length, Math.max(1, Math.floor(maximum)))
  if (count === 0) return []
  return Array.from({ length: count }, (_, index) => {
    const local = count === 1 ? 0 : Math.round(index * (length - 1) / (count - 1))
    return strip.direction === 'forward'
      ? strip.start_index + local
      : strip.start_index + length - 1 - local
  })
}
