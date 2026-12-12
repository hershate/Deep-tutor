import { useCallback, useEffect, useState } from 'react'
import { backend, backendErrorMessage, reportBackendError } from '../backend/client'
import type { ProviderProfile, WriteReceipt } from '../backend/client'
import type { Preferences } from '../pages/Settings'
import { practiceBankBackend, type BankItem, type BankSource } from '../backend/practiceBank'
import { Badge, Button, SectionHeader, Toggle } from './UI'

type BankPreferences = Preferences & { subjectiveIndependentReview?: boolean; semanticDedupReview?: boolean }
type Props = { preferences: BankPreferences; setPreferences: (p: BankPreferences | ((current: BankPreferences) => BankPreferences)) => Promise<WriteReceipt> }

export default function BankPanel({ preferences, setPreferences }: Props) {
  const [sources, setSources] = useState<BankSource[]>([])
  const [items, setItems] = useState<BankItem[]>([])
  const [profiles, setProfiles] = useState<ProviderProfile[]>([])
  const [sourceId, setSourceId] = useState(0)
  const [name, setName] = useState('')
  const [license, setLicense] = useState('')
  const [allowedUse, setAllowedUse] = useState('personal')
  const [retention, setRetention] = useState(30)
  const [pendingDedup, setPendingDedup] = useState(0)
  const [expiringSoon, setExpiringSoon] = useState(0)
  const [total, setTotal] = useState(0)
  const [reviewer, setReviewer] = useState('')
  const [manualStars, setManualStars] = useState<Record<number, number>>({})
  const [busy, setBusy] = useState(false)
  const [message, setMessage] = useState('')

  const refresh = useCallback(async () => {
    const [sourceResult, itemResult] = await Promise.all([practiceBankBackend.sources(), practiceBankBackend.list({ limit: 200 })])
    setSources(sourceResult.sources)
    setItems(itemResult.items)
    setPendingDedup(itemResult.pendingDedup)
    setExpiringSoon(itemResult.expiringSoon)
    setTotal(itemResult.total)
    setRetention(sourceResult.dedupRetentionDays)
    if (!sourceId && sourceResult.sources.length) setSourceId(sourceResult.sources[0].id)
  }, [sourceId])
  useEffect(() => { void refresh().catch(error => setMessage(backendErrorMessage(error))) }, [])
  useEffect(() => { void backend.listProviderProfiles().then(setProfiles).catch(reportBackendError) }, [])

  const run = async <T,>(action: () => Promise<T>, success: string | ((result: T) => string)) => {
    if (busy) return
    setBusy(true); setMessage('')
    try {
      const result = await action()
      await refresh()
      setMessage(typeof success === 'function' ? success(result) : success)
    }
    catch (error) { setMessage(backendErrorMessage(error)); reportBackendError(error) }
    finally { setBusy(false) }
  }
  const register = () => run(async () => {
    if (!name.trim() || !license.trim()) throw { code: 'invalid_bank_source', message: '来源名称与许可不能为空' }
    const result = await practiceBankBackend.registerSource({ name: name.trim(), license: license.trim(), allowedUse })
    setSourceId(result.id); setName(''); setLicense('')
  }, '已登记题库来源')
  const importFile = async () => {
    const paths = await backend.openMaterialFiles()
    const path = paths?.[0]
    if (path) await run(() => practiceBankBackend.importFile(path, sourceId), '题库导入已完成；疑似重复项进入待处理队列')
  }
  const hasPending = pendingDedup > 0
  const pending = items.filter(item => item.reviewStatus === 'pending_dedup')
  const ready = items.filter(item => !['pending_dedup', 'rejected'].includes(item.reviewStatus)).slice(0, 80)
  const independentReview = preferences.subjectiveIndependentReview !== false
  const semanticReview = preferences.semanticDedupReview === true
  const saveFlag = (key: 'subjectiveIndependentReview' | 'semanticDedupReview', value: boolean) => {
    void setPreferences(current => ({ ...current, [key]: value })).catch(error => {
      setMessage(backendErrorMessage(error))
      reportBackendError(error)
    })
  }
  const reviewDedup = (itemId: number) => run(
    () => practiceBankBackend.reviewDedupItem(itemId, reviewer),
    result => `${result.duplicate ? '疑似重复' : '不视为重复'}：${result.reason}（${result.reviewerModel}）。请继续选择保留或丢弃。`,
  )

  return <section className="surface setting-section" id="setting-5"><SectionHeader title="题库整理" description="长期题库正本与作答快照分离；导入、去重、复核、许可和清理都走真实后端。" action={<Badge tone={hasPending ? 'amber' : 'green'}>{hasPending ? `${pendingDedup} 条待去重` : '无待处理重复项'}</Badge>} />
    {message && <p className="form-help" role="status">{message}</p>}
    {expiringSoon > 0 && <p className="form-help" role="status">有 {expiringSoon} 条候选将在 7 天内到期；明确保留后不再自动清理。</p>}
    {hasPending && (pendingDedup >= 500 || (total > 0 && pendingDedup * 10 >= total)) && <p className="form-help"><strong>待去重项较多，请先执行到期清理，再决定保留或丢弃，避免占用题库配额。</strong></p>}
    <div className="form-grid"><label>来源名称<input value={name} onChange={event => setName(event.target.value)} placeholder="例如：校内公开题库" /></label><label>许可标识<input value={license} onChange={event => setLicense(event.target.value)} placeholder="例如：CC-BY-4.0" /></label><label>允许使用范围<select value={allowedUse} onChange={event => setAllowedUse(event.target.value)}><option value="personal">个人学习</option><option value="noncommercial">非商业使用</option><option value="commercial">允许商用</option></select></label><Button onClick={() => void register()} disabled={busy || !name.trim() || !license.trim()}>登记来源</Button></div>
    <div className="form-grid"><label>导入来源<select value={sourceId} onChange={event => setSourceId(Number(event.target.value))}>{sources.map(source => <option value={source.id} key={source.id}>{source.name} · {source.license}</option>)}</select></label><div className="data-actions"><Button variant="secondary" disabled={busy || !sourceId} onClick={() => void importFile()}>导入 JSON / ZIP</Button><Button variant="ghost" disabled={busy || !sourceId} onClick={() => void run(() => practiceBankBackend.retireSource(sourceId), '该来源题目已下架，不再进入新题组')}>下架当前来源</Button></div></div>
    <details className="bank-dedup-settings" open={hasPending}><summary>疑似重复与生命周期（{pendingDedup}）</summary><label>候选保留期<select value={retention} onChange={event => { const days = Number(event.target.value); setRetention(days); void run(() => practiceBankBackend.setRetention(days), `候选保留期已设为 ${days} 天`) }}><option value={7}>7 天</option><option value={30}>30 天</option><option value={90}>90 天</option></select></label><div className="data-actions"><Button variant="secondary" disabled={busy || !hasPending} onClick={() => void run(() => practiceBankBackend.resolveDedup(true), '候选已全部保留为独立题')}>全部保留</Button><Button variant="ghost" disabled={busy || !hasPending} onClick={() => void run(() => practiceBankBackend.resolveDedup(false), '未采用候选已全部丢弃')}>全部丢弃</Button><Button variant="ghost" disabled={busy} onClick={() => void run(() => practiceBankBackend.cleanupDedup(), '已执行到期候选清理')}>立即清理到期项</Button></div>{pending.map(item => <div className="bank-dedup-candidate" key={item.id}><p className="form-help">#{item.id} · {item.prompt} · 相似度 {item.dedupScore == null ? '待复核' : `${Math.round(item.dedupScore * 100)}%`}</p>{item.dedupAdvice && <p className="form-help">语义建议：{item.dedupAdvice.duplicate ? '疑似重复' : '不视为重复'} · {item.dedupAdvice.reason} · {item.dedupAdvice.reviewerModel}；仍需人工决定。</p>}<div className="data-actions">{semanticReview ? <Button variant="ghost" size="sm" disabled={busy || !reviewer} onClick={() => void reviewDedup(item.id)}>语义复核</Button> : <span className="form-help">仅本地候选</span>}<Button variant="ghost" size="sm" disabled={busy} onClick={() => void run(() => practiceBankBackend.resolveDedupItem(item.id, true), `候选 #${item.id} 已保留为独立题`)}>保留此题</Button><Button variant="ghost" size="sm" disabled={busy} onClick={() => void run(() => practiceBankBackend.resolveDedupItem(item.id, false), `候选 #${item.id} 已丢弃`)}>丢弃此题</Button></div></div>)}{pendingDedup > pending.length && <p className="form-help">批量保留或丢弃覆盖全部 {pendingDedup} 条候选，不仅是当前列表。</p>}</details>
    <Toggle checked={independentReview} onChange={value => saveFlag('subjectiveIndependentReview', value)} label="主观题独立模型复核" description="关闭后仅执行程序校验并标记未独立复核，不调用模型；开启后需选择不同模型。" />
    <Toggle checked={semanticReview} onChange={value => saveFlag('semanticDedupReview', value)} label="疑似重复语义复核" description="默认关闭。开启后可对本地候选调用不同模型，消耗自有额度；只给建议，不自动删除题目。" />
    <label>独立复核模型档案<select value={reviewer} disabled={!independentReview && !semanticReview} onChange={event => setReviewer(event.target.value)}><option value="">选择已启用且不同于命题模型的档案</option>{profiles.filter(profile => profile.enabled).map(profile => <option key={profile.id} value={profile.id}>{profile.name}</option>)}</select></label>
    <div className="bank-item-list">{ready.map(item => {
      const expired = item.validUntil ? new Date(item.validUntil).getTime() < Date.now() : false
      const manualStar = manualStars[item.id] ?? item.difficultyStar
      return <article className="bank-item-row" key={item.id}>
        <div>
          <Badge tone={expired || item.reviewStatus === 'draft' ? 'amber' : 'green'}>{expired ? '待复审' : item.reviewStatus === 'draft' ? '未独立复核' : item.reviewStatus === 'reviewed_by_program_only' ? (['short', 'essay'].includes(item.kind) ? '程序校验 · 未独立复核' : '程序校验') : '已复核'}</Badge>
          <strong>{item.prompt}</strong>
          <p>难度 {item.difficultyStar}★ · {item.difficultySource === 'external_label' ? '外部标注' : item.difficultySource === 'manual' ? '人工指定' : 'Agent 判定'}{item.difficultyP !== null ? ` · P=${item.difficultyP.toFixed(2)}` : ''}{item.difficultyCi !== null ? ` · 区间宽度 ${item.difficultyCi.toFixed(2)}（未群体校准）` : ''} · {item.sourceLicense || '未标许可'}</p>
          {item.validUntil && <p>有效期至 {item.validUntil}，到期不自动删除。</p>}
          {item.difficultyChange && <p>最近变更：{item.difficultyChange.reason} · {new Date(item.difficultyChange.changedAt).toLocaleString()}</p>}
        </div>
        <div className="data-actions">
          <select aria-label={`人工定级 ${item.id}`} value={manualStar} onChange={event => {
            const star = Number(event.target.value)
            setManualStars(current => ({ ...current, [item.id]: star }))
          }}>{[1,2,3,4,5].map(star => <option key={star} value={star}>{star}★</option>)}</select>
          <Button variant="ghost" size="sm" disabled={busy} onClick={() => void run(() => practiceBankBackend.setDifficulty(item.id, manualStar, item.difficultyP, '人工指定难度并锁定'), '已人工定级并锁定')}>人工定级</Button>
          <Button variant="ghost" size="sm" disabled={busy} onClick={() => void run(() => practiceBankBackend.judgeDifficulty(item.id), '已按真实来源重新评估难度')}>评估难度</Button>
          {['short', 'essay'].includes(item.kind) && <Button variant="ghost" size="sm" disabled={busy || (independentReview && !reviewer)} onClick={() => void run(() => practiceBankBackend.review(item.id, independentReview ? reviewer : ''), independentReview ? '独立主观复核已完成' : '已仅执行程序校验，未调用模型')}>{independentReview ? '独立复核' : '仅程序校验'}</Button>}
        </div>
      </article>
    })}{!ready.length && <p className="form-help">尚无可管理题目。请先登记来源并导入，或在练习页把真实题组提升进题库。</p>}</div>
  </section>
}
