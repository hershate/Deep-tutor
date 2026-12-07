import type { ReactNode } from 'react'
import ReactMarkdown from 'react-markdown'
import type { Components } from 'react-markdown'
import remarkGfm from 'remark-gfm'
import { ArrowRight, Sparkles, Zap } from './icons'
import { Button, MarkdownLink, ProgressBar } from './UI'
import type { GameCurrencies, GamePet } from '../backend/game'
import { petLineNames } from '../game/presentation'
import { prepareMarkdown } from '../markdown/prepare'

export { petLineNames }

const loreMarkdownComponents: Components = {
  a: MarkdownLink,
  table: ({ node: _node, ...props }) => <div className="lore-table-scroll"><table {...props} /></div>,
}
const loreRemarkPlugins = [remarkGfm]

export function LoreMarkdown({ source }: { source: string }) {
  return <div className="lore-markdown"><ReactMarkdown remarkPlugins={loreRemarkPlugins} components={loreMarkdownComponents}>{prepareMarkdown(source)}</ReactMarkdown></div>
}

export const sourceNames: Record<string, string> = {
  lecture_unit: '讲义单元', plan_step: '计划步骤', practice_set: '客观题组',
  subjective_short: '简答评分', subjective_essay: '论述评分', exam: '模拟考试',
  mistake_mastered: '变式掌握', mistake_eliminated: '消灭错题', checkin: '每日打卡',
  focus: '专注学习', review: '记忆复习', dungeon_layer: '秘境层结算',
  gacha_pull: '祈愿消耗', shop_purchase: '商店购买', care: '伙伴照看',
  level_up: '伙伴升级', level_up_batch: '批量升级', dungeon_revive: '秘境复活',
  gacha_low_star_fold: '低星折算', absolute_drop: '绝对限定', career_promote: '门类转职',
}

export function sourceName(source: string) {
  return sourceNames[source] ?? source.replaceAll('_', ' ')
}

export function levelCap(pet: GamePet) {
  return pet.career ? 100 : 60
}

export function levelUpCost(level: number, times = 1) {
  return Array.from({ length: times }, (_, index) => 20 + (level + index) * 10).reduce((sum, value) => sum + value, 0)
}

export function CurrencyBar({ currencies, compact = false }: { currencies: GameCurrencies; compact?: boolean }) {
  return <div className={`game-currencies ${compact ? 'is-compact' : ''}`} aria-label={`源能 ${currencies.essence}，能量 ${currencies.vitality}`}>
    <span className="currency-essence"><Sparkles size={16} /><span>{compact ? '源' : '源能'}</span><strong>{currencies.essence}</strong></span>
    <span className="currency-vitality"><Zap size={16} /><span>{compact ? '能' : '能量'}</span><strong>{currencies.vitality}</strong></span>
  </div>
}

export function GamePageHeading({ title, description, currencies, actions }: { title: string; description: string; currencies?: GameCurrencies; actions?: ReactNode }) {
  return <div className="game-page-heading"><div><h1>{title}</h1><p>{description}</p></div><div className="game-heading-actions">{currencies && <CurrencyBar currencies={currencies} />}{actions}</div></div>
}

export function GameTabs({ items, value, onChange, label }: { items: string[]; value: string; onChange: (value: string) => void; label: string }) {
  return <nav className="game-tabs" aria-label={label}>{items.map(item => <button key={item} className={value === item ? 'active' : ''} aria-pressed={value === item} onClick={() => onChange(item)}>{item}</button>)}</nav>
}

export function PetStatusMeters({ pet }: { pet: GamePet }) {
  const stats = [
    { label: '饱食', value: pet.hunger },
    { label: '清洁', value: pet.cleanliness },
    { label: '心情', value: pet.mood },
  ]
  return <div className="pet-status-meters">{stats.map(stat => <div key={stat.label}><span>{stat.label}<strong>{stat.value}</strong></span><ProgressBar value={stat.value} tone={stat.value <= 20 ? 'amber' : 'green'} srLabel={`${stat.label} ${stat.value} / 100`} /></div>)}</div>
}

export function GameLink({ children, onClick, secondary = false }: { children: ReactNode; onClick: () => void; secondary?: boolean }) {
  return <Button variant={secondary ? 'secondary' : 'ghost'} size="sm" onClick={onClick}>{children}<ArrowRight size={14} /></Button>
}

export function starLabel(stars: number) {
  return '★'.repeat(Math.max(1, Math.min(5, stars)))
}

export function acquiredViaName(value: string) {
  return ({ shop: '商店直购', gacha: '祈愿获得', 'reward-layer': '秘境奖励关', 'absolute-layer': '绝对限定关', test: '测试记录' } as Record<string, string>)[value] ?? value
}

export function petStatusName(pet: GamePet) {
  if (pet.weakenedSince) return '虚弱'
  if (Math.min(pet.hunger, pet.cleanliness, pet.mood) <= 20) return '需要照看'
  return '状态良好'
}
