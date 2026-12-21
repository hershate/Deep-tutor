import { useCallback, useEffect, useRef, useState } from 'react'
import { ArrowRight, Brain, CalendarClock, Check, ChevronRight, CircleAlert, CircleHelp, Clock3, Layers3, Plus, RotateCcw, Sparkles } from '../components/icons'
import { Badge, Button, ConfirmDialog, EmptyState, hasOpenModal, LearningPath, Modal, ProgressBar, SectionHeader } from '../components/UI'
import { backend, onBackendEvent, reportBackendError, type LearningPlan, backendErrorMessage } from '../backend/client'
import { reviewBackend, type ReviewCard, type ReviewCardInput, type ReviewGrade, type ReviewHistoryEntry, type ReviewStats } from '../backend/review'
import { clampToBytes } from '../limits'
import type { PageId } from '../data'

const emptyStats: ReviewStats = { dueToday: 0, retention: null, estimatedMinutes: 0, tomorrow: 0, calendar: [] }
const emptyInput: ReviewCardInput = { front: '', back: '', tag: '', planId: null, nodeId: null }
const gradeNames: Record<ReviewGrade, string> = { again: '再来一次', hard: '困难', good: '良好', easy: '轻松' }
const firstGradeDays: Record<ReviewGrade, string> = { again: '10 分钟后', hard: '首次 2 天', good: '首次 5 天', easy: '首次 12 天' }
// 89#5：副标签按当前卡实际间隔/难度计算——原先恒显「首次 X 天」，非首次
// 卡四个按钮全部失真（如间隔 12.5 天 ease 2.5 的卡按「良好」实际得 31 天，
// 按钮仍写「首次 5 天」）；调度系数与 review/mod.rs schedule_next 一致
const gradeHint = (card: ReviewCard | null, grade: ReviewGrade): string => {
  if (!card || grade === 'again') return firstGradeDays[grade]
  if (card.repetitions === 0) return firstGradeDays[grade]
  const days = grade === 'hard' ? card.intervalDays * 1.2 : grade === 'good' ? card.intervalDays * card.ease : card.intervalDays * card.ease * 1.3
  return `${Math.max(1, Math.round(days))} 天后`
}

