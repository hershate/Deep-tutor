import { lazy, Suspense } from 'react'
import type { GamePet } from '../backend/game'
import { assetManifest } from './assetManifest'
import { qingquePetFor } from './qingqueAssets'
import { yinhuPetFor } from './yinhuAssets'
import { modelCoverFor } from './modelCovers'
const GLBModel = lazy(() => import('../components/GLBModel'))

export type PetMood = 'happy' | 'neutral' | 'sad' | 'weakened'
export type PetAction = 'feed' | 'clean' | 'comfort' | 'levelUp' | 'promote'

export interface PetStageProps {
  line: string
  level: number
  career: string | null
  appearance: Record<string, string>
  mood: PetMood
  action?: PetAction
  size: 'sm' | 'lg'
  interactiveModel?: boolean
}

export function derivePetMood(pet: GamePet): PetMood {
  if (pet.weakenedSince) return 'weakened'
  const stats = [pet.hunger, pet.cleanliness, pet.mood]
  if (stats.some(value => value <= 20)) return 'sad'
  if (stats.every(value => value >= 60)) return 'happy'
  return 'neutral'
}

export const petLineNames: Record<string, string> = {
  chinese: '语文', math: '数学', english: '英语', physics: '物理', chemistry: '化学',
  biology: '生物', politics: '政治', history: '历史', geography: '地理',
}

function PetDrawing({ line }: { line: string }) {
  const common = <><circle className="pet-aura" cx="60" cy="60" r="48" /><path className="pet-ground" d="M25 103 Q60 94 95 103" /></>
  const face = <><circle className="pet-eye" cx="49" cy="59" r="2.4" /><circle className="pet-eye" cx="71" cy="59" r="2.4" /><path className="pet-mouth" d="M55 69 Q60 73 65 69" /></>
  if (line === 'math') return <>{common}<path className="pet-body" d="M32 43 39 25 51 38 Q60 34 69 38 L82 25 88 45 83 76 Q76 94 60 94 42 94 36 76Z" /><path className="pet-detail" d="M52 47 60 39 68 47 60 55Z M82 76 Q104 68 94 91 86 103 72 94" />{face}<path className="pet-accent" d="M25 34h10M30 29v10M91 21l5 5m0-5-5 5" /></>
  if (line === 'english') return <>{common}<path className="pet-body" d="M37 44 Q43 28 61 32 82 35 85 59 88 82 69 93 48 96 35 78 27 61 37 44Z" /><path className="pet-detail" d="M39 57Q20 61 31 82 41 78 47 66M78 47l14-9-4 16" /><path className="pet-beak" d="M53 64 66 64 59 72Z" /><circle className="pet-eye" cx="48" cy="55" r="2.4" /><circle className="pet-eye" cx="72" cy="55" r="2.4" /><path className="pet-accent" d="M22 27h13M28.5 20.5v13M91 76v15m-6-7h12" /></>
  if (line === 'physics') return <>{common}<path className="pet-body" d="M32 45 38 26 52 39 Q60 36 68 39 L83 26 88 47 84 75 75 91 52 96 37 82Z" /><path className="pet-detail" d="M78 77Q100 81 88 98M37 52l13 8M70 48l12 8" />{face}<path className="pet-accent" d="M61 15 53 31h9l-6 13 17-19h-9l7-10Z" /></>
  if (line === 'chemistry') return <>{common}<path className="pet-body" d="M57 50Q37 24 27 39 17 55 39 69 22 85 40 91 53 94 60 78 67 94 80 91 98 85 81 69 103 55 93 39 83 24 63 50Z" /><path className="pet-detail" d="M60 49v29M39 45l14 13M81 45 67 58M42 82l11-8M78 82 67 74" /><path className="pet-accent" d="M54 20 60 12 66 20 60 28Z" />{face}</>
  if (line === 'biology') return <>{common}<path className="pet-body" d="M35 48Q41 31 60 34 81 34 86 56 91 80 73 92 51 102 34 82 25 65 35 48Z" /><path className="pet-detail" d="M42 79Q60 69 78 79M45 88Q60 81 75 88M79 37Q87 20 97 22 96 36 79 37Z" />{face}<path className="pet-accent" d="M23 31Q37 28 38 42 25 43 23 31Z" /></>
  if (line === 'politics') return <>{common}<path className="pet-body" d="M39 45Q45 32 60 34 77 34 82 48L86 75Q78 94 60 94 42 94 34 75Z" /><path className="pet-detail" d="M45 40 35 25 28 22M38 32 28 33M75 40 85 25 92 22M82 32 92 33M35 48 25 43M85 48 95 43" />{face}<path className="pet-accent" d="M60 14v14M48 18h24M49 18 43 27h12ZM71 18 65 27h12Z" /></>
  if (line === 'history') return <>{common}<path className="pet-body" d="M29 60Q31 32 60 31 89 32 91 60L85 86Q60 102 35 86Z" /><path className="pet-detail" d="M60 32v62M31 58h58M39 43Q60 53 81 43M39 78Q60 68 81 78M45 58a15 15 0 0 0 30 0" />{face}<path className="pet-accent" d="M60 47v12l8 5" /></>
  if (line === 'geography') return <>{common}<path className="pet-body" d="M52 50Q39 29 24 36 12 46 33 64 19 75 37 85 51 91 60 76 69 91 83 85 101 75 87 64 108 46 96 36 81 29 68 50Z" /><path className="pet-detail" d="M60 49v27M30 48l20 13M90 48 70 61M29 76l20-6M91 76 71 70" />{face}<path className="pet-accent" d="M25 22 36 32 45 22 56 35 68 19 82 34" /></>
  return <>{common}<path className="pet-body" d="M36 43Q42 27 60 33 79 28 86 46L82 77Q74 94 58 94 40 91 34 73Z" /><path className="pet-detail" d="M36 47 26 36 26 55 35 60M82 44l13-7-4 17M45 82Q37 101 24 91 29 79 42 73" />{face}<path className="pet-beak" d="M55 64 70 63 61 72Z" /><path className="pet-accent" d="M28 22h12M34 16v12M88 25l6 6m0-6-6 6" /></>
}

