import { useState } from 'react'
import { ArrowRight, BookOpen, Brain, CalendarDays, Check, ChevronRight, CircleAlert, Clock3, Flame, Lightbulb, LoaderCircle, Play, RotateCcw, Sparkles, Timer, TrendingUp } from '../components/icons'
import type { PageId, Task } from '../data'
import { Badge, Button, MiniBars, ProgressBar, ProgressRing, SectionHeader } from '../components/UI'
import { reportBackendError, expectedOutcomeHint } from '../backend/client'
import type { WriteReceipt } from '../backend/client'
import type { DashboardOverview } from '../backend/engagement'
import { gameBackend } from '../backend/game'
import { localId } from '../ids'
import { PetStage, derivePetMood } from '../game/presentation'

/** 摘要由 App 全局加载一次并随事件刷新（侧栏与今日页共用），页面自身不再重复请求。 */
const petLineNames: Record<string, string> = {
  chinese: '语文', math: '数学', english: '英语', physics: '物理', chemistry: '化学',
  biology: '生物', politics: '政治', history: '历史', geography: '地理',
}
export default function Dashboard({ tasks, setTasks, onNavigate, onFocus, notify, overview, summaryError, onRetrySummary }: { tasks: Task[]; setTasks: (tasks: Task[] | ((current: Task[]) => Task[])) => Promise<WriteReceipt>; onNavigate: (page: PageId) => void; onFocus: (taskId?: number) => void; notify: (message: string) => void; overview: DashboardOverview | null; summaryError: string; onRetrySummary: () => void }) {
  const error = summaryError
  // 43#3：在途翻转集——勾选后立即按目标态渲染（IPC 往返期间控件不再无响应），
  // 同一任务在途时的二次点击直接忽略（原先连点两次经串行化相互抵消）
  const [pendingToggles, setPendingToggles] = useState<Set<number>>(() => new Set())
  // 43#13：快捷占位任务落库进行中禁用，连点不再堆叠多条
  const [addingTask, setAddingTask] = useState(false)
  // 激励层照看动作在途标记：同一时刻只允许一个照看请求（能量扣费幂等，但按钮不宜连点）
  const [caringAction, setCaringAction] = useState('')
  // D-01（S0-①）：升级入口在途标记
  const [upgrading, setUpgrading] = useState(false)
  /** D-11 基础版：余额不足走引导提示，只有意外错误才进红色通道 */
  const reportOrHint = (error: unknown) => {
    const hint = expectedOutcomeHint(error)
    if (hint) notify(hint)
    else reportBackendError(error, 'write')
  }
  if (!overview && error) return <div className="page-loading" role="alert"><CircleAlert size={25} /><h2>学习摘要读取失败</h2><p>{error}</p><Button onClick={onRetrySummary}>重新读取</Button></div>
  if (!overview) return <div className="page-loading" role="status"><LoaderCircle size={22} className="spin" />正在读取真实学习摘要…</div>
  const shownDone = (task: Task) => task.done !== pendingToggles.has(task.id)
  const done = tasks.filter(shownDone).length
  const completion = tasks.length ? Math.round(done / tasks.length * 100) : 0
  const next = overview.nextTask
  const nextPage: PageId = next?.kind === '复习' ? 'review' : next?.kind === '练习' ? 'practice' : next?.kind === '项目' ? 'projects' : 'study'
  const recommendation = overview.recommendation
  const pet = overview.gamePets.find(item => item.active) ?? overview.gamePets[0]
  const upgradeCost = pet ? 20 + pet.level * 10 : 0
  const upgrade = () => {
    if (!pet || upgrading || caringAction) return
    setUpgrading(true)
    void gameBackend
      .levelUp(pet.line, 1, localId())
      .then(next => {
        const level = next.pets.find(item => item.line === pet.line)?.level ?? pet.level + 1
        notify(`已升级到 Lv.${level}`)
      })
      .catch(reportOrHint)
      .finally(() => setUpgrading(false))
  }
  const care = (action: 'feed' | 'clean' | 'comfort') => {
    if (!pet || caringAction) return
    setCaringAction(action)
    void gameBackend
      .careForPet(pet.line, action, localId())
      .then(() => notify(action === 'feed' ? '已喂食，饱食恢复' : action === 'clean' ? '已清洁，清洁度恢复' : '已哄慰，心情恢复'))
      .catch(reportOrHint)
      .finally(() => setCaringAction(''))
  }
  const weeklyMinutes = overview.week.reduce((sum, day) => sum + day.seconds / 60, 0)
  const toggleTask = (id: number) => {
    if (pendingToggles.has(id)) return
    setPendingToggles(current => new Set(current).add(id))
    void setTasks(current => current.map(task => task.id === id ? { ...task, done: !task.done } : task))
      .catch(taskError => reportBackendError(taskError, 'write'))
      .finally(() => setPendingToggles(current => { const nextSet = new Set(current); nextSet.delete(id); return nextSet }))
  }
  const formatDate = (value: string) => {
    // 纯日期串（YYYY-MM-DD）按本地时区解析：Date.parse 会按 UTC 零点，
    // 西半球时区 toLocaleDateString 会显示成前一天（13#15）
    const plain = /^(\d{4})-(\d{2})-(\d{2})$/.exec(value)
    if (plain) {
      const [year, month, day] = [Number(plain[1]), Number(plain[2]) - 1, Number(plain[3])] as const
      return new Date(year, month, day).toLocaleDateString('zh-CN')
    }
    const timestamp = Date.parse(value)
    return Number.isNaN(timestamp) ? value : new Date(timestamp).toLocaleDateString('zh-CN')
  }
  return <div className="page dashboard-page">
    <div className="page-heading"><div><p className="date-line">{new Date().toLocaleDateString('zh-CN', { year: 'numeric', month: 'long', day: 'numeric', weekday: 'long' })}</p><h1>你好，{overview.name}。</h1><p>根据真实记录，选择下一步，而不是填充示例目标。</p></div><Button variant="secondary" onClick={() => onFocus()}><Play size={17} />进入专注</Button></div>
    <section className="today-hero"><div className="hero-orbit" aria-hidden="true"><span /><span /><span /></div><div className="today-hero-copy"><span title={overview.goal || undefined}><Badge tone="green">当前目标 · {overview.goal || '尚未设置学习目标'}</Badge></span><h2>把「不知道学什么」<br />变成清晰的下一步。</h2>{next ? <><p>下一站：{next.title} · {next.detail}</p><div className="hero-actions"><Button variant="light" size="lg" onClick={() => onNavigate(nextPage)}>继续学习<ArrowRight size={18} /></Button><span><Clock3 size={16} />预计 {next.minutes} 分钟</span></div></> : <><p>当前没有待完成任务，可以创建下一项真实学习活动。</p><div className="hero-actions"><Button variant="light" size="lg" onClick={() => onNavigate('plan')}>查看共育航线<ArrowRight size={18} /></Button></div></>}</div><div className="hero-progress"><ProgressRing value={overview.progress} size={148}><div><strong>{overview.progress}%</strong><span>方案生成进度</span></div></ProgressRing><p>{overview.deadline ? `目标日 ${formatDate(overview.deadline)}` : '尚未设置目标日'}</p></div></section>
    <div className="dashboard-grid"><section className="surface task-surface"><SectionHeader title="学习任务清单" description={`${done}/${tasks.length} 项已完成 · 约 ${tasks.filter(task => !shownDone(task)).reduce((sum, task) => sum + task.duration, 0)} 分钟剩余`} action={<Button variant="ghost" size="sm" onClick={() => onNavigate('plan')}>查看航线<ChevronRight size={16} /></Button>} /><div className="task-progress"><ProgressBar value={completion} srLabel={`今日任务完成度 ${Math.round(completion)}%`} /><span>{completion}%</span></div><div className="task-list">{tasks.slice(0, 100).map((task, index) => <div className={`task-row ${shownDone(task) ? 'is-done' : ''}`} key={task.id}><button className="task-check" aria-label={shownDone(task) ? `将${task.title}标为未完成` : `完成${task.title}`} onClick={() => toggleTask(task.id)}>{shownDone(task) ? <Check size={16} /> : <span>{index + 1}</span>}</button><div className="task-copy"><strong>{task.title}</strong><span>{task.subject} · {task.kind}</span></div><span className="task-time">{task.duration} 分钟</span>{!shownDone(task) && <button className="task-go" aria-label={`专注${task.title}`} title="专注此任务" onClick={() => onFocus(task.id)}><Timer size={16} /></button>}{!shownDone(task) && <button className="task-go" aria-label={`开始${task.title}`} onClick={() => onNavigate(task.kind === '复习' ? 'review' : task.kind === '练习' ? 'practice' : task.kind === '项目' ? 'projects' : 'study')}><Play size={16} /></button>}</div>)}{!tasks.length && <p className="form-help">还没有任务，先添加一项真实学习活动。</p>}{tasks.length > 100 && <p className="form-help">任务较多，当前显示前 100 条；可在共育航线中清理已完成任务。</p>}</div><button className="text-action" disabled={addingTask} onClick={() => { setAddingTask(true); void setTasks(current => [...current, { id: localId(), title: '新的学习任务', subject: '待分类', duration: 20, done: false, kind: '学习' }]).then(() => notify('任务已保存，可在共育航线中编辑')).catch(error => reportBackendError(error, 'write')).finally(() => setAddingTask(false)) }}>{addingTask ? '正在添加…' : '＋ 添加学习任务'}</button></section>
      <aside className="dashboard-side"><section className="surface review-callout"><div className="review-callout-head"><span className="soft-icon"><RotateCcw size={19} /></span><Badge tone="amber">记忆到期</Badge></div><h3>{overview.reviewDue} 张记忆卡等待复习</h3><p>按真实到期时间安排主动回忆。</p><div className="review-meta"><span>预计 {overview.reviewMinutes} 分钟</span></div><Button onClick={() => onNavigate('review')}>开始复习<ArrowRight size={17} /></Button></section><section className="surface streak-panel"><div><Flame size={20} /><strong>连续记录 {overview.streak} 天</strong></div><p>保持节奏，但休息也算计划的一部分。</p><div className="week-dots">{overview.week.map((day, index) => { const weekday = ['日', '一', '二', '三', '四', '五', '六'][new Date(`${day.kind}T00:00:00`).getDay()] || String(index + 1); return <div key={day.kind} aria-label={`周${weekday}：${day.seconds > 0 ? `已学习 ${Math.round(day.seconds / 60)} 分钟` : '未学习'}`}><span className={day.seconds > 0 ? 'active' : ''} aria-hidden="true">{day.seconds > 0 && <Check size={13} />}</span><small aria-hidden="true">{weekday}</small></div> })}</div></section><section className="surface pet-panel"><div className="pet-head">{pet && <PetStage line={pet.line} level={pet.level} career={pet.career} appearance={pet.appearance ?? {}} mood={derivePetMood(pet)} size="sm" />}<Badge tone="blue">激励伙伴</Badge></div><h3>{pet ? `${petLineNames[pet.line] ?? pet.line}伙伴 · Lv.${pet.level}${pet.weakenedSince ? ' · 虚弱' : ''}` : '尚未开始养成'}</h3><p>学习新知识积累源能，刷题与打卡积累能量；状态值归零太久会掉级，别忘记喂食。</p><div className="pet-stats"><span>源能 {overview.gameCurrencies.essence}</span><span>能量 {overview.gameCurrencies.vitality}</span>{pet && <span>饱食 {pet.hunger}</span>}{pet && <span>清洁 {pet.cleanliness}</span>}{pet && <span>心情 {pet.mood}</span>}</div>{pet && <div className="pet-actions">{pet.level < 60 ? <Button variant="secondary" size="sm" disabled={upgrading || caringAction !== '' || overview.gameCurrencies.essence < upgradeCost} title={overview.gameCurrencies.essence < upgradeCost ? `源能不足，还差 ${upgradeCost - overview.gameCurrencies.essence}` : undefined} onClick={upgrade}>{upgrading ? '正在升级…' : `升级到 Lv.${pet.level + 1}（${upgradeCost} 源能）`}</Button> : <Button variant="secondary" size="sm" onClick={() => onNavigate('nursery')}>已到 60 级 · 去转职</Button>}<Button variant="ghost" size="sm" disabled={caringAction !== ''} onClick={() => care('feed')}>喂食（5 能量）</Button><Button variant="ghost" size="sm" disabled={caringAction !== ''} onClick={() => care('clean')}>清洁（5 能量）</Button><Button variant="ghost" size="sm" disabled={caringAction !== ''} onClick={() => care('comfort')}>哄慰（5 能量）</Button></div>}<div className="pet-navigation-links"><Button variant="ghost" size="sm" onClick={() => onNavigate('nursery')}>培育舱</Button><Button variant="ghost" size="sm" onClick={() => onNavigate('collection')}>图鉴成就</Button><Button variant="ghost" size="sm" onClick={() => onNavigate('dungeon')}>去秘境</Button></div></section></aside>
    </div>
    <div className="dashboard-lower"><section className="surface rhythm-panel"><SectionHeader title="近 7 天学习节奏" description={`真实记录 ${(weeklyMinutes / 60).toFixed(1)} 小时 · 柱高为每日分钟`} action={<Badge tone="green"><TrendingUp size={13} />真实数据</Badge>} /><MiniBars values={overview.week.map(day => day.seconds / 60)} labels={overview.week.map(day => new Date(`${day.kind}T00:00:00`).toLocaleDateString('zh-CN', { weekday: 'short' }))} /><div className="rhythm-stats"><div><span>有效学习记录</span><strong>{(overview.focusSeconds / 3600).toFixed(1)}<small>小时</small></strong></div><div><span>主动练习</span><strong>{overview.practiceCount}<small>题</small></strong></div><div><span>记忆保持率（近 4 周）</span><strong>{overview.retentionPercent === null ? '—' : `${Math.round(overview.retentionPercent * 100)}%`}</strong></div></div></section><section className="surface insight-panel"><div className="insight-title"><Sparkles size={19} /><h2>知舟的学习观察</h2></div>{recommendation ? <><p><strong>{recommendation.title}</strong>：{recommendation.detail}</p><div className="insight-evidence"><CircleAlert size={17} /><span>建议来自当前工作区的真实证据。</span></div><Button variant="secondary" onClick={() => recommendation.kind === 'focus' ? onFocus() : onNavigate('practice')}><Lightbulb size={17} />{recommendation.kind === 'focus' ? '开始真实专注' : '前往针对练习'}</Button></> : <><p>当前没有足够的证据生成学习建议。</p><Button variant="secondary" onClick={() => onNavigate('plan')}><BookOpen size={17} />查看共育航线</Button></>}</section><section className="surface upcoming-panel"><SectionHeader title="接下来" action={<CalendarDays size={19} />} />{overview.upcoming.length ? overview.upcoming.map((item, itemIndex) => <button className="upcoming-item" key={`${item.kind}-${item.title}-${item.date}-${itemIndex}`} onClick={() => onNavigate(item.page)}><UpcomingDate value={item.date} /><div><strong>{item.title}</strong><p>{item.detail}</p></div></button>) : <p className="form-help">暂无已安排的考试或项目。</p>}<button className="text-action" onClick={() => onNavigate('projects')}>查看项目与里程碑<ArrowRight size={15} /></button></section></div>
    <div className="demo-note"><Brain size={15} />首页只使用当前工作区的真实记录；空状态代表尚无数据，不填充示例。</div>
  </div>
}

function UpcomingDate({ value }: { value: string }) {
  const plain = /^(\d{4})-(\d{2})-(\d{2})$/.exec(value)
  const parsed = plain
    ? new Date(Number(plain[1]), Number(plain[2]) - 1, Number(plain[3]))
    : new Date(value)
  const valid = !Number.isNaN(parsed.getTime())
  const full = valid ? parsed.toLocaleDateString('zh-CN') : value
  const day = valid ? String(parsed.getDate()) : '—'
  const month = valid ? `${parsed.getMonth() + 1} 月` : ''
  return <time className="upcoming-date" dateTime={value} aria-label={full}><strong>{day}</strong><small>{month}</small></time>
}
