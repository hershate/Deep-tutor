import { Component, lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState } from 'react'
import type { ComponentProps, ReactNode } from 'react'
import { getCurrentWebview } from '@tauri-apps/api/webview'
import { Bell, BookOpen, Brain, CalendarDays, Check, ChevronDown, ChevronRight, CircleAlert, Command, FileText, FolderKanban, Home, ListChecks, LoaderCircle, Map, Menu, Moon, MoreHorizontal, Pause, Play, Plus, Search, Settings as SettingsIcon, Sparkles, Sun, TimerReset, TrendingUp, Users, X } from './components/icons'
import type { LucideIcon } from './components/icons'
import Dashboard from './pages/Dashboard'
import Plan from './pages/Plan'
import KnowledgeMap from './pages/KnowledgeMap'
import Practice from './pages/Practice'
import Review from './pages/Review'

import Projects from './pages/Projects'
import Reports from './pages/Reports'
import Community from './pages/Community'
import Settings from './pages/Settings'

import SharedPlan from './pages/SharedPlan'
import AgentTaskCenter from './components/AgentTaskCenter'
import DataDirectoryPanel, { DataDirectoryNotice } from './components/DataDirectoryPanel'
import SecurityPanel from './components/SecurityPanel'
import { Badge, Button, ConfirmDialog, EmptyState, hasOpenModal, IconButton, Modal, useFocusContainment } from './components/UI'
import type { PageId, Project, Task, GeneratorDraft } from './data'
import { backendErrorMessage, isCancelRace, onBackendEvent, reportBackendError } from './backend/client'
import type { AppSnapshot } from './backend/client'
import { useBackendState } from './backend/useBackendState'
import { useSnapshotSlice } from './backend/snapshotStore'
import { engagementBackend } from './backend/engagement'
import { syncBackend } from './backend/sync'
import type { SyncOverview } from './backend/sync'
import { quickPages } from './backend/engagement'
import type { DashboardOverview, NextAction, NotificationOverview, ProactiveOverview, SearchResult } from './backend/engagement'
import { communityBackend } from './backend/community'
import { importMaterialPaths, summarizeMaterialImport } from './backend/materialImport'
import { clampToBytes } from './limits'
import { localId } from './ids'
import { readableErrorMessage } from './errors'
import { applyAccountTheme, cacheTheme } from './theme'
import { reportsBackend } from './backend/reports'
import type { FocusSession } from './backend/reports'
import type { PracticeTarget } from './backend/practice'
import { gamePageIds, isNavigationPage, navigationForGameUI, primaryForPage, workspaceLandingPage, createNavigationContext, navigationContextForWorkspace } from './navigation'
import type { PrimaryNavigationId, StudyTarget, MapFocus, ReportTarget } from './navigation'
import { useProviderGate } from './backend/useProviderGate'

const StudyRoom = lazy(() => import('./pages/StudyRoom'))
const ArkTeacher = lazy(() => import('./pages/ArkTeacher'))
const Forum = lazy(() => import('./pages/Forum'))
const PlanGenerator = lazy(() => import('./pages/PlanGenerator'))
const Nursery = lazy(() => import('./pages/Nursery'))
const Dungeon = lazy(() => import('./pages/Dungeon'))
const GachaShop = lazy(() => import('./pages/GachaShop'))
const Collection = lazy(() => import('./pages/Collection'))

const primaryIcons: Record<PrimaryNavigationId, LucideIcon> = {
  mentor: Brain,
  today: Home,
  learning: BookOpen,
  growth: TrendingUp,
  forum: Users,
}

const activityStatusNames: Record<string, string> = { queued: '等待执行', running: '进行中', cancelling: '正在取消', done: '已完成', failed: '失败', cancelled: '已取消', interrupted: '已中断' }
const syncKindNames: Record<string, string> = { check: '连接检测', upload: '上传', download: '下载', import: '导入', restore: '恢复' }

function isAppPage(value: string): value is PageId {
  return isNavigationPage(value) || value === 'settings' || value === 'shared'
}

function expandedParentFor(page: PageId): PrimaryNavigationId | null {
  const parent = primaryForPage(page)
  return parent === 'mentor' || parent === 'learning' || parent === 'growth' ? parent : null
}

function BrandMark() {
  return <svg viewBox="0 0 36 36" aria-hidden="true" className="brand-mark"><path d="M7 9.5 18 5l11 4.5v15L18 30 7 24.5Z" fill="none" stroke="currentColor" strokeWidth="1.8"/><path d="m7 9.5 11 5 11-5M18 14.5V30M11.5 18.5l6.5 3 6.5-3" fill="none" stroke="currentColor" strokeWidth="1.8"/><path d="m23 7 2-3 2 3" fill="none" stroke="currentColor" strokeWidth="1.8"/></svg>
}

