import { useCallback, useEffect, useState } from 'react'
import { backend, backendErrorMessage, reportBackendError } from '../backend/client'
import type { ProviderProfile } from '../backend/client'
import { practiceBankBackend, type BankItem, type BankSource } from '../backend/practiceBank'
import { Badge, Button, SectionHeader } from './UI'

export default function BankPanel() {
  const [sources, setSources] = useState<BankSource[]>([])
  const [items, setItems] = useState<BankItem[]>([])
  const [profiles, setProfiles] = useState<ProviderProfile[]>([])
  const [sourceId, setSourceId] = useState(0)
  const [name, setName] = useState('')
  const [license, setLicense] = useState('')
  const [allowedUse, setAllowedUse] = useState('personal')
  const [retention, setRetention] = useState(30)
  const [reviewer, setReviewer] = useState('')
  const [busy, setBusy] = useState(false)
  const [message, setMessage] = useState('')

  const refresh = useCallback(async () => {
    const [sourceResult, itemResult] = await Promise.all([practiceBankBackend.sources(), practiceBankBackend.list({ limit: 200 })])
    setSources(sourceResult.sources)
    setItems(itemResult.items)
    if (!sourceId && sourceResult.sources.length) setSourceId(sourceResult.sources[0].id)
  }, [sourceId])
  useEffect(() => { void refresh().catch(error => setMessage(backendErrorMessage(error))) }, [])
  useEffect(() => { void backend.listProviderProfiles().then(setProfiles).catch(reportBackendError) }, [])

  const run = async (action: () => Promise<unknown>, success: string) => {
    if (busy) return
    setBusy(true); setMessage('')
    try { await action(); await refresh(); setMessage(success) }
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
  const pending = items.filter(item => item.reviewStatus === 'pending_dedup')
  const ready = items.filter(item => !['pending_dedup', 'rejected'].includes(item.reviewStatus)).slice(0, 80)

  return <section className="surface setting-section" id="setting-5"><SectionHeader title="题库整理" description="长期题库正本与作答快照分离；导入、去重、复核、许可和清理都走真实后端。" action={<Badge tone={pending.length ? 'amber' : 'green'}>{pending.length ? `${pending.length} 条待去重` : '无待处理重复项'}</Badge>} />
    {message && <p className="form-help" role="status">{message}</p>}
    <div className="form-grid"><label>来源名称<input value={name} onChange={event => setName(event.target.value)} placeholder="例如：校内公开题库" /></label><label>许可标识<input value={license} onChange={event => setLicense(event.target.value)} placeholder="例如：CC-BY-4.0" /></label><label>允许使用范围<select value={allowedUse} onChange={event => setAllowedUse(event.target.value)}><option value="personal">个人学习</option><option value="noncommercial">非商业使用</option><option value="commercial">允许商用</option></select></label><Button onClick={() => void register()} disabled={busy || !name.trim() || !license.trim()}>登记来源</Button></div>
    <div className="form-grid"><label>导入来源<select value={sourceId} onChange={event => setSourceId(Number(event.target.value))}>{sources.map(source => <option value={source.id} key={source.id}>{source.name} · {source.license}</option>)}</select></label><div className="data-actions"><Button variant="secondary" disabled={busy || !sourceId} onClick={() => void importFile()}>导入 JSON / ZIP</Button><Button variant="ghost" disabled={busy || !sourceId} onClick={() => void run(() => practiceBankBackend.retireSource(sourceId), '该来源题目已下架，不再进入新题组')}>下架当前来源</Button></div></div>
    <details className="bank-dedup-settings" open={pending.length > 0}><summary>疑似重复与生命周期（{pending.length}）</summary><label>候选保留期<select value={retention} onChange={event => { const days = Number(event.target.value); setRetention(days); void run(() => practiceBankBackend.setRetention(days), `候选保留期已设为 ${days} 天`) }}><option value={7}>7 天</option><option value={30}>30 天</option><option value={90}>90 天</option></select></label><div className="data-actions"><Button variant="secondary" disabled={busy || !pending.length} onClick={() => void run(() => practiceBankBackend.resolveDedup(true), '候选已全部保留为独立题')}>全部保留</Button><Button variant="ghost" disabled={busy || !pending.length} onClick={() => void run(() => practiceBankBackend.resolveDedup(false), '未采用候选已全部丢弃')}>全部丢弃</Button><Button variant="ghost" disabled={busy} onClick={() => void run(() => practiceBankBackend.cleanupDedup(), '已执行到期候选清理')}>立即清理到期项</Button></div>{pending.map(item => <p className="form-help" key={item.id}>#{item.id} · {item.prompt} · 相似度 {item.dedupScore == null ? '待复核' : `${Math.round(item.dedupScore * 100)}%`}</p>)}</details>
    <label>独立主观复核档案<select value={reviewer} onChange={event => setReviewer(event.target.value)}><option value="">选择不同供应商档案</option>{profiles.filter(profile => profile.enabled).map(profile => <option key={profile.id} value={profile.id}>{profile.name}</option>)}</select></label>
    <div className="bank-item-list">{ready.map(item => <article className="bank-item-row" key={item.id}><div><Badge tone={item.reviewStatus === 'draft' ? 'amber' : 'green'}>{item.reviewStatus}</Badge><strong>{item.prompt}</strong><p>难度 {item.difficultyStar}★ · {item.difficultySource} · {item.sourceLicense || '未标许可'}</p></div><div className="data-actions"><Button variant="ghost" size="sm" disabled={busy} onClick={() => void run(() => practiceBankBackend.judgeDifficulty(item.id), '已按真实来源重新评估难度')}>评估难度</Button>{['short', 'essay'].includes(item.kind) && <Button variant="ghost" size="sm" disabled={busy || !reviewer} onClick={() => void run(() => practiceBankBackend.review(item.id, reviewer), '独立主观复核已完成')}>独立复核</Button>}</div></article>)}{!ready.length && <p className="form-help">尚无可管理题目。请先登记来源并导入，或在练习页把真实题组提升进题库。</p>}</div>
  </section>
}
