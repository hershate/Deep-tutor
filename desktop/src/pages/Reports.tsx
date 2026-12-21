import { useCallback, useEffect, useRef, useState } from 'react'
import { BookOpenCheck, Brain, CircleAlert, Clock3, Download, LoaderCircle, Target, TrendingUp } from '../components/icons'
import { Badge, Button, EmptyState, LineChart, MiniBars, ProgressBar, RevealExport, SectionHeader } from '../components/UI'
import { CalendarReport, PlanReport } from '../components/ReportViews'
import { backendErrorMessage, onBackendEvent, reportBackendError } from '../backend/client'
import { reportsBackend } from '../backend/reports'
import { engagementBackend } from '../backend/engagement'
import type { LearningReport, CalendarReport as CalendarData, TrendPoint } from '../backend/reports'
import type { DashboardOverview } from '../backend/engagement'

const periods = [{ id: '4w', label: '近 4 周' }, { id: '8w', label: '近 8 周' }, { id: 'semester', label: '本学期' }]
const percent = (value: number | null) => value === null ? '—' : `${Math.round(value * 100)}%`
const hours = (seconds: number) => (seconds / 3600).toFixed(1)

function Trend({ points }: { points: TrendPoint[] }) {
  if (!points.length) return <EmptyState title="暂无掌握证据" description="完成真实练习或复习后，这里才会出现按日期统计的掌握估计。" />
  const values = points.map(point => Math.round((point.value ?? 0) * 100))
  const labels = points.map(point => point.label)
  return points.length > 1 ? <LineChart values={values} labels={labels} /> : <MiniBars values={values} labels={labels} />
}

