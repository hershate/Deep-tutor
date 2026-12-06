// S7（计划 §9.3/§9.1）：表现层接口——本轮只落类型、推导与空实现，不改任何
// 行为；资产与 Rive/howler 的实际接入属 Phase 7（§9.1 原则 3）。所有表现
// 调用都包在容错里：抛错只记 console，绝不拖累业务逻辑（§9.1 原则 4）。
import { createElement } from 'react'
import type { GamePet } from '../backend/game'
import { assetManifest } from './assetManifest'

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
}

/** 心情推导（V1 占位口径，数值可在资产接入时调整）：虚弱优先；任一状态
 * ≤ 20 记 sad；全部 ≥ 60 记 happy；其余 neutral。 */
export function derivePetMood(pet: GamePet): PetMood {
  if (pet.weakenedSince) return 'weakened'
  const stats = [pet.hunger, pet.cleanliness, pet.mood]
  if (stats.some(value => value <= 20)) return 'sad'
  if (stats.every(value => value >= 60)) return 'happy'
  return 'neutral'
}

const moodColor: Record<PetMood, string> = {
  happy: '#2e7d32',
  neutral: '#6b7280',
  sad: '#b45309',
  weakened: '#b91c1c',
}

const petLineNames: Record<string, string> = {
  chinese: '语文', math: '数学', english: '英语', physics: '物理', chemistry: '化学',
  biology: '生物', politics: '政治', history: '历史', geography: '地理',
}

/** 伙伴形象占位（V1 缺省占位：领域名首字 + 状态色）。资产接入后本组件换成
 * Rive/图片渲染，入参契约不变；动作（V2/V3）在占位阶段只做标记，不播动画。 */
export function PetStage(props: PetStageProps) {
  try {
    const manifestKey = `${props.line}:${props.career ?? 'pre'}`
    const asset = assetManifest.pets[manifestKey] ?? assetManifest.pets[props.line]
    if (asset) {
      // 资产到位后的渲染路径（本地打包资源，CSP 的 img-src 'self' 已允许）
      return createElement('img', {
        src: asset,
        alt: petLineNames[props.line] ?? props.line,
        width: props.size === 'lg' ? 96 : 48,
        height: props.size === 'lg' ? 96 : 48,
      })
    }
    const name = petLineNames[props.line] ?? props.line
    return createElement(
      'span',
      {
        role: 'img',
        'aria-label': `${name}伙伴（${props.mood}）`,
        title: props.action ? `${name} · 动作：${props.action}` : name,
        style: {
          display: 'inline-flex',
          alignItems: 'center',
          justifyContent: 'center',
          width: props.size === 'lg' ? 96 : 48,
          height: props.size === 'lg' ? 96 : 48,
          borderRadius: '50%',
          border: `2px solid ${moodColor[props.mood]}`,
          color: moodColor[props.mood],
          fontWeight: 700,
          fontSize: props.size === 'lg' ? 32 : 18,
        },
      },
      name.slice(0, 1),
    )
  } catch (error) {
    console.error('PetStage 占位渲染失败（不影响业务）', error)
    return null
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

/** 音效通道空实现（A1–A18 的统一入口）：资产与 howler 属 Phase 7；
 * 现在「播放」即查一次登记表（未登记则静默），调用方无需判空。 */
export const audioBus = {
  play(cue: AudioCue) {
    try {
      const asset = assetManifest.audio[cue]
      if (!asset || muted) return
      // Phase 7：经 howler 播放；当前登记表恒空，实际走到这里即静默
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
  /** 静音偏好：S2 接入个人资料持久化（§9.5 的保存通道待核对字段名） */
  setMuted(value: boolean) {
    muted = value
  },
  isMuted() {
    return muted
  },
}
