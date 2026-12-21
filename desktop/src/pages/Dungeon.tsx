import { useCallback, useEffect, useRef, useState } from 'react'
import { Check, CircleAlert, LoaderCircle, RefreshCw } from '../components/icons'
import { Badge, Button, ConfirmDialog, EmptyState, GameWorkspaceNav, ProgressBar, SectionHeader } from '../components/UI'
import type { PageId } from '../data'
import { backendErrorMessage, deltaThrottle, expectedOutcomeHint, onBackendEvent, reportBackendError } from '../backend/client'
import { localId } from '../ids'
import type { QuestionSubject } from '../backend/practice'
import { practiceBackend, type PracticeDetail } from '../backend/practice'
import { QuestionText } from '../components/QuestionText'
import { gameBackend, type DungeonState, type GameOverview } from '../backend/game'
import { GamePageHeading, petLineNames as gamePetLineNames } from '../components/GameUI'
import { PetStage, derivePetMood } from '../game/presentation'

/** 秘境闯关：每层一个随机题组（5 题），答错扣命，通关逐层发币。 */
const petLineNames: Record<string, string> = {
  chinese: '语文', math: '数学', english: '英语', physics: '物理', chemistry: '化学',
  biology: '生物', politics: '政治', history: '历史', geography: '地理',
}
const layerKindNames: Record<string, string> = {
  normal: '普通层', reward: '奖励关', punish: '挑战关', absolute: '绝对限定',
}

