import { useCallback, useEffect, useRef, useState } from 'react'
import { AlertTriangle, ArrowDownToLine, ArrowRight, CalendarRange, Check, ChevronLeft, ChevronRight, CircleAlert, Clock3, LoaderCircle, Plus, RefreshCw, Share2, SlidersHorizontal, Sparkles, Target, Trash2 } from '../components/icons'
import type { PageId, Task } from '../data'
import { Badge, Button, ConfirmDialog, EmptyState, Modal, ProgressBar, SectionHeader } from '../components/UI'
import ExportCenter from '../components/ExportCenter'
import SharePlanDialog from '../components/SharePlanDialog'
import { backendErrorMessage, onBackendEvent, reportBackendError } from '../backend/client'
import type { WriteReceipt } from '../backend/client'
import { localId } from '../ids'
import { localShareUrl } from '../backend/sharing'
import { planningBackend } from '../backend/planning'
import type { PlanAlternative, PlanOverview, ScheduleEvent } from '../backend/planning'
import { clampToBytes } from '../limits'
import { statusName } from '../status'
import type { DashboardOverview } from '../backend/engagement'

const weekDays = ['周一', '周二', '周三', '周四', '周五', '周六', '周日']
// P-133：排期日期上限——后端排期周需「周一起点 + 7 天」仍可表示
// （planning/mod.rs 的 week_bounds），time 未启用 large-dates，可表示的
// 最大日期是 9999-12-31。9999-12-27 是周一，其所在周起点 +7 天越过上限，
// 故最后一个可用日期是 9999-12-26（周日，所在周起于 9999-12-20）。
const SCHEDULE_MAX_DATE = '9999-12-26'
function localDate(date: Date) {
  return `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, '0')}-${String(date.getDate()).padStart(2, '0')}`
}
function currentMonday() {
  const date = new Date()
  date.setHours(12, 0, 0, 0)
  date.setDate(date.getDate() - (date.getDay() + 6) % 7)
  return localDate(date)
}
function shiftWeek(start: string, amount: number) {
  const date = new Date(`${start}T12:00:00`)
  date.setDate(date.getDate() + amount * 7)
  return localDate(date)
}

