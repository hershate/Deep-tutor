import type { GameAchievementEvidence, GamePet, InventoryItem } from '../backend/game'

export type AchievementContext = {
  pets: GamePet[]
  inventory: InventoryItem[]
  evidence: GameAchievementEvidence
  unlockedSkills: number
}

export type Achievement = {
  id: string
  title: string
  description: string
  unlocked: boolean
  progress: number
  target: number
  proof: string
}

export function buildAchievements({ pets, inventory, evidence, unlockedSkills }: AchievementContext): Achievement[] {
  const maxLevel = Math.max(0, ...pets.map(pet => pet.level))
  const skilledPets = pets.filter(pet => pet.level >= 10).length
  const completed = evidence.completedDungeons
  const itemCount = inventory.reduce((sum, item) => sum + item.count, 0)
  const rareCount = evidence.fiveStarPulls
  const essenceEarned = evidence.essenceEarned
  const vitalityEarned = evidence.vitalityEarned
  const careerCount = pets.filter(pet => pet.career).length
  const rows = [
    ['first-essence', '新知初燃', '首次通过学习获得源能', essenceEarned, 1, `学习已产出 ${essenceEarned} 源能`],
    ['first-vitality', '行动有回响', '首次通过学习、复习、专注、打卡或秘境获得能量', vitalityEarned, 1, `学习相关记录已产出 ${vitalityEarned} 能量`],
    ['first-level', '伙伴成长', '任意伙伴达到 2 级', maxLevel, 2, `当前最高 Lv.${maxLevel}`],
    ['first-skill', '初识技艺', '解锁第一个伙伴技能', unlockedSkills, 1, `已解锁 ${unlockedSkills} 个技能`],
    ['first-dungeon', '秘境初探', '开启第一次秘境挑战', evidence.dungeonRuns, 1, `已记录 ${evidence.dungeonRuns} 次秘境`],
    ['first-clear', '破境而出', '完成一次完整秘境通关', completed, 1, `已通关 ${completed} 次`],
    ['first-item', '行囊渐丰', '获得第一件装备', itemCount, 1, `背包共有 ${itemCount} 件装备`],
    ['five-star', '星光见证', '祈愿获得一件 5★ 装备', rareCount, 1, `祈愿记录中有 ${rareCount} 件 5★`],
    ['career', '职业觉醒', '任意伙伴完成一次门类转职', careerCount, 1, `已转职 ${careerCount} 只伙伴`],
    ['polymath', '三域同行', '三只伙伴分别达到 10 级', skilledPets, 3, `${skilledPets} 只伙伴达到 10 级`],
    ['level-sixty', '知行致远', '任意伙伴达到 60 级', maxLevel, 60, `当前最高 Lv.${maxLevel}`],
  ] as const
  return rows.map(([id, title, description, progress, target, proof]) => ({
    id, title, description,
    unlocked: progress >= target,
    progress: Math.min(progress, target), target, proof,
  }))
}

export function achievementSummary(achievements: Achievement[]) {
  const unlocked = achievements.filter(item => item.unlocked).length
  return { unlocked, total: achievements.length, percent: achievements.length ? Math.round(unlocked / achievements.length * 100) : 0 }
}
