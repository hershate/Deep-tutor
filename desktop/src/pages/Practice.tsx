import { useCallback, useEffect, useRef, useState } from 'react'
import { ArrowRight, BookOpenCheck, CheckCircle2, ChevronRight, CircleAlert, Clock3, Lightbulb, RefreshCw, RotateCcw, SlidersHorizontal, Target, XCircle } from '../components/icons'
import { Badge, Button, EmptyState, LearningPath, Modal, ProgressBar, RevealExport, SectionHeader } from '../components/UI'
import SubjectivePractice from '../components/SubjectivePractice'
import ExamWorkspace from '../components/ExamWorkspace'
import { backend, backendErrorMessage, onBackendEvent, reportBackendError, type LearningPlan, isCancelRace, deltaThrottle } from '../backend/client'
import type { PageId } from '../data'
import { practiceBackend, type PracticeDetail, type PracticeInput, type PracticeMistake, type PracticeSet, type PracticeTarget, type QuestionSubject } from '../backend/practice'
import { practiceBankBackend, type BankItem } from '../backend/practiceBank'
import { QuestionText } from '../components/QuestionText'
import { statusName } from '../status'
import { clampToBytes } from '../limits'

type Tab = 'practice' | 'subjective' | 'mistakes' | 'exam'
const emptyInput: PracticeInput = { planId: '', stageId: null, count: 5, difficulty: 'adaptive', feedbackMode: 'immediate', kinds: ['choice', 'fill'] }
const subjectNames: Record<QuestionSubject, string> = {
  chinese: '语文', math: '数学', english: '英语', physics: '物理', chemistry: '化学',
  biology: '生物', politics: '政治', history: '历史', geography: '地理',
}
const stageNames: Record<'junior' | 'senior', string> = { junior: '初中', senior: '高中' }
/** 随机题组的领域与学段编在 stage_id（`random:{line}:{stage}`，S0-② 如实展示） */
const randomMeta = (set: PracticeSet) => {
  if (set.mode !== 'random') return null
  const match = /^random:([^:]+):([^:]+)$/.exec(set.stageId ?? '')
  if (!match) return { line: '', stage: 'senior' as const }
  return { line: match[1], stage: match[2] as 'junior' | 'senior' }
}


