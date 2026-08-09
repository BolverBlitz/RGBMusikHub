import type { GroupSpan, Strip } from './types'

const clamp = (value: number, minimum: number, maximum: number) =>
  Math.max(minimum, Math.min(maximum, Math.floor(value)))

export function physicalSpanStart(strip: Strip, span: GroupSpan): number {
  return strip.direction === 'forward'
    ? strip.start_index + span.start
    : strip.start_index + strip.length - span.start - span.length
}

export function withPhysicalSpanStart(
  strip: Strip,
  span: GroupSpan,
  requestedStart: number,
): GroupSpan {
  const length = clamp(span.length, 1, strip.length)
  const relative = clamp(requestedStart - strip.start_index, 0, strip.length - length)
  const start = strip.direction === 'forward'
    ? relative
    : strip.length - relative - length
  return { ...span, start, length }
}

export function withPhysicalSpanLength(
  strip: Strip,
  span: GroupSpan,
  requestedLength: number,
): GroupSpan {
  const physicalStart = physicalSpanStart(strip, span)
  const maximum = strip.start_index + strip.length - physicalStart
  const length = clamp(requestedLength, 1, maximum)
  return withPhysicalSpanStart(strip, { ...span, length }, physicalStart)
}
