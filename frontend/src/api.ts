import type { AppConfig, AudioEndpoint, ControllerOutput, LiveMessage } from './types'

export interface InspectedController { name:string; host:string; udp_port:number; led_count:number; color_mode:'rgb'|'rgbw'; outputs:ControllerOutput[] }

async function request<T>(url:string, init?:RequestInit):Promise<T> {
  const response = await fetch(url, {headers:{'Content-Type':'application/json'}, ...init})
  if (!response.ok) { const body = await response.json().catch(()=>({error:response.statusText})); throw new Error(body.error ?? response.statusText) }
  if (response.status === 204) return undefined as T
  return response.json()
}
export const api = {
  config: () => request<AppConfig>('/api/v1/config'),
  save: (config:AppConfig) => request<AppConfig>('/api/v1/config',{method:'PUT',body:JSON.stringify(config)}),
  endpoints: () => request<AudioEndpoint[]>('/api/v1/audio/endpoints'),
  inspect: (host:string) => request<InspectedController>('/api/v1/controllers/inspect',{method:'POST',body:JSON.stringify({host})}),
  health: (host:string) => request<void>('/api/v1/controllers/health',{method:'POST',body:JSON.stringify({host})}),
  discover: () => request<InspectedController[]>('/api/v1/controllers/discover',{method:'POST'}),
  start: () => request<void>('/api/v1/runtime/start',{method:'POST'}),
  stop: () => request<void>('/api/v1/runtime/stop',{method:'POST'}),
  status: () => request<{running:boolean}>('/api/v1/runtime/status'),
  live: (onMessage:(value:LiveMessage)=>void) => {
    const scheme = location.protocol === 'https:' ? 'wss' : 'ws'
    const ws = new WebSocket(`${scheme}://${location.host}/api/v1/live`)
    ws.onmessage = event => onMessage(JSON.parse(event.data))
    return ws
  }
}
