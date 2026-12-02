export type UUID = string
export type ColorMode = 'rgb' | 'rgbw'
export interface ControllerOutput { index: number; name: string; start_index: number; length: number; pins: number[]; reversed: boolean; led_type: number }
export interface Controller { id: UUID; name: string; host: string; udp_port: number; led_count: number; color_mode: ColorMode; outputs: ControllerOutput[] }
export interface Point { x: number; y: number }
export interface Strip { id: UUID; name: string; controller_id: UUID; output_index: number | null; start_index: number; length: number; direction: 'forward' | 'reverse'; points: Point[] }
export interface GroupSpan { strip_id: UUID; start: number; length: number; reverse: boolean }
export interface LedGroup { id: UUID; name: string; spans: GroupSpan[] }
export interface Layout { id: UUID; name: string; strips: Strip[]; groups: LedGroup[] }
export interface GradientStop { position: number; color: [number, number, number] }
export interface CommonEffect { low_hz: number; high_hz: number; sensitivity: number; noise_gate: number; attack: number; release: number; brightness: number; white_mix: number; gradient: GradientStop[] }
export type NoteAnalyzer = 'adaptive_fft' | 'color_chord'
export type FlowTrigger = 'notes' | 'bass' | 'drums' | 'both' | 'beat'
export type PercussionTarget = 'bass' | 'drums' | 'both'
export type PercussionColorStyle = 'solid' | 'gradient'
export type BeatDivision = 'beat' | 'half_beat' | 'quarter_beat' | 'auto'
export type NoteColorMode = 'color_wheel' | 'custom' | 'white'
export interface NoteSection { start: number; end: number }
export type Effect =
  | { type: 'amplitude'; common: CommonEffect; origin: Origin; origin_position: number }
  | { type: 'spectrum'; common: CommonEffect; mapping: 'linear' | 'mirror' }
  | { type: 'color_chord'; common: CommonEffect; note_colors: number[][]; peak_threshold: number }
  | { type: 'note_segments'; common: CommonEffect; note_colors: number[][]; note_sections: NoteSection[]; color_mode: NoteColorMode; peak_threshold: number }
  | { type: 'violin_segments'; common: CommonEffect }
  | { type: 'violin_motion'; common: CommonEffect }
  | { type: 'percussion'; common: CommonEffect; target: PercussionTarget; color_style: PercussionColorStyle; solid_color: [number,number,number] }
  | { type: 'beat'; common: CommonEffect; division: BeatDivision; color_style: PercussionColorStyle; solid_color: [number,number,number]; pulse_decay: number }
  | { type: 'note_flow'; common: CommonEffect; origin: Origin; speed: number; trail: number; onset_threshold: number; analyzer: NoteAnalyzer; trigger: FlowTrigger; beat_division: BeatDivision; color_style: PercussionColorStyle; solid_color: [number,number,number]; note_colors: number[][] }
export type Origin = 'left' | 'right' | 'center' | 'full'
export interface GroupEffect { group_id: UUID; effect: Effect }
export interface Preset { id: UUID; layout_id: UUID; name: string; fps: 15 | 20 | 25 | 30; master_brightness: number; effects: GroupEffect[] }
export interface AudioSettings { follow_default: boolean; endpoint_id: string | null; input_gain: number }
export interface AppConfig { schema_version: number; controllers: Controller[]; layouts: Layout[]; presets: Preset[]; active_layout_id: UUID | null; active_preset_id: UUID | null; audio: AudioSettings; autostart: boolean }
export interface LiveFrame { controller_id: UUID; pixels: {r:number;g:number;b:number;w:number}[] }
export interface LiveMessage { running:boolean; level:number; onset_strength:number; bass_confidence:number; drum_confidence:number; bass_strength:number; drum_strength:number; bass_event_id:number; drum_event_id:number; beat_bpm:number; beat_confidence:number; beat_strength:number; beat_event_id:number; beat_tick:number; beat_auto_division:number; spectrum:number[]; chroma:number[]; notes:number[]; colorchord_chroma:number[]; colorchord_notes:number[]; violin_note:number|null; event_id:number; frames:LiveFrame[]; error:string|null }
export interface AudioEndpoint { id:string; name:string; is_default:boolean }

export const defaultCommon = (): CommonEffect => ({
  low_hz: 20, high_hz: 20000, sensitivity: 1, noise_gate: .01, attack: .65,
  release: .18, brightness: 1, white_mix: 0,
  gradient: [{position:0,color:[0,0,0]},{position:.35,color:[0,80,255]},{position:.7,color:[180,0,255]},{position:1,color:[255,40,0]}]
})
export const noteColors = [[255,55,55],[255,120,30],[255,190,20],[210,255,30],[90,255,40],[20,255,140],[10,235,255],[20,130,255],[90,70,255],[170,50,255],[235,40,220],[255,45,130]]
export const noteSections = Array.from({length:12},(_,index)=>({start:index/12,end:(index+1)/12}))
export const makeEffect = (type: Effect['type']): Effect => {
  if (type === 'amplitude') return {type, common:defaultCommon(), origin:'center', origin_position:.5}
  if (type === 'spectrum') return {type, common:defaultCommon(), mapping:'mirror'}
  if (type === 'color_chord') return {type, common:defaultCommon(), peak_threshold:.24, note_colors:noteColors.map(color=>[...color])}
  if (type === 'note_segments') return {type, common:defaultCommon(), peak_threshold:.24, note_colors:noteColors.map(color=>[...color]), note_sections:noteSections.map(section=>({...section})), color_mode:'color_wheel'}
  if (type === 'violin_segments' || type === 'violin_motion') return {
    type,
    common: {
      ...defaultCommon(),
      low_hz: 196,
      high_hz: 2093,
      noise_gate: .003,
      gradient: [
        {position:0,color:[0,175,255]},
        {position:.5,color:[157,90,255]},
        {position:1,color:[255,70,100]},
      ],
    },
  }
  if (type === 'percussion') return {type, common:defaultCommon(), target:'both', color_style:'solid', solid_color:[255,70,15]}
  if (type === 'beat') return {type, common:defaultCommon(), division:'auto', color_style:'solid', solid_color:[255,70,15], pulse_decay:.1}
  return {type, common:defaultCommon(), origin:'left', speed:.35, trail:.12, onset_threshold:.25, analyzer:'adaptive_fft', trigger:'notes', beat_division:'auto', color_style:'solid', solid_color:[255,70,15], note_colors:noteColors}
}
