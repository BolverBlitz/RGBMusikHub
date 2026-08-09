import type { GradientStop } from './types'

export function normalizeGradient(stops: GradientStop[]): GradientStop[] {
  const ordered = structuredClone(stops)
    .map(stop => ({...stop, position:Math.max(0,Math.min(1,stop.position))}))
    .sort((a,b)=>a.position-b.position)
  if (!ordered.length) return [{position:0,color:[0,0,0]},{position:1,color:[255,255,255]}]
  if (ordered[0].position>0) ordered.unshift({position:0,color:[...ordered[0].color]})
  if (ordered.at(-1)!.position<1) ordered.push({position:1,color:[...ordered.at(-1)!.color]})
  return ordered
}

export function sampleGradient(stops: GradientStop[],position:number):[number,number,number] {
  const ordered=normalizeGradient(stops),clamped=Math.max(0,Math.min(1,position))
  const upper=ordered.findIndex(stop=>stop.position>=clamped)
  if(upper<=0)return[...ordered[0].color]
  const a=ordered[upper-1],b=ordered[upper],mix=(clamped-a.position)/Math.max(.0001,b.position-a.position)
  return a.color.map((value,index)=>Math.round(value+(b.color[index]-value)*mix)) as [number,number,number]
}

export function insertGradientStop(stops:GradientStop[],position:number):GradientStop[] {
  const clamped=Math.max(.01,Math.min(.99,position))
  return [...normalizeGradient(stops),{position:clamped,color:sampleGradient(stops,clamped)}].sort((a,b)=>a.position-b.position)
}