export default function App() {
  const initialPage = isAppPage(window.location.hash.slice(1)) ? window.location.hash.slice(1) as PageId : 'today'
  const [page, setPage] = useState<PageId>(initialPage)
  const [expandedNav, setExpandedNav] = useState<PrimaryNavigationId | null>(() => expandedParentFor(initialPage))
  const [workspacePages, setWorkspacePages] = useState<Partial<Record<PrimaryNavigationId, PageId>>>({})
  const providerGate = useProviderGate(page !== 'shared')
  // P-040：拖放导入监听跨页常驻（原先依赖数组含 page，切页即卸载监听并
  // 冻结进度胶囊），shared 页的跳过改在 drop 回调里按当前页判定
  const pageRef = useRef<PageId>(page)
  useEffect(() => { pageRef.current = page }, [page])
  // P-040 返工：导入守卫的存活标记与「effect 重跑」解耦——原先用 effect
  // 内的 disposed 闭包标志，依赖数组（ready/loginRequired）变化时 cleanup
  // 即置 true，进行中导入的进度回调与 finally 被跳过，胶囊永久冻结
  // （会话失效/重新登录即触发）。此处只在组件真正卸载时置 false。
  const importAliveRef = useRef(true)
  useEffect(() => {
    importAliveRef.current = true
    return () => { importAliveRef.current = false }
  }, [])
  const { ready, startupError, loginRequired, replaceCollection, resetApplication, importBackup, importNotes } = useBackendState()
  const tasks = useSnapshotSlice('tasks')
  const projects = useSnapshotSlice('projects')
  const preferences = useSnapshotSlice('preferences')
  const workspaceId = useSnapshotSlice('workspaceId')
  const gameUIEnabled = preferences.gameUIEnabled === true
  const visibleNavigation = navigationForGameUI(gameUIEnabled)
  useEffect(() => {
    const owner = visibleNavigation.find(section => section.groups.some(group => group.items.some(item => item.page === page)))
    if (owner) setWorkspacePages(current => current[owner.id] === page ? current : { ...current, [owner.id]: page })
  }, [page, gameUIEnabled])
  // 24#5：集合 setter 支持更新函数（以最新集合为基准），消除一帧双写的静默丢失
  const setTasks = (value: Task[] | ((current: Task[]) => Task[])) => replaceCollection('tasks', value)
  const setNotes = (value: AppSnapshot['notes'] | ((current: AppSnapshot['notes']) => AppSnapshot['notes'])) => replaceCollection('notes', value)
  const setProjects = (value: Project[] | ((current: Project[]) => Project[])) => replaceCollection('projects', value)
  const setPreferences = (value: AppSnapshot['preferences'] | ((current: AppSnapshot['preferences']) => AppSnapshot['preferences'])) => replaceCollection('preferences', value)
  const [mobileNav, setMobileNav] = useState(false)
  const [navigationContext, setNavigationContext] = useState(() => createNavigationContext(workspaceId))
  const currentNavigation = navigationContextForWorkspace(workspaceId, navigationContext)
  const { studyTarget, practiceTarget, mapPlanId, mapNodeTarget, planTarget, reportTarget } = currentNavigation
  const setStudyTarget = (studyTarget: StudyTarget | null) => setNavigationContext(current => ({ ...current, studyTarget }))
  const setPracticeTarget = (practiceTarget: PracticeTarget | null) => setNavigationContext(current => ({ ...current, practiceTarget }))
  const setMapPlanId = (mapPlanId: string | null) => setNavigationContext(current => ({ ...current, mapPlanId }))
  const setMapNodeTarget = (mapNodeTarget: MapFocus | null) => setNavigationContext(current => ({ ...current, mapNodeTarget }))
  const setPlanTarget = (planTarget: string | null) => setNavigationContext(current => ({ ...current, planTarget }))
  const setReportTarget = (reportTarget: ReportTarget | null) => setNavigationContext(current => ({ ...current, reportTarget }))
  useEffect(() => {
    setNavigationContext(current => navigationContextForWorkspace(workspaceId, current))
  }, [workspaceId])
  // 150#7：方案生成页的输入草稿槽——「前往方舟智核」会离页，
  // 组件本地 state 随之丢失（目标/基础/日期/里程碑与资料勾选全清）。
  // 用 ref 承载：逐字输入不触发 App 重渲染，离页再回来时按草稿恢复
  const generatorDraftRef = useRef<GeneratorDraft | null>(null)
  const [activityTab, setActivityTab] = useState<'notifications' | 'tasks' | 'background'>('notifications')
  const [proactiveActivity, setProactiveActivity] = useState<ProactiveOverview | null>(null)
  const [syncActivity, setSyncActivity] = useState<SyncOverview | null>(null)
  const [backgroundError, setBackgroundError] = useState('')
  const [backgroundReload, setBackgroundReload] = useState(0)
  const [backgroundBusy, setBackgroundBusy] = useState('')
  const backgroundSeq = useRef(0)
  const [modal, setModal] = useState<'search' | 'quick' | 'activity' | null>(null)
  // A-10：多槽 toast——两个并发后端错误后到不再覆盖先到
  const [toasts, setToasts] = useState<{ id: number; message: string; tone: 'info' | 'error' }[]>([])
  // 133#8：拖放大批量导入的进行中反馈——原先只在终态 toast 一次，数百文件
  // 分钟级静默；chip 常驻显示「正在导入资料 N/M」
  const [importProgress, setImportProgress] = useState('')
  useEffect(() => {
    if (modal !== 'activity' || activityTab !== 'background') return
    const ticket = ++backgroundSeq.current
    setBackgroundError('')
    void Promise.allSettled([engagementBackend.proactiveOverview(), syncBackend.overview()]).then(([proactive, sync]) => {
      if (ticket !== backgroundSeq.current) return
      const errors: string[] = []
      if (proactive.status === 'fulfilled') setProactiveActivity(proactive.value)
      else errors.push(backendErrorMessage(proactive.reason))
      if (sync.status === 'fulfilled') setSyncActivity(sync.value)
      else errors.push(backendErrorMessage(sync.reason))
      setBackgroundError(errors.join('；'))
    })
    return () => { backgroundSeq.current += 1 }
  }, [modal, activityTab, backgroundReload])
  const [quickType, setQuickType] = useState('任务')
  const [quickTitle, setQuickTitle] = useState('')
  // 43#1：快速记录保存中的防抖态
  const [quickBusy, setQuickBusy] = useState(false)
  const [focusOpen, setFocusOpen] = useState(false)
  const [focusSession, setFocusSession] = useState<FocusSession | null>(null)
  // A-19：从任务行进入专注时携带的任务 id（无关联专注为 null）
  const focusTaskRef = useRef<number | null>(null)
  const focusWorkspaceRef = useRef(workspaceId)
  const [focusBusy, setFocusBusy] = useState(false)
  // 91#6：进入专注时 focus() 概要返回前的恢复期——层内先按默认 25:00 与
  //「开始专注」渲染，运行中会话会在响应到达后跳变；恢复期显示占位而非默认值
  const [focusLoading, setFocusLoading] = useState(false)
  // 91#9：取消并重置专注的确认层——图标按钮直点即丢弃剩余计划时长，
  // 误触无恢复手段；与全仓删除/清空/重置类的 ConfirmDialog 口径对齐
  const [focusResetOpen, setFocusResetOpen] = useState(false)
  const [notifications, setNotifications] = useState<NotificationOverview | null>(null)
  const [notificationsError, setNotificationsError] = useState('')
  // 115#4：预约提醒弹层读取最近的免打扰状态——claim effect 的依赖不含
  // notifications（否则每 30s 轮询都要重挂定时器），经 ref 取最新值
  const notificationsRef = useRef(notifications)
  useEffect(() => { notificationsRef.current = notifications }, [notifications])
  // 115#15：侧栏「记忆复习」角标只数复习类未读——unreadCount 是全类型合计，
  // 原先仅有未读「方案已生成/预约」通知时复习导航也挂角标，屡次失准后
  // 用户会忽略真正的复习提醒；顶栏铃铛仍显示合计（通知中心入口语义正确）
  const reviewUnread = notifications ? notifications.items.filter(item => !item.readAt && item.kind === 'review').length : 0
  // 91#8：通知中心两条写路径的 busy 防重——角标要等 IPC 返回才清零，
  // 在途期间连点会发出多余的 mark_all_read/mark_read 与重复页面跳转
  const [notificationBusy, setNotificationBusy] = useState(false)
  useEffect(() => {
    focusWorkspaceRef.current = workspaceId
    focusTaskRef.current = null
    generatorDraftRef.current = null
    setWorkspacePages({})
    setQuickTitle('')
    setQuickType('任务')
    setQuickBusy(false)
    setModal(null)
    setMobileNav(false)
    setToasts([])
    setNotifications(null)
    setNotificationsError('')
    setNotificationBusy(false)
    setProactiveActivity(null)
    setSyncActivity(null)
    setBackgroundError('')
    setBackgroundBusy('')
    setImportProgress('')
    setFocusOpen(false)
    setFocusSession(null)
    setFocusBusy(false)
    setFocusLoading(false)
    setFocusResetOpen(false)
    setHomeSummary(null)
    setHomeNextAction(null)
    setHomeSummaryError('')
    setRewardToasts([])
    setRewardMissed(false)
  }, [workspaceId])
  // 91#10：全局模型任务角标——导师抽屉/供应商真实请求在关闭入口或离开
  // 页面后无可感知的运行标识，取消入口分散；按 agent run 与 provider
  // chat 的开始/终态事件计数
  const [modelTasks, setModelTasks] = useState(0)
  const [homeSummary, setHomeSummary] = useState<DashboardOverview | null>(null)
  const [homeNextAction, setHomeNextAction] = useState<NextAction | null>(null)
  useEffect(() => {
    // 91#10：模型任务计数——agent run 与 provider chat 的开始/终态事件；
    // 问知舟按钮据此显示运行角标（导师抽屉关闭后任务仍在后台消耗预算）
    if (!ready || loginRequired) return
    let active = true
    let stop: (() => void) | undefined
    // 104#2：订阅重建（ready/loginRequired 翻转）时清零重计——重建窗口
    // 错过的终态事件会使角标残留「N 个任务进行中」而任务中心无运行任务
    setModelTasks(0)
    void onBackendEvent(event => {
      if (!active) return
      // 104#2：resume 不匹配 started 使跨会话恢复的 run 不计数——
      // 恢复的 run 终态仍按映射 −1，角标提前归零
      if (event.kind === 'agent.run_started' || event.kind === 'agent.run_resumed' || event.kind === 'provider.chat_started') setModelTasks(current => current + 1)
      else if (/^agent\.run_(completed|failed|cancelled|degraded)$/.test(event.kind) || /^provider\.chat_(completed|failed|cancelled|interrupted)$/.test(event.kind)) setModelTasks(current => Math.max(0, current - 1))
    }).then(unlisten => { if (active) stop = unlisten; else unlisten() }).catch(() => { /* 角标尽力而为：订阅失败仅失去指示，不影响任务本身 */ })
    return () => { active = false; stop?.() }
  }, [ready, loginRequired, workspaceId])

  // 43#11：useCallback 稳定化——拖放监听等 effect 依赖 notify，原先每次渲染
  // 新建函数导致监听被反复注销/重挂，渲染间隙的拖入会被 WebView2 吞掉
  const notify = useCallback((message: string) => setToasts(current => [...current, { id: Date.now() + Math.random(), message, tone: 'info' as const }].slice(-4)), [])
  const dismissToast = (id: number) => setToasts(current => current.filter(toast => toast.id !== id))
  // 浏览器前进/后退或手动改 hash 时同步路由（navigate 只单向写 hash）
  useEffect(() => {
    const sync = () => {
      const target = window.location.hash.slice(1)
      if (isAppPage(target)) {
        setPage(current => (current === target ? current : target as PageId))
        setExpandedNav(expandedParentFor(target as PageId))
      }
    }
    window.addEventListener('hashchange', sync)
    window.addEventListener('popstate', sync)
    return () => { window.removeEventListener('hashchange', sync); window.removeEventListener('popstate', sync) }
  }, [])
  // 退出只读分享页：清掉地址栏 share 令牌并回到主界面
  const exitShared = useCallback(() => {
    const url = new URL(window.location.href)
    if (!url.searchParams.has('share') && url.hash !== '#shared') return
    url.searchParams.delete('share')
    if (url.hash === '#shared') url.hash = ''
    window.history.replaceState(null, '', url.pathname + url.search + url.hash)
    setPage(previous => (previous === 'shared' ? 'today' : previous))
  }, [])
  useEffect(() => {
    // 后端错误以错误样式（alert）播报，与成功提示区分，不再共用绿色对勾
    const onError = (event: Event) => setToasts(current => [...current, { id: Date.now() + Math.random(), message: (event as CustomEvent<string>).detail, tone: 'error' as const }].slice(-4))
    window.addEventListener('backend-error', onError)
    // 134#8：状态类信息走独立 notice 通道——原先「正在等待…请稍候」类提示
    // 经 backend-error 播报，被渲染为红色 role=alert 错误 toast，用户以为
    // 保存出错；notice 以普通状态样式（role=status）呈现
    const onNotice = (event: Event) => setToasts(current => [...current, { id: Date.now() + Math.random(), message: (event as CustomEvent<string>).detail, tone: 'info' as const }].slice(-4))
    window.addEventListener('backend-notice', onNotice)
    return () => { window.removeEventListener('backend-error', onError); window.removeEventListener('backend-notice', onNotice) }
  }, [])
  // 32#15：每条 toast 独立计时——原先依赖整个数组，任一新提示会重建全部
  // 计时器，旧提示的剩余存活时间被重置为满时长；以已登记集合保证每条只排一次
  const scheduledToasts = useRef<Set<number>>(new Set())
  useEffect(() => {
    for (const toast of toasts) {
      if (scheduledToasts.current.has(toast.id)) continue
      scheduledToasts.current.add(toast.id)
      // 134#2：时长按字数自适应——固定 3.2s/5.2s 下长统计文案（备份跳过
      // 计数、多文件失败明细可达 60+ 字）读一半即逝且无历史回看；超过短文案
      // 基线（16 字）后每字 +120ms（中文约 5-8 字/秒），封顶 10s
      const extra = Math.max(0, toast.message.length - 16) * 120
      window.setTimeout(() => {
        scheduledToasts.current.delete(toast.id)
        setToasts(current => current.filter(item => item.id !== toast.id))
      }, Math.min(10000, (toast.tone === 'error' ? 5200 : 3200) + extra))
    }
  }, [toasts])
  // 51#6：序号守卫——事件密集期多轮 notifications() 并发时，后到的旧响应
  // 不再把角标回跳。144#4：seq 与 load 从 effect 闭包提升为组件级——通知
  // 弹层「重新读取」原先直调 backend.notifications() 绕过序号通道，慢失败
  // 晚到仍会覆盖新请求成功后的清错
  const notificationsSeq = useRef(0)
  const notificationsLive = useRef(false)
  // 150#1：回传本次读取到的概览（失败为 null）——预约提醒弹层需要在通知
  // 尚未加载（或读取失败）时补读一次，拿到真实 suppressed 才决定是否弹层
  const loadNotifications = useCallback(async (): Promise<NotificationOverview | null> => {
    const ticket = ++notificationsSeq.current
    try {
      const next = await engagementBackend.notifications()
      if (notificationsLive.current && ticket === notificationsSeq.current) { setNotifications(next); setNotificationsError('') }
      return next
    } catch (error) {
      if (notificationsLive.current && ticket === notificationsSeq.current) { setNotificationsError(backendErrorMessage(error)); reportBackendError(error) }
      return null
    }
  }, [])
  useEffect(() => {
    if (!ready || loginRequired) return
    notificationsLive.current = true
    let stop: (() => void) | undefined
    void loadNotifications()
    void onBackendEvent(event => {
      if (['notifications.', 'review.', 'community.', 'plan.', 'study.checkin'].some(prefix => event.kind.startsWith(prefix))) void loadNotifications()
    }).then(unlisten => { if (notificationsLive.current) stop = unlisten; else unlisten() }).catch(error => { if (notificationsLive.current) { setNotificationsError(backendErrorMessage(error)); reportBackendError(error) } })
    // 80#7e：窗口隐藏暂停轮询（结果无人消费）；恢复可见立即补拉一轮
    const hidden = () => { if (document.hidden) window.clearInterval(timer) }
    const visible = () => { if (!document.hidden) { window.clearInterval(timer); timer = window.setInterval(() => { void loadNotifications() }, 300000); void loadNotifications() } }
    let timer = window.setInterval(() => { void loadNotifications() }, 300000)
    document.addEventListener('visibilitychange', onVisibility)
    function onVisibility() { document.hidden ? hidden() : visible() }
    return () => { notificationsLive.current = false; stop?.(); document.removeEventListener('visibilitychange', onVisibility); window.clearInterval(timer) }
  }, [ready, loginRequired, loadNotifications, workspaceId])
  const [homeSummaryError, setHomeSummaryError] = useState('')
  const [summaryReload, setSummaryReload] = useState(0)
  // G-10（S2）：右下角奖励条——来源相同且间隔 1 秒内的入账合并累加；
  // 点击跳方舟培育舱。game.reward_missed（D-12 降级）给一条非阻断提示
  const [rewardToasts, setRewardToasts] = useState<
    { id: number; kind: string; amount: number; sourceType: string; updatedAt: number }[]
  >([])
  const [rewardMissed, setRewardMissed] = useState(false)
  useEffect(() => {
    if (!ready || loginRequired) return
    let active = true
    let stop: (() => void) | undefined
    // 51#6：序号守卫——同上，dashboard() 并发时后到的旧摘要不再覆盖新值
    let seq = 0
    const load = async () => {
      const ticket = ++seq
      // 摘要全局只加载这一份：侧栏与"今日"页共用，前缀取两处需求并集，避免重复请求
      const [summary, nextAction] = await Promise.all([engagementBackend.dashboard(), engagementBackend.nextAction()])
      if (active && ticket === seq) { setHomeSummary(summary); setHomeNextAction(nextAction); setHomeSummaryError('') }
    }
    void load().catch(error => { if (active) { setHomeSummaryError(backendErrorMessage(error)); reportBackendError(error) } })
    void onBackendEvent(event => {
      // P-028：补 study.progress_changed——勾选阶段完成只发这一条事件
      // （后端 learning/knowledge.rs 的 set_reading_progress），它既不改 kv
      // 集合也不发 state.changed，原前缀表漏配导致「今日」页的下一站目标
      // 持续指向已完成阶段，直到无关事件偶然命中前缀才自愈
      // D-19（S0-①）：补 lecture.——讲义单元完成发源能/能量但只发
      // lecture.unit_completed，原前缀表漏配导致首页余额不刷新
      const changed = ['state.changed', 'plan.', 'study.checkin', 'study.progress_changed', 'security.session_started', 'focus.', 'practice.', 'review.', 'game.', 'lecture.', 'report.', 'notifications.'].some(prefix => event.kind.startsWith(prefix))
        || ['provider.profile_saved', 'provider.active_changed', 'provider.deleted'].includes(event.kind)
      if (active && changed) void load().catch(error => { if (active) { setHomeSummaryError(backendErrorMessage(error)); reportBackendError(error) } })
    }).then(unlisten => { if (active) stop = unlisten; else unlisten() }).catch(reportBackendError)
    return () => { active = false; stop?.() }
  }, [ready, loginRequired, summaryReload, workspaceId])
  useEffect(() => {
    if (!ready || loginRequired || !preferences.proactiveGeneration) return
    let active = true
    let timer: number | undefined
    const schedule = () => {
      window.clearTimeout(timer)
      timer = window.setTimeout(() => {
        if (active) void engagementBackend.runProactiveGeneration().catch(error => { if (active) reportBackendError(error, 'read') })
      }, 400)
    }
    schedule()
    let stop: (() => void) | undefined
    void onBackendEvent(event => {
      const relevant = ['plan.', 'study.progress_changed', 'lecture.', 'practice.'].some(prefix => event.kind.startsWith(prefix))
        || ['provider.profile_saved', 'provider.active_changed', 'provider.deleted'].includes(event.kind)
      if (active && relevant) schedule()
    }).then(unlisten => { if (active) stop = unlisten; else unlisten() }).catch(reportBackendError)
    return () => { active = false; window.clearTimeout(timer); stop?.() }
  }, [ready, loginRequired, preferences.proactiveGeneration])
  useEffect(() => {
    if (!ready || loginRequired) return
    let active = true
    let stop: (() => void) | undefined
    void onBackendEvent(event => {
      if (!active) return
      if (event.kind === 'game.reward_granted') {
        const payload = event.payload as { kind?: unknown; amount?: unknown; sourceType?: unknown }
        const amount = typeof payload.amount === 'number' ? payload.amount : 0
        if (amount <= 0) return
        const kind = typeof payload.kind === 'string' ? payload.kind : ''
        const sourceType = typeof payload.sourceType === 'string' ? payload.sourceType : ''
        const now = Date.now()
        setRewardToasts(current => {
          const recent = current.find(item => item.sourceType === sourceType && now - item.updatedAt < 1000)
          if (recent) {
            return current.map(item => item === recent ? { ...item, amount: item.amount + amount, updatedAt: now } : item)
          }
          return [...current.slice(-3), { id: now, kind, amount, sourceType, updatedAt: now }]
        })
      } else if (event.kind === 'game.reward_missed') {
        setRewardMissed(true)
      }
    }).then(unlisten => { if (active) stop = unlisten; else unlisten() }).catch(reportBackendError)
    return () => { active = false; stop?.() }
  }, [ready, loginRequired, workspaceId])
  // 4 秒后清理已过期的奖励条（数量上限 4，见上）
  useEffect(() => {
    if (!rewardToasts.length) return
    const timer = window.setTimeout(() => {
      const now = Date.now()
      setRewardToasts(current => current.filter(item => now - item.updatedAt < 4000))
    }, 4100)
    return () => window.clearTimeout(timer)
  }, [rewardToasts])
  useEffect(() => {
    // 社区预约提醒：后端只在被领取时投递（置 delivered_at 并发 community.reminder_due），
    // 应用打开期间每分钟领取一次到期提醒，触发通知中心刷新与弹层提示
    if (!ready || loginRequired) return
    let active = true
    // 91#4：写路径静默与 B-17 口径相悖——连续 3 轮领取失败降级提示一次
    // （预约提醒可能在静默失效），成功即复位计数，避免每分钟打扰
    let claimFailures = 0
    const claim = async () => {
      try {
        const due = await communityBackend.claimDueReminders()
        claimFailures = 0
        // 37#6：同一轮领取的多条到期预约逐条可见——原先只弹最后一条标题
        // 115#4：免打扰时段不主动弹层（通知中心仍保留行，30s 轮询刷新），
        // 与设置页「通知仍保留在中心，不主动弹出提醒」的承诺对齐
        // 150#1：免打扰判据必须来自真实通知概览——notifications 未加载
        // （启动瞬间 claim 先于 get_notifications 返回）或读取持续失败时
        // 原先取到 undefined，!undefined 为真，免打扰用户仍被主动弹出。
        // 此处补读一次；仍读不到则按「不主动弹出」处理（通知中心仍保留行）
        if (active && due.length) {
          const overview = notificationsRef.current ?? await loadNotifications()
          if (active && overview && !overview.suppressed) {
            const titles = due.map(item => item.title)
            const listed = titles.length > 5 ? `${titles.slice(0, 5).join('、')} 等` : titles.join('、')
            notify(due.length === 1 ? `预约「${listed}」即将开始` : `${due.length} 条预约即将开始：${listed}`)
          }
        }
      } catch {
        claimFailures += 1
        if (active && claimFailures === 3) notify('预约提醒连续领取失败，到期提醒可能延迟；恢复后自动续上')
        /* 其余失败轮次保持尽力而为：等待下一轮，不打断主界面 */
      }
    }
    void claim()
    // 80#7e：隐藏暂停、恢复即领（同通知轮询口径）
    let timer = window.setInterval(() => { void claim() }, 300000)
    const onVisibility = () => {
      if (document.hidden) window.clearInterval(timer)
      else { window.clearInterval(timer); timer = window.setInterval(() => { void claim() }, 300000); void claim() }
    }
    document.addEventListener('visibilitychange', onVisibility)
    return () => { active = false; document.removeEventListener('visibilitychange', onVisibility); window.clearInterval(timer) }
  }, [ready, loginRequired, loadNotifications, workspaceId])
  useEffect(() => {
    // 37#3：dragDropEnabled 早已开启但全仓无处理器——拖入被 WebView2 静默
    // 吞掉。现在全窗口接收 OS 拖放：文件经共享导入通道暂存进资料库，
    // 生成器/资料库页由 material.* 事件自动刷新
    // 144#1：只读分享页不渲染 import-progress 胶囊与 ToastStack，拖放导入
    // 会真实写入资料库却零反馈——与 Ctrl+K 的 136#6 同口径跳过 shared 页
    // P-040：依赖数组原先含 page，切页触发 cleanup 把 disposed 置 true，
    // 进度回调与 finally 的清空都被守卫跳过——导入进度胶囊永久冻结在
    // 最后一个数值并与「已导入完成」toast 同时存在。监听器改为跨页常驻，
    // shared 页的跳过改在 drop 回调里按当前页判定（pageRef）。
    // P-040 返工：disposed 只用于「本 effect 的监听器是否仍有效」；
    // 导入进度与 finally 改看 importAliveRef——依赖数组变化（会话失效/
    // 重新登录）触发的 effect 重跑不再冻结进行中导入的胶囊。
    if (!ready || loginRequired) return
    let disposed = false
    let unlisten: (() => void) | undefined
    void getCurrentWebview().onDragDropEvent(event => {
      if (disposed || event.payload.type !== 'drop') return
      if (pageRef.current === 'shared') return
      const paths = event.payload.paths
      if (!paths?.length) return
      setImportProgress(`正在导入资料 0/${paths.length}`)
      void importMaterialPaths(paths, (processed, total) => { if (importAliveRef.current) setImportProgress(`正在导入资料 ${processed}/${total}`) })
        .then(summary => notify(summarizeMaterialImport(summary)))
        .catch(error => reportBackendError(error, 'write'))
        .finally(() => { if (importAliveRef.current) setImportProgress('') })
    }).then(remove => { if (disposed) remove(); else unlisten = remove })
      .catch(() => { /* 拖放监听不可用时保持无拖放行为，不影响主流程 */ })
    return () => { disposed = true; unlisten?.() }
  }, [ready, loginRequired, notify])
  useEffect(() => {
    // P-123：主题在真实偏好到达前不套用默认浅色——bootstrap 未完成时 preferences
    // 是空快照（theme: 'light'），深色主题用户冷启动与重新登录后都会看到一次
    // 浅→深闪变。ready 且不在登录页时快照才是真实偏好，此时套用并回写缓存；
    // 此前保持首帧前套用的缓存主题不变。辅助类（字号/对比度/动效）沿用原口径
    // P-123 返工：缓存按账户分区（theme.ts）——真实偏好按 workspaceId
    // （后端 owner id，即账户 id）回写，切换账户后不会把上一个账户的主题记到
    // 新账户名下；快照过渡期（session_started 后 workspaceId 归零的空快照）
    // 不套用也不回写，避免把默认浅色写进上一个账户的缓存条目。
    document.documentElement.classList.toggle('large-text', preferences.largeText)
    document.documentElement.classList.toggle('high-contrast', preferences.highContrast)
    document.documentElement.classList.toggle('reduce-motion', preferences.reducedMotion)
    if (loginRequired) {
      // 账户选择页不属于任何账户——不沿用上一个账户的配色
      document.documentElement.dataset.theme = 'light'
      return
    }
    if (!ready || workspaceId <= 0) return
    document.documentElement.dataset.theme = preferences.theme
    cacheTheme(workspaceId, preferences.theme)
  }, [preferences, ready, loginRequired, workspaceId])
  useEffect(() => {
    // P-123 返工：切换本地账户时立即换成目标账户自己的缓存主题——否则切换
    // 期间（登录页与 bootstrap 等待新快照）沿用上一个账户的配色，属跨账户
    // 视觉串用。security.session_started 事件带 userId（后端签发会话时写入
    // 同一事务），据此取该账户的缓存主题；未缓存则回落默认浅色。新账户的
    // 真实偏好随后由上面的 effect 覆盖。
    let stop: (() => void) | undefined
    void onBackendEvent(event => {
      if (event.kind !== 'security.session_started') return
      const userId = Number(event.payload.userId)
      applyAccountTheme(Number.isInteger(userId) && userId > 0 ? userId : null)
    }).then(unlisten => { stop = unlisten }).catch(() => { /* 事件不可用时只影响切换瞬间的配色，不影响主流程 */ })
    return () => { stop?.() }
  }, [])
  useEffect(() => {
    const handler = (event: KeyboardEvent) => {
      if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === 'k') {
        // 14#4：专注层 z90 完全遮挡搜索模态（z70），此时打开只会劫持键盘焦点。
        // 133#6：modal 为单值状态——任一 App 级弹层打开时再开搜索会直接顶替
        // （快速记录半填内容丢失）；补 !modal 守卫（页面级弹层经 hasOpenModal
        // 判定）。136#6：只读分享页不渲染 SearchLayer——写入 modal 状态会在
        // 返回应用后凭空弹出搜索层，补 page !== 'shared'
        if (!focusOpen && !modal && !hasOpenModal() && page !== 'shared') { event.preventDefault(); setModal('search') }
      }
      // P-072：IME 组字期间的 Esc 用于取消候选词，不得当作关闭手势——
      // Chromium 组字时派发的 keydown 带 isComposing=true（Enter 路径早有
      // 同款守卫），漏判会把弹层/专注层连同半填内容一起收起
      if (event.key === 'Escape' && !event.isComposing) {
        // 24#2：Esc 分层仲裁——Modal（含确认框）打开时交给弹层栈处理最顶层，
        // 专注层次之，最后才收起抽屉/移动导航/共享页，一次 Esc 只关一层。
        // 133#7：弹层判定改用 MODAL_STACK 真源——原先 .overlay 类名查询与
        // 弹层栈脱钩，自绘弹层/类名重构会让 Esc 穿透关错层
        if (hasOpenModal()) return
        if (focusOpen) { setFocusOpen(false); return }
        setMobileNav(false); exitShared()
      }
    }
    window.addEventListener('keydown', handler); return () => window.removeEventListener('keydown', handler)
  }, [exitShared, focusOpen, modal, page])
  const openFocus = (taskId?: number) => {
    // A-19：从任务行进入时可携带任务 id，专注秒计入任务桶参与取大——
    // 否则「自由专注 + 勾选任务」双来源双计（03#20 原场景）
    const requestedWorkspace = workspaceId
    focusTaskRef.current = taskId ?? null
    setFocusOpen(true)
    setFocusLoading(true)
    void reportsBackend.focus().then(overview => {
      if (focusWorkspaceRef.current === requestedWorkspace) setFocusSession(overview.active)
    }).catch(error => {
      if (focusWorkspaceRef.current === requestedWorkspace) reportBackendError(error)
    }).finally(() => {
      if (focusWorkspaceRef.current === requestedWorkspace) setFocusLoading(false)
    })
  }
  const toggleFocus = async () => {
    if (focusBusy) return
    const requestedWorkspace = focusWorkspaceRef.current
    setFocusBusy(true)
    try {
      const next = focusSession?.status === 'running' ? await reportsBackend.pauseFocus() : focusSession?.status === 'paused' ? await reportsBackend.resumeFocus() : await reportsBackend.startFocus(focusTaskRef.current, 25 * 60)
      if (focusWorkspaceRef.current === requestedWorkspace) setFocusSession(next)
    // P-093：同型缺口——恢复分支的 no_paused_focus/focus_active 是竞态码
    // （专注已在别处收尾或已恢复），按 isCancelRace 口径静默，不弹红色错误
    } catch (error) {
      if (focusWorkspaceRef.current === requestedWorkspace && !isCancelRace(error)) reportBackendError(error, 'write')
    } finally {
      if (focusWorkspaceRef.current === requestedWorkspace) setFocusBusy(false)
    }
  }
  const finishFocus = async (cancelled: boolean): Promise<FocusSession | null> => {
    if (!focusSession || focusBusy) return null
    const requestedWorkspace = focusWorkspaceRef.current
    setFocusBusy(true)
    try {
      const done = cancelled ? await reportsBackend.cancelFocus() : await reportsBackend.completeFocus()
      if (focusWorkspaceRef.current !== requestedWorkspace) return done
      setFocusSession(done)
      focusTaskRef.current = null
      notify(`${cancelled ? '已取消并保存' : '已完成'} ${done.actualSeconds} 秒真实专注`)
      return done
    } catch (error) {
      if (focusWorkspaceRef.current !== requestedWorkspace) return null
      // 19#2：会话已在别处收尾（并发完成/重启恢复）——本地作废，避免
      // 计时层每秒重试造成 1Hz 错误风暴
      const code = typeof error === 'object' && error !== null && 'code' in error ? String((error as { code?: unknown }).code) : ''
      if (code === 'no_active_focus') {
        setFocusSession(null)
        focusTaskRef.current = null
        notify('专注会话已结束')
        return null
      }
      reportBackendError(error, 'write')
      return null
    } finally {
      if (focusWorkspaceRef.current === requestedWorkspace) setFocusBusy(false)
    }
  }
  const resetFocus = async () => {
    const requestedWorkspace = focusWorkspaceRef.current
    if (focusSession && ['running', 'paused'].includes(focusSession.status) && !(await finishFocus(true))) return
    if (focusWorkspaceRef.current !== requestedWorkspace) return
    focusTaskRef.current = null
    setFocusSession(null)
  }
  // 140#2：App 级弹层的顶栏/侧栏入口与 Ctrl+K（133#6）同款守卫——原先
  // 直接 setModal 互相顶替，任一弹层半填中点另一入口会无确认卸载原弹层
  // （133#6 的守卫只覆盖了键盘路径）
  const openAppModal = (next: 'search' | 'quick' | 'activity') => {
    if (modal || hasOpenModal()) return
    setModal(next)
  }
  const navigate = (target: PageId) => {
    setPage(target); setExpandedNav(expandedParentFor(target)); window.location.hash = target; setMobileNav(false)
    // 24#7：系统级 prefers-reduced-motion 同样禁用平滑滚动——显式 behavior
    // 会覆盖 CSS 的 scroll-behavior，只看应用内偏好会让系统设置失效
    const systemReduced = window.matchMedia('(prefers-reduced-motion: reduce)').matches
    window.scrollTo({ top: 0, behavior: preferences.reducedMotion || systemReduced ? 'auto' : 'smooth' })
  }
  const activatePrimary = (id: PrimaryNavigationId) => {
    const section = visibleNavigation.find(item => item.id === id)
    if (!section) return
    setExpandedNav(id)
    navigate(workspaceLandingPage(section, workspacePages[id]))
  }
  const addQuick = async () => {
    // 43#1：busy 防抖——清空发生在 await 之后，双击/回车连击会经 inflight
    // 串行化落两条 id 不同的同标题记录（对照 Plan 页 addTask 的 busy 守卫）
    if (quickBusy || !quickTitle.trim()) return
    setQuickBusy(true)
    try {
      if (quickType === '任务') await setTasks(current => [...current, { id: localId(), title: quickTitle.trim(), subject: '快速记录', duration: 20, done: false, kind: '学习' }])
      // 19#3：updated 持久化 ISO 时间戳（渲染层格式化为相对时间），不再写入
      // 相对时间文案「刚刚」——那会让笔记永远显示"刚刚"
      else await setNotes(current => [{ id: localId(), title: quickTitle.trim(), excerpt: '通过全局快速记录创建。', tag: '复盘', updated: new Date().toISOString(), content: quickTitle.trim() }, ...current])
      notify(`${quickType}已保存`); setQuickTitle(''); setModal(null)
    } catch (error) { reportBackendError(error, 'write') } finally { setQuickBusy(false) }
  }
  const importAll = (path: string) => importBackup(path)
  const resetAll = async () => {
    const next = await resetApplication()
    notify('本地任务、笔记、资料、项目、草稿和偏好已清空')
    return next
  }
  const openSearchResult = (result: SearchResult) => {
    if (result.kind === 'node' && result.planId) {
      // 120#5：节点结果按标注落知识地图并定位选中——原先被 planId+stageId
      // 分支抢先跳学习空间，与结果的「知识节点」图标/副标题割裂
      setMapPlanId(result.planId)
      setMapNodeTarget({ planId: result.planId, nodeId: result.id, nonce: Date.now(), view: 'network' })
      navigate('map')
    } else if (result.planId && result.stageId) {
      setStudyTarget({ planId: result.planId, stageId: result.stageId, nonce: Date.now() })
      navigate('study')
    } else {
      navigate(result.page)
    }
    setModal(null)
  }
  const markAllRead = async () => {
    // 91#8：在途期间按钮保持可点会发出重复 mark_all_read
    if (notificationBusy) return
    setNotificationBusy(true)
    try {
      setNotifications(await engagementBackend.markAllRead())
      setModal(null)
      notify('通知已全部标为已读')
    } catch (error) { reportBackendError(error, 'write') } finally { setNotificationBusy(false) }
  }
  const readNotification = async (id: string, page: PageId) => {
    // 91#8：同上，重复 mark_read 会触发两次页面跳转造成列表闪烁
    if (notificationBusy) return
    setNotificationBusy(true)
    try {
      setNotifications(await engagementBackend.markRead(id))
      setModal(null)
      navigate(page)
    } catch (error) { reportBackendError(error, 'write') } finally { setNotificationBusy(false) }
  }
  const openNextAction = (next: NextAction) => {
    if (next.action === 'free') return
    const { target } = next
    if (target.page === 'study' && target.planId && target.stageId) {
      setStudyTarget({ planId: target.planId, stageId: target.stageId, nonce: Date.now(), autoStart: true })
    } else if (target.page === 'practice' && target.planId && target.stageId) {
      setPracticeTarget({ planId: target.planId, stageId: target.stageId, nodeId: target.nodeId ?? '', nonce: Date.now(), setId: target.setId, questionId: target.questionId, questionKind: target.questionKind, autoStart: true })
    } else if (target.page === 'reports' && target.planId && target.stageId) {
      setReportTarget({ planId: target.planId, stageId: target.stageId })
    }
    navigate(target.page)
  }
  const runCommandAction = (command: 'review' | 'continue') => {
    setModal(null)
    if (command === 'review') navigate('review')
    else if (homeNextAction && homeNextAction.action !== 'free') openNextAction(homeNextAction)
    else navigate('study')
  }
  const cancelBackgroundSync = async (id: string) => {
    if (backgroundBusy) return
    setBackgroundBusy(id)
    try {
      await syncBackend.cancel(id)
      notify('已请求取消同步，最终状态由后端保存')
      setBackgroundReload(current => current + 1)
    } catch (error) { reportBackendError(error, 'write') }
    finally { setBackgroundBusy('') }
  }
  const renderTeacher = (target: PageId) => <TeacherSnapshotPage page={target} workspaceId={workspaceId} gate={providerGate} onNavigate={navigate} notify={notify} setNotes={setNotes} onImportNotes={importNotes} onboarding={homeNextAction?.state === 'provider_missing' || homeNextAction?.state === 'plan_missing'} onProactiveGenerationChange={enabled => setPreferences(current => ({ ...current, proactiveGeneration: enabled }))} />
  const renderSettings = (advancedTab?: 'providers' | 'integrations') => <SettingsSnapshotPage preferences={preferences} setPreferences={setPreferences} onImport={importAll} onReset={resetAll} notify={notify} advancedTab={advancedTab} />
  const renderPage = () => {
    if (!gameUIEnabled && gamePageIds.has(page)) return <div className="page"><EmptyState title="激励层已隐藏" description="当前只显示学习主线。开启激励层入口后，可继续使用既有宠物、图鉴、秘境与祈愿存档。" action={<Button onClick={() => navigate('settings')}>前往设置开启</Button>} /></div>
    switch (page) {
      case 'today': return <Dashboard tasks={tasks} setTasks={setTasks} onNavigate={navigate} overview={homeSummary} nextAction={homeNextAction} onNextAction={openNextAction} summaryError={homeSummaryError} onRetrySummary={() => setSummaryReload(current => current + 1)} gameUIEnabled={gameUIEnabled} />
      case 'generator': return <PlanGenerator onNavigate={navigate} notify={notify} draftRef={generatorDraftRef} aiEnabled={providerGate.ready} />
      case 'plan': return <Plan setTasks={setTasks} onNavigate={navigate} notify={notify} focusPlanId={planTarget} onFocusConsumed={() => setPlanTarget(null)} growth={homeSummary} gameUIEnabled={gameUIEnabled} />
      case 'agent':
      case 'library':
      case 'wiki': return renderTeacher(page)
      // 104#1：学习空间「专注模式」入口原先绕过 openFocus（不拉取后端
      // 会话、不置 loading）——存在运行中会话时点「开始专注」撞
      // focus_active，且先按默认 25:00 渲染（91#6 要消除的场景）
      case 'study': return <StudyRoom target={studyTarget} onFocus={() => openFocus()} onNavigate={navigate} onPractice={(planId, stageId, nodeId) => { setPracticeTarget({ planId, stageId, nodeId, nonce: Date.now(), autoStart: true }); navigate('practice') }} notify={notify} onTargetConsumed={() => setStudyTarget(null)} />
      case 'map': return <KnowledgeMap onNavigate={navigate} notify={notify} initialPlanId={mapPlanId} focusTarget={mapNodeTarget} onFocusConsumed={() => setMapNodeTarget(null)} onStudy={(planId, stageId) => { setStudyTarget({ planId, stageId, nonce: Date.now() }); navigate('study') }} onPractice={(planId, stageId, nodeId) => { setPracticeTarget({ planId, stageId, nodeId, nonce: Date.now() }); navigate('practice') }} />
      case 'practice': return <Practice notify={notify} target={practiceTarget} onTargetConsumed={() => setPracticeTarget(null)} onNavigate={navigate} onStudy={(planId, stageId) => { setStudyTarget({ planId, stageId, nonce: Date.now() }); navigate('study') }} onOpenNetwork={(questionId, planId) => { setMapPlanId(planId); setMapNodeTarget({ planId, nodeId: '', nonce: Date.now(), view: 'network', questionId }); navigate('map') }} />
      case 'review': return <Review notify={notify} onNavigate={navigate} />
      case 'dungeon': return <Dungeon notify={notify} onNavigate={navigate} />
      case 'gacha': return <GachaShop notify={notify} onNavigate={navigate} />
      case 'collection': return <Collection notify={notify} onNavigate={navigate} />
      case 'nursery': return <Nursery notify={notify} onNavigate={navigate} />
      case 'projects': return <Projects projects={projects} setProjects={setProjects} onNavigateMap={planId => { setMapPlanId(planId); navigate('map') }} notify={notify} />
      case 'reports': return <Reports notify={notify} target={reportTarget} onTargetConsumed={() => setReportTarget(null)} onOpenPlan={planId => { setPlanTarget(planId); navigate('plan') }} activity={homeSummary} />
      case 'community': return <Community notify={notify} onNavigate={navigate} gameUIEnabled={gameUIEnabled} />
      case 'forum': return <Forum notify={notify} onNavigate={navigate} />
      case 'settings': return renderSettings()
      case 'providers':
      case 'integrations': return renderSettings(page)
    }
  }

  if (page === 'shared') {
    return <div className="shared-screen">
      <header className="shared-topbar"><BrandMark /><strong>知舟 · 只读分享预览</strong><Button variant="secondary" size="sm" onClick={exitShared}><X size={15} />返回应用</Button></header>
      <SharedPlan token={new URLSearchParams(window.location.search).get('share')} />
    </div>
  }

  if (startupError) {
    return <main className="page-loading startup-recovery"><h1>本地数据或实时连接打开失败</h1><p role="alert">{startupError}</p><DataDirectoryPanel /><ToastStack toasts={toasts} onClose={dismissToast} /></main>
  }
  if (loginRequired) {
    return <main className="page-loading access-gate"><h1>选择本地用户</h1><p>会话已过期或尚未建立。请选择本地身份，继续进入对应的学习工作区。</p><div className="surface access-gate-panel"><SecurityPanel notify={notify} /></div><ToastStack toasts={toasts} onClose={dismissToast} /></main>
  }
  if (!ready) {
    return <main className="page-loading" role="status"><LoaderMark />正在打开本地学习数据…<ToastStack toasts={toasts} onClose={dismissToast} /></main>
  }

  return <div className={`app-shell ${page === 'study' ? 'study-mode' : ''}`}>
    <a className="skip-link" href="#main-content" onClick={event => { event.preventDefault(); document.getElementById('main-content')?.focus() }}>跳到主要内容</a>
    {mobileNav && <button className="nav-backdrop" aria-label="关闭导航" onClick={() => setMobileNav(false)} />}
    <aside id="app-sidebar" className={`sidebar ${mobileNav ? 'is-open' : ''}`}>
      <div className="brand"><BrandMark /><div><strong>知舟</strong><span>个人学习操作系统</span></div><IconButton label="关闭导航" className="mobile-close" onClick={() => setMobileNav(false)}><X size={19} /></IconButton></div>
      <nav className="main-nav" aria-label="主导航">{visibleNavigation.map(section => {
        const Icon = primaryIcons[section.id]
        const active = primaryForPage(page) === section.id
        const expandable = section.groups.length > 0
        const expanded = expandedNav === section.id
        return <section className={`nav-primary ${active ? 'is-active' : ''}`} key={section.id}>
          <div className={`nav-primary-row ${expandable ? 'has-expand' : ''}`}>
            <button
              className={`nav-primary-button ${active ? 'active' : ''}`}
              aria-current={section.page && page === section.page ? 'page' : undefined}
              onClick={() => activatePrimary(section.id)}
            >
              <Icon size={19} /><span>{section.label}</span>
              {section.id === 'learning' && reviewUnread > 0 && <i>{reviewUnread}</i>}
            </button>
            {expandable && <button className="nav-expand-button" aria-label={`${expanded ? '收起' : '展开'}${section.label}栏目`} aria-expanded={expanded} aria-controls={`nav-children-${section.id}`} onClick={() => setExpandedNav(current => current === section.id ? null : section.id)}><ChevronDown size={15} className={expanded ? 'nav-chevron is-open' : 'nav-chevron'} /></button>}
          </div>
          {expanded && <div className="nav-children" id={`nav-children-${section.id}`}>
            {section.groups.map(group => <div className="nav-group" key={group.label}>
              <span className="nav-label">{group.label}</span>
              {group.items.map(item => <button key={item.page} className={`nav-detail-button ${page === item.page ? 'active' : ''}`} aria-current={page === item.page ? 'page' : undefined} onClick={() => navigate(item.page)}>
                <ChevronRight size={14} /><span>{item.label}</span>{item.page === 'review' && reviewUnread > 0 && <i>{reviewUnread}</i>}
              </button>)}
            </div>)}
          </div>}
        </section>
      })}</nav>
      <div className="sidebar-bottom"><button className={page === 'settings' ? 'active' : ''} aria-current={page === 'settings' ? 'page' : undefined} onClick={() => navigate('settings')}><SettingsIcon size={18} /><span>设置与偏好</span></button><div className="sidebar-profile"><span>{(homeSummary?.name || '本').slice(0, 1)}</span><div><strong>{homeSummary?.name || '本地学习者'}</strong><small>连续学习 {homeSummary?.streak ?? 0} 天</small></div><button aria-label="个人设置" onClick={() => navigate('settings')}><MoreHorizontal size={18} /></button></div></div>
    </aside>

    <div className="app-main">
      <header className="topbar"><div className="topbar-left"><IconButton label="打开导航" className="mobile-menu" onClick={() => setMobileNav(true)}><Menu size={20} /></IconButton><button className="global-search" onClick={() => openAppModal('search')}><Search size={17} /><span>搜索、新建或继续…</span><kbd>Ctrl + K</kbd></button></div><div className="topbar-actions"><button className="quick-add" onClick={() => openAppModal('quick')}><Plus size={18} /><span>快速记录</span></button><IconButton label={preferences.theme === 'light' ? '切换深色模式' : '切换明亮模式'} onClick={() => setPreferences(current => ({ ...current, theme: current.theme === 'light' ? 'dark' : 'light' }))}  /* 35#5：updater 形态——渲染闭包整对象会被排队写入整体覆盖（32#13 同型） */>{preferences.theme === 'light' ? <Moon size={18} /> : <Sun size={18} />}</IconButton><IconButton label="活动中心" className="notification-button" onClick={() => { setActivityTab('notifications'); openAppModal('activity') }}><Bell size={18} />{notifications && notifications.unreadCount > 0 && <i>{notifications.unreadCount}</i>}</IconButton><Button variant="secondary" size="sm" className="ask-agent" onClick={() => providerGate.ready ? navigate('agent') : navigate('providers')} title={modelTasks > 0 ? `${modelTasks} 个模型请求进行中（Agent 每步模型调用同时计数），点击打开方舟老师；运行中的任务可在 Agent 任务中心查看或取消` : undefined}>{modelTasks > 0 && <span className="live-dot" aria-hidden="true" />}<Sparkles size={16} />问知舟</Button></div></header>
      {/* P-001：数据目录缺失提示的全局横幅——启动错误页与设置页之外的
          正常运行路径也要能看到，否则用户只见到一个空工作区 */}
      <DataDirectoryNotice onOpenSettings={() => navigate('settings')} />
      <main id="main-content" className="main-content" tabIndex={-1}><Suspense fallback={<div className="page-loading" role="status"><LoaderMark />正在加载学习工作区…</div>}><PageErrorBoundary key={`${workspaceId}:${primaryForPage(page) === 'mentor' ? 'mentor' : page}`}>{renderPage()}</PageErrorBoundary></Suspense></main>
      {gameUIEnabled && rewardToasts.length > 0 && <div className="reward-stack" aria-live="polite">{rewardToasts.map(item => <button key={item.id} className={`reward-toast reward-${item.kind}`} onClick={() => navigate('nursery')}><strong>{item.kind === 'essence' ? '源能' : item.kind === 'vitality' ? '能量' : item.kind} +{item.amount}</strong><small>点击前往方舟培育舱</small></button>)}</div>}
      {gameUIEnabled && rewardMissed && <div className="reward-missed" role="status">有奖励未能入账，已记录；学习记录不受影响。<button onClick={() => setRewardMissed(false)}>知道了</button></div>}
    </div>

    <nav className="mobile-bottom-nav" aria-label="移动端快捷导航"><button className={page === 'today' ? 'active' : ''} aria-current={page === 'today' ? 'page' : undefined} onClick={() => navigate('today')}><Home size={20} /><span>今日</span></button><button className={primaryForPage(page) === 'learning' ? 'active' : ''} onClick={() => activatePrimary('learning')}><BookOpen size={20} /><span>学习</span></button><button className="bottom-search" onClick={() => openAppModal('search')}><Search size={20} /><span>搜索</span></button><button onClick={() => setMobileNav(true)} aria-expanded={mobileNav} aria-controls="app-sidebar"><Menu size={20} /><span>全部</span></button></nav>


    <SearchLayer key={workspaceId} open={modal === 'search'} onClose={() => setModal(null)} onOpenResult={openSearchResult} onOpenQuick={(type = '任务') => { setQuickType(type); setModal('quick') }} onCommand={runCommandAction} gameUIEnabled={gameUIEnabled} />
    <Modal open={modal === 'quick'} onClose={() => setModal(null)} title="搜索与快速记录">
      <div className="command-mode" aria-label="操作模式"><button onClick={() => setModal('search')}>搜索</button><button className="active" aria-pressed="true">快速记录</button></div>
      <div className="form-stack"><div className="segmented">{['任务', '笔记'].map(item => <button className={quickType === item ? 'active' : ''} aria-pressed={quickType === item} key={item} onClick={() => setQuickType(item)}>{item}</button>)}</div><label>{quickType === '任务' ? '要做什么？' : '想记下什么？'}<input autoFocus value={quickTitle} onChange={e => setQuickTitle(clampToBytes(e.target.value, 500))} onKeyDown={e => { if (e.key === 'Enter' && !e.nativeEvent.isComposing) void addQuick() }} placeholder={quickType === '任务' ? '例如：复习递归错题' : '例如：先验概率决定判断的起点'} /></label><p className="form-help">{quickType === '任务' ? '将加入今日任务，之后可在共育航线中调整。' : '将保存到共学笔记，标签为「复盘」。'}</p><Button onClick={() => void addQuick()} disabled={quickBusy || !quickTitle.trim()}>{quickBusy ? '正在保存…' : `保存${quickType}`}</Button></div>
    </Modal>
    <Modal open={modal === 'activity'} onClose={() => setModal(null)} title="活动中心">
      {importProgress && <div className="activity-inline-progress" role="status"><LoaderCircle size={16} className="spin" /><span>{importProgress}</span><small>离开本页不会取消导入</small></div>}
      <div className="segmented activity-tabs"><button className={activityTab === 'notifications' ? 'active' : ''} aria-pressed={activityTab === 'notifications'} onClick={() => setActivityTab('notifications')}>通知与提醒</button><button className={activityTab === 'tasks' ? 'active' : ''} aria-pressed={activityTab === 'tasks'} onClick={() => setActivityTab('tasks')}>Agent 任务{modelTasks > 0 ? `（${modelTasks}）` : ''}</button><button className={activityTab === 'background' ? 'active' : ''} aria-pressed={activityTab === 'background'} onClick={() => setActivityTab('background')}>后台任务</button></div>
      {activityTab === 'notifications' ? <>
        {notificationsError && <div className="form-error" role="alert"><span>{notificationsError}</span><Button variant="ghost" size="sm" onClick={() => { setNotificationsError(''); void loadNotifications() }}>重新读取</Button></div>}
        {notifications?.suppressed && <p className="form-help">当前处于免打扰时段；通知仍保留在中心，不主动弹出提醒。</p>}
        <div className="notification-list">{notifications?.items.map(item => <button key={item.id} disabled={notificationBusy} onClick={() => void readNotification(item.id, item.page)}><span className="notification-icon"><Bell size={18} /></span><div><strong>{item.title}</strong><p>{item.body}</p><small>{new Date(item.createdAt).toLocaleString()} · {item.readAt ? '已读' : '未读'}</small></div></button>)}{notifications && !notifications.items.length && <div className="search-empty">当前没有真实通知。到期复习、计划和预约会在这里出现。</div>}{!notifications && !notificationsError && <div className="search-empty">正在读取真实通知…</div>}</div><Button variant="ghost" disabled={!notifications || notifications.unreadCount === 0 || notificationBusy} onClick={() => void markAllRead()}><Check size={16} />全部标为已读</Button>
      </> : activityTab === 'tasks' ? <AgentTaskCenter notify={notify} /> : <div className="activity-background"><div className="activity-background-head"><strong>真实后台状态</strong><Button variant="ghost" size="sm" onClick={() => setBackgroundReload(current => current + 1)}>刷新</Button></div>{backgroundError && <div className="form-error" role="alert">{backgroundError}</div>}<section><h3>资料导入</h3><p>{importProgress || '当前没有进行中的批量导入；已有资料不受影响。'}</p></section><section><h3>提前生成</h3>{proactiveActivity ? <><p>今日已生成 {proactiveActivity.usedLectureUnits} 个讲义单元、{proactiveActivity.usedPracticeQuestions} 道练习题。</p>{proactiveActivity.jobs.map(job => <div className="activity-job" key={`${job.kind}-${job.planId}-${job.stageId}`}><span>{job.kind === 'lecture' ? '讲义' : '练习'} · {job.planId} / {job.stageId}</span><Badge tone={job.status === 'failed' ? 'amber' : 'neutral'}>{activityStatusNames[job.status] ?? job.status}</Badge>{job.error && <small>{job.error}</small>}</div>)}{!proactiveActivity.jobs.length && <p className="form-help">当前没有待处理的提前生成任务。</p>}</> : <p>正在读取提前生成状态…</p>}</section><section><h3>同步</h3>{syncActivity ? <>{!syncActivity.config && <p>尚未配置同步；本地学习不受影响。</p>}{syncActivity.nextAutoSyncAt && <p>下次自动同步：{new Date(syncActivity.nextAutoSyncAt).toLocaleString()}</p>}{syncActivity.jobs.slice(0, 5).map(job => <div className="activity-job" key={job.id}><span>{syncKindNames[job.kind] ?? job.kind} · {new Date(job.updatedAt).toLocaleString()}</span><Badge tone={job.status === 'failed' ? 'amber' : 'neutral'}>{activityStatusNames[job.status] ?? job.status}</Badge>{job.error && <small>{job.error.code}：{job.error.message}</small>}{['running', 'cancelling'].includes(job.status) && <Button variant="ghost" size="sm" disabled={backgroundBusy === job.id || job.status === 'cancelling'} onClick={() => void cancelBackgroundSync(job.id)}>请求取消</Button>}</div>)}{!syncActivity.jobs.length && syncActivity.config && <p className="form-help">尚无同步任务。</p>}</> : <p>正在读取同步状态…</p>}</section></div>}
    </Modal>

    {focusOpen && <FocusLayer
      session={focusSession}
      tasks={tasks}
      busy={focusBusy}
      loading={focusLoading}
      onToggle={() => void toggleFocus()}
      onFinish={finishFocus}
      onReset={() => setFocusResetOpen(true)}
      onExit={() => setFocusOpen(false)}
    />}
    <ConfirmDialog
      open={focusResetOpen}
      onClose={() => setFocusResetOpen(false)}
      onConfirm={() => { setFocusResetOpen(false); void resetFocus() }}
      title="取消当前专注并重置？"
      description="剩余计划时长将作废（已发生的专注秒数会保留），且无法恢复本次时段，需要从头重新开始。"
      confirmLabel="取消并重置"
    />
    {/* P-122：导入进度胶囊与 toast 栈原共用同一固定锚点，同时出现时完全重叠；
        两者同放入底部固定容器纵向排列（胶囊在下、toast 在上） */}
    <div className="bottom-overlay">
      {importProgress && modal !== 'activity' && <div className="import-progress" role="status" aria-live="polite"><LoaderCircle size={15} className="spin" />{importProgress}</div>}
      <ToastStack toasts={toasts} onClose={dismissToast} />
    </div>
  </div>
}

