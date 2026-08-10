import { describe, expect, it } from 'vitest'
import { makeEffect, noteColors } from './types'

describe('effect defaults', () => {
  it('creates a centered amplitude effect with a complete gradient', () => {
    const effect = makeEffect('amplitude')
    expect(effect.type).toBe('amplitude')
    expect(effect.common.gradient[0].position).toBe(0)
    expect(effect.common.gradient.at(-1)?.position).toBe(1)
    if (effect.type === 'amplitude') {
      expect(effect.origin).toBe('center')
      expect(effect.origin_position).toBe(.5)
    }
  })

  it('provides all twelve chromatic note colors', () => {
    const effect = makeEffect('note_flow')
    expect(noteColors).toHaveLength(12)
    if (effect.type === 'note_flow') {
      expect(effect.note_colors).toHaveLength(12)
      expect(effect.onset_threshold).toBeGreaterThan(0)
      expect(effect.analyzer).toBe('adaptive_fft')
      expect(effect.trigger).toBe('notes')
      expect(effect.beat_division).toBe('auto')
    }
  })

  it('creates a ColorChord mode with a chromatic palette', () => {
    const effect = makeEffect('color_chord')
    expect(effect.type).toBe('color_chord')
    if (effect.type === 'color_chord') {
      expect(effect.note_colors).toHaveLength(12)
      expect(effect.peak_threshold).toBeCloseTo(.24)
    }
  })

  it('creates independent fixed note segments', () => {
    const effect = makeEffect('note_segments')
    expect(effect.type).toBe('note_segments')
    if (effect.type === 'note_segments') {
      expect(effect.note_colors).toHaveLength(12)
      expect(effect.note_sections).toHaveLength(12)
      expect(effect.note_sections[0]).toEqual({start:0,end:1/12})
      expect(effect.note_sections[11]).toEqual({start:11/12,end:1})
      expect(effect.color_mode).toBe('color_wheel')
      expect(effect.peak_threshold).toBeCloseTo(.24)
    }
  })

  it('creates a full-strip percussion effect with automatic balanced defaults', () => {
    const effect = makeEffect('percussion')
    expect(effect.type).toBe('percussion')
    if (effect.type === 'percussion') {
      expect(effect.target).toBe('both')
      expect(effect.color_style).toBe('solid')
      expect(effect.solid_color).toEqual([255, 70, 15])
    }
  })

  it('creates a live beat-synced full-strip effect', () => {
    const effect = makeEffect('beat')
    expect(effect.type).toBe('beat')
    if (effect.type === 'beat') {
      expect(effect.division).toBe('auto')
      expect(effect.color_style).toBe('solid')
      expect(effect.pulse_decay).toBeCloseTo(.1)
    }
  })

})
