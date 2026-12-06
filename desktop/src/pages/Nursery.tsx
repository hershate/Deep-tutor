import { useCallback, useEffect, useRef, useState } from 'react'
import { CircleAlert, LoaderCircle, RefreshCw } from '../components/icons'
import { Badge, Button, EmptyState, SectionHeader } from '../components/UI'
import { backendErrorMessage, reportBackendError, expectedOutcomeHint } from '../backend/client'
import { localId } from '../ids'
import type { QuestionSubject } from '../backend/practice'
import {
  gameBackend,
  nurseryBackend,
  type CareerEntry,
  type GameOverview,
  type PetSkill,
} from '../backend/game'

/** 养成所：九只宠物的技能携带、门类转职与捏脸参数。 */
const petLineNames: Record<string, string> = {
  chinese: '语文', math: '数学', english: '英语', physics: '物理', chemistry: '化学',
  biology: '生物', politics: '政治', history: '历史', geography: '地理',
}
export default function Nursery({ notify }: { notify: (message: string) => void }) {
  const [overview, setOverview] = useState<GameOverview | null>(null)
  const [careers, setCareers] = useState<CareerEntry[] | null>(null)
  const [selectedLine, setSelectedLine] = useState<QuestionSubject>('chinese')
  const [skills, setSkills] = useState<PetSkill[] | null>(null)
  const [loadError, setLoadError] = useState('')
  const [busy, setBusy] = useState('')
  const disposed = useRef(false)

  const loadOverview = useCallback(async () => {
    const next = await gameBackend.overview()
    if (!disposed.current) setOverview(next)
  }, [])

  const loadSkills = useCallback(async (line: QuestionSubject) => {
    const next = await nurseryBackend.listPetSkills(line)
    if (!disposed.current) setSkills(next)
  }, [])

  const loadCareers = useCallback(async () => {
    const next = await nurseryBackend.listCareers()
    if (!disposed.current) setCareers(next)
  }, [])

  useEffect(() => {
    Promise.all([loadOverview(), loadCareers(), loadSkills('chinese')])
      .catch(error => { if (!disposed.current) { setLoadError(backendErrorMessage(error)); reportBackendError(error) } })
    return () => { disposed.current = true }
  }, [loadOverview, loadCareers, loadSkills])

  const selectLine = (line: QuestionSubject) => {
    setSelectedLine(line)
    setSkills(null)
    void loadSkills(line).catch(reportBackendError)
  }

  /** D-11 基础版：余额不足走引导提示，只有意外错误才进红色通道 */
  const reportOrHint = (error: unknown) => {
    const hint = expectedOutcomeHint(error)
    if (hint) notify(hint)
    else reportBackendError(error, 'write')
  }

  // D-02（S0-①）：「管理选中」与「出战」分离——首页照看永远作用于出战伙伴
  const activate = (line: QuestionSubject) => {
    if (busy) return
    setBusy(`activate-${line}`)
    void gameBackend
      .activatePet(line)
      .then(next => { setOverview(next); notify('已设为出战，首页照看将作用于这只伙伴') })
      .catch(reportOrHint)
      .finally(() => setBusy(''))
  }

  // D-01（S0-①）：升级入口——费用 20 + 等级×10 源能，余额不足禁用并显示差额
  const upgrade = (line: QuestionSubject, level: number) => {
    if (busy) return
    setBusy(`upgrade-${line}`)
    void gameBackend
      .levelUp(line, 1, localId())
      .then(next => {
        setOverview(next)
        notify(`已升级到 Lv.${(next.pets.find(item => item.line === line)?.level ?? level + 1)}`)
      })
      .catch(reportOrHint)
      .finally(() => setBusy(''))
  }

  const toggleSkill = (skill: PetSkill) => {
    if (!skills || busy) return
    const carried = skills.filter(item => item.carried).map(item => item.id)
    const nextIds = skill.carried
      ? carried.filter(id => id !== skill.id)
      : [...carried, skill.id]
    setBusy(skill.id)
    void nurseryBackend
      .setCarriedSkills(selectedLine, nextIds)
      .then(next => { setSkills(next); notify('技能携带已更新') })
      .catch(error => reportBackendError(error, 'write'))
      .finally(() => setBusy(''))
  }

  const promote = (careerId: string) => {
    if (busy) return
    setBusy(careerId)
    void nurseryBackend
      .promoteCareer(selectedLine, careerId, localId())
      .then(next => { setOverview(next); notify('转职完成，基础形象已生成') })
      .catch(error => reportBackendError(error, 'write'))
      .finally(() => setBusy(''))
  }

  const setAppearance = (key: string, value: string) => {
    if (busy) return
    setBusy(key)
    void nurseryBackend
      .setAppearance(selectedLine, { [key]: value })
      .then(() => { notify('捏脸参数已保存'); return loadOverview() })
      .catch(error => reportBackendError(error, 'write'))
      .finally(() => setBusy(''))
  }

  const pet = overview?.pets.find(item => item.line === selectedLine) ?? null

  return <div className="page nursery-page">
    <div className="page-heading"><div><h1><RefreshCw size={22} /> 养成所</h1><p>九大领域的伙伴在此修炼：携带技能、晋升门类、雕琢形象。效果只作用于游戏世界，不影响判分。</p></div><Button variant="ghost" onClick={() => { void loadOverview().catch(reportBackendError); void loadSkills(selectedLine).catch(reportBackendError) }}><RefreshCw size={15} />刷新</Button></div>
    {loadError && <div className="form-error" role="alert"><CircleAlert size={16} />{loadError}</div>}
    {!overview && !loadError && <div className="page-loading" role="status"><LoaderCircle size={22} className="spin" />正在读取养成数据…</div>}
    {overview && <>
      <section className="surface">
        <SectionHeader title="伙伴一览" description="点击切换正在管理的伙伴；「设为出战」决定首页照看与升级作用的对象。各宠物独立成长。" />
        <div className="pet-actions">{overview.pets.map(item => <span key={item.line} className="pet-entry"><Button variant={item.line === selectedLine ? 'primary' : 'ghost'} size="sm" onClick={() => selectLine(item.line as QuestionSubject)}>{petLineNames[item.line] ?? item.line} · Lv.{item.level}{item.career ? ' · 已转职' : ''}{item.weakenedSince ? ' · 虚弱' : ''}{item.active ? ' · 出战中' : ''}</Button>{!item.active && <Button variant="secondary" size="sm" disabled={busy !== ''} title="首页照看与首页升级将作用于出战的伙伴" onClick={() => activate(item.line as QuestionSubject)}>设为出战</Button>}</span>)}</div>
      </section>
      {pet && <section className="surface">
        <SectionHeader title={`${petLineNames[selectedLine] ?? selectedLine}伙伴状态`} description={pet.career ? `已转职：${pet.career}` : '预大学形态；满 60 级可在下方转职'} action={<Badge tone={pet.weakenedSince ? 'red' : 'green'}>{pet.weakenedSince ? '虚弱' : '健康'}</Badge>} />
        <div className="pet-stats"><span>饱食 {pet.hunger}</span><span>清洁 {pet.cleanliness}</span><span>心情 {pet.mood}</span><span>源能 {overview.currencies.essence}</span><span>能量 {overview.currencies.vitality}</span></div>
        {/* D-01（S0-①）：升级入口——费用 20 + 等级×10 源能；到上限改指转职 */}
        {pet.level < 60 ? <div className="pet-actions">
          <Button size="sm" disabled={busy !== '' || overview.currencies.essence < 20 + pet.level * 10} title={overview.currencies.essence < 20 + pet.level * 10 ? `源能不足，还差 ${20 + pet.level * 10 - overview.currencies.essence}` : undefined} onClick={() => upgrade(selectedLine, pet.level)}>{busy === `upgrade-${selectedLine}` ? '正在升级…' : `升级到 Lv.${pet.level + 1}（${20 + pet.level * 10} 源能）`}</Button>
        </div> : <p className="form-help">已到预大学段上限（60 级）：可在下方「门类转职」晋升。</p>}
      </section>}
      <section className="surface">
        <SectionHeader title="技能携带" description={`解锁后可携带；最多 4 个。携带技能的效果只作用于游戏经济与秘境辅助。`} />
        {skills?.length ? <div className="form-stack">{skills.map(skill => <div className="pet-actions" key={skill.id} style={{ alignItems: 'center' }}><Button variant={skill.carried ? 'primary' : skill.unlocked ? 'secondary' : 'ghost'} size="sm" disabled={busy !== '' || !skill.unlocked} onClick={() => toggleSkill(skill)}>{skill.name}（Lv.{skill.unlockLevel} 解锁{skill.carried ? ' · 携带中' : skill.unlocked ? '' : ' · 未解锁'}）</Button><span className="form-help">{skill.effectText}</span></div>)}</div> : <p className="form-help">正在读取技能…</p>}
      </section>
      <section className="surface">
        <SectionHeader title="门类转职" description="满 60 级后晋升为大学门类职业线；每次转职生成新的基础形象。" />
        {careers?.length ? <div className="form-stack">{careers.map(career => {
          const active = pet?.career === career.id
          return <div className="pet-actions" key={career.id} style={{ alignItems: 'center' }}><Button variant={active ? 'primary' : 'secondary'} size="sm" disabled={busy !== '' || !pet || (pet.level ?? 0) < 60} title={`固定特征槽位：${career.traitSlots.join('、')}`} onClick={() => promote(career.id)}>{career.name}{active ? ' · 当前' : ''}</Button><span className="form-help">来源领域：{career.sourceLines.map(line => petLineNames[line] ?? line).join('、')} · 特征槽位：{career.traitSlots.join('、')}</span></div>
        })}</div> : <p className="form-help">正在读取门类目录…</p>}
        {pet && pet.level < 60 && <p className="form-help">转职门槛：本伙伴等级满 60（当前 Lv.{pet.level}）。</p>}
      </section>
      <section className="surface">
        <SectionHeader title="捏脸参数" description="自由参数（后端白名单下发）；门类固定特征槽位不受影响。高亮为当前选中。" />
        <div className="form-stack">{(overview.appearanceRules ?? []).map(rule => {
          const current = pet?.appearance?.[rule.key]
          return <div className="pet-actions" key={rule.key}><span className="form-help">{rule.label}{current ? ` · 当前：${rule.values.find(value => value.id === current)?.label ?? current}` : ''}</span>{rule.values.map(value => <Button key={value.id} variant={current === value.id ? 'primary' : 'ghost'} size="sm" disabled={busy !== ''} onClick={() => setAppearance(rule.key, value.id)}>{value.label}</Button>)}</div>
        })}</div>
      </section>
    </>}
    {!overview && <Button variant="ghost" onClick={() => { void loadOverview().catch(reportBackendError) }}><RefreshCw size={15} />重试</Button>}
    {overview && !careers && !loadError && <EmptyState title="门类目录尚未读取" description="下拉刷新后重试。" />}
  </div>
}