function TeacherSnapshotPage(props: Omit<ComponentProps<typeof ArkTeacher>, 'notes' | 'resources'>) {
  const notes = useSnapshotSlice('notes')
  const resources = useSnapshotSlice('resources')
  return <ArkTeacher {...props} notes={notes} resources={resources} />
}

function SettingsSnapshotPage(props: Omit<ComponentProps<typeof Settings>, 'counts'>) {
  const tasks = useSnapshotSlice('tasks')
  const notes = useSnapshotSlice('notes')
  const resources = useSnapshotSlice('resources')
  const projects = useSnapshotSlice('projects')
  const counts = useMemo(() => ({ tasks: tasks.length, notes: notes.length, resources: resources.length, projects: projects.length }), [tasks, notes, resources, projects])
  return <Settings {...props} counts={counts} />
}

function LoaderMark() { return <span className="loader-mark" aria-hidden="true" /> }

// 136#4：页面级错误边界——原先全仓只有 main.tsx 顶层一个（信息项 14 已知
// 设计），任一页面 render 抛错或懒加载 chunk 失败时 React 卸载整树：侧栏、
// 其余页面与全部未持久化本地 UI 状态（社区回复草稿、快速记录半填内容）一并
// 丢失，只剩整应用错误页；此处只替换当前页，侧栏导航保持可用。key={page}
// 使切页即换新边界实例——离开出错页自动恢复，不带错误态跨页
class PageErrorBoundary extends Component<{ children: ReactNode }, { failed: boolean; message: string }> {
  state = { failed: false, message: '' }
  static getDerivedStateFromError(error: unknown) {
    // P-130：生产构建的 React 内部错误是压缩串，原样展示只剩英文错误码
    // 评审 NEW：失败标志独立于文案——用 message 真值判定是否渲染兜底页时，
    // 错误描述为空串则状态仍为空值，边界重新渲染子树并再次抛错，本页兜底页
    // 不出现，错误继续上抛到顶层边界（整应用错误页）
    return { failed: true, message: readableErrorMessage(error) }
  }
  componentDidCatch(error: unknown) {
    console.error('页面渲染失败', error)
  }
  render() {
    if (this.state.failed) {
      return <div className="page-loading" role="alert" style={{ minHeight: '60vh' }}>
        <h1>本页遇到问题</h1>
        <p>{this.state.message}</p>
        <p>其他页面不受影响，可从左侧导航离开；重试不清除已保存的数据。</p>
        <div style={{ display: 'flex', gap: 8, justifyContent: 'center' }}>
          <Button variant="secondary" onClick={() => this.setState({ failed: false, message: '' })}>重试本页</Button>
          <Button variant="ghost" onClick={() => window.location.reload()}>重新加载应用</Button>
        </div>
      </div>
    }
    return this.props.children
  }
}