export default function Dungeon({ notify, onNavigate }: { notify: (message: string) => void; onNavigate: (page: PageId) => void }) {
  const [dungeon, setDungeon] = useState<DungeonState | null>(null)
  const [overview, setOverview] = useState<GameOverview | null>(null)
  const [detail, setDetail] = useState<PracticeDetail | null>(null)
  const [loadError, setLoadError] = useState('')
  const [busy, setBusy] = useState('')
  // S0-③：开启表单的内联错误——生成失败回到表单并说明原因，不残留运行
  const [startError, setStartError] = useState('')
  // S0-③（B-s13/D-04）：放弃与复活都要过确认框
  const [abandonOpen, setAbandonOpen] = useState(false)
  const [reviveOpen, setReviveOpen] = useState(false)
  // S0-③（D-20）：主观题判分失败的「放弃该题按 0 分」确认框
  const [abandonQuestionOpen, setAbandonQuestionOpen] = useState(false)
  const abandonQuestionRef = useRef<number | null>(null)
  const [startLine, setStartLine] = useState<QuestionSubject>('chinese')
  const [startStage, setStartStage] = useState<'junior' | 'senior'>('senior')
  const [drafts, setDrafts] = useState<Record<number, string>>({})
  // B-s9（S2）：选择题两步提交的「已选下标」，提交时才判分扣命
  const [choiceSelected, setChoiceSelected] = useState<number | null>(null)
  const draftTimers = useRef(new Map<number, number>())
  const draftLoadedFor = useRef<number | null>(null)
  const disposed = useRef(false)
  const loadSequence = useRef(0)
  const activeSetId = useRef<number | null>(null)

  const loadDungeon = useCallback(async () => {
    const ticket = ++loadSequence.current
    const [next, nextOverview] = await Promise.all([gameBackend.dungeonState(), gameBackend.overview()])
    if (disposed.current || ticket !== loadSequence.current) return
    setDungeon(next)
    setOverview(nextOverview)
    setLoadError('')
    const setId = next.run?.layerSetId ?? null
    if (activeSetId.current !== setId) {
      activeSetId.current = setId
      setDetail(null)
    }
    if (setId !== null) {
      const layerDetail = await practiceBackend.detail(setId)
      if (!disposed.current && ticket === loadSequence.current && activeSetId.current === setId) setDetail(layerDetail)
    }
  }, [])

  useEffect(() => {
    disposed.current = false
    void loadDungeon().catch(error => { if (!disposed.current) { setLoadError(backendErrorMessage(error)); reportBackendError(error) } })
    // D-15（S0-③）：生成在后台完成/失败、层结算、复活等事件发生时页面自动
    // 重读——此前页面没有任何监听，生成完成后停在「正在生成本层题组…」，
    // 只能切页再切回
    const throttled = deltaThrottle()
    let effectDisposed = false
    let unlisten: (() => void) | undefined
    onBackendEvent(event => {
      if (!disposed.current && (event.kind.startsWith('practice.') || event.kind.startsWith('game.'))) {
        throttled(() => { void loadDungeon().catch(reportBackendError) })
      }
    }).then(stop => { if (effectDisposed) stop(); else unlisten = stop }).catch(reportBackendError)
    return () => { effectDisposed = true; disposed.current = true; unlisten?.(); throttled.cancel() }
  }, [loadDungeon])

  // 主观题判分流式：答题后轮询层题组详情直到全部 done（秘境层固定 immediate 口径）。
  // B-s11（S2/G-UI-9）：上限 60 次（约 90 秒），到顶停轮询转「稍后回来看」的
  // 手动刷新——事件监听（D-15）仍会在 grading 状态变化时自动重读
  const [pollExhausted, setPollExhausted] = useState(false)
  const hasGrading = detail?.answers.some(answer => answer.status === 'grading') ?? false
  useEffect(() => {
    if (!detail || !hasGrading) return
    const setId = detail.set.id
    let attempts = 0
    let stopped = false
    const timer = setInterval(() => {
      attempts += 1
      if (attempts > 60) {
        stopped = true
        clearInterval(timer)
        if (!disposed.current) setPollExhausted(true)
        return
      }
      void practiceBackend.detail(setId).then(next => {
        if (disposed.current || stopped || activeSetId.current !== setId) return
        setDetail(next)
        if (!next.answers.some(answer => answer.status === 'grading')) {
          stopped = true
          clearInterval(timer)
        }
      }).catch(error => { if (!disposed.current && activeSetId.current === setId) reportBackendError(error) })
    }, 1500)
    return () => { stopped = true; clearInterval(timer) }
  }, [detail?.set.id, hasGrading])
  useEffect(() => { setPollExhausted(false) }, [detail?.set.id, hasGrading])
  // 新题组载入时复位两步提交选择；B-s10（S2）：读取
  // 未作答主观题的草稿（意外关闭后回到原题原文）
  useEffect(() => {
    if (!detail) return
    setChoiceSelected(null)
    if (draftLoadedFor.current === detail.set.id) return
    draftLoadedFor.current = detail.set.id
    for (const question of detail.questions) {
      if (!['short', 'essay'].includes(question.kind)) continue
      if (detail.answeredQuestionIds.includes(question.id)) continue
      void practiceBackend.getAnswerDraft(question.id).then(draft => {
        if (disposed.current || !draft) return
        setDrafts(current => current[question.id] !== undefined ? current : { ...current, [question.id]: draft })
      }).catch(reportBackendError)
    }
  }, [detail?.set.id])

  /** 所有写动作统一走这里：成功提示、失败按预期码分流，最后重读状态 */
  const withBusy = (tag: string, action: () => Promise<unknown>, done?: string) => {
    if (busy) return
    setBusy(tag)
    void action()
      .then(() => { if (done) notify(done) })
      .catch(error => {
        const hint = expectedOutcomeHint(error)
        if (hint) notify(hint)
        else reportBackendError(error, 'write')
      })
      .finally(() => { setBusy(''); void loadDungeon().catch(reportBackendError) })
  }

  const start = () => {
    if (busy) return
    setStartError('')
    setBusy('start')
    void gameBackend.startDungeon(startLine, startStage)
      .then(() => {
        notify('秘境已开启')
        return loadDungeon().catch(error => {
          if (!disposed.current) { setLoadError(backendErrorMessage(error)); reportBackendError(error) }
        })
      })
      .catch(error => setStartError(backendErrorMessage(error)))
      .finally(() => setBusy(''))
  }

  // S0-③（D-05）：结算不再追加生成请求（D-18 由后端兜底），失败不弹成功提示
  const settle = () => {
    const current = dungeon?.run
    if (!current || busy) return
    setBusy('settle')
    void gameBackend.settleDungeonLayer(current.id)
      .then(() => { notify('本层已结算'); return loadDungeon() })
      .catch(error => reportBackendError(error, 'write'))
      .finally(() => setBusy(''))
  }

  const refresh = () => { void loadDungeon().catch(reportBackendError) }

  const submitAnswer = (questionId: number, answer: number | string) => {
    if (!detail || busy) return
    const setId = detail.set.id
    const ticket = ++loadSequence.current
    setBusy(`q-${questionId}`)
    const timer = draftTimers.current.get(questionId)
    if (timer) { clearTimeout(timer); draftTimers.current.delete(questionId) }
    void practiceBackend
      .submit(setId, questionId, answer)
      .then(() => practiceBackend.detail(setId))
      .then(next => {
        if (disposed.current || ticket !== loadSequence.current || activeSetId.current !== setId) return
        setDetail(next)
        setDrafts(current => { const copy = { ...current }; delete copy[questionId]; return copy })
        setChoiceSelected(null)
      })
      .catch(error => reportBackendError(error, 'write'))
      .finally(() => {
        setBusy('')
        if (ticket !== loadSequence.current && !disposed.current) void loadDungeon().catch(reportBackendError)
      })
  }

  // S0-③（D-20）：主观题判分失败/被打断/被取消的三个出口——后端命令早就在
  // （练习页与考试页在用），秘境页此前一个都没接，层因此永远做不完
  const gradingAction = (tag: string, action: () => Promise<PracticeDetail>, done: string) => {
    if (busy || !detail) return
    const setId = detail.set.id
    const ticket = ++loadSequence.current
    setBusy(tag)
    void action()
      .then(next => {
        if (!disposed.current && ticket === loadSequence.current && activeSetId.current === setId) setDetail(next)
        notify(done)
      })
      .catch(error => reportBackendError(error, 'write'))
      .finally(() => {
        setBusy('')
        if (ticket !== loadSequence.current && !disposed.current) void loadDungeon().catch(reportBackendError)
      })
  }
  const confirmAbandonQuestion = () => {
    const answerId = abandonQuestionRef.current
    setAbandonQuestionOpen(false)
    if (answerId === null) return
    gradingAction(`abandon-answer-${answerId}`, () => practiceBackend.abandonAnswer(answerId), '该题已按 0 分计，可继续作答本题组的其他题目')
  }

  const run = dungeon?.run ?? null
  const companion = overview?.pets.find(pet => pet.line === (run?.line ?? startLine)) ?? null
  const setStatus = detail?.set.status
  const layerGenerating = setStatus !== undefined && ['generating', 'cancelling'].includes(setStatus)
  const layerGenerateFailed = setStatus !== undefined && ['failed', 'cancelled', 'interrupted'].includes(setStatus)
  const answeredIds = new Set(detail?.answeredQuestionIds ?? [])
  const pending = detail?.questions.filter(question => !answeredIds.has(question.id)) ?? []
  const wrongCount = detail?.answers.filter(answer => answer.status === 'done' && answer.correct === false).length ?? 0
  // D-10（S0-③）：通关后 currentLayer 已写为 total+1，界面不再拼出「第 4/3 层」
  const hudTitle = run
    ? run.status === 'completed'
      ? `已通关（${run.totalLayers} 层） · ${layerKindNames[run.layerKind] ?? run.layerKind}`
      : `第 ${Math.min(run.currentLayer, run.totalLayers)}/${run.totalLayers} 层 · ${layerKindNames[run.layerKind] ?? run.layerKind}`
    : ''

  return <div className="page dungeon-page"><GameWorkspaceNav current="dungeon" onNavigate={onNavigate} />
    <GamePageHeading title="秘境闯关" description="3 层随机题组检验真实掌握；答错扣生命，通关获得能量，错题自动回到学习闭环。" currencies={overview?.currencies} actions={<div className="heading-actions"><Badge tone="blue">{petLineNames[run?.line ?? startLine] ?? run?.line ?? startLine}线</Badge><Button variant="secondary" size="sm" onClick={refresh}><RefreshCw size={15} />刷新</Button></div>} />
    {loadError && <div className="form-error" role="alert"><CircleAlert size={16} />{loadError}<Button variant="ghost" size="sm" onClick={refresh}><RefreshCw size={14} />重试</Button></div>}
    {!dungeon && !loadError && <div className="page-loading" role="status"><LoaderCircle size={22} className="spin" />正在读取秘境状态…</div>}
    <section className="dungeon-rule-strip"><div><strong>3 × 5</strong><span>三层 · 每层五题</span></div><div><strong>3</strong><span>初始生命 · 技能可增加</span></div><div><strong>0</strong><span>现金消费 · 只使用学习能量</span></div>{companion && <div className="dungeon-companion"><PetStage line={companion.line} level={companion.level} career={companion.career} appearance={companion.appearance ?? {}} mood={derivePetMood(companion)} size="sm" /><span><strong>{gamePetLineNames[companion.line]}伙伴</strong><small>Lv.{companion.level} · {companion.career ?? '与你共同挑战'}</small></span></div>}</section>
    {run && run.status !== 'failed' && <section className="surface dungeon-hud"><SectionHeader title={hudTitle} description={`${petLineNames[run.line] ?? run.line}线 · ${run.stage === 'junior' ? '初中' : '高中'}学段`} action={run.status === 'active' ? <Button variant="ghost" size="sm" onClick={() => setAbandonOpen(true)}>放弃本次秘境</Button> : undefined} />
      <ProgressBar value={Math.min(Math.round((run.currentLayer - 1) / run.totalLayers * 100), 100)} srLabel={`秘境进度 ${run.currentLayer}/${run.totalLayers} 层`} />
      <div className="dungeon-layer-track" aria-label={`当前第 ${Math.min(run.currentLayer, run.totalLayers)} 层，共 ${run.totalLayers} 层`}>{Array.from({ length: run.totalLayers }, (_, index) => index + 1).map(layer => <span key={layer} className={layer < run.currentLayer || run.status === 'completed' ? 'is-done' : layer === run.currentLayer ? 'is-current' : ''}>{layer < run.currentLayer || run.status === 'completed' ? <Check size={14} /> : layer}</span>)}</div>
      <div className="pet-stats"><span>能量累计 {run.rewardVitality}</span>{run.absoluteHit && <span>已遇绝对限定</span>}{run.status === 'active' && (() => {
        // G-06（S2）：生命实时显示——结算后生命 − 本层已错题数
        const effectiveLives = Math.max(run.lives - wrongCount, 0)
        return <Badge tone={effectiveLives > 1 ? 'green' : effectiveLives === 1 ? 'amber' : 'red'}>实时生命 {effectiveLives}{effectiveLives === 1 ? '（再错 1 题耗尽）' : ''}</Badge>
      })()}</div>
      {run.status === 'completed' && <div className="dungeon-dead"><p>秘境通关！奖励已入账，可在下方开启下一次挑战。</p></div>}
    </section>}
    {dungeon && (!run || run.status === 'abandoned' || run.status === 'completed') && <section className="surface dungeon-form"><SectionHeader title={run?.status === 'completed' ? '再来一次' : '开启新的秘境'} description="选择学科领域与学段；开启后生成第一层随机题组。" />
      <div className="dungeon-kind-guide"><span><strong>普通层</strong><small>巩固当前领域</small></span><span><strong>奖励关</strong><small>额外装备掉落</small></span><span><strong>挑战关</strong><small>难度更高，能量加成</small></span><span><strong>绝对限定</strong><small>极低概率独特掉落</small></span></div>
      <div className="form-stack">
        <label className="form-field"><span>学科领域</span><select value={startLine} onChange={event => setStartLine(event.target.value as QuestionSubject)}>{Object.entries(petLineNames).map(([id, name]) => <option key={id} value={id}>{name}</option>)}</select></label>
        <label className="form-field"><span>学段</span><select value={startStage} onChange={event => setStartStage(event.target.value as 'junior' | 'senior')}><option value="senior">高中</option><option value="junior">初中</option></select></label>
        {startError && <p className="form-help" role="alert">生成失败：{startError}。处理后可直接再点一次，本条秘境没有残留记录。</p>}
        <Button disabled={busy !== ''} onClick={start}>{busy === 'start' ? '正在生成第一层…' : '开启秘境（生成第 1 层）'}</Button>
      </div></section>}
    {run?.status === 'active' && run.layerSetId === null && <section className="surface"><p className="form-help">本层题组还没有生成：需要已配置的模型供应商，生成完成后自动出现；也可以手动重试。</p><div className="pet-actions"><Button variant="secondary" disabled={busy !== ''} onClick={() => withBusy('ensure', () => gameBackend.ensureDungeonLayer(run.id))}>{busy === 'ensure' ? '正在生成…' : '生成题组'}</Button><Button variant="ghost" disabled={busy !== ''} onClick={() => setAbandonOpen(true)}>放弃本次秘境</Button></div></section>}
    {run?.status === 'active' && detail && layerGenerating && <section className="surface"><p className="form-help">{detail.set.status === 'cancelling' ? '正在取消生成本层题组…' : '正在生成本层题组…'}完成后会自动出现，不需要刷新页面。</p><Button variant="ghost" disabled={busy !== ''} onClick={() => setAbandonOpen(true)}>放弃本次秘境</Button></section>}
    {run?.status === 'active' && detail && layerGenerateFailed && <section className="surface"><p className="form-help" role="alert">本层题组没有生成成功：{detail.set.error ? backendErrorMessage(detail.set.error) : '生成任务已停止'}。可以重新生成（已入账的奖励不受影响），或放弃本次秘境。</p><div className="pet-actions"><Button disabled={busy !== ''} onClick={() => withBusy('ensure', () => gameBackend.ensureDungeonLayer(run.id))}>{busy === 'ensure' ? '正在重新生成…' : '重新生成'}</Button><Button variant="ghost" disabled={busy !== ''} onClick={() => setAbandonOpen(true)}>放弃本次秘境</Button></div></section>}
    {run?.status === 'active' && detail && detail.set.status === 'ready' && <section className="surface">
      <SectionHeader title="本层题目" description={`${pending.length} 题待作答 · 本层已错 ${wrongCount} 题（每错 1 题扣 1 生命）`} />
      {pollExhausted && detail.answers.some(answer => answer.status === 'grading') && <p className="form-help" role="alert">判分时间较长，已停止自动等待；可点「刷新秘境状态」手动查看，结果稍后自动送达。</p>}
      {detail.questions.map(question => {
        const answered = answeredIds.has(question.id)
        const answer = detail.answers.find(item => item.questionId === question.id)
        const draft = drafts[question.id]
        const gradingStuck = answer !== undefined && ['failed', 'cancelled', 'interrupted'].includes(answer.status)
        return <div className="dungeon-question" key={question.id}>
          <div className="question-top"><Badge tone={answered ? (answer?.correct ? 'green' : 'red') : 'neutral'}>{answered ? (answer?.correct ? '答对' : answer ? (answer.status === 'done' ? '答错' : '评分未完成') : '答错') : `第 ${question.position + 1} 题`}</Badge><strong><QuestionText text={question.prompt} /></strong></div>
          {!answered && question.kind === 'choice' && <div className="form-stack">
            <div className="pet-actions" role="radiogroup" aria-label={`第 ${question.position + 1} 题选项`}>{question.options.map((option, index) => <Button key={index} variant={choiceSelected === index ? 'primary' : 'secondary'} size="sm" aria-pressed={choiceSelected === index} disabled={busy !== ''} onClick={() => setChoiceSelected(index)}>{String.fromCharCode(65 + index)}. {option}</Button>)}</div>
            {/* B-s9（S2）：两步提交——点选可改选，「提交」才判分扣命；数字键 1–4 选择 */}
            <Button size="sm" disabled={busy !== '' || choiceSelected === null} onClick={() => { if (choiceSelected !== null) submitAnswer(question.id, choiceSelected) }}>提交本题（答案不可更改）</Button>
          </div>}
          {!answered && question.kind === 'fill' && <div className="pet-actions"><input className="form-control" value={draft ?? ''} onChange={event => setDrafts(current => ({ ...current, [question.id]: event.target.value }))} aria-label={`第 ${question.position + 1} 题作答`} /><Button size="sm" disabled={busy !== '' || !draft} onClick={() => submitAnswer(question.id, draft)}>提交</Button></div>}
          {!answered && (question.kind === 'short' || question.kind === 'essay') && <div className="form-stack">
            <textarea className="form-control" rows={question.kind === 'essay' ? 6 : 3} value={draft ?? ''} onChange={event => {
              const next = event.target.value
              setDrafts(current => ({ ...current, [question.id]: next }))
              // B-s10（S2）：800ms 防抖落库——意外关闭后回到原题原文
              const timer = draftTimers.current.get(question.id)
              if (timer) clearTimeout(timer)
              draftTimers.current.set(question.id, window.setTimeout(() => {
                draftTimers.current.delete(question.id)
                void practiceBackend.setAnswerDraft(question.id, next).catch(reportBackendError)
              }, 800))
            }} aria-label={`第 ${question.position + 1} 题作答`} />
            <Button size="sm" disabled={busy !== '' || !draft || answer?.status === 'grading' || answer?.status === 'cancelling'} onClick={() => submitAnswer(question.id, draft)}>{answer?.status === 'grading' ? '判分中…' : answer?.status === 'cancelling' ? '正在取消判分…' : '提交判分'}</Button>
          </div>}
          {!answered && answer && gradingStuck && <div className="form-stack" role="alert"><p className="form-help">评分没有完成：{answer.error ? backendErrorMessage(answer.error) : '评分任务已停止'}。可以恢复评分（首选），或取消本次评分，或放弃该题按 0 分计入本层。</p><div className="pet-actions"><Button size="sm" disabled={busy !== ''} onClick={() => gradingAction(`resume-${answer.id}`, () => practiceBackend.resumeAnswer(answer.id), '评分已恢复')}>恢复评分</Button><Button variant="secondary" size="sm" disabled={busy !== ''} onClick={() => gradingAction(`cancel-${answer.id}`, () => practiceBackend.cancelAnswer(answer.id), '评分已取消')}>取消评分</Button><Button variant="ghost" size="sm" disabled={busy !== ''} onClick={() => { abandonQuestionRef.current = answer.id; setAbandonQuestionOpen(true) }}>放弃该题，按 0 分计</Button></div></div>}
          {answered && answer?.correct === false && <div className="form-stack">
            {answer.response != null && <p className="form-help">你的作答：{typeof answer.response === 'string' ? answer.response : `${String.fromCharCode(65 + Number(answer.response))}. ${question.options[Number(answer.response)] ?? ''}`}</p>}
            {/* G-05（S2）：正确答案必显；解析按需展开 */}
            <p className="form-help">正确答案：{question.kind === 'choice' && typeof answer.feedback?.answer === 'number' ? `${String.fromCharCode(65 + answer.feedback.answer)}. ${question.options[answer.feedback.answer] ?? ''}` : String(answer.feedback?.answer ?? '')}</p>
            {(answer.feedback?.explanation || question.hint) && <details><summary>查看解析</summary><p className="form-help">{answer.feedback?.explanation || question.hint}</p></details>}
          </div>}
        </div>
      })}
    </section>}
    {run?.status === 'active' && detail?.set.status === 'completed' && <section className="surface"><SectionHeader title="本层完成" description="结算后进入下一层；下一层题组在结算后生成，需要已配置的模型供应商。" /><div className="pet-actions"><Button size="lg" disabled={busy !== ''} onClick={settle}>{busy === 'settle' ? '结算中…' : '结算本层并进入下一层'}</Button><Button variant="secondary" disabled={busy !== ''} onClick={() => setAbandonOpen(true)}>带着已得奖励结束本次秘境（见好就收）</Button></div></section>}
    {run?.status === 'failed' && <section className="surface dungeon-dead"><p>生命耗尽，秘境挑战失败。已得奖励已保留：可以消耗 50 能量复活（满生命、全额奖励），或降难重试本层（免费、恢复 1 点生命、本层奖励减半），或放弃本次秘境保留奖励退出。</p><div className="pet-actions"><Button disabled={busy !== ''} onClick={() => setReviveOpen(true)}>复活（50 能量）</Button><Button variant="secondary" disabled={busy !== ''} onClick={() => withBusy('retry', () => gameBackend.reviveDungeon(run.id, localId(), 'retry_lower'), '降难重试已开始，正在生成本层新题组')}>{busy === 'retry' ? '正在开始…' : '降难重试（免费）'}</Button><Button variant="ghost" disabled={busy !== ''} onClick={() => setAbandonOpen(true)}>放弃本次秘境</Button></div></section>}
    {run && ['completed', 'failed', 'abandoned'].includes(run.status) && <Button variant="secondary" onClick={refresh}><RefreshCw size={15} />刷新秘境状态</Button>}
    {dungeon && dungeon.history.length > 0 && <section className="surface"><SectionHeader title="最近 10 次秘境" description="历史记录仅供回顾；上方始终显示最新挑战，只有最新一条可继续。" /><div className="practice-history-list">{dungeon.history.map(item => <div className="dungeon-history-entry" key={item.id}><span><Badge tone={item.status === 'completed' ? 'green' : item.status === 'failed' ? 'red' : 'neutral'}>{item.status === 'completed' ? '通关' : item.status === 'failed' ? '失败' : item.status === 'abandoned' ? '已放弃' : '进行中'}</Badge> <strong>{petLineNames[item.line] ?? item.line}线 · {item.stage === 'junior' ? '初中' : '高中'}</strong><small>到第 {Math.min(item.currentLayer, item.totalLayers)}/{item.totalLayers} 层 · 能量奖励 {item.rewardVitality}</small></span></div>)}</div></section>}
    {!detail && run?.status === 'active' && run.layerSetId !== null && !layerGenerateFailed && <div className="page-loading" role="status"><LoaderCircle size={22} className="spin" />正在读取本层题组…</div>}
    {dungeon && !dungeon.run && !loadError && <EmptyState title="暂无秘境记录" description="开启第一次秘境挑战后，这里会显示历程。" />}

    <ConfirmDialog open={abandonOpen} onClose={() => setAbandonOpen(false)} onConfirm={() => { setAbandonOpen(false); if (run) withBusy('abandon', () => gameBackend.abandonDungeon(run.id), '已放弃本次秘境') }} title="放弃本次秘境？" description="放弃后已入账的奖励保留，未结算的本层进度作废；本条记录标记为已放弃，可随时开启新的秘境。" confirmLabel="放弃本次秘境" busy={busy !== ''} />
    <ConfirmDialog open={reviveOpen} onClose={() => setReviveOpen(false)} onConfirm={() => { setReviveOpen(false); if (run) withBusy('revive', () => gameBackend.reviveDungeon(run.id, localId()), '复活成功，正在生成本层新题组') }} title="消耗 50 能量复活？" description="复活恢复满生命并重打本层，奖励按全额结算；若题组生成失败，可稍后在页面上一键重新生成。" confirmLabel="复活（50 能量）" busy={busy !== ''} />
    <ConfirmDialog open={abandonQuestionOpen} onClose={() => setAbandonQuestionOpen(false)} onConfirm={confirmAbandonQuestion} title="放弃该题评分？" description="该题将按 0 分计入本层并标记为已放弃，不可撤销；原始作答保留，不会伪造模型评分。" confirmLabel="放弃本题，按 0 分计" busy={busy !== ''} />
  </div>
}