export default function Reports({ notify, target, onTargetConsumed, onOpenPlan, activity }: { notify: (message: string) => void; target?: { planId: string; stageId: string } | null; onTargetConsumed?: () => void; onOpenPlan: (planId: string) => void; activity?: DashboardOverview | null }) {
  const [period, setPeriod] = useState('8w')
  const [snapshotId, setSnapshotId] = useState<number | null>(null)
  const [view, setView] = useState('总览')
  const [report, setReport] = useState<LearningReport | null>(null)
  const [calendar, setCalendar] = useState<CalendarData | null>(null)
  const [error, setError] = useState('')
  const [busy, setBusy] = useState('')
  // 134#10：导出落盘路径——供「在资源管理器中显示」定位（后端已登记回执）
  const [exportPath, setExportPath] = useState('')
  const [selected, setSelected] = useState<string[]>([])
  const reportReadInFlight = useRef('')
  useEffect(() => { if (target) setView('按方案') }, [target])
  useEffect(() => {
    if (!target || !report) return
    const id = `stage-report:${target.planId.replace(/^plan-/, '')}:${target.stageId}`
    if (reportReadInFlight.current === id) return
    reportReadInFlight.current = id
    void engagementBackend.markRead(id)
      .then(() => onTargetConsumed?.())
      .catch(error => { reportReadInFlight.current = ''; reportBackendError(error, 'write') })
  }, [target, report, onTargetConsumed])

  // 28#4：序号守卫——切周期/事件风暴期并发刷新先发后至时，旧响应不得
  // 覆盖新周期的数据（tab 与图表短暂错配）
  const refreshSequence = useRef(0)
  // 62#3：周期切换在途无加载指示——视图停留旧周期数据且无任何反馈
  const [pending, setPending] = useState(false)
  const refresh = useCallback(async () => {
    const ticket = ++refreshSequence.current
    setPending(true)
    try {
      const [next, days] = await Promise.all([reportsBackend.report(period, snapshotId ?? undefined), reportsBackend.calendar()])
      if (ticket !== refreshSequence.current) return
      setReport(next)
      setCalendar(days)
      setError('')
    } catch (cause) {
      if (ticket !== refreshSequence.current) return
      setError(backendErrorMessage(cause)); reportBackendError(cause)
    } finally {
      // 被更新的请求取代时不落闸——由取代者负责复位
      if (ticket === refreshSequence.current) setPending(false)
    }
  }, [period, snapshotId])
  // 76#6：监听只挂载一次——原先依赖含 refresh（随 period 变化），切周期先注销
  // 再异步重挂，间隙到达的事件被丢弃；回调经 ref 取最新（51#9 同型）
  const refreshRef = useRef(refresh)
  useEffect(() => { refreshRef.current = refresh })
  useEffect(() => { void refresh() }, [refresh])
  useEffect(() => {
    let active = true
    let stop: (() => void) | undefined
    void onBackendEvent(event => {
      if (active && ['focus.', 'study.checkin', 'practice.', 'review.', 'plan.', 'report.', 'state.changed'].some(prefix => event.kind.startsWith(prefix))) void refreshRef.current()
    }).then(unlisten => { if (active) stop = unlisten; else unlisten() }).catch(reportBackendError)
    return () => { active = false; stop?.() }
  }, [])
  // 后台事件频繁重拉报告：只清掉已不存在的建议勾选，保留仍然有效的选择
  useEffect(() => { setSelected(previous => previous.filter(id => report?.recommendations.some(item => item.id === id) ?? false)) }, [report])

  const exportReport = async () => {
    setBusy('export')
    try {
      const destination = await reportsBackend.save()
      if (!destination) return
      const result = await reportsBackend.export(destination, period, snapshotId ?? undefined)
      setExportPath(destination)
      notify(`真实学习报告已导出：${result.bytes.toLocaleString()} 字节`)
    } catch (error) { reportBackendError(error) } finally { setBusy('') }
  }
  const adopt = async (ids: string[]) => {
    if (!ids.length || busy) return
    setBusy('adopt')
    try {
      const result = await reportsBackend.adopt(ids, period)
      notify(result.focus ? '已根据建议开始真实专注计时' : `已按真实建议加入 ${result.added} 项任务`)
      await refresh()
    } catch (error) { reportBackendError(error, 'write') } finally { setBusy('') }
  }
  const metrics = report?.metrics
  const difference = metrics && metrics.previousFocusSeconds > 0 ? (metrics.focusSeconds - metrics.previousFocusSeconds) / metrics.previousFocusSeconds : null
  return <div className="page reports-page">
    <div className="page-heading"><div><h1>学习报告</h1><p>只展示真实记录；没有证据时不以示例数字代替。</p></div><div className="heading-actions"><div className="segmented" aria-busy={pending}>{periods.map(item => <button key={item.id} className={period === item.id ? 'active' : ''} aria-pressed={period === item.id} onClick={() => { setPeriod(item.id); setSnapshotId(null) }}>{item.label}</button>)}{pending && <LoaderCircle size={15} className="spin" role="img" aria-label="正在切换周期" aria-hidden={false} />}</div><Button variant="secondary" disabled={busy === 'export'} onClick={() => void exportReport()}>{busy === 'export' ? <LoaderCircle size={16} className="spin" /> : <Download size={17} />}导出</Button>{exportPath && <RevealExport path={exportPath} />}</div></div>
    <div className="report-view-tabs">{['总览', '日历', '按方案'].map(item => <button key={item} className={view === item ? 'active' : ''} aria-pressed={view === item} onClick={() => setView(item)}>{item}</button>)}</div>
    {report && report.snapshots.length > 0 && <div className="report-snapshot-toolbar"><label>报告版本<select aria-label="报告版本" value={snapshotId ?? ''} onChange={event => setSnapshotId(event.target.value ? Number(event.target.value) : null)}><option value="">按当前分类重算</option>{report.snapshots.map(snapshot => <option key={snapshot.id} value={snapshot.id}>快照 {snapshot.id} · {new Date(snapshot.createdAt).toLocaleString()}</option>)}</select></label><span className="form-help">{report.recalculated ? '当前报告使用现行分类与原得分率口径；变化才另存快照，每方案保留最近 20 份。' : '正在阅读不可变历史快照；不会回填新证据，也不用于当前方案跳转。'}</span></div>}
    {error && <div className="form-error" role="alert"><CircleAlert size={16} /><span>{error}</span><Button variant="ghost" size="sm" onClick={() => { setError(''); void refresh() }}>重新读取</Button></div>}
    {!report ? error ? null : <div className="page-loading" role="status"><LoaderCircle size={22} className="spin" />正在读取真实学习记录…</div> : <>
      {view === '日历' && <CalendarReport data={calendar} onSaved={setCalendar} notify={notify} />}
      {view === '按方案' && <PlanReport report={report} onOpenPlan={planId => report.recalculated ? onOpenPlan(planId) : notify('历史快照仅供回看，请切换到当前报告再进入方案')} onAdopt={async ids => { if (report.recalculated) await adopt(ids); else notify('历史建议仅供回看，请切换到当前报告再采纳') }} busy={busy === 'adopt'} />}
      {view === '总览' && <>
        <div className="report-metrics"><div><span><Clock3 size={17} />有效学习记录</span><strong>{hours(metrics!.focusSeconds)}<small>小时</small></strong><p>{difference === null ? '按真实专注与已完成任务时间计算' : `${difference >= 0 ? '较上一周期增加' : '较上一周期减少'} ${Math.abs(difference * 100).toFixed(1)}%`}</p></div><div><span><BookOpenCheck size={17} />主动练习</span><strong>{metrics!.practiceCount}<small>题</small></strong><p>正确率 {percent(metrics!.correctPercent)}</p></div><div><span><Brain size={17} />记忆保持率</span><strong>{percent(metrics!.retentionPercent)}</strong><p>仅统计本周期真实复习</p></div><div><span><Target size={17} />目标状态</span><strong>{metrics!.goalStatus}</strong><p>{metrics!.goalDetail}</p></div></div>
        <div className="report-main-grid"><section className="surface report-trend"><SectionHeader title="掌握度变化" description="按真实证据日期计算，不把学习时长当作掌握度。" action={<Badge tone="green"><TrendingUp size={13} />真实证据</Badge>} /><Trend points={report.trend} /></section><aside className="surface time-composition"><SectionHeader title="专注时间构成" description={`已完成专注共 ${hours(report.timeComposition.reduce((sum, item) => sum + item.seconds, 0))} 小时`} />{report.timeComposition.length ? <div className="donut-legend">{report.timeComposition.map(item => <div key={item.kind}><span>{item.kind}</span><strong>{hours(item.seconds)}h</strong><ProgressBar value={Math.round(item.seconds / Math.max(1, report.timeComposition.reduce((sum, entry) => sum + entry.seconds, 0)) * 100)} srLabel={`${item.kind} 专注占比 ${Math.round(item.seconds / Math.max(1, report.timeComposition.reduce((sum, entry) => sum + entry.seconds, 0)) * 100)}%`} /></div>)}</div> : <EmptyState title="暂无已完成专注" description="开始并完成一次真实计时后，将按任务类型展示投入。" />}</aside></div>
        <div className="report-secondary-grid"><section className="surface mastery-table"><SectionHeader title="能力证据明细" description="掌握估计、练习与复习分别来自实际记录。" /><div className="table-wrap"><table><thead><tr><th scope="col">知识领域</th><th scope="col">掌握估计</th><th scope="col">练习正确率</th><th scope="col">复习保持</th><th scope="col">证据</th></tr></thead><tbody>{report.masteries.map(row => <tr key={`${row.planId}-${row.nodeId}`}><td><strong>{row.title}</strong></td><td><div className="table-progress"><ProgressBar value={Math.round((row.mastery ?? 0) * 100)} srLabel={`${row.title} 掌握估计 ${Math.round((row.mastery ?? 0) * 100)}%`} /><span>{percent(row.mastery)}</span></div></td><td>{percent(row.practiceAccuracy)}</td><td>{percent(row.retention)}</td><td>{row.evidenceCount} 条</td></tr>)}</tbody></table>{!report.masteries.length && <EmptyState title="没有能力证据" description="当前周期没有可计算的练习或复习记录。" />}</div></section><aside className="surface report-recommendations"><SectionHeader title="下一步建议" description="根据当前真实证据生成；采纳后才写入任务。" />{report.recommendations.length ? report.recommendations.map((item, index) => <label className="recommendation-item" key={item.id}><input type="checkbox" checked={selected.includes(item.id)} onChange={() => setSelected(previous => previous.includes(item.id) ? previous.filter(id => id !== item.id) : [...previous, item.id])} /><span>{String(index + 1).padStart(2, '0')}</span><div><h3>{item.title}</h3><p>{item.detail}</p></div></label>) : <EmptyState title="暂无可生成的建议" description="当前周期的练习、复习或专注证据不足；完成学习记录后再查看。" />}<Button variant="secondary" disabled={!report.recalculated || !selected.length || busy === 'adopt'} onClick={() => void adopt(selected)}>{!report.recalculated ? '历史建议仅供回看' : busy === 'adopt' ? '正在写入真实任务…' : '采纳所选建议'}</Button></aside></div>
        <details className="report-method"><summary>指标口径与证据范围</summary><span>专注使用实际秒数，已完成任务使用其保存的方案分钟，同一任务两者只取较大者不重复相加；掌握估计按本周期窗口汇总练习、复习与考试证据（知识地图为全历史口径），不代表标准化考试成绩；主动练习只计实际作答的题。</span></details>
        {activity && <div className="report-secondary-grid report-activity-review"><section className="surface rhythm-panel"><SectionHeader title="近 7 天学习节奏" description={`真实记录 ${(activity.week.reduce((sum, day) => sum + day.seconds / 60, 0) / 60).toFixed(1)} 小时 · 柱高为每日分钟`} action={<Badge tone="green"><TrendingUp size={13} />真实数据</Badge>} /><MiniBars values={activity.week.map(day => day.seconds / 60)} labels={activity.week.map(day => new Date(`${day.kind}T00:00:00`).toLocaleDateString('zh-CN', { weekday: 'short' }))} /><div className="rhythm-stats"><div><span>有效学习记录</span><strong>{(activity.focusSeconds / 3600).toFixed(1)}<small>小时</small></strong></div><div><span>主动练习</span><strong>{activity.practiceCount}<small>题</small></strong></div><div><span>连续记录</span><strong>{activity.streak}<small>天</small></strong></div></div></section><section className="surface insight-panel"><div className="insight-title"><Brain size={19} /><h2>知舟的学习观察</h2></div>{activity.recommendation ? <><p><strong>{activity.recommendation.title}</strong>：{activity.recommendation.detail}</p><div className="insight-evidence"><CircleAlert size={17} /><span>建议来自当前工作区的真实证据；接下来还有 {activity.upcoming.length} 项安排。</span></div></> : <p>当前没有足够的证据生成学习建议。</p>}</section></div>}
      </>}
    </>}
  </div>
}