export default function Review({ notify, onNavigate }: { notify: (message: string) => void; onNavigate: (page: PageId) => void }) {
  const [card, setCard] = useState<ReviewCard | null>(null)
  const [loadError, setLoadError] = useState('')
  // P-038：统计是否真的读到过——首次读取失败时 stats 仍是 emptyStats
  //（dueToday=0、tomorrow=0），直接渲染就是凭空数据
  const [statsLoaded, setStatsLoaded] = useState(false)
  const [cards, setCards] = useState<ReviewCard[]>([])
  const [plans, setPlans] = useState<LearningPlan[]>([])
  const [stats, setStats] = useState<ReviewStats>(emptyStats)
  const [flipped, setFlipped] = useState(false)
  const [reviewed, setReviewed] = useState(0)
  const [busy, setBusy] = useState(false)
  const [manageOpen, setManageOpen] = useState(false)
  const [editorOpen, setEditorOpen] = useState(false)
  const [editing, setEditing] = useState<ReviewCard | null>(null)
  const [input, setInput] = useState<ReviewCardInput>(emptyInput)
  const [historyCard, setHistoryCard] = useState<number | null>(null)
  const [history, setHistory] = useState<ReviewHistoryEntry[]>([])
  const [logicOpen, setLogicOpen] = useState(false)

  // 51#3：序号守卫——评分后的 refresh 与事件 refresh 并发时，后到的旧响应
  // 不再把刚评过的卡拉回作答位（原先会污染 SM-2 间隔数据）
  const refreshSeq = useRef(0)
  const refresh = useCallback(async () => {
    const ticket = ++refreshSeq.current
    setLoadError('')
    try {
      const [next, allCards, nextStats, allPlans] = await Promise.all([
        reviewBackend.next(), reviewBackend.list(), reviewBackend.stats(), backend.listLearningPlans(),
      ])
      if (ticket !== refreshSeq.current) return
      setCard(next)
      setCards(allCards)
      setStats(nextStats)
      setStatsLoaded(true)
      // P-045：保留全部方案（含未成形知识图谱的方案）——项目删除后方案
      // 回到未采用态，卡片仍指向它，下拉必须能列出该方案（否则 select
      // 落到空白项）。后端 validate_scope 只在同时关联知识点时才要求方案
      // 已成形（review/mod.rs:232-242），未成形方案同样可关联，按
      // plan.result 过滤会把这类卡片再次落到空白项。
      setPlans(allPlans)
    } catch (error) {
      // 156#4：错误路径过 ticket 守卫——旧刷新的失败晚到不再在成功清错后重设横幅
      if (ticket === refreshSeq.current) { setLoadError(backendErrorMessage(error)); reportBackendError(error) }
    }
  }, [])

  useEffect(() => {
    // P-038：加载失败时错误横幅与「读取失败」面板互斥——原先两者同时呈现，
    // 视觉权重大于横幅的假空态让用户以为「今天没有卡要复习」
    // 156#4：错误处理已随 ticket 守卫移入 refresh 本体
    void refresh()
    let unlisten: (() => void) | undefined
    // 32#2：晚解析守卫——卸载早于 listen() resolve 时立即注销，不再泄漏
    // 一份绑定已卸载组件的回调（StrictMode 双挂载必现）
    let disposed = false
    onBackendEvent(event => {
      if (event.kind.startsWith('review.') || event.kind.startsWith('plan.')) void refresh().catch(reportBackendError)
    }).then(stopListening => { if (disposed) stopListening(); else unlisten = stopListening }).catch(reportBackendError)
    return () => { disposed = true; unlisten?.() }
  }, [refresh])

  const grade = useCallback(async (level: ReviewGrade) => {
    if (!card || !flipped || busy) return
    setBusy(true)
    try {
      const result = await reviewBackend.grade(card.id, level)
      setReviewed(value => value + 1)
      setFlipped(false)
      await refresh()
      const days = result.card.intervalDays
      notify(level === 'again' ? '已记录，将在 10 分钟后再次到期' : `已记录为「${gradeNames[level]}」，下次间隔 ${days.toFixed(2)} 天`)
    } catch (error) { reportBackendError(error, 'write') } finally { setBusy(false) }
  }, [card, flipped, busy, refresh, notify])

  useEffect(() => {
    const handler = (event: KeyboardEvent) => {
      if (editorOpen || manageOpen || !card || busy) return
      // 19#1：全局搜索/通知/快速记录/导师抽屉/专注层等 App 级弹层打开时
      // 不响应复习快捷键——否则空格被吞无法输入，翻面态数字键会在后台
      // 真实评分写库；焦点在输入框内同样跳过
      // P-142：弹层判定改用 MODAL_STACK 真源（133#7 同型修复）——原先用
      // document.querySelector('.overlay') 类名查询判「有弹层打开」，自绘弹层
      // 或类名重构即静默失效；App 级抽屉与专注层不入弹层栈，仍按其专用类名判定
      if (hasOpenModal() || document.querySelector('.drawer-overlay, .focus-overlay')) return
      if (event.target instanceof HTMLElement && event.target.closest('input, textarea, select, [contenteditable="true"]')) return
      if (event.code === 'Space') {
        // 68#2：焦点在按钮上时空格应激活按钮——只对 flashcard 之外的按钮让位
        //（flashcard 自身的 preventDefault 恰好防双翻，属正确部分）
        if (event.target instanceof HTMLElement && event.target.closest('button') && !event.target.closest('.flashcard')) return
        // 68#6：长按空格 keydown 每 33ms 重复触发翻面——repeat 只翻一次
        if (event.repeat) { event.preventDefault(); return }
        event.preventDefault(); setFlipped(value => !value)
      }
      const keys: Record<string, ReviewGrade> = { Digit1: 'again', Digit2: 'hard', Digit3: 'good', Digit4: 'easy' }
      if (flipped && keys[event.code]) { event.preventDefault(); void grade(keys[event.code]) }
    }
    window.addEventListener('keydown', handler)
    return () => window.removeEventListener('keydown', handler)
  }, [flipped, card, busy, editorOpen, manageOpen, grade])

  const edit = (item?: ReviewCard) => {
    setEditing(item ?? null)
    setInput(item ? { front: item.front, back: item.back, tag: item.tag, planId: item.planId, nodeId: item.nodeId } : emptyInput)
    setEditorOpen(true)
  }
  const save = async () => {
    if (!input.front.trim() || !input.back.trim() || busy) return
    setBusy(true)
    try {
      const payload = { ...input, front: input.front.trim(), back: input.back.trim(), tag: input.tag?.trim() || null, nodeId: input.planId ? input.nodeId : null }
      if (editing) await reviewBackend.update(editing.id, payload)
      else await reviewBackend.create(payload)
      setEditorOpen(false)
      await refresh()
      notify(editing ? '记忆卡修改已保存' : '记忆卡已加入复习队列')
    } catch (error) { reportBackendError(error, 'write') } finally { setBusy(false) }
  }
  // 20#5：删除记忆卡不可恢复（历史仍可查询）——确认后再执行
  const [removeCard, setRemoveCard] = useState<ReviewCard | null>(null)
  const remove = async (item: ReviewCard) => {
    // 115#10：remove 参与 busy——删除在途期间同卡「暂停/历史/编辑」原先
    // 可点出与用户操作矛盾的伪 not_found；ConfirmDialog 同步透传 busy
    if (busy) return
    setBusy(true)
    try {
      await reviewBackend.remove(item.id)
      if (historyCard === item.id) { setHistoryCard(null); setHistory([]) }
      await refresh()
      notify('记忆卡已删除，历史记录仍可查询')
    } catch (error) { reportBackendError(error, 'write') } finally { setBusy(false) }
  }
  const suspend = async (item: ReviewCard) => {
    // 32#10：busy 守卫——refresh 完成前的快速双击会两次取相互抵消
    if (busy) return
    setBusy(true)
    try {
      await reviewBackend.suspend(item.id, !item.suspended)
      await refresh()
      notify(item.suspended ? '记忆卡已恢复到复习队列' : '记忆卡已暂停，不会出现在到期队列')
    } catch (error) { reportBackendError(error, 'write') } finally { setBusy(false) }
  }
  // 51#3：showHistory 同型守卫——快速点 A 再点 B，A 后到不再覆盖 B 的展开区
  const historySeq = useRef(0)
  const showHistory = async (id: number) => {
    if (historyCard === id) { setHistoryCard(null); return }
    const ticket = ++historySeq.current
    try {
      const entries = await reviewBackend.history(id)
      if (ticket !== historySeq.current) return
      setHistory(entries)
      setHistoryCard(id)
    } catch (error) { reportBackendError(error) }
  }
  const nodes = plans.find(plan => plan.id === input.planId)?.result?.graph.nodes ?? []
  // P-045：下拉列出「已采用方案 + 卡片当前关联但已回到未采用态的方案」
  //——项目删除后关联方案不再被采用，原先只列已采用方案会让 select 落到
  // 空白项，用户看不到自己关联的是哪个方案
  const adoptedPlans = plans.filter(plan => plan.adoptedProjectId !== null)
  const linkedPlan = input.planId ? plans.find(plan => plan.id === input.planId) : undefined
  const planOptions = linkedPlan && linkedPlan.adoptedProjectId === null ? [...adoptedPlans, linkedPlan] : adoptedPlans
  const maximum = Math.max(...stats.calendar.map(day => day.count), 1)

  return <div className="page review-page">
    {loadError && <div className="form-error" role="alert"><span>复习数据读取失败：{loadError}</span><Button variant="secondary" size="sm" onClick={() => { setLoadError(''); void refresh().catch(error => { setLoadError(backendErrorMessage(error)); reportBackendError(error) }) }}>重试</Button></div>}
    <div className="page-heading"><div><h1>记忆复习</h1><p>先努力回忆，再查看答案；每次反馈都会持久化并计算下次到期时间。</p></div><div className="heading-actions"><Button variant="secondary" onClick={() => setManageOpen(true)}>管理记忆卡</Button><Button onClick={() => edit()}><Plus size={17} />创建记忆卡</Button></div></div>
    <LearningPath current="复习" onNavigate={step => { if (step !== '复习') onNavigate(step === '学习' ? 'study' : 'practice') }} />
    <div className="review-stats"><div><Layers3 size={20} /><span>今日待复习</span><strong>{statsLoaded ? stats.dueToday : '—'}<small>{statsLoaded ? '张' : ''}</small></strong></div><div><Brain size={20} /><span>历史反馈保持率</span><strong>{statsLoaded ? (stats.retention ?? '—') : '—'}<small>{statsLoaded && stats.retention !== null ? '%' : ''}</small></strong></div><div><Clock3 size={20} /><span>预计用时</span><strong>{statsLoaded ? stats.estimatedMinutes : '—'}<small>{statsLoaded ? '分钟' : ''}</small></strong></div><div><CalendarClock size={20} /><span>明日到期</span><strong>{statsLoaded ? stats.tomorrow : '—'}<small>{statsLoaded ? '张' : ''}</small></strong></div></div>
    <div className="review-layout">
      <section className="review-workspace">
        {card ? <>
          <div className="review-progress"><span>本次已复习 {reviewed} 张 · 当前还有 {stats.dueToday} 张今日到期</span><ProgressBar value={reviewed / Math.max(reviewed + stats.dueToday, 1) * 100} srLabel={`复习进度 ${Math.round(reviewed / Math.max(reviewed + stats.dueToday, 1) * 100)}%`} /><Badge tone="neutral">{card.tag}</Badge></div>
          <button className={`flashcard ${flipped ? 'is-flipped' : ''}`} onClick={() => setFlipped(!flipped)} disabled={busy} aria-label={flipped ? '查看问题' : '查看答案'}>
            <div className="flashcard-face flashcard-front"><span>问题</span><h2>{card.front}</h2><small><CircleHelp size={15} />先在心里作答，再点击查看答案</small></div>
            <div className="flashcard-face flashcard-back"><span>参考答案</span><h2>{card.back}</h2><small>对照你的回答，再诚实选择记忆程度</small></div>
          </button>
          <div className="review-keyboard">Space 翻卡 · 1 再来一次 · 2 困难 · 3 良好 · 4 轻松</div>
          {!flipped ? <Button size="lg" onClick={() => setFlipped(true)}>显示答案<ChevronRight size={18} /></Button> : <div className="review-grade">{(['again', 'hard', 'good', 'easy'] as ReviewGrade[]).map(level => <button key={level} className={`grade-${level}`} onClick={() => void grade(level)} disabled={busy}><span>{gradeNames[level]}</span><small>{gradeHint(card, level)}</small></button>)}</div>}
        </> : loadError ? <div className="review-complete"><span><CircleAlert size={32} /></span><h2>复习数据读取失败</h2><p>到期队列与复习统计暂时不可用，本次未读取到任何到期卡片。请重试后再看本轮安排。</p><div><Button onClick={() => { setLoadError(''); void refresh().catch(error => { setLoadError(backendErrorMessage(error)); reportBackendError(error) }) }}><RotateCcw size={17} />重试读取</Button><Button variant="secondary" onClick={() => setManageOpen(true)}>查看全部记忆卡</Button></div></div> : <div className="review-complete"><span><Check size={32} /></span><h2>{reviewed ? '本轮到期卡片复习完成' : '现在没有到期卡片'}</h2><p>本次完成 {reviewed} 次主动回忆；明日到期 {stats.tomorrow} 张。暂停或未来到期的卡片不会提前出现。</p><div><Button onClick={() => { void refresh().catch(reportBackendError) }}><RotateCcw size={17} />刷新到期队列</Button><Button variant="secondary" onClick={() => setManageOpen(true)}>查看全部记忆卡</Button></div></div>}
      </section>
      <aside className="review-side"><section className="surface forgetting-panel"><SectionHeader title="记忆节奏" description="未来 7 天真实到期卡片" /><div className="review-calendar">{stats.calendar.map((day, index) => <div key={day.date}><span style={{ height: `${Math.max(2, day.count / maximum * 96)}px` }} className={index === 0 ? 'active' : ''} /><small>{day.label}</small><strong>{day.count}</strong></div>)}</div></section><section className="surface review-method"><Sparkles size={20} /><h3>为什么先显示问题？</h3><p>主动回忆会暴露「看得熟但想不起」的假性掌握。反馈会保存为复习历史，并作为关联知识节点的学习证据。</p><button onClick={() => setLogicOpen(!logicOpen)}>了解复习安排逻辑<ArrowRight size={15} /></button>{logicOpen && <p>首次反馈：困难 2 天、良好 5 天、轻松 12 天；之后按上次间隔与难度系数计算。再来一次为 10 分钟，并清零连续次数。保持率按困难 60%、良好 80%、轻松 100% 的历史反馈均值计算（再来一次按 0% 计入均值）；预计每张 40 秒。</p>}</section></aside>
    </div>
    <Modal open={editorOpen} onClose={() => setEditorOpen(false)} title={editing ? '编辑记忆卡' : '创建记忆卡'}><div className="form-stack"><label>正面 · 问题<textarea rows={3} value={input.front} disabled={busy} onChange={event => setInput({ ...input, front: clampToBytes(event.target.value, 8000) })} placeholder="尽量一次只检查一个知识节点" /></label><label>背面 · 参考答案<textarea rows={4} value={input.back} disabled={busy} onChange={event => setInput({ ...input, back: clampToBytes(event.target.value, 20000) })} placeholder="保留关键解释，避免整段复制" /></label><label>标签<input value={input.tag ?? ''} disabled={busy} onChange={event => setInput({ ...input, tag: clampToBytes(event.target.value, 100) })} placeholder="例如：概率基础" /></label><label>关联学习方案<select value={input.planId ?? ''} disabled={busy} onChange={event => setInput({ ...input, planId: event.target.value || null, nodeId: null })}><option value="">不关联方案</option>{planOptions.map(plan => <option key={plan.id} value={plan.id}>{plan.adoptedProjectId === null ? `${plan.goal}（方案未采用）` : plan.goal}</option>)}</select></label>{input.planId && <label>关联知识节点<select value={input.nodeId ?? ''} disabled={busy} onChange={event => setInput({ ...input, nodeId: event.target.value || null })}><option value="">整个方案</option>{nodes.map(node => <option key={node.id} value={node.id}>{node.title}</option>)}</select></label>}<Button onClick={() => void save()} disabled={busy || !input.front.trim() || !input.back.trim()}>{editing ? '保存修改' : '加入复习队列'}</Button></div></Modal>
    <ConfirmDialog open={removeCard !== null} onClose={() => setRemoveCard(null)} onConfirm={() => { const item = removeCard; setRemoveCard(null); if (item) void remove(item) }} title="删除这张记忆卡？" description={`将删除「${removeCard?.front ?? ''}」及其复习排期；历史评分记录仍可查询。此操作不可恢复。`} confirmLabel="确认删除" busy={busy} />
    <Modal open={manageOpen} onClose={() => setManageOpen(false)} title={`管理 ${cards.length} 张记忆卡`} wide><div className="review-card-list">{cards.length === 0 && <EmptyState title="还没有记忆卡" description="关闭此窗口后可创建第一张。" />}{cards.length >= 200 && <p className="form-help">列表按到期时间排序，最多显示前 200 张；更早到期的旧卡仍会正常进入复习队列。</p>}{cards.map(item => <div className="review-card-row" key={item.id}><div><Badge tone={item.suspended ? 'amber' : 'neutral'}>{item.suspended ? '已暂停' : item.tag}</Badge><h3>{item.front}</h3><p>到期：{new Date(item.dueAt).toLocaleString()} · 间隔 {item.intervalDays.toFixed(2)} 天 · 难度系数 {item.ease.toFixed(2)}</p><div className="row-actions"><Button size="sm" variant="secondary" onClick={() => edit(item)}>编辑</Button><Button size="sm" variant="ghost" onClick={() => void suspend(item)}>{item.suspended ? '恢复' : '暂停'}</Button><Button size="sm" variant="ghost" onClick={() => void showHistory(item.id)}>{historyCard === item.id ? '收起历史' : '历史'}</Button><Button size="sm" variant="ghost" onClick={() => setRemoveCard(item)}>删除</Button></div>{historyCard === item.id && <div>{history.length ? history.map(entry => <p key={entry.id}>{new Date(entry.reviewedAt).toLocaleString()} · {gradeNames[entry.grade]} · {entry.previousInterval.toFixed(2)} → {entry.nextInterval.toFixed(2)} 天</p>) : <p>这张卡片还没有复习历史。</p>}</div>}</div></div>)}</div></Modal>
  </div>
}
