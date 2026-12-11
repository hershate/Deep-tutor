import { useMemo } from 'react'
import { ArrowRight, Brain, CalendarDays, Check, CircleAlert, Clock3, Flame, LoaderCircle, RotateCcw, Sparkles, TrendingUp } from '../components/icons'
import type { PageId, Task } from '../data'
import { Badge, Button, MiniBars, ProgressBar, ProgressRing, SectionHeader } from '../components/UI'
import type { DashboardOverview, NextAction } from '../backend/engagement'
import { PetStage, derivePetMood } from '../game/presentation'

const petLineNames: Record<string, string> = {
  chinese: '语文', math: '数学', english: '英语', physics: '物理', chemistry: '化学',
  biology: '生物', politics: '政治', history: '历史', geography: '地理',
}
const nextActionLabels: Record<NextAction['action'], string> = {
  configure_provider: '配置模型', create_plan: '建立学习方案', review: '开始复习', study: '学下一阶段',
  practice: '做对应练习', variant: '做错题变式', report: '看阶段报告', free: '自由选择',
}

export default function Dashboard({ tasks, onNavigate, overview, nextAction, onNextAction, summaryError, onRetrySummary, gameUIEnabled }: { tasks: Task[]; onNavigate: (page: PageId) => void; overview: DashboardOverview | null; nextAction: NextAction | null; onNextAction: (action: NextAction) => void; summaryError: string; onRetrySummary: () => void; gameUIEnabled: boolean }) {
  const { done, completion, weeklyMinutes, visibleTasks } = useMemo(() => {
    const completed = tasks.filter(task => task.done).length
    return {
      done: completed,
      completion: tasks.length ? Math.round(completed / tasks.length * 100) : 0,
      weeklyMinutes: overview?.week.reduce((sum, day) => sum + day.seconds / 60, 0) ?? 0,
      visibleTasks: tasks.slice(0, 100),
    }
  }, [tasks, overview])
  if ((!overview || !nextAction) && summaryError) return <div className="page-loading" role="alert"><CircleAlert size={25} /><h2>学习摘要读取失败</h2><p>{summaryError}</p><Button onClick={onRetrySummary}>重新读取</Button></div>
  if (!overview || !nextAction) return <div className="page-loading" role="status"><LoaderCircle size={22} className="spin" />正在解析真实学习状态与下一步…</div>
  const pet = overview.gamePets.find(item => item.active) ?? overview.gamePets[0]
  const recommendation = overview.recommendation
  const formatDate = (value: string) => {
    const plain = /^(\d{4})-(\d{2})-(\d{2})$/.exec(value)
    if (plain) return new Date(Number(plain[1]), Number(plain[2]) - 1, Number(plain[3])).toLocaleDateString('zh-CN')
    const timestamp = Date.parse(value)
    return Number.isNaN(timestamp) ? value : new Date(timestamp).toLocaleDateString('zh-CN')
  }
  return <div className="page dashboard-page">
    <div className="page-heading"><div><p className="date-line">{new Date().toLocaleDateString('zh-CN', { year: 'numeric', month: 'long', day: 'numeric', weekday: 'long' })}</p><h1>你好，{overview.name}。</h1><p>下一步由当前工作区的真实状态解析。</p></div></div>
    <section className="today-hero">
      <div className="hero-orbit" aria-hidden="true"><span /><span /><span /></div>
      <div className="today-hero-copy">
        <span title={overview.goal || undefined}><Badge tone="green">当前目标 · {overview.goal || '尚未设置学习目标'}</Badge></span>
        <h2>{overview.nextTask?.title ?? nextActionLabels[nextAction.action]}</h2>
        <p>{nextAction.reason}</p>
        {nextAction.state === 'free' ? <div className="hero-actions">
          {([['plan', '共育航线'], ['study', '学习空间'], ['practice', '练习测评'], ['review', '记忆复习'], ['reports', '学习报告']] as const).map(([page, label]) => <Button key={page} variant="light" size="sm" onClick={() => onNavigate(page)}>{label}</Button>)}
        </div> : <div className="hero-actions">
          <Button variant="light" size="lg" onClick={() => onNextAction(nextAction)}>{nextActionLabels[nextAction.action]}<ArrowRight size={18} /></Button>
          {nextAction.action === 'study' && overview.nextTask && <span><Clock3 size={16} />预计 {overview.nextTask.minutes} 分钟</span>}
        </div>}
      </div>
      <div className="hero-progress"><ProgressRing value={overview.progress} size={148}><div><strong>{overview.progress}%</strong><span>方案生成进度</span></div></ProgressRing><p>{overview.deadline ? `目标日 ${formatDate(overview.deadline)}` : '尚未设置目标日'}</p></div>
    </section>
    <div className="dashboard-grid">
      <section className="surface task-surface">
        <SectionHeader title="今日任务" description={`${done}/${tasks.length} 项已完成 · 约 ${tasks.filter(task => !task.done).reduce((sum, task) => sum + task.duration, 0)} 分钟剩余`} />
        <div className="task-progress"><ProgressBar value={completion} srLabel={`今日任务完成度 ${completion}%`} /><span>{completion}%</span></div>
        <div className="task-list">{visibleTasks.map((task, index) => <div className={`task-row ${task.done ? 'is-done' : ''}`} key={task.id}>
          <span className="task-check" aria-label={task.done ? `${task.title}已完成` : `${task.title}未完成`}>{task.done ? <Check size={16} /> : <span>{index + 1}</span>}</span>
          <div className="task-copy"><strong>{task.title}</strong><span>{task.subject} · {task.kind}</span></div><span className="task-time">{task.duration} 分钟</span>
        </div>)}{!tasks.length && <p className="form-help">还没有任务，可在共育航线中建立学习活动。</p>}{tasks.length > 100 && <p className="form-help">任务较多，当前显示前 100 条；完整清单位于共育航线。</p>}</div>
      </section>
      <aside className="dashboard-side">
        <section className="surface review-callout"><div className="review-callout-head"><span className="soft-icon"><RotateCcw size={19} /></span><Badge tone="amber">记忆到期</Badge></div><h3>{overview.reviewDue} 张记忆卡等待复习</h3><p>按真实到期时间安排主动回忆。</p><div className="review-meta"><span>预计 {overview.reviewMinutes} 分钟</span></div></section>
        <section className="surface streak-panel"><div><Flame size={20} /><strong>连续记录 {overview.streak} 天</strong></div><p>保持节奏，但休息也算计划的一部分。</p><div className="week-dots">{overview.week.map((day, index) => { const weekday = ['日', '一', '二', '三', '四', '五', '六'][new Date(`${day.kind}T00:00:00`).getDay()] || String(index + 1); return <div key={day.kind} aria-label={`周${weekday}：${day.seconds > 0 ? `已学习 ${Math.round(day.seconds / 60)} 分钟` : '未学习'}`}><span className={day.seconds > 0 ? 'active' : ''} aria-hidden="true">{day.seconds > 0 && <Check size={13} />}</span><small aria-hidden="true">{weekday}</small></div> })}</div></section>
        {gameUIEnabled && <section className="surface pet-panel"><div className="pet-head">{pet && <PetStage line={pet.line} level={pet.level} career={pet.career} appearance={pet.appearance ?? {}} mood={derivePetMood(pet)} size="sm" />}<Badge tone="blue">激励伙伴</Badge></div><h3>{pet ? `${petLineNames[pet.line] ?? pet.line}伙伴 · Lv.${pet.level}${pet.weakenedSince ? ' · 虚弱' : ''}` : '尚未开始养成'}</h3><p>激励层只展示真实存档，学习主线不依赖宠物操作。</p><div className="pet-stats"><span>源能 {overview.gameCurrencies.essence}</span><span>能量 {overview.gameCurrencies.vitality}</span>{pet && <span>饱食 {pet.hunger}</span>}{pet && <span>清洁 {pet.cleanliness}</span>}{pet && <span>心情 {pet.mood}</span>}</div></section>}
      </aside>
    </div>
    <div className="dashboard-lower">
      <section className="surface rhythm-panel"><SectionHeader title="近 7 天学习节奏" description={`真实记录 ${(weeklyMinutes / 60).toFixed(1)} 小时 · 柱高为每日分钟`} action={<Badge tone="green"><TrendingUp size={13} />真实数据</Badge>} /><MiniBars values={overview.week.map(day => day.seconds / 60)} labels={overview.week.map(day => new Date(`${day.kind}T00:00:00`).toLocaleDateString('zh-CN', { weekday: 'short' }))} /><div className="rhythm-stats"><div><span>有效学习记录</span><strong>{(overview.focusSeconds / 3600).toFixed(1)}<small>小时</small></strong></div><div><span>主动练习</span><strong>{overview.practiceCount}<small>题</small></strong></div><div><span>记忆保持率（近 4 周）</span><strong>{overview.retentionPercent === null ? '—' : `${Math.round(overview.retentionPercent * 100)}%`}</strong></div></div></section>
      <section className="surface insight-panel"><div className="insight-title"><Sparkles size={19} /><h2>知舟的学习观察</h2></div>{recommendation ? <><p><strong>{recommendation.title}</strong>：{recommendation.detail}</p><div className="insight-evidence"><CircleAlert size={17} /><span>建议来自当前工作区的真实证据。</span></div></> : <p>当前没有足够的证据生成学习建议。</p>}</section>
      <section className="surface upcoming-panel"><SectionHeader title="接下来" action={<CalendarDays size={19} />} />{overview.upcoming.length ? overview.upcoming.map((item, itemIndex) => <div className="upcoming-item" key={`${item.kind}-${item.title}-${item.date}-${itemIndex}`}><UpcomingDate value={item.date} /><div><strong>{item.title}</strong><p>{item.detail}</p></div></div>) : <p className="form-help">暂无已安排的考试或项目。</p>}</section>
    </div>
    <div className="demo-note"><Brain size={15} />首页只使用当前工作区的真实记录；空状态代表尚无数据，不填充示例。</div>
  </div>
}

function UpcomingDate({ value }: { value: string }) {
  const plain = /^(\d{4})-(\d{2})-(\d{2})$/.exec(value)
  const parsed = plain ? new Date(Number(plain[1]), Number(plain[2]) - 1, Number(plain[3])) : new Date(value)
  const valid = !Number.isNaN(parsed.getTime())
  const full = valid ? parsed.toLocaleDateString('zh-CN') : value
  const day = valid ? String(parsed.getDate()) : '—'
  const month = valid ? `${parsed.getMonth() + 1} 月` : ''
  return <time className="upcoming-date" dateTime={value} aria-label={full}><strong>{day}</strong><small>{month}</small></time>
}