export function PetStage(props: PetStageProps) {
  const name = petLineNames[props.line] ?? props.line
  const fallback = <span className={`pet-stage pet-stage-${props.size} pet-line-${props.line} pet-mood-${props.mood} ${props.action ? `pet-action-${props.action}` : ''}`} role="img" aria-label={`${name}伙伴，等级 ${props.level}，${props.mood}`} title={props.action ? `${name} · ${props.action}` : name}>
    <svg viewBox="0 0 120 120" aria-hidden="true"><PetDrawing line={props.line} /></svg>
    {props.career && <span className="pet-career-mark">职</span>}
  </span>
  try {
    const manifestKey = `${props.line}:${props.career ?? 'pre'}`
    const asset = assetManifest.pets[manifestKey] ?? assetManifest.pets[props.line]
    if (asset) return <img className={`pet-stage pet-stage-${props.size} pet-asset`} src={asset} alt={`${name}伙伴`} />
    const model = qingquePetFor(props.line, props.level, props.career) ?? yinhuPetFor(props.line, props.level, props.career)
    const cover = model ? modelCoverFor(model.resource_id) : null
    const staticStage = cover ? <img className={`pet-stage pet-stage-${props.size} pet-line-${props.line} pet-mood-${props.mood}`} src={cover} alt={`${model?.display_name ?? name}静态封面`} draggable={false} /> : fallback
    if (props.interactiveModel && model) return <Suspense fallback={staticStage}><GLBModel title={model.display_name} resourceId={model.resource_id} heightM={model.height_m} lods={model.lods} compact className={`pet-stage pet-stage-${props.size} pet-line-${props.line} pet-glb pet-mood-${props.mood}`} fallback={staticStage} /></Suspense>
    return staticStage
  } catch (error) {
    console.error('PetStage 渲染失败（不影响业务）', error)
    return fallback
  }
}

export type AudioCue =
  | 'reward_essence' | 'reward_vitality' | 'care_feed' | 'care_clean' | 'care_comfort'
  | 'level_up' | 'skill_unlock' | 'promote_reveal' | 'dungeon_start'
  | 'answer_correct' | 'answer_wrong' | 'layer_settle' | 'drop_rare'
  | 'dungeon_fail' | 'dungeon_clear' | 'gacha_reveal_low' | 'gacha_reveal_high' | 'gacha_five'

export type MusicScene = 'home' | 'nursery' | 'dungeon' | 'gacha'

let muted = false
let currentMusic: MusicScene | null = null

export const audioBus = {
  play(cue: AudioCue) {
    try {
      const asset = assetManifest.audio[cue]
      if (!asset || muted) return
      console.debug('audioBus.play（资产未接入，静默）', cue)
    } catch (error) {
      console.error('audioBus.play 失败（不影响业务）', error)
    }
  },
  music(scene: MusicScene | null) {
    try {
      if (scene === currentMusic) return
      currentMusic = scene
      const asset = scene ? assetManifest.music[scene] : undefined
      if (!asset || muted) return
      console.debug('audioBus.music（资产未接入，静默）', scene)
    } catch (error) {
      console.error('audioBus.music 失败（不影响业务）', error)
    }
  },
  setMuted(value: boolean) { muted = value },
  isMuted() { return muted },
}
