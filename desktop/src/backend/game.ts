import { invoke } from '@tauri-apps/api/core'
import type { QuestionSubject } from './practice'

export interface GamePet {
  line: string
  active: boolean
  level: number
  hunger: number
  cleanliness: number
  mood: number
  career: string | null
  weakenedSince: string | null
}

export interface GameCurrencies {
  essence: number
  vitality: number
}

export interface GameOverview {
  pets: GamePet[]
  currencies: GameCurrencies
}

export interface DungeonRun {
  id: number
  line: string
  stage: string
  status: 'active' | 'completed' | 'failed' | 'abandoned'
  currentLayer: number
  totalLayers: number
  lives: number
  layerKind: 'normal' | 'reward' | 'punish' | 'absolute'
  layerSetId: number | null
  rewardEssence: number
  rewardVitality: number
  absoluteHit: boolean
}

export interface DungeonState {
  run: DungeonRun | null
}

export const gameBackend = {
  overview: () => invoke<GameOverview>('get_game_overview'),
  activatePet: (line: string) => invoke<GameOverview>('activate_pet', { line }),
  levelUp: (line: string) => invoke<GameOverview>('level_up', { line }),
  careForPet: (line: string, action: 'feed' | 'clean' | 'comfort') =>
    invoke<GameOverview>('care_for_pet', { line, action }),
  dungeonState: () => invoke<DungeonState>('get_dungeon_state'),
  startDungeon: (line: QuestionSubject, stage: 'junior' | 'senior') =>
    invoke<DungeonState>('start_dungeon', { line, stage }),
  settleDungeonLayer: (runId: number) => invoke<DungeonState>('settle_dungeon_layer', { runId }),
  ensureDungeonLayer: (runId: number) => invoke<DungeonState>('ensure_dungeon_layer', { runId }),
  reviveDungeon: (runId: number) => invoke<DungeonState>('revive_dungeon', { runId }),
  abandonDungeon: (runId: number) => invoke<DungeonState>('abandon_dungeon', { runId }),
}