export default function Plan({ setTasks, onNavigate, notify, focusPlanId, onFocusConsumed, growth, gameUIEnabled }: { setTasks: (tasks: Task[] | ((current: Task[]) => Task[])) => Promise<WriteReceipt>; onNavigate: (page: PageId) => void; notify: (message: string) => void; focusPlanId?: string | null; onFocusConsumed?: () => void; growth?: DashboardOverview | null; gameUIEnabled: boolean }) {
  const [overview, setOverview] = useState<PlanOverview | null>(null)
  const [weekStart, setWeekStart] = useState(currentMonday)
  const [busy, setBusy] = useState('')
  const [error, setError] = useState('')
  // P-109：overview 读取失败单独成态——原先与写操作错误共用 error，
  // 首读在途（overview 仍为 null）时目标区落入「尚未创建学习方案」空态，
  // 首读失败时错误横幅与该空态同时呈现，两处信号互相矛盾
  const [loadError, setLoadError] = useState('')
  const [addOpen, setAddOpen] = useState(false)
  const [goalOpen, setGoalOpen] = useState(false)
  const [alternativesOpen, setAlternativesOpen] = useState(false)
  const [alternatives, setAlternatives] = useState<PlanAlternative[]>([])
  const [selectedTask, setSelectedTask] = useState<ScheduleEvent | null>(null)
  const [taskDate, setTaskDate] = useState('')
  const [deleteTaskOpen, setDeleteTaskOpen] = useState(false)
  const [title, setTitle] = useState('')
  const [subject, setSubject] = useState('')
  const [duration, setDuration] = useState(30)
  const [newTaskDate, setNewTaskDate] = useState(localDate(new Date()))
  const [goal, setGoal] = useState('')
  const [deadline, setDeadline] = useState('')
  const [weeklyHours, setWeeklyHours] = useState(15)
  const [level, setLevel] = useState('')
  const [exportOpen, setExportOpen] = useState(false)
  const [shareOpen, setShareOpen] = useState(false)
  // 43#5：强度 segmented 外观是筛选、行为是覆盖性重排——点击先落确认层
  const [intensityTarget, setIntensityTarget] = useState<string | null>(null)
  // P-138：报告页按方案打开时的查看目标——非空时周历与写操作都针对该方案，
  // 为空时沿用后端 adopted-first 口径（当前采用方案）。首值取 focusPlanId：
  // 从报告页直接进入时首读就是所点方案，不先闪一次当前采用方案
  const [viewPlanId, setViewPlanId] = useState<string | null>(focusPlanId ?? null)
  const plan = overview?.plan ?? null
  const ready = Boolean(plan?.result && ['done', 'degraded'].includes(plan.status))
  const progress = overview?.stages.length ? Math.round(overview.stages.filter(stage => stage.completed).length / overview.stages.length * 100) : 0
  const load = overview?.loadPercent ?? 0
  const loadText = load > 100 ? '超出每周可投入时间' : load >= 75 ? '接近每周投入上限' : '仍有可安排的余量'
  const activePet = growth?.gamePets.find(pet => pet.active) ?? growth?.gamePets[0] ?? null

  // 51#2：序号守卫——快速翻周/事件并发时，后到的旧周响应不再覆盖新周视图
  const refreshSeq = useRef(0)
  // 70#2：默认周从 ref 取最新——写路径补偿刷新若捕获旧渲染闭包（applyIntensity
  // 在途时用户翻周），旧闭包 refresh() 会以 W1 请求并以更新的序号通过 51#2 守卫，
  // 造成表头 W2、内容 W1 且无自愈的错周视图
  const weekStartRef = useRef(weekStart)
  useEffect(() => { weekStartRef.current = weekStart })
  // P-138：查看目标同样走 ref——refresh 是空依赖的稳定回调，事件订阅与
  // 写路径补偿刷新都要取最新的查看方案，不能捕获旧闭包
  const viewPlanIdRef = useRef(viewPlanId)
  useEffect(() => { viewPlanIdRef.current = viewPlanId }, [viewPlanId])
  const refresh = useCallback(async (week?: string) => {
    const target = week ?? weekStartRef.current
    const ticket = ++refreshSeq.current
    try {
      const next = await planningBackend.overview(target, viewPlanIdRef.current ?? undefined)
      if (ticket !== refreshSeq.current) return
      setOverview(next)
      setError('')
      setLoadError('')
    } catch (cause) { if (ticket === refreshSeq.current) setLoadError(backendErrorMessage(cause)) }
  }, [])
  // 51#9：事件监听只挂载一次——原先依赖含 refresh（随 weekStart 变化），
  // 每次翻周都先注销再异步重挂，间隙到达的事件被丢弃；回调经 ref 取最新
  const refreshRef = useRef(refresh)
  useEffect(() => { refreshRef.current = refresh })
  useEffect(() => { void refresh() }, [weekStart, viewPlanId])
  // P-138：报告页点开的方案落到本页——查看目标变化即重取该方案的周历，
  // 消费后清空父级目标，避免下次进入仍锁在旧方案
  useEffect(() => {
    if (!focusPlanId) return
    setViewPlanId(focusPlanId)
    onFocusConsumed?.()
  }, [focusPlanId])
  useEffect(() => {
    let active = true
    let stop: (() => void) | undefined
    void onBackendEvent(event => {
      if (active && (event.kind.startsWith('plan.') || event.kind === 'security.session_started' || (event.kind === 'state.changed' && ['tasks', 'preferences'].includes(String(event.payload.namespace))))) void refreshRef.current()
    }).then(unlisten => { if (active) stop = unlisten; else unlisten() }).catch(reportBackendError)
    return () => { active = false; stop?.() }
  }, [])

  const changeIntensity = async (intensity: string) => {
    if (busy || !ready) return
    setBusy('intensity')
    try {
      await planningBackend.applyIntensity(intensity, weekStart, viewPlanId ?? undefined)
      notify(`已按「${intensity}」保存全部方案排期与任务时长`)
      // 60#1：写回值不得直写 setOverview——applyIntensity 在途时用户翻周，
      // 后到的 W1 响应会绕过 51#2 序号守卫盖掉 W2 视图（错周无自愈）；
      // 改经 refresh 统一过守卫取数
      await refresh()
    } catch (cause) { setError(backendErrorMessage(cause)) } finally { setBusy('') }
  }
  const showAlternatives = async () => {
    setBusy('alternatives')
    try {
      setAlternatives(await planningBackend.alternatives(weekStart, viewPlanId ?? undefined))
      setAlternativesOpen(true)
    } catch (cause) { setError(backendErrorMessage(cause)) } finally { setBusy('') }
  }
  const openGoal = () => {
    if (!plan) return
    // P-096：预填按后端同界（1000 字节）截断——导入或旧版方案的目标可能
    // 超出上限，不截断则保存必被 invalid_goal 拒绝
    setGoal(clampToBytes(plan.goal, 1000)); setDeadline(plan.deadline); setWeeklyHours(overview?.weeklyHours ?? 15); setLevel(plan.level)
    setError(''); setGoalOpen(true)
  }
  const saveGoal = async () => {
    if (!plan || busy) return
    setBusy('goal'); setError('')
    try {
      const next = await planningBackend.updateGoal({ planId: plan.id, goal, deadline, weeklyHours, level })
      setGoalOpen(false)
      notify(next.status === 'running' || next.status === 'cancelling' ? '目标已保存，原生再规划已开始' : `目标已保存，再规划状态：${statusName(next.status)}`)
      await refresh()
    } catch (cause) { setError(backendErrorMessage(cause)) } finally { setBusy('') }
  }
  const addTask = async () => {
    if (!title.trim() || busy) return
    setBusy('task')
    try {
      const id = localId()
      // 后端合法区间 1..=10080 分钟：手输越界值在提交前钳制，避免整单被拒后输入丢失
      const minutes = Math.min(10080, Math.max(1, Math.round(duration) || 1))
      // 20#2：title 上限 500B、subject 上限 100B（后端同界）；科目留空回退
      // 方案目标时先截断，长目标不再令保存必败
      await setTasks(current => [...current, { id, title: title.trim(), subject: clampToBytes(subject.trim() || plan?.goal || '综合学习', 100), duration: minutes, done: false, kind: '学习' }])
      // A-7：成功后清除旧错误，重开弹窗不再显示上次的失败提示
      setError('')
      setTitle(''); setAddOpen(false)
      if (plan && newTaskDate) {
        try {
          await planningBackend.assignTaskDate(id, newTaskDate, viewPlanId ?? undefined)
          notify('任务已保存并加入所选日期')
        } catch (cause) {
          // 51#7：任务本体已落库、仅排期失败——分段提示，用户不必重提整个表单
          // （原先错误提示不分段，重试会创建第二条同标题任务）
          notify(`任务已保存，但加入所选日期失败：${backendErrorMessage(cause)}。可稍后在待排期列表重选日期`)
        }
      } else notify('任务已保存，可在待排期列表中选择日期')
      await refresh()
    } catch (cause) { setError(backendErrorMessage(cause)) } finally { setBusy('') }
  }
  const saveTaskDate = async () => {
    if (!selectedTask?.taskId || !taskDate || busy) return
    setBusy('schedule')
    try {
      const next = await planningBackend.assignTaskDate(selectedTask.taskId, taskDate, viewPlanId ?? undefined)
      // 60#1 同型：写回值不直写 overview——跨周由 setWeekStart 触发 effect
      // 过守卫重取；同周 effect 不重挂，显式刷新。
      // 70#2：与 ref 中的最新周比较——写路径在途翻周时旧闭包比较恒真，
      // refresh(旧周) 会以新序号过守卫盖掉新周视图
      if (next.weekStart === weekStartRef.current) await refresh(next.weekStart)
      else setWeekStart(next.weekStart)
      setSelectedTask(null)
      notify('任务日期已保存到真实排期')
    } catch (cause) { setError(backendErrorMessage(cause)) } finally { setBusy('') }
  }
  const toggleTask = async () => {
    if (!selectedTask?.taskId || busy) return
    setBusy('toggle')
    try {
      // 32#9：以 updater 内的最新集合取反——弹窗快照在打开期间可能被事件写入改变
      await setTasks(current => current.map(task => task.id === selectedTask.taskId ? { ...task, done: !task.done } : task))
      setSelectedTask(null); await refresh()
    } catch (cause) { setError(backendErrorMessage(cause)) } finally { setBusy('') }
  }
  const deleteTask = async () => {
    const id = selectedTask?.taskId
    if (!id || busy) return
    setBusy('delete')
    try {
      let removed = false
      await setTasks(current => current.filter(task => {
        if (task.id !== id) return true
        removed = true
        return false
      }))
      setSelectedTask(null)
      setDeleteTaskOpen(false)
      notify(removed ? '任务已删除，关联排期已同步清理' : '任务已在其他窗口移除')
      await refresh()
    } catch (cause) { setError(backendErrorMessage(cause)) } finally { setBusy('') }
  }
  const openTask = (event: ScheduleEvent) => {
    setSelectedTask(event); setTaskDate(event.date ?? weekStart); setError('')
  }
  const weekEnd = overview ? shiftWeek(overview.weekStart, 1) : ''
  const endLabel = weekEnd ? localDate(new Date(new Date(`${weekEnd}T12:00:00`).getTime() - 86400000)) : ''
  return <div className="page plan-page">
    <div className="page-heading"><div><h1>共育航线</h1><p>规划真实学习，也让同行伙伴在学习成果中持续成长。</p></div><div className="heading-actions"><Button variant="secondary" disabled={!ready} onClick={() => setShareOpen(true)}><Share2 size={17} />分享</Button><Button variant="secondary" onClick={() => setExportOpen(true)}><ArrowDownToLine size={17} />导出</Button><Button onClick={() => onNavigate('generator')}><Sparkles size={17} />生成共育航线</Button><Button variant="secondary" onClick={() => { setSubject(current => current || plan?.goal || ''); setError(''); setAddOpen(true) }}><Plus size={17} />添加任务</Button></div></div>
    <section className="surface co-growth-panel">
      <SectionHeader title={gameUIEnabled ? '我的修行 × 同行伙伴' : '我的修行'} description={gameUIEnabled ? '真实学习行为产出源能与能量；游戏资源只服务伙伴成长，不代表学习能力或判分结果。' : '学习目标、排期与阶段进度均来自真实记录。'} />
      <div className="co-growth-grid">
        <div><span>我的修行</span><strong>{plan?.goal ?? '尚未创建学习方案'}</strong><small>{overview ? `本周已排 ${Math.round(overview.weeklyMinutes)} 分钟 · 阶段阅读 ${progress}%` : '正在读取真实学习计划…'}</small></div>
        {gameUIEnabled && <div><span>同行伙伴</span><strong>{activePet ? `当前出战伙伴 · Lv.${activePet.level}` : '尚未形成出战伙伴'}</strong><small>{growth ? `源能 ${growth.gameCurrencies.essence} · 能量 ${growth.gameCurrencies.vitality}` : '正在读取真实共育状态…'}</small></div>}
      </div>
      <div className="co-growth-actions"><Button variant="secondary" size="sm" onClick={() => onNavigate('today')}>继续学习</Button><Button variant="ghost" size="sm" onClick={() => onNavigate('agent')}>询问方舟老师</Button>{gameUIEnabled && <Button variant="ghost" size="sm" onClick={() => onNavigate('nursery')}>培育伙伴</Button>}</div>
    </section>
    {/* 120#8：三个自带错误区块的弹窗（添加任务/任务排期/调整目标）打开期间
        页面级横幅不重复展示——关闭弹窗后顶部残留且无关闭按钮。
        121#13：补关闭按钮（对齐 PlanGenerator）——原先只能靠下一次成功操作清除 */}
    {error && !addOpen && !goalOpen && !selectedTask && <div className="form-error" role="alert"><AlertTriangle size={16} />{error}<Button variant="ghost" size="sm" onClick={() => setError('')}>关闭</Button></div>}
    {/* P-109：已有数据但刷新失败——保留旧值并明示其可能过期 */}
    {overview !== null && loadError && <div className="form-error" role="alert"><AlertTriangle size={16} />学习方案刷新失败，当前显示的是上次读取的结果：{loadError}<Button variant="ghost" size="sm" onClick={() => { setLoadError(''); void refresh() }}>重试</Button></div>}
    {/* P-138：从学习报告按方案打开时明示当前查看对象——否则用户会以为
        周历与写操作仍落在「当前采用方案」上；退出按钮回到默认口径 */}
    {viewPlanId && <div className="form-help" role="status">正在查看方案 {viewPlanId}（从学习报告打开）· 排期与强度改动只作用于该方案。<Button variant="ghost" size="sm" onClick={() => setViewPlanId(null)}>回到当前方案</Button></div>}
    {plan ? <section className="goal-strip">
      <div className="goal-main"><span className="goal-icon"><Target size={25} /></span><div><span>{viewPlanId ? '当前查看方案' : '当前主目标'} · {plan.id} · v{plan.version}</span><h2>{plan.goal}</h2><p>目标日 {plan.deadline} · 每周可投入 {overview?.weeklyHours ?? 0} 小时 · {plan.adoptedProjectId === null ? '尚未采用' : '已采用'}</p></div></div>
      <div className="goal-progress"><div><strong>{progress}%</strong><span>阶段阅读进度</span></div><ProgressBar value={progress} srLabel={`阶段阅读进度 ${Math.round(progress)}%`} /></div>
      <Button variant="secondary" onClick={openGoal}><SlidersHorizontal size={17} />调整目标</Button>
    </section> : overview === null ? loadError
      // P-109：首读失败给错误态（可重试），不再与「尚未创建学习方案」空态并存；
      // 加载/失败态对齐全站 .page-loading 约定（Dashboard/AgentCenter/StudyRoom 同款）
      ? <section className="surface"><div className="page-loading" role="alert"><CircleAlert size={25} /><h2>学习方案读取失败</h2><p>{loadError}</p><Button onClick={() => { setLoadError(''); void refresh() }}>重新读取</Button></div></section>
      : <section className="surface"><div className="page-loading" role="status"><LoaderCircle size={22} className="spin" />正在读取学习方案…</div></section>
      : <section className="surface"><EmptyState title="尚未创建学习方案" description="填写目标即可生成方案，辅助资料可选；采用后会出现排期与阶段。你也可以直接添加并保存自己的任务。" action={<Button onClick={() => onNavigate('generator')}>创建真实方案</Button>} /></section>}
    {plan && !ready && <div className="capacity-warning"><RefreshCw size={18} className={plan.status === 'running' ? 'spin' : ''} /><div><strong>方案状态：{statusName(plan.status)} · 生成进度 {plan.progress}%</strong><p>{plan.error ? `${plan.error.code}：${plan.error.message}${plan.error.code === 'invalid_persisted_plan' ? '。该方案数据不完整，无法恢复——请重新生成或新建方案（原方案的目标与已完成步骤仍留在历史中）。' : ''}` : plan.status === 'running' ? '正在等待原生步骤与真实事件，不会提前展示新的排期。' : '当前没有完整可采用的方案结果。'}</p><Button variant="secondary" size="sm" onClick={() => onNavigate('generator')}>查看真实生成步骤</Button></div></div>}

    <details className="plan-tools"><summary>计划工具 · {overview?.intensity ?? '标准'}强度</summary><div className="plan-toolbar">
      <div className="segmented" aria-label="学习强度">{(['稳妥', '标准', '冲刺'] as const).map(item => <button key={item} disabled={!ready || busy === 'intensity'} className={overview?.intensity === item ? 'active' : ''} aria-pressed={overview?.intensity === item} onClick={() => setIntensityTarget(item)}>{item}</button>)}</div>
      <div className="plan-toolbar-actions"><span><Clock3 size={16} />本周已排 {Math.round((overview?.weeklyMinutes ?? 0) / 6) / 10} 小时 / 可投入 {overview?.weeklyHours ?? 0} 小时</span><Button variant="secondary" size="sm" disabled={!ready || busy === 'intensity'} onClick={() => setIntensityTarget(overview?.intensity ?? '标准')}><RefreshCw size={16} />按强度保存排期</Button></div>
    </div></details>
    {/* P-002：该方案的排期分钟是强度记录引入前的历史值，库内无缩放因子记录，
        真实基数不可反推——界面显示的强度以「库内现有分钟即基数」为口径 */}
    {overview?.intensityLegacy && <p className="form-help">该方案创建于强度记录引入前：排期分钟沿用历史值，原始基数无法反推——切换强度以库内现有分钟为基准。</p>}

    <section className="calendar-surface">
      <SectionHeader title={overview ? `${overview.weekStart}–${endLabel}` : '正在读取真实周历'} description="仅显示已保存的日期、任务和预计分钟数；未指定具体时间的任务不会虚构时刻。" action={<div className="calendar-nav"><button aria-label="上一周" onClick={() => setWeekStart(shiftWeek(weekStart, -1))}><ChevronLeft size={18} /></button><button className="today-button" onClick={() => setWeekStart(currentMonday())}>本周</button><button aria-label="下一周" onClick={() => setWeekStart(shiftWeek(weekStart, 1))}><ChevronRight size={18} /></button></div>} />
      <div className="week-calendar">{(overview?.days ?? []).map((day, index) => <div className={`day-column ${day.date === localDate(new Date()) ? 'is-today' : ''}`} key={day.date}><div className="day-head"><strong>{weekDays[index]}</strong><span>{day.date.slice(5)}</span><button aria-label={`在 ${day.date} 添加任务`} onClick={() => { setNewTaskDate(day.date); setAddOpen(true) }}>＋</button></div><div className="day-events">{day.events.slice(0, 50).map((event, eventIndex) => <button className={`calendar-event event-${event.kind}`} key={`${event.kind}-${event.taskId ?? event.title}-${eventIndex}`} onClick={() => openTask(event)}><span>{event.minutes} 分钟{event.done ? ' · 已完成' : ''}</span><strong>{event.title}</strong><small>{event.kind}</small></button>)}{/* 126#11：单日 >50 条静默截断改为明示（对齐待排期 500 条文案范式） */}{day.events.length > 50 && <p className="form-help">当日还有 {day.events.length - 50} 条未显示，可在下方待排期任务中查看。</p>}</div></div>)}</div>
      {overview && !overview.days.some(day => day.events.length) && <EmptyState title="本周没有已排期任务" description="可从下方待排期任务选择真实日期，或切换周查看已有安排。" />}
    </section>

    {overview && overview.unscheduled.length > 0 && <section className="surface"><SectionHeader title="待排期任务" description="这些任务已保存，但当前方案中没有日期。选择任务即可安排或调整日期；列表最多显示 500 条。" /><div className="milestone-list">{overview.unscheduled.map(event => <button className="milestone-row" key={event.taskId} onClick={() => openTask(event)}><span className="milestone-marker"><CalendarRange size={15} /></span><div><strong>{event.title}</strong><small>{event.kind} · {event.minutes} 分钟{event.done ? ' · 已完成' : ''}</small></div><Badge>选择日期</Badge></button>)}</div></section>}

    <div className="plan-bottom-grid">
      <section className="surface milestone-panel"><SectionHeader title="阶段里程碑" description="完成状态来自真实阅读记录；掌握证据请在知识地图与报告中查看。" /><div className="milestone-list">
        {overview?.stages.map((stage, index) => <div className="milestone-row" key={stage.id}><span className={`milestone-marker ${stage.completed ? 'done' : ''}`}>{stage.completed ? <Check size={15} /> : index + 1}</span><div><strong>{stage.title}</strong><small>{stage.minutes} 分钟 · 难度 {stage.difficulty}/5 · {stage.nodeIds.length} 个知识节点</small></div><Badge tone={stage.completed ? 'green' : 'neutral'}>{stage.completed ? '已完成' : '待完成'}</Badge></div>)}
        {overview && !overview.stages.length && <EmptyState title="没有完整阶段" description="方案生成并保存真实阶段后，才会显示里程碑。" />}
      </div></section>
      <section className="surface workload-panel"><SectionHeader title="学习负荷" description="按本周已排任务分钟数 ÷ 每周可投入时间计算。" /><div className="workload-number"><strong>{load}<small>%</small></strong><span>{loadText}</span></div><ProgressBar value={load} tone="blue" srLabel={`学习负荷 ${Math.round(load)}%`} /><p>本周已排 {overview?.weeklyMinutes ?? 0} 分钟，可投入 {(overview?.weeklyHours ?? 0) * 60} 分钟。替代安排基于当前周的真实任务，不会自动移动日期。</p><Button variant="ghost" disabled={!ready || busy === 'alternatives'} onClick={() => void showAlternatives()}>查看替代安排<ArrowRight size={16} /></Button></section>
    </div>

    <Modal open={addOpen} onClose={() => setAddOpen(false)} title="添加学习任务"><div className="form-stack"><label>任务名称<input autoFocus value={title} onChange={event => setTitle(clampToBytes(event.target.value, 500))} placeholder="输入要实际完成的学习任务" /></label><label>科目或方向<input value={subject} onChange={event => setSubject(clampToBytes(event.target.value, 100))} placeholder="例如：当前方案主题" /></label><div className="form-grid"><label>预计时长（分钟）<input type="number" min={1} max={10080} value={duration} onChange={event => setDuration(Number(event.target.value))} /></label><label>安排日期<input type="date" value={newTaskDate} max={SCHEDULE_MAX_DATE} onChange={event => setNewTaskDate(event.target.value)} disabled={!plan} /></label></div>{!plan && <p className="form-help">尚无方案，任务会保存在待排期列表中。</p>}{error && <div className="form-error" role="alert"><AlertTriangle size={16} />{error}</div>}<Button onClick={() => void addTask()} disabled={!title.trim() || busy === 'task'}>{busy === 'task' ? '正在保存…' : '保存任务并排期'}</Button></div></Modal>
    <Modal open={Boolean(selectedTask)} onClose={() => setSelectedTask(null)} title="任务与排期"><div className="form-stack"><h3>{selectedTask?.title}</h3><p>{selectedTask?.kind} · {selectedTask?.minutes} 分钟 · {selectedTask?.done ? '已完成' : '未完成'}</p><label>实际安排日期<input type="date" value={taskDate} max={SCHEDULE_MAX_DATE} onChange={event => setTaskDate(event.target.value)} /></label>{error && <div className="form-error" role="alert"><AlertTriangle size={16} />{error}</div>}<Button disabled={!taskDate || busy === 'schedule'} onClick={() => void saveTaskDate()}>{busy === 'schedule' ? '正在保存…' : '保存日期'}</Button><Button variant="secondary" disabled={busy === 'toggle'} onClick={() => void toggleTask()}>{selectedTask?.done ? '标记为未完成' : '标记为已完成'}</Button><Button variant="ghost" disabled={!selectedTask?.taskId || busy === 'delete'} onClick={() => setDeleteTaskOpen(true)}><Trash2 size={16} />删除任务</Button></div></Modal>
    <Modal open={goalOpen} onClose={() => setGoalOpen(false)} title="调整学习目标"><div className="form-stack">{plan?.adoptedProjectId !== null ? <div className="modal-callout"><AlertTriangle size={18} /><span>已采用方案的学习记录必须保留，不能直接重跑。请通过 AI 方案生成创建新版本，采用新版本不会修改旧方案的完成记录。</span><Button variant="secondary" onClick={() => { setGoalOpen(false); onNavigate('generator') }}>创建新方案</Button></div> : <><label>目标名称<input value={goal} onChange={event => setGoal(clampToBytes(event.target.value, 1000))} maxLength={1000} /></label><div className="form-grid"><label>目标日期<input type="date" value={deadline} min={localDate(new Date())} onChange={event => setDeadline(event.target.value)} /></label>{/* 126#9：min 不早于今天（后端同口径拒绝过去日期） */}<label>每周可投入（小时）<input type="number" value={weeklyHours} onChange={event => { const parsed = Number(event.target.value); setWeeklyHours(Number.isFinite(parsed) ? Math.round(parsed) : 0) }} min={1} max={80} /></label></div><label>当前掌握情况<textarea rows={3} value={level} onChange={event => setLevel(clampToBytes(event.target.value, 1000))} /></label><div className="modal-callout"><CalendarRange size={18} /><span>保存后会真正从知识图谱步骤重新生成。现有版本先进入历史，真实生成完成后才能采用；失败会保留错误，不会显示虚假成功。</span></div>{error && <div className="form-error" role="alert"><AlertTriangle size={16} />{error}</div>}<Button onClick={() => void saveGoal()} disabled={busy === 'goal' || !goal.trim() || !deadline || !level.trim() || weeklyHours < 1 || weeklyHours > 80}>{busy === 'goal' ? '正在保存并启动…' : '保存并重新规划'}</Button></>}</div></Modal>
    <Modal open={alternativesOpen} onClose={() => setAlternativesOpen(false)} title="本周替代安排"><div className="form-stack">{alternatives.map(item => <button className="milestone-row" key={item.intensity} disabled={busy === 'intensity'} onClick={() => { setAlternativesOpen(false); setIntensityTarget(item.intensity) }}><span className="milestone-marker"><Clock3 size={15} /></span><div><strong>{item.intensity} · {item.weeklyMinutes} 分钟</strong><small>占每周可投入时间的 {item.loadPercent}%，保留当前任务日期</small></div><Badge tone={overview?.intensity === item.intensity ? 'green' : 'neutral'}>{overview?.intensity === item.intensity ? '当前方案' : '采用此强度'}</Badge></button>)}</div></Modal>
    <ConfirmDialog open={deleteTaskOpen} onClose={() => { if (busy !== 'delete') setDeleteTaskOpen(false) }} onConfirm={() => void deleteTask()} title="删除这个任务？" description={`将删除「${selectedTask?.title ?? ''}」及其排期关联；专注历史保留，但不再关联此任务。此操作不可恢复。`} confirmLabel="确认删除" busy={busy === 'delete'} />
    {/* P-143：文案与实现对齐——强度切换只按比例缩放每条任务的分钟数与阶段
        分钟（planning/mod.rs:544-551 不改任何日期），原文案称「时长与日期」
        会被覆盖、「手动调整过的排期也会被覆盖」与实际行为及同页「保留当前
        任务日期」的替代安排弹窗自相矛盾 */}
    <ConfirmDialog open={intensityTarget !== null} onClose={() => setIntensityTarget(null)} onConfirm={() => { const next = intensityTarget; setIntensityTarget(null); if (next) void changeIntensity(next) }} title={`按「${intensityTarget ?? ''}」缩放全部任务时长？`} description="会以该强度重新保存全部方案任务的时长（每条任务的分钟数按比例缩放），任务日期全部保留，手动调整过的日期不受影响；此操作不可撤销。想先看各强度的工作量，可点「查看替代安排」预览。" confirmLabel="确认调整" busy={busy === 'intensity'} />
    <ExportCenter open={exportOpen} onClose={() => setExportOpen(false)} notify={notify} initialPlanId={ready ? plan?.id : undefined} />
    <SharePlanDialog open={shareOpen} onClose={() => setShareOpen(false)} notify={notify} initialPlanId={ready ? plan?.id : undefined} onPreview={token => { window.history.replaceState(null, '', localShareUrl(token)); setShareOpen(false); onNavigate('shared') }} />
  </div>
}
