import { useCallback, useEffect, useRef, useState } from 'react'
import { CircleAlert, LoaderCircle, RefreshCw, Sparkles } from '../components/icons'
import { Badge, Button, ConfirmDialog, EmptyState, GameWorkspaceNav, SectionHeader } from '../components/UI'
import type { PageId } from '../data'
import { GamePageHeading, GameTabs, PetStatusMeters, levelCap, levelUpCost, petLineNames, petStatusName } from '../components/GameUI'
import { PetStage, derivePetMood } from '../game/presentation'
import { backendErrorMessage, reportBackendError, expectedOutcomeHint, onBackendEvent, deltaThrottle } from '../backend/client'
import { localId } from '../ids'
import type { QuestionSubject } from '../backend/practice'
import { gameBackend, nurseryBackend } from '../backend/game'
import type { CareerEntry, GameOverview, PetSkill } from '../backend/game'

const tabs = ['伙伴养成', '技能携带', '转职与形象']

export default function Nursery({ notify, onNavigate }: { notify: (message: string) => void; onNavigate: (page: PageId) => void }) {
  const [overview, setOverview] = useState<GameOverview | null>(null)
  const [careers, setCareers] = useState<CareerEntry[] | null>(null)
  const [selectedLine, setSelectedLine] = useState<QuestionSubject>('chinese')
  const [skills, setSkills] = useState<PetSkill[] | null>(null)
  const [tab, setTab] = useState('伙伴养成')
  const [loadError, setLoadError] = useState('')
  const [busy, setBusy] = useState('')
  const [upgradeTimes, setUpgradeTimes] = useState(1)
  const [upgradeConfirm, setUpgradeConfirm] = useState(false)
  const [careerId, setCareerId] = useState('')
  const [appearanceDraft, setAppearanceDraft] = useState<Record<string, string>>({})
  const disposed = useRef(false)
  const skillSequence = useRef(0)
  const overviewSequence = useRef(0)
  const pageSequence = useRef(0)
  const selectedLineRef = useRef<QuestionSubject>('chinese')
  const careerLineRef = useRef<QuestionSubject>('chinese')

  const applyOverview = (next: GameOverview) => {
    overviewSequence.current += 1
    if (!disposed.current) setOverview(next)
  }
  const loadOverview = useCallback(async () => {
    const ticket = ++overviewSequence.current
    const next = await gameBackend.overview()
    if (!disposed.current && ticket === overviewSequence.current) setOverview(next)
  }, [])
  const loadCareers = useCallback(async () => {
    const next = await nurseryBackend.listCareers()
    if (!disposed.current) setCareers(next)
  }, [])
  const loadSkills = useCallback(async (line: QuestionSubject) => {
    const ticket = ++skillSequence.current
    const next = await nurseryBackend.listPetSkills(line)
    if (!disposed.current && ticket === skillSequence.current) setSkills(next)
  }, [])
  const reportOrHint = (error: unknown) => {
    const hint = expectedOutcomeHint(error)
    if (hint) notify(hint)
    else reportBackendError(error, 'write')
  }

  const loadPage = useCallback(async () => {
    const ticket = ++pageSequence.current
    try {
      await Promise.all([loadOverview(), loadCareers(), loadSkills(selectedLineRef.current)])
      if (!disposed.current && ticket === pageSequence.current) setLoadError('')
    } catch (error) {
      if (!disposed.current && ticket === pageSequence.current) { setLoadError(backendErrorMessage(error)); reportBackendError(error) }
    }
  }, [loadOverview, loadCareers, loadSkills])

  useEffect(() => {
    disposed.current = false
    void loadPage()
    const throttled = deltaThrottle()
    let effectDisposed = false
    let unlisten: (() => void) | undefined
    onBackendEvent(event => {
      if (!disposed.current && event.kind.startsWith('game.')) throttled(() => {
        void loadOverview().catch(reportBackendError)
        void loadSkills(selectedLineRef.current).catch(reportBackendError)
      })
    }).then(stop => { if (effectDisposed) stop(); else unlisten = stop }).catch(reportBackendError)
    return () => { effectDisposed = true; disposed.current = true; unlisten?.(); throttled.cancel() }
  }, [loadPage, loadOverview, loadSkills])

  const pet = overview?.pets.find(item => item.line === selectedLine) ?? null
  const cap = pet ? levelCap(pet) : 60
  const maxTimes = pet ? Math.min(10, cap - pet.level) : 1
  const cost = pet ? levelUpCost(pet.level, Math.min(upgradeTimes, maxTimes)) : 0

  useEffect(() => {
    setAppearanceDraft(pet?.appearance ?? {})
    setUpgradeTimes(1)
  }, [selectedLine, pet?.career])

  const selectLine = (line: QuestionSubject) => {
    selectedLineRef.current = line
    setSelectedLine(line)
    setSkills(null)
    void loadSkills(line).catch(reportBackendError)
  }
  const activate = (line: QuestionSubject) => {
    if (busy) return
    setBusy(`activate-${line}`)
    void gameBackend.activatePet(line)
      .then(next => { applyOverview(next); notify('已设为出战，首页照看将作用于这只伙伴') })
      .catch(reportOrHint)
      .finally(() => setBusy(''))
  }
  const care = (action: 'feed' | 'clean' | 'comfort') => {
    if (!pet || busy) return
    const line = selectedLine
    setBusy(action)
    void gameBackend.careForPet(line, action, localId())
      .then(next => { applyOverview(next); notify(({ feed: '喂食完成，饱食恢复', clean: '清洁完成，清洁度恢复', comfort: '哄慰完成，心情恢复' } as const)[action]) })
      .catch(reportOrHint)
      .finally(() => setBusy(''))
  }
  const upgrade = () => {
    if (!pet || busy || maxTimes < 1) return
    const times = Math.min(upgradeTimes, maxTimes)
    const line = selectedLine
    setBusy('upgrade')
    void gameBackend.levelUp(line, times, localId())
      .then(next => {
        applyOverview(next)
        notify(`已消耗 ${levelUpCost(pet.level, times)} 源能，升级到 Lv.${next.pets.find(item => item.line === line)?.level ?? pet.level + times}`)
      })
      .catch(reportOrHint)
      .finally(() => { setBusy(''); setUpgradeConfirm(false) })
  }
  const toggleSkill = (skill: PetSkill) => {
    if (!skills || busy) return
    const carried = skills.filter(item => item.carried).map(item => item.id)
    if (!skill.carried && carried.length >= 4) { notify('携带已满（4/4），请先取消一个技能'); return }
    const nextIds = skill.carried ? carried.filter(id => id !== skill.id) : [...carried, skill.id]
    const ticket = ++skillSequence.current
    setBusy(skill.id)
    void nurseryBackend.setCarriedSkills(selectedLine, nextIds)
      .then(next => { if (!disposed.current && ticket === skillSequence.current) setSkills(next); notify('技能携带已更新') })
      .catch(error => reportBackendError(error, 'write'))
      .finally(() => setBusy(''))
  }
  const recommendSkills = () => {
    if (!skills || busy) return
    const ids = skills.filter(skill => skill.unlocked).slice(0, 4).map(skill => skill.id)
    const ticket = ++skillSequence.current
    setBusy('recommend')
    void nurseryBackend.setCarriedSkills(selectedLine, ids)
      .then(next => { if (!disposed.current && ticket === skillSequence.current) setSkills(next); notify(ids.length ? `已按解锁顺序携带 ${ids.length} 个技能，可继续微调` : '暂无可携带技能') })
      .catch(error => reportBackendError(error, 'write'))
      .finally(() => setBusy(''))
  }
  const promote = () => {
    if (!careerId || busy) return
    const line = careerLineRef.current
    const id = careerId
    setBusy('promote')
    void nurseryBackend.promoteCareer(line, id, localId())
      .then(next => { applyOverview(next); setCareerId(current => current === id ? '' : current); notify(`${petLineNames[line]}伙伴转职完成，等级上限已开放至 100，门类技能将随等级解锁`) })
      .catch(error => reportBackendError(error, 'write'))
      .finally(() => setBusy(''))
  }
  const saveAppearance = () => {
    if (!pet || busy) return
    const line = selectedLine
    setBusy('appearance')
    void nurseryBackend.setAppearance(line, appearanceDraft)
      .then(next => { applyOverview(next); if (selectedLineRef.current === line) setAppearanceDraft(next.pets.find(item => item.line === line)?.appearance ?? {}); notify('伙伴形象已保存') })
      .catch(error => reportBackendError(error, 'write'))
      .finally(() => setBusy(''))
  }
  const randomAppearance = () => {
    setAppearanceDraft(Object.fromEntries((overview?.appearanceRules ?? []).map(rule => [rule.key, rule.values[Math.floor(Math.random() * rule.values.length)]?.id].filter(Boolean))) as Record<string, string>)
  }

  return <div className="page nursery-page"><GameWorkspaceNav current="nursery" onNavigate={onNavigate} />
    <GamePageHeading title="方舟培育舱" description="学习让伙伴成长，照看让陪伴持续。技能与装备只作用于游戏世界，不影响判分。" currencies={overview?.currencies} actions={<Button variant="secondary" size="sm" onClick={() => void loadPage()}><RefreshCw size={15} />刷新</Button>} />
    {loadError && <div className="form-error" role="alert"><CircleAlert size={16} />{loadError}<Button variant="ghost" size="sm" onClick={() => void loadPage()}>重试</Button></div>}
    {!overview && !loadError && <div className="page-loading" role="status"><LoaderCircle size={22} className="spin" />正在读取养成数据…</div>}
    {overview && <>
      <section className="nursery-roster" aria-label="九领域伙伴列表">{overview.pets.map(item => <article className={`nursery-roster-item ${item.line === selectedLine ? 'is-selected' : ''}`} key={item.line}>
        <button className="nursery-roster-select" onClick={() => selectLine(item.line as QuestionSubject)} aria-pressed={item.line === selectedLine}>
          <PetStage line={item.line} level={item.level} career={item.career} appearance={item.appearance ?? {}} mood={derivePetMood(item)} size="sm" />
          <span><strong>{petLineNames[item.line]}</strong><small>Lv.{item.level}{item.career ? ' · 已转职' : ''}</small></span>
          {item.active && <Badge tone="green">出战</Badge>}
        </button>
        {!item.active && <button className="nursery-activate" disabled={busy !== ''} onClick={() => activate(item.line as QuestionSubject)}>设为出战</button>}
      </article>)}</section>

      {pet && <section className="nursery-hero surface">
        <div className="nursery-hero-visual"><PetStage line={pet.line} level={pet.level} career={pet.career} appearance={pet.appearance ?? {}} mood={derivePetMood(pet)} size="lg" interactiveModel action={busy === 'upgrade' ? 'levelUp' : busy === 'promote' ? 'promote' : undefined} /><Badge tone={pet.weakenedSince ? 'red' : 'green'}>{petStatusName(pet)}</Badge></div>
        <div className="nursery-hero-copy"><div className="nursery-title-line"><div><h2>{petLineNames[selectedLine]}伙伴</h2><p>{pet.career ? `${pet.career} 职业线 · 等级上限 100` : '预大学形态 · 60 级后可转职'}</p></div><strong className="nursery-level">Lv.{pet.level}</strong></div><PetStatusMeters pet={pet} />
          <div className="nursery-care-actions"><Button variant="secondary" size="sm" disabled={busy !== '' || pet.hunger >= 100} onClick={() => care('feed')}>{pet.hunger >= 100 ? '饱食已满' : '喂食 · 5 能量'}</Button><Button variant="secondary" size="sm" disabled={busy !== '' || pet.cleanliness >= 100} onClick={() => care('clean')}>{pet.cleanliness >= 100 ? '清洁已满' : '清洁 · 5 能量'}</Button><Button variant="secondary" size="sm" disabled={busy !== '' || pet.mood >= 100} onClick={() => care('comfort')}>{pet.mood >= 100 ? '心情已满' : '哄慰 · 5 能量'}</Button></div>
        </div>
      </section>}

      <GameTabs items={tabs} value={tab} onChange={setTab} label="培育舱栏目" />

      {tab === '伙伴养成' && pet && <section className="nursery-panel surface"><SectionHeader title="消耗源能，推进成长" description={`从 Lv.${pet.level} 继续升级；升级费用随当前等级递增。`} action={<Badge tone="blue">{pet.career ? '职业成长' : '预大学成长'}</Badge>} />
        {maxTimes > 0 ? <div className="upgrade-workbench"><div className="upgrade-cost"><span>本次升级</span><strong>{cost}<small> 源能</small></strong><p>当前余额 {overview.currencies.essence} · {overview.currencies.essence >= cost ? '可以升级' : `还差 ${cost - overview.currencies.essence}`}</p></div><div className="upgrade-controls"><div className="segmented" aria-label="升级级数">{[1, 5, 10].map(times => <button key={times} className={upgradeTimes === times ? 'active' : ''} disabled={times > maxTimes} aria-pressed={upgradeTimes === times} onClick={() => setUpgradeTimes(times)}>升 {times} 级</button>)}</div><Button disabled={busy !== '' || overview.currencies.essence < cost} title={overview.currencies.essence < cost ? `源能不足，还差 ${cost - overview.currencies.essence}` : undefined} onClick={() => upgradeTimes >= 5 ? setUpgradeConfirm(true) : upgrade()}>{busy === 'upgrade' ? <LoaderCircle size={16} className="spin" /> : <Sparkles size={16} />}{busy === 'upgrade' ? '正在升级…' : `升级到 Lv.${pet.level + Math.min(upgradeTimes, maxTimes)}`}</Button></div></div> : <EmptyState title={pet.career ? '已经到达 100 级上限' : '已经达到转职等级'} description={pet.career ? '当前伙伴已完成本轮全部等级成长。' : '前往转职与形象，选择大学门类职业线，开放 100 级上限与门类技能。'} action={!pet.career ? <Button onClick={() => setTab('转职与形象')}>选择职业线</Button> : undefined} />}
        <div className="nursery-learning-guide"><Sparkles size={18} /><div><strong>源能从哪里来？</strong><p>完成讲义单元与计划步骤。复习、刷题、专注和打卡产出能量，用于照看、装备和祈愿。</p></div></div>
      </section>}

      {tab === '技能携带' && <section className="nursery-panel surface"><SectionHeader title="技能携带" description={`已携带 ${skills?.filter(skill => skill.carried).length ?? 0}/4 · 只影响游戏经济与秘境辅助`} action={<Button variant="secondary" size="sm" disabled={busy !== '' || !skills?.some(skill => skill.unlocked)} onClick={recommendSkills}>一键携带推荐</Button>} />
        {skills?.length ? <div className="skill-list">{skills.map(skill => <article className={`skill-row ${skill.carried ? 'is-carried' : ''}`} key={skill.id}><div><Badge tone={skill.carried ? 'green' : skill.unlocked ? 'blue' : 'neutral'}>{skill.carried ? '携带中' : skill.unlocked ? `Lv.${skill.unlockLevel} 已解锁` : `Lv.${skill.unlockLevel} 解锁`}</Badge><h3>{skill.name}</h3><p>{skill.effectText}</p></div><Button variant={skill.carried ? 'secondary' : skill.unlocked ? 'primary' : 'ghost'} size="sm" disabled={busy !== '' || !skill.unlocked} onClick={() => toggleSkill(skill)}>{skill.carried ? '取消携带' : '携带'}</Button></article>)}</div> : <div className="page-loading"><LoaderCircle size={20} className="spin" />正在读取技能…</div>}
      </section>}

      {tab === '转职与形象' && pet && <div className="nursery-advanced">
        <section className="nursery-panel surface"><SectionHeader title="大学门类转职" description="满 60 级后选择职业线；再次转职会生成新基础形象，等级与技能保留。" action={<Badge tone={pet.level >= 60 ? 'green' : 'neutral'}>{pet.level >= 60 ? '可以转职' : `当前 Lv.${pet.level}`}</Badge>} />
          {careers?.length ? <div className="career-grid">{careers.map(career => <article className={`career-card ${pet.career === career.id ? 'is-current' : ''}`} key={career.id}><div><Badge tone={pet.career === career.id ? 'green' : 'neutral'}>{pet.career === career.id ? '当前职业' : career.name}</Badge><h3>{career.name}</h3><p>来源：{career.sourceLines.map(line => petLineNames[line] ?? line).join('、')}</p><small>固定特征：{career.traitSlots.join('、')}</small></div><Button variant={pet.career === career.id ? 'secondary' : 'primary'} size="sm" disabled={busy !== '' || pet.level < 60} onClick={() => { careerLineRef.current = selectedLine; setCareerId(career.id) }}>{pet.career === career.id ? '再次转职' : `转职为${career.name}`}</Button></article>)}</div> : <EmptyState title="门类目录尚未读取" description="点击页面顶部刷新，重新读取真实职业目录。" />}
        </section>
        <section className="nursery-panel surface"><SectionHeader title="形象编辑" description="所有改动先预览，保存时才写入当前伙伴；职业固定特征不受影响。" action={<div className="heading-actions"><Button variant="ghost" size="sm" onClick={randomAppearance}>随机搭配</Button><Button variant="ghost" size="sm" onClick={() => setAppearanceDraft(pet.appearance ?? {})}>恢复已保存</Button></div>} />
          <div className="appearance-workbench"><div className="appearance-preview"><PetStage line={pet.line} level={pet.level} career={pet.career} appearance={appearanceDraft} mood={derivePetMood(pet)} size="lg" /><strong>{petLineNames[pet.line]} · 形象预览</strong></div><div className="appearance-rules">{(overview.appearanceRules ?? []).map(rule => <fieldset key={rule.key}><legend>{rule.label}</legend><div>{rule.values.map(value => <button key={value.id} className={appearanceDraft[rule.key] === value.id ? 'active' : ''} aria-pressed={appearanceDraft[rule.key] === value.id} onClick={() => setAppearanceDraft(current => ({ ...current, [rule.key]: value.id }))}>{value.label}</button>)}</div></fieldset>)}<Button disabled={busy !== ''} onClick={saveAppearance}>{busy === 'appearance' ? '正在保存…' : '保存伙伴形象'}</Button></div></div>
        </section>
      </div>}
    </>}

    <ConfirmDialog open={upgradeConfirm} onClose={() => setUpgradeConfirm(false)} onConfirm={upgrade} title={`连续升级 ${Math.min(upgradeTimes, maxTimes)} 级？`} description={`将消耗 ${cost} 源能，把${petLineNames[selectedLine]}伙伴从 Lv.${pet?.level} 提升至 Lv.${(pet?.level ?? 0) + Math.min(upgradeTimes, maxTimes)}；每级扣费都可审计，重试不会重复扣除。`} confirmLabel={`升级并消耗 ${cost} 源能`} busy={busy === 'upgrade'} />
    <ConfirmDialog open={Boolean(careerId)} onClose={() => setCareerId('')} onConfirm={promote} title={`转职为${careers?.find(career => career.id === careerId)?.name ?? '新职业'}？`} description={`将把${petLineNames[careerLineRef.current]}伙伴转为所选职业，开放 100 级与门类技能；本次会重新生成基础形象并覆盖当前捏脸，等级与已学技能保留。`} confirmLabel="确认转职" busy={busy === 'promote'} />
  </div>
}