function SearchResultIcon({ kind }: { kind: string }) {
  const icons: Record<string, LucideIcon> = { note: FileText, material: BookOpen, node: Map, plan: CalendarDays, task: ListChecks, project: FolderKanban }
  const Icon = icons[kind] || Search
  return <Icon size={18} />
}

function Highlight({ text, query }: { text: string; query: string }) {
  if (!query.trim()) return <>{text}</>
  const parts = text.split(new RegExp(`(${query.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')})`, 'ig'))
  return <>{parts.map((part, index) => part.toLowerCase() === query.toLowerCase() ? <mark key={index}>{part}</mark> : part)}</>
}

// 多槽错误/成功提示堆叠（A-10）：并发后端错误各自可见，互不覆盖
function ToastStack({ toasts, onClose }: { toasts: { id: number; message: string; tone: 'info' | 'error' }[]; onClose: (id: number) => void }) {
  if (!toasts.length) return null
  return <div className="toast-stack">{toasts.map(toast => <div key={toast.id} className={`toast ${toast.tone === 'error' ? 'toast-error' : ''}`} role={toast.tone === 'error' ? 'alert' : 'status'}>{toast.tone === 'error' ? <CircleAlert size={17} /> : <Check size={17} />}<span>{toast.message}</span><button aria-label="关闭提示" onClick={() => onClose(toast.id)}><X size={15} /></button></div>)}</div>
}

