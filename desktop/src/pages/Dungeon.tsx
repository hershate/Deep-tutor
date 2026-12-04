import { useCallback, useEffect, useRef, useState } from 'react'
import { CircleAlert, LoaderCircle, RefreshCw, Trophy } from '../components/icons'
import { Badge, Button, EmptyState, ProgressBar, SectionHeader } from '../components/UI'
import { reportBackendError, backendErrorMessage } from '../backend/client'
import type { QuestionSubject } from '../backend/practice'
import { practiceBackend, type PracticeDetail } from '../backend/practice'
import { gameBackend, type DungeonState } from '../backend/game'

/** 秘境闯关：每层一个随机题组（5 题），答错扣命，通关逐层发币。 */
const petLineNames: Record<string, string> = {
  chinese: '语文', math: '数学', english: '英语', physics: '物理', chemistry: '化学',
  biology: '生物', politics: '政治', history: '历史', geography: '地理',
}
const layerKindNames: Record<string, string> = {
  normal: '普通层', reward: '奖励关', punish: '惩罚关', absolute: '绝对限定',
}

export default function Dungeon({ notify }: { notify: (message: string) => void }) {
  const [dungeon, setDungeon] = useState<DungeonState | null>(null)
  const [detail, setDetail] = useState<PracticeDetail | null>(null)
  const [loadError, setLoadError] = useState('')
  const [busy, setBusy] = useState('')
  const [startLine, setStartLine] = useState<QuestionSubject>('chinese')
  const [startStage, setStartStage] = useState<'junior' | 'senior'>('senior')
  const [drafts, setDrafts] = useState<Record<number, string>>({})
  const disposed = useRef(false)

  const loadDungeon = useCallback(async () => {
    const next = await gameBackend.dungeonState()
    if (disposed.current) return
    setDungeon(next)
    const setId = next.run?.layerSetId ?? null
    if (setId !== null) {
      const layerDetail = await practiceBackend.detail(setId)
      if (!disposed.current) setDetail(layerDetail)
    } else if (!disposed.current) {
      setDetail(null)
    }
  }, [])

  useEffect(() => {
    void loadDungeon().catch(error => { if (!disposed.current) { setLoadError(backendErrorMessage(error)); reportBackendError(error) } })
    return () => { disposed.current = true }
  }, [loadDungeon])

  // 主观题判分流式：答题后轮询层题组详情直到全部 done（秘境层固定 immediate 口径，
  // 论述判分通常数秒；上限 60 秒后停止轮询交由手动刷新）
  useEffect(() => {
    if (!detail || !detail.answers.some(answer => answer.status === 'grading')) return
    const timer = setInterval(() => {
      void practiceBackend.detail(detail.set.id).then(next => {
        if (disposed.current) return
        setDetail(next)
        if (!next.answers.some(answer => answer.status === 'grading')) clearInterval(timer)
      }).catch(reportBackendError)
    }, 1500)
    return () => clearInterval(timer)
  }, [detail])

  const refresh = () => { void loadDungeon().catch(reportBackendError) }
  const withBusy = (tag: string, action: () => Promise<unknown>, done?: string) => {
    if (busy) return
    setBusy(tag)
    void action().then(() => { if (done) notify(done); return loadDungeon() })
      .then(() => { if (done) refresh() })
      .catch(error => reportBackendError(error, 'write'))
      .finally(() => setBusy(''))
  }

  const run = dungeon?.run ?? null
  const answeredIds = new Set(detail?.answeredQuestionIds ?? [])
  const pending = detail?.questions.filter(question => !answeredIds.has(question.id)) ?? []
  const wrongCount = detail?.answers.filter(answer => answer.status === 'done' && answer.correct === false).length ?? 0

  const submitAnswer = (questionId: number, answer: number | string) => {
    if (!detail || busy) return
    setBusy(`q-${questionId}`)
    void practiceBackend
      .submit(detail.set.id, questionId, answer)
      .then(() => practiceBackend.detail(detail.set.id))
      .then(next => setDetail(next))
      .catch(error => reportBackendError(error, 'write'))
      .finally(() => setBusy(''))
  }

  const start = () => {
    if (busy) return
    setBusy('start')
    void gameBackend.startDungeon(startLine, startStage)
      .then(() => { notify('秘境已开启'); return loadDungeon() })
      .then(refresh)
      .catch(error => reportBackendError(error, 'write'))
      .finally(() => setBusy(''))
  }

  return <div className="page dungeon-page">
    <div className="page-heading"><div><h1><Trophy size={22} /> 秘境闯关</h1><p>每层一个随机题组：答错扣生命，通关得源能与能量；奖励关有额外收获，绝对限定关可遇不可求。</p></div><Badge tone="blue">{petLineNames[startLine] ?? startLine}线</Badge></div>
    {loadError && <div className="form-error" role="alert"><CircleAlert size={16} />{loadError}<Button variant="ghost" size="sm" onClick={refresh}><RefreshCw size={14} />重试</Button></div>}
    {!dungeon && !loadError && <div className="page-loading" role="status"><LoaderCircle size={22} className="spin" />正在读取秘境状态…</div>}
    {dungeon && (!run || ['completed', 'abandoned'].includes(run.status)) && <section className="surface dungeon-form"><SectionHeader title="开启新的秘境" description="选择学科领域与学段；开启后生成第一层随机题组。" />
      <div className="form-stack">
        <label className="form-field"><span>学科领域</span><select value={startLine} onChange={event => setStartLine(event.target.value as QuestionSubject)}>{Object.entries(petLineNames).map(([id, name]) => <option key={id} value={id}>{name}</option>)}</select></label>
        <label className="form-field"><span>学段</span><select value={startStage} onChange={event => setStartStage(event.target.value as 'junior' | 'senior')}><option value="senior">高中</option><option value="junior">初中</option></select></label>
        <Button disabled={busy !== ''} onClick={start}>{busy === 'start' ? '正在生成第一层…' : '开启秘境（生成第 1 层）'}</Button>
      </div></section>}
    {run && <section className="surface dungeon-hud"><SectionHeader title={`第 ${run.currentLayer}/${run.totalLayers} 层 · ${layerKindNames[run.layerKind] ?? run.layerKind}`} description={`${petLineNames[run.line] ?? run.line}线 · ${run.stage === 'junior' ? '初中' : '高中'}学段`} action={<Badge tone={run.lives > 1 ? 'green' : run.lives > 0 ? 'amber' : 'red'}>生命 {run.lives}</Badge>} />
      <ProgressBar value={Math.round((run.currentLayer - 1) / run.totalLayers * 100)} srLabel={`秘境进度 ${run.currentLayer}/${run.totalLayers} 层`} />
      <div className="pet-stats"><span>源能累计 {run.rewardEssence}</span><span>能量累计 {run.rewardVitality}</span>{run.absoluteHit && <span>已遇绝对限定</span>}</div>
      {run.status === 'failed' && <div className="dungeon-dead"><p>生命耗尽，秘境挑战失败。已得奖励已保留，可消耗 50 能量复活重打本层，或放弃本次秘境。</p><div className="pet-actions"><Button disabled={busy !== ''} onClick={() => withBusy('revive', () => gameBackend.reviveDungeon(run.id), '复活成功')}>复活（50 能量）</Button><Button variant="secondary" disabled={busy !== ''} onClick={() => withBusy('abandon', () => gameBackend.abandonDungeon(run.id), '已放弃本次秘境')}>放弃本次秘境</Button></div></div>}
      {run.status === 'completed' && <div className="dungeon-dead"><p>秘境通关！奖励已入账，可在下方开启下一次挑战。</p></div>}
    </section>}
    {run?.status === 'active' && run.layerSetId === null && <section className="surface"><p className="form-help">下一层题组生成中：需要已配置的模型供应商，生成完成后自动出现。</p><Button variant="secondary" disabled={busy !== ''} onClick={() => withBusy('ensure', () => gameBackend.ensureDungeonLayer(run.id), '题组已生成')}>重试生成</Button></section>}
    {run?.status === 'active' && detail && detail.set.status !== 'completed' && ['generating'].includes(detail.set.status) && <section className="surface"><p className="form-help">正在生成本层题组…</p></section>}
    {run?.status === 'active' && detail && detail.set.status === 'ready' && <section className="surface">
      <SectionHeader title="本层题目" description={`${pending.length} 题待作答 · 本层已错 ${wrongCount} 题（每错 1 题扣 1 生命）`} />
      {detail.questions.map(question => {
        const answered = answeredIds.has(question.id)
        const answer = detail.answers.find(item => item.questionId === question.id)
        const draft = drafts[question.id]
        return <div className="dungeon-question" key={question.id}>
          <div className="question-top"><Badge tone={answered ? (answer?.correct ? 'green' : 'red') : 'neutral'}>{answered ? (answer?.correct ? '答对' : '答错') : `第 ${question.position + 1} 题`}</Badge><strong>{question.prompt}</strong></div>
          {!answered && question.kind === 'choice' && <div className="pet-actions">{question.options.map((option, index) => <Button key={index} variant="secondary" size="sm" disabled={busy !== ''} onClick={() => submitAnswer(question.id, index)}>{String.fromCharCode(65 + index)}. {option}</Button>)}</div>}
          {!answered && question.kind === 'fill' && <div className="pet-actions"><input className="form-control" value={draft ?? ''} onChange={event => setDrafts(current => ({ ...current, [question.id]: event.target.value }))} aria-label={`第 ${question.position + 1} 题作答`} /><Button size="sm" disabled={busy !== '' || !draft} onClick={() => submitAnswer(question.id, draft)}>提交</Button></div>}
          {!answered && (question.kind === 'short' || question.kind === 'essay') && <div className="form-stack"><textarea className="form-control" rows={question.kind === 'essay' ? 6 : 3} value={draft ?? ''} onChange={event => setDrafts(current => ({ ...current, [question.id]: event.target.value }))} aria-label={`第 ${question.position + 1} 题作答`} /><Button size="sm" disabled={busy !== '' || !draft} onClick={() => submitAnswer(question.id, draft)}>{answer?.status === 'grading' ? '判分中…' : '提交判分'}</Button></div>}
          {answered && answer?.correct === false && answer.response != null && <p className="form-help">你的作答：{String(answer.response)}</p>}
        </div>
      })}
    </section>}
    {run?.status === 'active' && detail?.set.status === 'completed' && <section className="surface"><SectionHeader title="本层完成" description="结算后进入下一层或完成秘境；下一层题组需要已配置的模型供应商。" /><Button size="lg" disabled={busy !== ''} onClick={() => withBusy('settle', () => gameBackend.settleDungeonLayer(run.id).then(() => gameBackend.ensureDungeonLayer(run.id)).catch(error => { reportBackendError(error, 'write') }), '本层已结算')}>{busy === 'settle' ? '结算中…' : '结算本层并进入下一层'}</Button></section>}
    {run && ['completed', 'failed', 'abandoned'].includes(run.status) && <Button variant="secondary" onClick={refresh}><RefreshCw size={15} />刷新秘境状态</Button>}
    {!detail && run?.status === 'active' && run.layerSetId !== null && <div className="page-loading" role="status"><LoaderCircle size={22} className="spin" />正在读取本层题组…</div>}
    {dungeon && !dungeon.run && !loadError && <EmptyState title="暂无秘境记录" description="开启第一次秘境挑战后，这里会显示历程。" />}
  </div>
}
