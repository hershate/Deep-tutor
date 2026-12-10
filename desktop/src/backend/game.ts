import { invoke } from '@tauri-apps/api/core'
import { invokeDialog } from './client'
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
  /** 当前捏脸参数（方舟培育舱标当前选中态，G-17） */
  appearance: Record<string, string> | null
}

export interface AppearanceRule {
  key: string
  label: string
  values: { id: string; label: string }[]
}

export interface GameOverview {
  pets: GamePet[]
  currencies: GameCurrencies
  /** 捏脸白名单与中文标签由后端下发（G-17） */
  appearanceRules: AppearanceRule[]
  achievementEvidence: GameAchievementEvidence
}

export interface GameCurrencies {
  essence: number
  vitality: number
}

export interface GameAchievementEvidence {
  dungeonRuns: number
  completedDungeons: number
  fiveStarPulls: number
  essenceEarned: number
  vitalityEarned: number
}

export interface GameLedgerEntry {
  id: number
  kind: 'essence' | 'vitality' | string
  amount: number
  sourceType: string
  refId: string
  createdAt: string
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
  /** 最近 10 次秘境（含本次），按时间倒序（G-12） */
  history: DungeonRun[]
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
  effectText: string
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
  effectText: string
}

export interface GachaPoolView {
  pool: string
  fivePity: number
  fourPity: number
  guaranteedUp: boolean
  fatePoint: number
  totalPulls: number
  ruleVersion: number
}

export interface ShopView {
  balanceVitality: number
  entries: ShopEntry[]
  /** G-04（S2）：两个卡池的保底进度与规则版本 */
  pools: GachaPoolView[]
}

export const gameBackend = {
  overview: () => invoke<GameOverview>('get_game_overview'),
  activatePet: (line: string) => invoke<GameOverview>('activate_pet', { line }),
  // S1：times（1–10）与 requestId 幂等键（§7.8）
  levelUp: (line: string, times: number, requestId: number | string) =>
    invoke<GameOverview>('level_up', { line, times, requestId: String(requestId) }),
  careForPet: (line: string, action: 'feed' | 'clean' | 'comfort', requestId: number | string) =>
    invoke<GameOverview>('care_for_pet', { line, action, requestId: String(requestId) }),
  dungeonState: () => invoke<DungeonState>('get_dungeon_state'),
  startDungeon: (line: QuestionSubject, stage: 'junior' | 'senior') =>
    invoke<DungeonState>('start_dungeon', { line, stage }),
  settleDungeonLayer: (runId: number) => invoke<DungeonState>('settle_dungeon_layer', { runId }),
  ensureDungeonLayer: (runId: number) => invoke<DungeonState>('ensure_dungeon_layer', { runId }),
  reviveDungeon: (runId: number, requestId: number | string, retryMode?: 'retry_lower') =>
    invoke<DungeonState>('revive_dungeon', { runId, requestId: String(requestId), retryMode }),
  abandonDungeon: (runId: number) => invoke<DungeonState>('abandon_dungeon', { runId }),
  gachaPull: (pool: 'standard' | 'banner', pulls: 1 | 10, requestId: number | string) =>
    invoke<GachaHistoryEntry[]>('gacha_pull', { pool, pulls, requestId: String(requestId) }),
  // G-11（S2）：游标分页（limit 上限 200，默认 90）
  listGachaHistory: (beforeId?: number, limit?: number) =>
    invoke<GachaHistoryEntry[]>('list_gacha_history', { beforeId, limit }),
  listGameLedger: (beforeId?: number, limit?: number) =>
    invoke<GameLedgerEntry[]>('list_game_ledger', { beforeId, limit }),
  exportGachaHistoryFile: (destination: string) =>
    invoke<{ bytes: number; sha256: string }>('export_gacha_history_file', { destination }),
  saveGachaHistory: () => invokeDialog<string>('plugin:dialog|save', {
    options: { title: '导出祈愿历史', defaultPath: 'DeepTutor-gacha-history.json', filters: [{ name: 'JSON 祈愿历史', extensions: ['json'] }] },
  }),
  listInventory: () => invoke<InventoryItem[]>('list_inventory'),
  getShop: () => invoke<ShopView>('get_shop'),
  buyEquipment: (itemId: string, requestId: number | string) =>
    invoke<InventoryItem[]>('buy_equipment', { itemId, requestId: String(requestId) }),
  // S1：显式目标值（幂等），不再翻转
  toggleCarryItem: (inventoryId: number, carried: boolean) =>
    invoke<InventoryItem[]>('toggle_carry_item', { inventoryId, carried }),
}

export interface PetSkill {
  id: string
  name: string
  unlockLevel: number
  unlocked: boolean
  carried: boolean
  /** 效果说明（后端配置生成的一句人话，G-17） */
  effectText: string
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
  promoteCareer: (line: QuestionSubject, careerId: string, requestId: number | string) =>
    invoke<GameOverview>('promote_career', { line, careerId, requestId: String(requestId) }),
  setAppearance: (line: QuestionSubject, appearance: Record<string, string>) =>
    invoke<GameOverview>('set_appearance', { line, appearance }),
}
