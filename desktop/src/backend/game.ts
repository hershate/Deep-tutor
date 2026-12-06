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

export interface InventoryItem {
  id: number
  itemId: string
  name: string
  stars: number
  carried: boolean
  acquiredVia: string
  /** 同名聚合后的件数（S1/G-11） */
  count: number
  createdAt: string
}

export interface GachaHistoryEntry {
  id: number
  pool: string
  seed: string
  itemId: string
  name: string
  stars: number
  isUp: boolean
  createdAt: string
}

export interface ShopEntry {
  itemId: string
  name: string
  stars: number
  cost: number
}

export interface ShopView {
  balanceVitality: number
  entries: ShopEntry[]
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
  gachaPull: (pool: 'standard' | 'banner', pulls: 1 | 10) =>
    invoke<GachaHistoryEntry[]>('gacha_pull', { pool, pulls }),
  listGachaHistory: () => invoke<GachaHistoryEntry[]>('list_gacha_history'),
  listInventory: () => invoke<InventoryItem[]>('list_inventory'),
  getShop: () => invoke<ShopView>('get_shop'),
  buyEquipment: (itemId: string) => invoke<InventoryItem[]>('buy_equipment', { itemId }),
  toggleCarryItem: (inventoryId: number) => invoke<InventoryItem[]>('toggle_carry_item', { inventoryId }),
}

export interface PetSkill {
  id: string
  name: string
  unlockLevel: number
  unlocked: boolean
  carried: boolean
}

export interface CareerEntry {
  id: string
  name: string
  traitSlots: string[]
  sourceLines: string[]
}

export const nurseryBackend = {
  listPetSkills: (line: QuestionSubject) => invoke<PetSkill[]>('list_pet_skills', { line }),
  setCarriedSkills: (line: QuestionSubject, ids: string[]) =>
    invoke<PetSkill[]>('set_carried_skills', { line, ids }),
  listCareers: () => invoke<CareerEntry[]>('list_careers'),
  promoteCareer: (line: QuestionSubject, careerId: string) =>
    invoke<GameOverview>('promote_career', { line, careerId }),
  setAppearance: (line: QuestionSubject, appearance: Record<string, string>) =>
    invoke<GameOverview>('set_appearance', { line, appearance }),
}