// 专注层独立组件（14#10）：计时器每秒只重渲染本层，
// 不再驱动整个 App reconcile；焦点圈禁也在此接线
function FocusLayer({ session, tasks, busy, loading = false, onToggle, onFinish, onReset, onExit }: {
  session: FocusSession | null
  tasks: Task[]
  busy: boolean
  loading?: boolean
  onToggle: () => void
  onFinish: (cancelled: boolean) => Promise<FocusSession | null>
  onReset: () => void
  onExit: () => void
}) {
  const [seconds, setSeconds] = useState(session?.remainingSeconds ?? 25 * 60)
  const ref = useRef<HTMLDivElement>(null)
  // 19#2：自动收尾只尝试一次——完成请求持久性失败时不再每秒重试+
  // 每秒错误 toast（1Hz 风暴），失败后由手动按钮接管；新会话重置标记
  const autoFinishedRef = useRef(false)
  // 76#4：onFinish 经 ref 取最新——deps 含每次渲染新建的函数会使 interval
  // 反复重建（清掉重 tick），事件/toast 密集期倒计时相位抖动可感。
  // 82#1：ref 必须在组件顶层声明——76#4 原把 useRef 放进 effect 回调，
  // running 会话下在渲染上下文外调 Hook，React 18 的 passive effect 期
  // dispatcher 直接抛 Invalid hook call，专注层一启动即被 ErrorBoundary
  // 整树替换
  const finishRef = useRef(onFinish)
  finishRef.current = onFinish
  // 128#5：busy 经 ref 供 tick 读取——依赖数组收敛到 session 后闭包值
  // 不再随操作翻转重建 interval（相位漂移），auto-finish 守卫仍读最新值
  const busyRef = useRef(busy)
  busyRef.current = busy
  useFocusContainment(ref, true)
  useEffect(() => {
    setSeconds(session ? session.remainingSeconds : 25 * 60)
    autoFinishedRef.current = false
  }, [session])
  useEffect(() => {
    if (session?.status !== 'running') return
    const tick = () => {
      const remaining = Math.max(0, session.plannedSeconds - Math.floor((Date.now() - Date.parse(session.startedAt)) / 1000))
      setSeconds(remaining)
      if (remaining === 0 && !busyRef.current && !autoFinishedRef.current) {
        autoFinishedRef.current = true
        void finishRef.current(false)
      }
    }
    tick()
    const timer = window.setInterval(tick, 1000)
    return () => window.clearInterval(timer)
    // eslint-disable-next-line react-hooks/exhaustive-deps -- busy 经 busyRef 读取（128#5），依赖收敛到 session 不随操作翻转重建相位
  }, [session])
  const minutes = Math.floor(seconds / 60).toString().padStart(2, '0')
  const display = (seconds % 60).toString().padStart(2, '0')
  return <div className="focus-overlay" role="dialog" aria-modal="true" aria-label="专注学习" tabIndex={-1} ref={ref}><div className="focus-top"><div><BrandMark /><span>知舟 · 专注空间</span></div><IconButton label="退出专注" onClick={onExit}><X size={22} /></IconButton></div><div className="focus-content"><p>当前任务</p><h2>{session?.taskId ? tasks.find(task => task.id === session.taskId)?.title || `任务 #${session.taskId}` : '自由专注'}</h2>{loading && !session ? <div className="focus-timer" role="status">正在恢复专注状态…</div> : <div className="focus-timer" role="timer" aria-label={`专注计时 ${minutes} 分 ${display} 秒`}><span>{minutes}</span><i>:</i><span>{display}</span></div>}<div className="focus-actions"><Button variant="light" size="lg" disabled={busy || loading} onClick={onToggle}>{session?.status === 'running' ? <Pause size={20} /> : <Play size={20} />}{session?.status === 'running' ? '暂停' : session?.status === 'paused' ? '继续专注' : '开始专注'}</Button><Button variant="light" disabled={busy || !session || !['running', 'paused'].includes(session.status)} onClick={() => void onFinish(false)}>结束并保存</Button>{/* 104#9：恢复 loading 期 session 为 null，重置确认后是空操作——禁用 */}
<IconButton label="取消当前专注并重置" disabled={busy || (loading && !session)} onClick={onReset}><TimerReset size={21} /></IconButton></div><span className="focus-quote">一次只做好一件事。计时、暂停和完成都由原生后端保存。</span></div><button className="focus-exit" onClick={onExit}>Esc 退出专注</button></div>
}

