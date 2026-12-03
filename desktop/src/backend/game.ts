import { invoke } from '@tauri-apps/api/core'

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

export const gameBackend = {
  overview: () => invoke<GameOverview>('get_game_overview'),
  activatePet: (line: string) => invoke<GameOverview>('activate_pet', { line }),
  levelUp: (line: string) => invoke<GameOverview>('level_up', { line }),
  careForPet: (line: string, action: 'feed' | 'clean' | 'comfort') =>
    invoke<GameOverview>('care_for_pet', { line, action }),
}
