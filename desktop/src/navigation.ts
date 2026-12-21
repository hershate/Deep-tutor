import type { PageId } from './data'
import type { PracticeTarget } from './backend/practice'

export type StudyTarget = { planId: string; stageId: string; nonce: number; autoStart?: boolean }
export type MapFocus = { planId: string; nodeId: string; nonce: number; view?: 'tree' | 'network'; questionId?: number; bankItemId?: number }
export type ReportTarget = { planId: string; stageId: string }
export type LearningNavigationContext = {
  workspaceId: number
  studyTarget: StudyTarget | null
  practiceTarget: PracticeTarget | null
  mapPlanId: string | null
  mapNodeTarget: MapFocus | null
  planTarget: string | null
  reportTarget: ReportTarget | null
}

export function createNavigationContext(workspaceId: number): LearningNavigationContext {
  return { workspaceId, studyTarget: null, practiceTarget: null, mapPlanId: null, mapNodeTarget: null, planTarget: null, reportTarget: null }
}

export function navigationContextForWorkspace(workspaceId: number, current: LearningNavigationContext): LearningNavigationContext {
  return current.workspaceId === workspaceId ? current : createNavigationContext(workspaceId)
}

export type PrimaryNavigationId = 'mentor' | 'today' | 'learning' | 'growth' | 'forum'
export type NavigationItem = { page: PageId; label: string }
export type NavigationGroup = { label: string; items: NavigationItem[] }
export type PrimaryNavigation = {
  id: PrimaryNavigationId
  label: string
  page?: PageId
  groups: NavigationGroup[]
}

export const primaryNavigation: PrimaryNavigation[] = [
  {
    id: 'mentor',
    label: '方舟老师',
    groups: [{
      label: '问学与共学',
      items: [
        { page: 'agent', label: '问学对话' },
        { page: 'library', label: '共学笔记' },
        { page: 'wiki', label: '资料与 Wiki' },
      ],
    }],
  },
  { id: 'today', label: '今日', page: 'today', groups: [] },
  {
    id: 'learning',
    label: '学习',
    groups: [
      {
        label: '新知探索',
        items: [
          { page: 'study', label: '学习空间' },
          { page: 'map', label: '知识地图' },
        ],
      },
      {
        label: '温故知新',
        items: [
          { page: 'practice', label: '练习与测评' },
          { page: 'review', label: '记忆复习' },
        ],
      },
    ],
  },
  {
    id: 'growth',
    label: '成长',
    groups: [
      {
        label: '我的修行',
        items: [
          { page: 'plan', label: '共育航线' },
          { page: 'projects', label: '项目作品' },
          { page: 'reports', label: '学习报告' },
          { page: 'community', label: '同舟会' },
        ],
      },
      {
        label: '同行伙伴',
        items: [
          { page: 'nursery', label: '方舟培育舱' },
          { page: 'collection', label: '图鉴与成就' },
          { page: 'dungeon', label: '秘境闯关' },
          { page: 'gacha', label: '祈愿与商店' },
        ],
      },
    ],
  },
  { id: 'forum', label: '知海论坛', page: 'forum', groups: [] },
]

export const gamePageIds: ReadonlySet<PageId> = new Set(['nursery', 'collection', 'dungeon', 'gacha'])

export function workspaceLandingPage(section: PrimaryNavigation, lastVisited?: PageId | null): PageId {
  if (section.page) return section.page
  const items = section.groups.flatMap(group => group.items)
  return items.find(item => item.page === lastVisited)?.page ?? items[0]?.page ?? 'today'
}

export function navigationForGameUI(gameUIEnabled: boolean): PrimaryNavigation[] {
  if (gameUIEnabled) return primaryNavigation
  return primaryNavigation.map(section => ({
    ...section,
    groups: section.groups
      .map(group => ({ ...group, items: group.items.filter(item => !gamePageIds.has(item.page)) }))
      .filter(group => group.items.length > 0),
  }))
}

const parentAliases: Partial<Record<PageId, PrimaryNavigationId>> = {
  generator: 'growth',
}

export function primaryForPage(page: PageId): PrimaryNavigationId | null {
  const direct = primaryNavigation.find(section =>
    section.page === page || section.groups.some(group => group.items.some(item => item.page === page)),
  )
  return direct?.id ?? parentAliases[page] ?? null
}

export function isNavigationPage(value: string): value is PageId {
  return primaryNavigation.some(section =>
    section.page === value || section.groups.some(group => group.items.some(item => item.page === value)),
  ) || value === 'providers' || value === 'integrations' || value === 'generator'
}

export const tutorSessionTitles = ['方舟老师', '知舟导师'] as const