export default function Practice({ notify, target, onTargetConsumed, onNavigate, onOpenNetwork, onStudy }: { notify: (message: string) => void; target?: PracticeTarget | null; onTargetConsumed?: () => void; onNavigate?: (page: PageId) => void; onOpenNetwork?: (questionId: number, planId: string) => void; onStudy: (planId: string, stageId: string) => void }) {
  const [tab, setTab] = useState<Tab>('practice')
  // 76#3：考试/主观题长文草稿由本页持有——子组件随 tab 条件卸载不再丢稿
  //（计时仍由后端权威；对照笔记有后端草稿通道 43#1）
  const examDraftsRef = useRef<Record<number, string>>({})
  const subjectiveDraftsRef = useRef<Record<number, string>>({})
  const [plans, setPlans] = useState<LearningPlan[]>([])
  const [history, setHistory] = useState<PracticeSet[]>([])
  const [detail, setDetail] = useState<PracticeDetail | null>(null)
  const [mistakes, setMistakes] = useState<PracticeMistake[]>([])
  const [index, setIndex] = useState(0)
  const [selected, setSelected] = useState<number | null>(null)
  const [textAnswer, setTextAnswer] = useState('')
  const [hint, setHint] = useState(false)
  const [busy, setBusy] = useState(false)
  // 43#2：错题导出的独立 busy（busy 布尔位已被作答/收藏等复用）。
  // 134#9：取消生成的独立 busy——status 翻转前按钮仍可点，双击多发一次 IPC
  const [cancelling, setCancelling] = useState(false)
  const [exportBusy, setExportBusy] = useState(false)
  // 134#10：错题导出落盘路径——供「在资源管理器中显示」定位
  const [mistakeExportPath, setMistakeExportPath] = useState('')
  const [setupOpen, setSetupOpen] = useState(false)
  // S0-②（D-03）：出题来源分段——「按学习方案」与「随机学科」二选一
  const [setupSource, setSetupSource] = useState<'plan' | 'random' | 'bank'>('plan')
  const [bankItems, setBankItems] = useState<BankItem[]>([])
  const [bankSelected, setBankSelected] = useState<number[]>([])
  const [input, setInput] = useState<PracticeInput>(emptyInput)
  // S0-②（D-13 兜底）：错题读取失败不再拖垮整页——方案/历史失败仍是整页错误，
  // 错题失败只在本标签内提示并可重试
  const [mistakesError, setMistakesError] = useState('')
  const [loadError, setLoadError] = useState('')
  const currentId = useRef<number | null>(null)
  const requestId = useRef<string | null>(null)
  const autoStartedTarget = useRef<number | null>(null)

  useEffect(() => {
    if (!setupOpen) return
    void practiceBankBackend.list({ limit: 100 }).then(result => {
      setBankItems(result.items.filter(item => !['pending_dedup', 'rejected', 'draft'].includes(item.reviewStatus)))
      setBankSelected(current => current.filter(id => result.items.some(item => item.id === id)))
    }).catch(reportBackendError)
  }, [setupOpen])

  // 51#1：刷新序号守卫（照抄 Reports 28#4 的 refreshSequence 模式）——评分
  // 活跃期间事件密集刷新与用户切换练习集交错时，后到的旧响应不得回写，
  // 否则选中集被静默回退（A 切 B 后界面跳回 A、直播流串台）
  const refreshSequence = useRef(0)
  const refresh = useCallback(async () => {
    const ticket = ++refreshSequence.current
    setLoadError('')
    const [plansResult, historyResult, mistakesResult] = await Promise.allSettled([
      backend.listLearningPlans(), practiceBackend.history(), practiceBackend.mistakes(),
    ])
    if (ticket !== refreshSequence.current) return
    // 方案或历史失败仍是整页错误（页面主体依赖它们）；错题失败单独兜底
    if (plansResult.status === 'rejected') throw plansResult.reason
    if (historyResult.status === 'rejected') throw historyResult.reason
    // 51#1：只有已采用且有结果的方案进入下拉（原口径）
    const available = plansResult.value.filter(plan => plan.adoptedProjectId !== null && plan.result)
    setPlans(available)
    setHistory(historyResult.value)
    if (mistakesResult.status === 'fulfilled') {
      setMistakes(mistakesResult.value)
      setMistakesError('')
    } else {
      setMistakes([])
      setMistakesError(backendErrorMessage(mistakesResult.reason))
    }
    setInput(previous => previous.planId || !available[0] ? previous : { ...previous, planId: available[0].id })
    const id = currentId.current ?? historyResult.value[0]?.id ?? null
    currentId.current = id
    if (!id) { if (ticket === refreshSequence.current) setDetail(null); return }
    const next = await practiceBackend.detail(id)
    if (ticket !== refreshSequence.current) return
    requestId.current = next.set.requestId
    setDetail(next)
    setIndex(previous => Math.min(previous, Math.max(0, next.questions.filter(question => ['choice', 'fill'].includes(question.kind)).length - 1)))
  }, [])

  useEffect(() => {
    // 加载失败保留在页面上的错误横幅（含重试），不再只剩误导性空态
    void refresh().catch(error => { setLoadError(backendErrorMessage(error)); reportBackendError(error) })
    let unlisten: (() => void) | undefined
    // 32#2：晚解析守卫——卸载早于 listen() resolve 时立即注销，不再泄漏
    // 一份绑定已卸载组件的回调（StrictMode 双挂载必现）
    let disposed = false
    // 32#17：practice.* 事件密集期合并为一次全量刷新
    const throttledRefresh = deltaThrottle()
    onBackendEvent(event => {
      // 136#1：fire 回调补 disposed 判定——卸载后武装中的定时器触发不再发
      // 尾部 IPC（cancel 之外的第二道防线）
      if (event.kind.startsWith('practice.') && !disposed) throttledRefresh(() => void refresh().catch(reportBackendError))
    }).then(stop => { if (disposed) stop(); else unlisten = stop }).catch(reportBackendError)
    return () => { disposed = true; unlisten?.(); throttledRefresh.cancel() }
  }, [refresh])

  useEffect(() => {
    if (!target || target.autoStart) return
    setTab('practice')
    setSetupSource('plan')
    setInput(previous => ({ ...previous, planId: target.planId, stageId: target.stageId, nodeId: target.nodeId }))
    setSetupOpen(true)
    // 35#3：一次性导航目标消费即清——原先 App 级 target 永不清除，之后每次
    // 进入练习页都被拉回 practice 标签并强制弹窗
    onTargetConsumed?.()
  }, [target, onTargetConsumed])

  const chooseSet = (next: PracticeDetail) => {
    // 51#1：切换使在途刷新的序号失效——旧响应不得把界面拉回上一个选中集
    refreshSequence.current += 1
    currentId.current = next.set.id
    requestId.current = next.set.requestId
    setDetail(next)
    const objectiveQuestions = next.questions.filter(question => ['choice', 'fill'].includes(question.kind))
    setIndex(Math.max(0, objectiveQuestions.findIndex(question => !next.answeredQuestionIds.includes(question.id))))
    setSelected(null); setTextAnswer(''); setHint(false)
    setTab(next.set.mode === 'exam' ? 'exam' : next.set.kinds.some(kind => ['short', 'essay'].includes(kind)) ? 'subjective' : 'practice')
  }
  const generate = async (requestedInput?: PracticeInput) => {
    if (!requestedInput && setupSource === 'bank') {
      if (busy || !input.planId || !bankSelected.length) return
      setBusy(true)
      try {
        chooseSet(await practiceBankBackend.createSet(input.planId, bankSelected, input.feedbackMode))
        setSetupOpen(false)
        await refresh()
        notify('已从长期题库生成真实题组，题目与关系快照已保存')
      } catch (error) { reportBackendError(error) } finally { setBusy(false) }
      return
    }
    const generationInput = requestedInput ?? input
    const random = requestedInput ? false : setupSource === 'random'
    if (busy || !generationInput.kinds.length) return
    if (random ? !generationInput.subjectLine : !generationInput.planId) return
    setBusy(true)
    try {
      chooseSet(await practiceBackend.generate(random ? {
        ...generationInput,
        mode: 'random',
        planId: undefined,
        stageId: null,
        nodeId: null,
        variantOf: undefined,
        subjectLine: generationInput.subjectLine,
        subjectStage: generationInput.subjectStage ?? 'senior',
      } : {
        ...generationInput,
        mode: undefined,
        subjectLine: undefined,
        subjectStage: undefined,
      }))
      setSetupOpen(false)
      await refresh()
      notify('练习生成任务已保存，正在等待真实模型输出')
    } catch (error) { reportBackendError(error) } finally { setBusy(false) }
  }
  useEffect(() => {
    if (!target?.autoStart || autoStartedTarget.current === target.nonce || busy) return
    if (target.questionId && !target.questionKind) { setSetupOpen(true); return }
    autoStartedTarget.current = target.nonce
    const automaticInput: PracticeInput = {
      planId: target.planId,
      stageId: target.stageId,
      nodeId: target.nodeId || null,
      count: target.questionId ? 3 : 5,
      difficulty: 'adaptive',
      feedbackMode: 'immediate',
      kinds: target.questionId && target.questionKind ? [target.questionKind] : ['choice', 'fill', 'short', 'essay'],
      variantOf: target.questionId ?? undefined,
    }
    setSetupSource('plan')
    setInput(automaticInput)
    setSetupOpen(false)
    onTargetConsumed?.()
    void generate(automaticInput)
  }, [target, onTargetConsumed, busy])
  const cancel = async () => {
    // 134#9：busy 守卫对齐同页 20#7/32#10 范式——原先快速双击发出第二个
    // cancel IPC，后端返回 no_active_generation 后靠 isCancelRace 静默兜底
    if (!detail || cancelling) return
    setCancelling(true)
    try {
      setDetail(await practiceBackend.cancel(detail.set.id))
      await refresh()
      notify('已请求取消，正在停止模型请求')
    } catch (error) { if (!isCancelRace(error)) reportBackendError(error) } finally { setCancelling(false) }
  }
  const resume = async () => {
    if (!detail || busy) return
    setBusy(true)
    try {
      chooseSet(await practiceBackend.resume(detail.set.id))
      await refresh()
      notify('已从保存的任务状态恢复生成')
    } catch (error) { if (!isCancelRace(error)) reportBackendError(error) } finally { setBusy(false) }
  }
  const submit = async () => {
    if (!detail || busy) return
    const question = objectiveQuestions[index]
    if (!question || detail.answeredQuestionIds.includes(question.id)) return
    const answer = question.kind === 'choice' ? selected : textAnswer.trim()
    if (answer === null || answer === '') return
    setBusy(true)
    try {
      await practiceBackend.submit(detail.set.id, question.id, answer)
      setDetail(await practiceBackend.detail(detail.set.id))
      await refresh()
    } catch (error) { reportBackendError(error, 'write') } finally { setBusy(false) }
  }
  const bookmark = async () => {
    const question = objectiveQuestions[index]
    // 20#7：busy 守卫——快速双击会触发两次 toggle 相互抵消、两次详情拉取，
    // 且提示文案基于请求前闭包值与最终状态相反
    if (!question || busy) return
    setBusy(true)
    try {
      await practiceBackend.bookmark(question.id, !question.bookmarked)
      const next = await practiceBackend.detail(detail!.set.id)
      setDetail(next)
      const refreshed = next.questions.find(item => item.id === question.id)
      notify(refreshed?.bookmarked ? '已收藏本题、解析与资料依据' : '已取消收藏本题')
    } catch (error) { reportBackendError(error, 'write') } finally { setBusy(false) }
  }
  const exportMistakes = async () => {
    // 43#2：导出 busy——写盘期间按钮不可再点（连点会叠加多个保存对话框）
    if (exportBusy) return
    setExportBusy(true)
    try {
      // 37#5：与其他导出一致——原生保存对话框选位置，由后端落盘
      const destination = await backend.saveMaterialFile('DeepTutor-错题', 'json')
      if (!destination) return
      const result = await practiceBackend.exportMistakesFile(destination)
      // 134#10：记录落盘路径供 reveal 定位（后端已登记回执）
      setMistakeExportPath(destination)
      notify(`已从原生后端导出真实错题记录（${result.bytes.toLocaleString()} 字节）`)
    } catch (error) { reportBackendError(error) } finally { setExportBusy(false) }
  }
  const setMastered = async (item: PracticeMistake) => {
    // 32#10：busy 守卫——快速双击会两次取相互抵消
    if (busy) return
    setBusy(true)
    try {
      await practiceBackend.masterMistake(item.questionId, !item.mastered)
      setMistakes(await practiceBackend.mistakes())
      notify(item.mastered ? '已恢复为待巩固' : '已保存手动掌握标记')
    } catch (error) { reportBackendError(error, 'write') } finally { setBusy(false) }
  }
  const generateVariant = async (item: PracticeMistake) => {
    if (busy) return
    setBusy(true)
    try {
      chooseSet(await practiceBackend.generate({
        planId: item.planId,
        stageId: item.stageId,
        count: 3,
        difficulty: 'adaptive',
        feedbackMode: 'immediate',
        kinds: [item.kind],
        variantOf: item.questionId,
      }))
      await refresh()
      notify('已根据真实错题创建变式生成任务')
    } catch (error) { reportBackendError(error, 'write') } finally { setBusy(false) }
  }
  const selectHistory = async (id: number) => {
    // 51#1：busy 守卫——快速连点历史项会并发拉详情，后到者覆盖选中集
    if (busy) return
    setBusy(true)
    try { chooseSet(await practiceBackend.detail(id)) } catch (error) { reportBackendError(error) } finally { setBusy(false) }
  }

  const objectiveQuestions = detail?.questions.filter(question => ['choice', 'fill'].includes(question.kind)) ?? []
  const question = objectiveQuestions[index]
  const answered = question ? detail?.answeredQuestionIds.includes(question.id) ?? false : false
  const answer = question ? detail?.answers.find(item => item.questionId === question.id) : undefined
  const selectedValue = selected ?? (typeof answer?.response === 'number' ? answer.response : null)
  const plan = detail ? plans.find(item => item.id === detail.set.planId) : undefined
  const nodes = question?.nodeIds.map(id => plan?.result?.graph.nodes.find(node => node.id === id)?.title ?? id) ?? []
  const correctOption = typeof answer?.feedback?.answer === 'number' ? answer.feedback.answer : null
  const selectedPlan = plans.find(plan => plan.id === input.planId)
  // P-009：模拟考试卷不在「针对练习」「主观题」标签作答——这些标签没有
  // 倒计时提示，作答会静默计入考试，用户无从得知限时已开始
  const examNotice = <div className="practice-result"><span className="result-mark"><Clock3 size={34} /></span><h2>这是模拟考试卷</h2><p>模拟考试只在「模拟考试」标签作答，首次打开试卷才开始计时；这里不提供答题入口。</p><Button onClick={() => setTab('exam')}>打开模拟考试<ArrowRight size={17} /></Button></div>
  // P-112：错题本未掌握态显示节点原始 slug——节点 id 的语义是标题
  // （题头徽章、侧栏依据、生成弹窗下拉都按 graph.nodes 查标题），
  // 此处按错题所属方案查回标题，找不到时回退原 id
  const mistakeNodeTitles = (item: PracticeMistake) => {
    const graph = plans.find(plan => plan.id === item.planId)?.result?.graph
    return item.nodeIds.map(id => graph?.nodes.find(node => node.id === id)?.title ?? id)
  }
  /** 历史项/生成中的名称：随机题组如实标注领域与学段，其余按方案名 */
  const setLabel = (item: PracticeSet) => {
    const meta = randomMeta(item)
    if (meta) return `随机 · ${(subjectNames[meta.line as QuestionSubject] ?? meta.line) || '未指定领域'} · ${stageNames[meta.stage] ?? meta.stage}`
    return plans.find(plan => plan.id === item.planId)?.goal ?? item.planId
  }
  /** S0-②：入口统一——没有已采用的方案时直接落到「随机学科」分支 */
  const openSetup = () => {
    if (!plans.length) setSetupSource('random')
    setSetupOpen(true)
  }
  const detailRandomMeta = detail && detail.set.mode === 'random' ? randomMeta(detail.set) : null
  const firstLatency = detail?.metrics?.firstQuestionAt ? Math.max(0, Math.round((Date.parse(detail.metrics.firstQuestionAt) - Date.parse(detail.metrics.startedAt)) / 1000)) : null
  const readyLatency = detail?.metrics?.readyAt ? Math.max(0, Math.round((Date.parse(detail.metrics.readyAt) - Date.parse(detail.metrics.startedAt)) / 1000)) : null

  return <div className="page practice-page">
    <div className="page-heading"><div><h1>练习与测评</h1><p>题目、答案、解析和掌握证据都来自已保存的学习方案与真实模型结果；也可以不依赖方案，按学科随机出题。</p></div><Button onClick={openSetup}><SlidersHorizontal size={17} />生成练习</Button></div>
    <LearningPath current="练习" onNavigate={step => {
      if (step === '复习') onNavigate?.('review')
      if (step === '学习') {
        if (detail?.set.planId && detail.set.stageId) onStudy(detail.set.planId, detail.set.stageId)
        else onNavigate?.('study')
      }
    }} />
    {loadError && <div className="form-error" role="alert"><span>练习数据读取失败：{loadError}</span><Button variant="secondary" size="sm" onClick={() => { setLoadError(''); void refresh().catch(error => { setLoadError(backendErrorMessage(error)); reportBackendError(error) }) }}>重试</Button></div>}
    <div className="practice-tabs">{([{ id: 'practice', label: '练习' }, { id: 'mistakes', label: '错题本' }, { id: 'exam', label: '模拟考试' }] as { id: Tab; label: string }[]).map(item => <button key={item.id} className={tab === item.id || (item.id === 'practice' && tab === 'subjective') ? 'active' : ''} aria-pressed={tab === item.id || (item.id === 'practice' && tab === 'subjective')} onClick={() => setTab(item.id)}>{item.id === 'practice' ? <Target size={17} /> : item.id === 'mistakes' ? <RotateCcw size={17} /> : <Clock3 size={17} />}{item.label}{item.id === 'mistakes' && <span>{mistakes.filter(item => !item.mastered).length}</span>}</button>)}</div>
    {detail && ['practice', 'subjective'].includes(tab) && detail.set.kinds.some(kind => ['choice', 'fill'].includes(kind)) && detail.set.kinds.some(kind => ['short', 'essay'].includes(kind)) && <div className="practice-kind-switch" aria-label="题型作答区"><button className={tab === 'practice' ? 'active' : ''} onClick={() => setTab('practice')}>客观题</button><button className={tab === 'subjective' ? 'active' : ''} onClick={() => setTab('subjective')}>主观题</button></div>}

    {tab === 'practice' && <div className="practice-layout">
      <section className="surface question-surface">
        {!detail ? <div className="practice-result"><span className="result-mark"><BookOpenCheck size={36} /></span><h2>生成练习</h2><p>{plans.length ? '题目关联实际知识节点；方案包含资料时还会核验原文引用。也可以切换「随机学科」，不依赖方案直接出题。' : '还没有已采用的学习方案：可以直接按「随机学科」出题（不依赖方案与资料），或先在 AI 方案生成中创建并采用方案。'}</p><Button onClick={openSetup}>生成第一组练习<ArrowRight size={17} /></Button></div>
        : ['generating', 'cancelling'].includes(detail.set.status) ? <div className="practice-result" aria-live="polite"><span className="result-mark"><RefreshCw size={34} /></span><h2>{detail.set.status === 'cancelling' ? '正在取消生成' : '正在生成练习'}</h2><p>{setLabel(detail.set)} · 第 {detail.set.attempt} 次尝试</p><p>已校验 {detail.questions.length} / {detail.set.totalQuestions} 题{detail.questions.length < detail.set.totalQuestions ? '，其余题目将陆续出现' : '，整组即将就绪'}</p>{detail.questions.length > 0 && <div className="partial-question-list">{detail.questions.map((item, questionIndex) => <article key={item.id}><Badge tone="green">已校验 · 第 {questionIndex + 1} 题</Badge><h3><QuestionText text={item.prompt} /></h3></article>)}</div>}<p className="form-help">整组就绪后可作答；不会展示模型原始输出。{firstLatency !== null && `首题 ${firstLatency} 秒可见`}{readyLatency !== null && ` · 整组 ${readyLatency} 秒就绪`}{detail.metrics ? ` · 一次通过 ${detail.metrics.firstPassQuestions} 题 · 重试 ${detail.metrics.retryCount} 次` : ''}</p><Button variant="secondary" onClick={() => void cancel()} disabled={detail.set.status === 'cancelling' || cancelling}>取消生成</Button></div>
        : ['failed', 'cancelled', 'interrupted'].includes(detail.set.status) ? <div className="practice-result"><span className="result-mark"><CircleAlert size={34} /></span><h2>练习生成未完成</h2><p>{detail.set.error ? backendErrorMessage(detail.set.error) : '生成任务已停止'}</p><p>已保存的模型结果不会重复请求；需要重试时会使用新的请求标识。</p><Button onClick={() => void resume()} disabled={busy}>恢复生成<RefreshCw size={17} /></Button></div>
        : detail.set.mode === 'exam' ? examNotice
        : detail.set.status === 'completed' ? <div className="practice-result"><span className="result-mark"><BookOpenCheck size={36} /></span><p>{detail.set.mode === 'random' ? '本次随机练习' : '本次针对练习'}</p>{detail.set.score === null || detail.set.maxScore === null ? <h2>已完成 {detail.set.answeredQuestions} 题</h2> : <><h2>{Math.round(detail.set.score * 10) / 10} / {detail.set.maxScore}</h2><span>实际得分</span></>}<div className="result-analysis"><div><strong>{detail.set.mode === 'random' ? '随机题组完成：不依赖方案与资料，不写知识图谱证据' : '练习与知识证据已保存'}</strong><p>{detail.set.mode === 'random' ? `共提交 ${detail.set.answeredQuestions} 题。答错的题已进入错题本（随机题组的错题不支持生成变式）。` : `共提交 ${detail.set.answeredQuestions} 题。逐题答案与资料依据可在下方查看，掌握度同时参考其他学习与复习证据。`}</p></div>{detail.set.score !== null && detail.set.maxScore !== null ? <Badge tone={detail.set.maxScore > 0 && detail.set.score === detail.set.maxScore ? 'green' : 'amber'}>得分率 {detail.set.maxScore ? Math.round(detail.set.score / detail.set.maxScore * 100) : 0}%</Badge> : <Badge tone="neutral">提示模式：不公布总分</Badge>}</div><div className="result-actions">{detail.set.mode !== 'random' && detail.set.stageId ? <Button onClick={() => { const stageId = detail.set.stageId; if (stageId) onStudy(detail.set.planId, stageId) }}>返回学习<ArrowRight size={16} /></Button> : <Button onClick={openSetup}><RefreshCw size={17} />生成新练习</Button>}{detail.set.mode !== 'random' && <Button variant="secondary" onClick={openSetup}><RefreshCw size={17} />生成新练习</Button>}<Button variant="secondary" onClick={() => setTab('mistakes')}>查看错题本</Button><Button variant="ghost" onClick={() => onNavigate?.('review')}>到期复习</Button></div><details><summary>查看本组题目与解析</summary><div className="practice-citations">{detail.questions.map((item, questionIndex) => { const result = detail.answers.find(entry => entry.questionId === item.id); return <div key={item.id}><h3>{questionIndex + 1}. {item.prompt}</h3><p>{item.kind === 'choice' ? `正确选项：${typeof result?.feedback?.answer === 'number' ? item.options[result.feedback.answer] : '仅提示模式'}` : `参考答案：${result?.feedback?.answer ?? '仅提示模式'}`}</p><p>{result?.feedback?.explanation ?? result?.feedback?.hint}</p></div> })}</div></details></div>
        : question ? <>
          <div className="question-top"><div>{nodes.map(id => <Badge tone="green" key={id}>{plan?.result?.graph.nodes.find(node => node.id === id)?.title || id}</Badge>)} {/* 148#4：key 用节点 id——标题可同名 */}<span>{question.kind === 'choice' ? '单选题' : '填空题'} · 难度 {question.difficulty}/5</span></div><span>第 {index + 1} / {objectiveQuestions.length} 题</span></div>
          <ProgressBar value={detail.set.answeredQuestions / detail.set.totalQuestions * 100} srLabel={`作答进度 ${detail.set.answeredQuestions} / ${detail.set.totalQuestions} 题`} />
          <div className="question-body"><h2><QuestionText text={question.prompt} /></h2>{question.kind === 'choice' ? <div className="option-list">{question.options.map((option, optionIndex) => {
            const isCorrect = correctOption === optionIndex
            const isWrong = answered && selectedValue === optionIndex && answer?.correct === false
            return <button key={`${optionIndex}-${option}`} disabled={answered || busy} className={`${selectedValue === optionIndex ? 'selected' : ''} ${isCorrect ? 'correct' : ''} ${isWrong ? 'wrong' : ''}`} onClick={() => setSelected(optionIndex)}><span>{String.fromCharCode(65 + optionIndex)}</span><strong>{option}</strong>{isCorrect && <CheckCircle2 size={20} role="img" aria-label="正确选项" aria-hidden={false} />}{isWrong && <XCircle size={20} role="img" aria-label="你的错误选择" aria-hidden={false} />}</button>
          })}</div> : <input className="practice-fill-input" aria-label={`填空作答：${question.prompt}`} value={answered && typeof answer?.response === 'string' ? answer.response : textAnswer} disabled={answered || busy} onChange={event => setTextAnswer(clampToBytes(event.target.value, 30000))} placeholder="填写资料中的准确术语" />}
          {hint && !answered && <div className="hint-box"><Lightbulb size={18} /><p>{question.hint}</p></div>}
          {answered && answer && <div className={`answer-feedback ${answer.correct === true ? 'is-correct' : answer.correct === false ? 'is-wrong' : ''}`}><div>{answer.correct === true ? <CheckCircle2 size={21} /> : <CircleAlert size={21} />}<h3>{answer.correct === true ? '回答正确' : answer.correct === false ? '回答错误，解析与资料依据如下' : '答案已保存'}</h3></div><p>{answer.feedback?.explanation ?? answer.feedback?.hint ?? (detail.set.feedbackMode === 'deferred' ? '全部题目提交后统一显示答案与解析。' : '本组只提供提示，不显示标准答案。')}</p></div>}
          {answered && !answer && <div className="answer-feedback"><h3>答案已保存</h3><p>全部题目提交后统一显示答案与解析。</p></div>}
          {question.citations.length > 0 && <div className="practice-citations"><strong>本题资料依据</strong>{question.citations.map((citation, index) => <p key={`${citation.materialId}-${citation.quote}-${index}`}>资料 #{citation.materialId}：{citation.quote}</p>)}</div>}</div>
          <div className="question-actions">{onOpenNetwork && <Button variant="ghost" onClick={() => onOpenNetwork(question.id, detail.set.planId)}>知识网络</Button>}<Button variant="ghost" onClick={() => setHint(!hint)} disabled={answered}><Lightbulb size={17} />{hint ? '收起提示' : '只给一点提示'}</Button><Button variant="ghost" onClick={() => void bookmark()} disabled={busy}>{question.bookmarked ? '取消收藏' : '收藏解析'}</Button>{!answered ? <Button onClick={() => void submit()} disabled={busy || (question.kind === 'choice' ? selected === null : !textAnswer.trim())}>提交答案<ArrowRight size={17} /></Button> : <Button onClick={() => { setIndex(Math.min(index + 1, objectiveQuestions.length - 1)); setSelected(null); setTextAnswer(''); setHint(false) }} disabled={index === objectiveQuestions.length - 1}>下一题<ChevronRight size={17} /></Button>}</div>
        </> : <div className="practice-result"><p>{detail.questions.length ? '本组主观题有独立作答区，量规、草稿和评分记录保持不变。' : '题目尚未写入；题目由后端解析任务生成，稍后随事件自动更新。'}</p>{detail.questions.length > 0 && detail.set.kinds.some(kind => ['short', 'essay'].includes(kind)) && <Button onClick={() => setTab('subjective')}>打开主观题作答<ArrowRight size={16} /></Button>}</div>}
      </section>
      <aside className="practice-side"><section className="surface"><SectionHeader title="本组依据" description={detailRandomMeta ? '随机题组 · 不依赖学习方案与资料' : plan?.goal} />{detailRandomMeta ? <p className="side-copy">随机练习：{(subjectNames[detailRandomMeta.line as QuestionSubject] ?? detailRandomMeta.line) || '未指定领域'} · {stageNames[detailRandomMeta.stage] ?? detailRandomMeta.stage}。题目不携带资料引用与知识节点；答错自动进入错题本，但不支持生成变式。</p> : <p className="side-copy">范围：{detail?.set.nodeId ? `节点：${plan?.result?.graph.nodes.find(node => node.id === detail.set.nodeId)?.title ?? detail.set.nodeId}` : detail ? plan?.result?.stages.find(stage => stage.id === detail.set.stageId)?.title ?? '整个方案' : '尚未选择'}。每道题都通过知识节点校验；方案包含资料时还必须通过原文引用校验。</p>}{detail && <p className="side-copy">题型：{detail.set.kinds.map(kind => kind === 'choice' ? '单选' : kind === 'fill' ? '填空' : kind === 'short' ? '简答' : '论述').join('、')} · 反馈：{{ immediate: '逐题反馈', deferred: '统一反馈', hints: '只给提示' }[detail.set.feedbackMode]}</p>}</section><section className="surface"><SectionHeader title="真实练习历史" description="点击可恢复未完成的作答" /><div className="practice-history-list">{!history.length && <EmptyState title="还没有练习记录" description="生成并提交第一组练习后，真实练习历史会显示在这里。" />}{history.map(item => <button key={item.id} onClick={() => void selectHistory(item.id)}><span>{setLabel(item)}<small>第 {item.attempt} 次尝试 · {statusName(item.status)}</small></span><strong>{item.status === 'completed' && item.score !== null && item.maxScore !== null ? `${item.score} / ${item.maxScore}` : `${item.answeredQuestions} / ${item.totalQuestions}`}</strong></button>)}</div></section></aside>
    </div>}

    {tab === 'subjective' && <SubjectivePractice detail={detail} history={history} plans={plans} onUpdated={setDetail} onGenerated={chooseSet} onShowObjective={() => setTab('practice')} onShowExam={() => setTab('exam')} onNavigate={onNavigate} notify={notify} draftByQuestion={subjectiveDraftsRef} />}
    {tab === 'mistakes' && <section className="surface mistakes-surface"><SectionHeader title="真实错题与下一步" description="变式达到真实掌握阈值后自动更新原错题；手动标记会单独注明。" action={<><Button variant="secondary" size="sm" onClick={() => void exportMistakes()} disabled={exportBusy}>{exportBusy ? '正在导出…' : '导出错题'}</Button>{mistakeExportPath && <RevealExport path={mistakeExportPath} />}</>} />{mistakesError && <div className="form-error" role="alert"><span>错题本读取失败：{mistakesError}</span><Button variant="secondary" size="sm" onClick={() => { setMistakesError(''); void refresh().catch(error => { setMistakesError(backendErrorMessage(error)); reportBackendError(error) }) }}>重试</Button></div>}<div className="mistake-list">{!mistakes.length && !mistakesError && <EmptyState title="还没有错题" description="提交练习后，答错的题目会显示在这里。" />}{mistakes.map(item => <div className="mistake-row" key={item.questionId}><span className="mistake-count">{item.wrongCount}<small>次错误</small></span><div><Badge tone={item.mastered ? 'green' : 'neutral'}>{item.mastered ? item.masteredQuestionId ? `变式 #${item.masteredQuestionId} 通过` : '手动标记掌握' : item.planId ? mistakeNodeTitles(item).join('、') : `随机 · 无方案锚定`}</Badge><h3>{item.prompt}</h3><p>{item.reason} · 最近错误：{new Date(item.lastWrongAt).toLocaleString()}</p></div><div className="mistake-actions"><Button variant="secondary" size="sm" onClick={() => void generateVariant(item)} disabled={busy || !item.planId} title={item.planId ? undefined : '随机题组的错题不依赖方案，不支持生成变式'}>生成变式<ChevronRight size={15} /></Button><button onClick={() => void setMastered(item)} disabled={busy}>{item.mastered ? '恢复待巩固' : '标记掌握'}</button></div></div>)}</div></section>}
    {tab === 'exam' && <ExamWorkspace detail={detail} history={history} plans={plans} onUpdated={setDetail} onGenerated={chooseSet} notify={notify} draftByQuestion={examDraftsRef} />}

    <Modal open={setupOpen} onClose={() => setSetupOpen(false)} title="生成练习"><div className="form-stack"><div role="group" aria-label="出题来源" className="pet-actions"><Button variant={setupSource === 'plan' ? 'primary' : 'secondary'} size="sm" disabled={!plans.length} title={plans.length ? undefined : '需要先采用一个学习方案'} onClick={() => setSetupSource('plan')}>按学习方案</Button><Button variant={setupSource === 'random' ? 'primary' : 'secondary'} size="sm" onClick={() => setSetupSource('random')}>随机学科</Button><Button variant={setupSource === 'bank' ? 'primary' : 'secondary'} size="sm" onClick={() => setSetupSource('bank')}>长期题库</Button></div>{setupSource === 'bank' && <><label>抽题所属方案<select value={input.planId} onChange={event => setInput({ ...input, planId: event.target.value })}>{plans.map(plan => <option key={plan.id} value={plan.id}>{plan.goal}</option>)}</select></label><fieldset className="question-type-field"><legend>从长期题库选择 {bankSelected.length} 题</legend>{bankItems.map(item => <label key={item.id}><input type="checkbox" checked={bankSelected.includes(item.id)} onChange={event => setBankSelected(current => event.target.checked ? [...current, item.id] : current.filter(id => id !== item.id))} />{item.prompt} · {item.difficultyStar}★</label>)}{!bankItems.length && <p className="form-help">暂无可抽题目，请先在设置“题库整理”导入，或提升当前真实题组。</p>}</fieldset>{detail && <Button variant="secondary" size="sm" onClick={() => { setBusy(true); void practiceBankBackend.promoteSet(detail.set.id).then(() => { notify('当前题组已提升进长期题库') }).catch(error => { reportBackendError(error) }).finally(() => setBusy(false)) }} disabled={busy || !detail.set.planId}>提升当前题组进题库</Button>}</>}{setupSource === 'random' ? <><label>学习方案<select value={input.planId} onChange={event => setInput({ ...input, planId: event.target.value, stageId: null, nodeId: null })}><option value="" disabled>选择已采用的方案</option>{plans.map(plan => <option key={plan.id} value={plan.id}>{plan.goal}</option>)}</select></label><label>练习范围<select value={input.stageId ?? ''} onChange={event => setInput({ ...input, stageId: event.target.value || null, nodeId: null })}><option value="">整个学习方案</option>{selectedPlan?.result?.stages.map(stage => <option key={stage.id} value={stage.id}>{stage.title}</option>)}</select></label><label>针对知识节点（可选）<select value={input.nodeId ?? ''} onChange={event => setInput({ ...input, nodeId: event.target.value || null })}><option value="">当前范围的全部节点</option>{selectedPlan?.result?.stages.find(stage => stage.id === input.stageId)?.nodeIds.map(id => <option key={id} value={id}>{selectedPlan.result?.graph.nodes.find(node => node.id === id)?.title ?? id}</option>)}{!input.stageId && selectedPlan?.result?.graph.nodes.map(node => <option key={node.id} value={node.id}>{node.title}</option>)}</select></label></> : <><p className="form-help">随机题不依赖资料，因此不提供引用；答错的题会自动进入错题本，但不支持生成变式。</p><div className="form-grid"><label>学科领域<select value={input.subjectLine ?? ''} onChange={event => setInput({ ...input, subjectLine: (event.target.value || undefined) as QuestionSubject | undefined })}>{!input.subjectLine && <option value="" disabled>选择领域</option>}{(Object.keys(subjectNames) as QuestionSubject[]).map(line => <option key={line} value={line}>{subjectNames[line]}</option>)}</select></label><label>学段<select value={input.subjectStage ?? 'senior'} onChange={event => setInput({ ...input, subjectStage: event.target.value as 'junior' | 'senior' })}><option value="junior">初中</option><option value="senior">高中</option></select></label></div></>}<div className="form-grid"><label>题目数量<select value={input.count} onChange={event => setInput({ ...input, count: Number(event.target.value) })}>{[1, 5, 10, 20].map(count => <option key={count} value={count}>{count} 题</option>)}</select></label><label>难度<select value={input.difficulty} onChange={event => setInput({ ...input, difficulty: event.target.value as PracticeInput['difficulty'] })}><option value="adaptive">自适应</option><option value="basic">基础</option><option value="advanced">进阶</option><option value="comprehensive">综合</option></select></label></div><div className="question-type-presets"><Button variant="ghost" size="sm" onClick={() => setInput({ ...input, kinds: ['choice', 'fill'] })}>客观练习</Button><Button variant="ghost" size="sm" onClick={() => setInput({ ...input, kinds: ['short', 'essay'] })}>主观专项</Button></div><fieldset className="question-type-field"><legend>题型覆盖</legend>{(['choice', 'fill', 'short', 'essay'] as const).map(kind => <label key={kind}><input type="checkbox" checked={input.kinds.includes(kind)} onChange={event => setInput({ ...input, kinds: event.target.checked ? [...input.kinds, kind] : input.kinds.filter(item => item !== kind) })} />{{ choice: '单选 choice', fill: '填空 fill', short: '简答 short', essay: '论述 essay' }[kind]}</label>)}</fieldset><label>反馈方式<select value={input.feedbackMode} onChange={event => setInput({ ...input, feedbackMode: event.target.value as PracticeInput['feedbackMode'] })}><option value="immediate">每题提交后反馈</option><option value="deferred">全部完成后反馈</option><option value="hints">只给提示，不显示答案</option></select></label><Button onClick={() => void generate()} disabled={busy || !input.kinds.length || (setupSource === 'bank' ? !bankSelected.length : setupSource === 'plan' ? !input.planId : !input.subjectLine)}>开始真实生成<ArrowRight size={17} /></Button></div></Modal>
  </div>
}
