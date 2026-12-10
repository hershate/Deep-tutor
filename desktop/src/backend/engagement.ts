import { invoke } from '@tauri-apps/api/core'
import type { Recommendation, TimeSlice } from './reports'
import type { PageId } from '../data'
import type { GameCurrencies, GamePet } from './game'
import type { QuestionKind } from './practice'

/** 空查询时的页面快捷入口：与后端 pages() 保持一致，避免每次打开搜索都走一次 IPC。 */
export const quickPages: SearchResult[] = [
  ['agent', '方舟老师'], ['today', '今日'], ['study', '学习空间'], ['map', '知识地图'],
  ['practice', '练习与测评'], ['review', '记忆复习'], ['plan', '共育航线'], ['projects', '项目作品'],
  ['reports', '学习报告'], ['community', '同舟会'], ['nursery', '方舟培育舱'], ['dungeon', '秘境闯关'],
  ['gacha', '祈愿与商店'], ['collection', '图鉴与成就'], ['forum', '知海论坛'], ['library', '共学笔记'], ['wiki', '资料与 Wiki'],
  ['generator', '生成共育航线'], ['providers', '方舟智核'], ['integrations', '方舟工坊'], ['settings', '设置与偏好'],
].map(([page, title]) => ({ kind: 'page', id: page, title, subtitle: '功能页面', page: page as PageId, planId: null, stageId: null }))

export type SearchResult = {
  kind: string
  id: string
  title: string
  subtitle: string
  page: PageId
  planId: string | null
  stageId: string | null
}
export type NotificationItem = {
  id: string
  kind: string
  title: string
  body: string
  page: PageId
  createdAt: string
  readAt: string | null
}
export type NotificationOverview = { items: NotificationItem[]; unreadCount: number; suppressed: boolean }
export type LearningProfile = {
  name: string
  role: string
  goal: string
  language: string
  weeklyHours: number
  learningStyle: string
  explanationStyle: string
  quietStart: string
  quietEnd: string
  quietEnabled: boolean
  diagnosticStartedAt: string | null
}
export type DashboardTask = { title: string; detail: string; minutes: number; kind: string }
export type NextActionTarget = { page: PageId; planId: string | null; stageId: string | null; nodeId: string | null; setId: number | null; questionId: number | null; questionKind: QuestionKind | null }
export type NextAction = {
  state: 'provider_missing' | 'plan_missing' | 'review_due' | 'scheduled_study' | 'practice_pending' | 'mistake_pending' | 'report_unread' | 'free'
  action: 'configure_provider' | 'create_plan' | 'review' | 'study' | 'practice' | 'variant' | 'report' | 'free'
  target: NextActionTarget
  reason: string
}
export type ProactiveJob = { kind: string; planId: string; stageId: string; status: string; error: string | null }
export type ProactiveOverview = {
  enabled: boolean
  lectureUnitLimit: number
  practiceQuestionLimit: number
  usedLectureUnits: number
  usedPracticeQuestions: number
  jobs: ProactiveJob[]
  limitations: string[]
}
export type DashboardItem = { kind: string; title: string; detail: string; date: string; page: PageId }
export type DashboardOverview = {
  name: string
  goal: string
  nextTask: DashboardTask | null
  progress: number
  deadline: string | null
  reviewDue: number
  reviewMinutes: number
  streak: number
  week: TimeSlice[]
  focusSeconds: number
  practiceCount: number
  retentionPercent: number | null
  upcoming: DashboardItem[]
  recommendation: Recommendation | null
  gamePets: GamePet[]
  gameCurrencies: GameCurrencies
}

export const engagementBackend = {
  search: (query: string) => invoke<SearchResult[]>('search_workspace', { query }),
  notifications: () => invoke<NotificationOverview>('get_notifications'),
  markAllRead: () => invoke<NotificationOverview>('mark_all_notifications_read'),
  markRead: (id: string) => invoke<NotificationOverview>('mark_notification_read', { id }),
  profile: () => invoke<LearningProfile>('get_learning_profile'),
  saveProfile: (input: LearningProfile) => invoke<LearningProfile>('save_learning_profile', { input }),
  restartDiagnostic: () => invoke<LearningProfile>('restart_learning_diagnostic'),
  dashboard: () => invoke<DashboardOverview>('get_dashboard'),
  nextAction: () => invoke<NextAction>('get_next_action'),
  proactiveOverview: () => invoke<ProactiveOverview>('get_proactive_generation_overview'),
  runProactiveGeneration: () => invoke<ProactiveOverview>('run_proactive_generation'),
}
