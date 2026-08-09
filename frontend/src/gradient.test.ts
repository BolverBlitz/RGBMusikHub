import { describe, expect, it } from 'vitest'
import { insertGradientStop, normalizeGradient, sampleGradient } from './gradient'

describe('gradient editor helpers',()=>{
  it('adds fixed endpoints and sorts stops',()=>{
    expect(normalizeGradient([{position:.7,color:[7,8,9]},{position:.3,color:[1,2,3]}]).map(stop=>stop.position)).toEqual([0,.3,.7,1])
  })

  it('interpolates the color of a new fixed point',()=>{
    const stops=[{position:0,color:[255,0,0] as [number,number,number]},{position:1,color:[0,0,255] as [number,number,number]}]
    expect(sampleGradient(stops,.5)).toEqual([128,0,128])
    expect(insertGradientStop(stops,.5)[1]).toEqual({position:.5,color:[128,0,128]})
  })
})