// 全局搜索独立组件（14#11）：输入 state 只重渲染弹层，
// 击键不再整页 reconcile
function SearchLayer({ open, onClose, onOpenResult, onOpenQuick, onCommand, gameUIEnabled }: {
  open: boolean
  onClose: () => void
  onOpenResult: (result: SearchResult) => void
  onOpenQuick: (type?: '任务' | '笔记') => void
  onCommand: (command: 'review' | 'continue') => void
  gameUIEnabled: boolean
}) {
  const [query, setQuery] = useState('')
  const [results, setResults] = useState<SearchResult[]>([])
  const [searching, setSearching] = useState(false)
  const [error, setError] = useState('')
  // 20#9：键盘导航——↵ 角标暗示 Enter 打开，补上下方向键选择与高亮
  const [activeIndex, setActiveIndex] = useState(0)
  useEffect(() => {
    let active = true
    // 空查询直接给本地页面快捷入口，不发 IPC；有词时 120ms 去抖后走后端全文检索
    if (!query.trim()) { setResults(quickPages.filter(result => gameUIEnabled || !gamePageIds.has(result.page))); setSearching(false); setError(''); return }
    const timer = window.setTimeout(() => {
      setSearching(true)
      setError('')
      void engagementBackend.search(query).then(next => {
        if (active) setResults(next.filter(result => gameUIEnabled || !gamePageIds.has(result.page)))
      }).catch(cause => {
        if (active) { setError(backendErrorMessage(cause)); reportBackendError(cause) }
      }).finally(() => { if (active) setSearching(false) })
    }, 120)
    return () => { active = false; window.clearTimeout(timer) }
  }, [query, gameUIEnabled])
  useEffect(() => { setActiveIndex(0) }, [results])
  const openResult = (result: SearchResult) => { setQuery(''); onOpenResult(result) }
  // P-161：↑↓ 移动的高亮原先只有视觉底色（.active），读屏既不知道当前
  // 选中项，Enter 打开的目标也不可预知。按 ARIA 组合框模式补齐——
  // 输入框 role=combobox + aria-activedescendant，结果容器 role=listbox，
  // 每条结果 role=option + aria-selected；焦点仍留在输入框
  const activeResult = results[activeIndex]
  const onKeyDown = (event: React.KeyboardEvent<HTMLInputElement>) => {
    if (!results.length) return
    // 68#3：IME 组字期间 ↑↓ 用于选候选词，不挪动结果高亮（Enter 已有同款守卫）
    if (event.nativeEvent.isComposing) return
    if (event.key === 'ArrowDown') { event.preventDefault(); setActiveIndex(index => (index + 1) % results.length) }
    else if (event.key === 'ArrowUp') { event.preventDefault(); setActiveIndex(index => (index - 1 + results.length) % results.length) }
    else if (event.key === 'Enter' && !event.nativeEvent.isComposing) { event.preventDefault(); openResult(results[activeIndex] ?? results[0]) }
  }
  return <Modal open={open} onClose={() => { onClose(); setQuery('') }} title="搜索与快速记录">
    <div className="command-mode" aria-label="操作模式"><button className="active" aria-pressed="true">搜索</button><button onClick={() => onOpenQuick()}>快速记录</button></div>
    <div className="command-search"><Search size={20} /><input autoFocus role="combobox" aria-label="全局搜索" aria-expanded={results.length > 0} aria-controls="global-search-results" aria-autocomplete="list" aria-activedescendant={activeResult ? `global-search-option-${activeIndex}` : undefined} value={query} onChange={e => setQuery(clampToBytes(e.target.value, 200))} onKeyDown={onKeyDown} placeholder="输入页面、笔记、任务或知识节点…" /></div>{/* 120#12：结果数变化对读屏可见（焦点留在输入框，↑↓/Enter 键盘导航可发现）。121#10：live region 常驻只变文本——region 与内容同挂载的首播（0→N）常被读屏静默；空查询（quickPages 快捷入口）不播计数。P-161：补播当前选中项——aria-activedescendant 并非所有读屏都播报 */}
    <span className="visually-hidden" aria-live="polite">{query.trim() ? `${results.length} 条结果，↑↓ 选择，Enter 打开${activeResult ? `，当前选中「${activeResult.title}」` : ''}` : ''}</span>
    <div className="command-results" id="global-search-results" role={results.length ? 'listbox' : undefined} aria-label="搜索结果">{results.length ? results.map((result, index) => <button key={`${result.kind}-${result.id}`} id={`global-search-option-${index}`} role="option" aria-selected={index === activeIndex} className={index === activeIndex ? 'active' : ''} onMouseEnter={() => setActiveIndex(index)} onClick={() => openResult(result)}><SearchResultIcon kind={result.kind} /><div><strong><Highlight text={result.title} query={query} /></strong><span>{result.subtitle}</span></div><span aria-hidden="true">↵</span></button>) : <div className="search-empty" role={error ? 'alert' : undefined}>{searching ? '正在检索真实工作区…' : error || '没有找到匹配结果，请尝试其他关键词。'}</div>}</div>{!query.trim() && <div className="command-quick-actions" aria-label="快捷操作"><button onClick={() => onOpenQuick('任务')}><Plus size={15} />新建任务</button><button onClick={() => onOpenQuick('笔记')}><FileText size={15} />新建笔记</button><button onClick={() => onCommand('review')}><BookOpen size={15} />开始复习</button><button onClick={() => onCommand('continue')}><Play size={15} />继续学习</button></div>}<div className="command-hint"><Command size={14} />搜索全部真实内容，也可直接新建或继续学习。↑↓ 选择、Enter 打开、Esc 关闭</div>
  </Modal>
}
