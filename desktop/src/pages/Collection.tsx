import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { BookOpen, CheckCircle2, CircleAlert, LoaderCircle, RefreshCw, Sparkles, Trophy, Zap } from '../components/icons'
import { Badge, Button, EmptyState, GameWorkspaceNav, Modal, ProgressBar, SectionHeader } from '../components/UI'
import { CurrencyBar, GamePageHeading, GameTabs, LoreMarkdown, levelCap, petLineNames, petStatusName, sourceName } from '../components/GameUI'
import { PetStage, derivePetMood } from '../game/presentation'
import { achievementSummary, buildAchievements } from '../game/achievements'
import { characterCatalog, characterSkillCounts, loreChapters, realmRules } from '../game/characterCatalog'
import type { CharacterCard, Realm } from '../game/characterCatalog'
import { gameBackend, nurseryBackend } from '../backend/game'
import type { GameLedgerEntry, GameOverview, InventoryItem, PetSkill } from '../backend/game'
import { backendErrorMessage, deltaThrottle, onBackendEvent, reportBackendError } from '../backend/client'
import type { PageId } from '../data'
import type { QuestionSubject } from '../backend/practice'
import GLBModel from '../components/GLBModel'
import { qingquePets, qingqueSkills } from '../game/qingqueAssets'
import { yinhuPets, yinhuSkills } from '../game/yinhuAssets'
import { modelCoverFor } from '../game/modelCovers'

const modelPets = [...qingquePets, ...yinhuPets]
const modelSkills = [...qingqueSkills, ...yinhuSkills]

const lines = Object.keys(petLineNames) as QuestionSubject[]
const tabs = ['伙伴图鉴', '人物卡与谱系', '模型资源', '学习成就', '经济账本']

export default function Collection({ notify, onNavigate }: { notify: (message: string) => void; onNavigate: (page: PageId) => void }) {
  const [overview, setOverview] = useState<GameOverview | null>(null)
  const [inventory, setInventory] = useState<InventoryItem[]>([])
  const [ledger, setLedger] = useState<GameLedgerEntry[]>([])
  const [skills, setSkills] = useState<Record<string, PetSkill[]>>({})
  const [tab, setTab] = useState('伙伴图鉴')
  const [filter, setFilter] = useState('全部')
  const [ledgerKind, setLedgerKind] = useState('全部')
  const [realmFilter, setRealmFilter] = useState<'全部' | Realm>('全部')
  const [characterQuery, setCharacterQuery] = useState('')
  const [selectedCharacter, setSelectedCharacter] = useState<CharacterCard | null>(null)
  const [chapterId, setChapterId] = useState(loreChapters[0].id)
  const [modelPetId, setModelPetId] = useState(qingquePets[0].resource_id)
  const [modelSkillId, setModelSkillId] = useState(qingqueSkills[0].resource_id)
  const [error, setError] = useState('')
  const [loadingMore, setLoadingMore] = useState(false)
  const [ledgerExhausted, setLedgerExhausted] = useState(false)
  const disposed = useRef(false)
  const sequence = useRef(0)

  const load = useCallback(async () => {
    const ticket = ++sequence.current
    try {
      const [nextOverview, nextInventory, nextLedger, ...nextSkills] = await Promise.all([
        gameBackend.overview(), gameBackend.listInventory(), gameBackend.listGameLedger(undefined, 200),
        ...lines.map(line => nurseryBackend.listPetSkills(line)),
      ])
      if (disposed.current || ticket !== sequence.current) return
      setOverview(nextOverview)
      setInventory(nextInventory)
      setLedger(nextLedger)
      setSkills(Object.fromEntries(lines.map((line, index) => [line, nextSkills[index]])))
      setLedgerExhausted(nextLedger.length < 200)
      setError('')
    } catch (cause) {
      if (!disposed.current && ticket === sequence.current) setError(backendErrorMessage(cause))
    }
  }, [])

  useEffect(() => {
    disposed.current = false
    void load()
    const throttled = deltaThrottle()
    let effectDisposed = false
    let unlisten: (() => void) | undefined
    onBackendEvent(event => {
      if (['game.', 'practice.', 'review.', 'lecture.', 'focus.', 'study.checkin'].some(prefix => event.kind.startsWith(prefix))) throttled(() => void load())
    }).then(stop => { if (effectDisposed) stop(); else unlisten = stop }).catch(reportBackendError)
    return () => { effectDisposed = true; disposed.current = true; unlisten?.(); throttled.cancel() }
  }, [load])

  const achievements = useMemo(() => overview ? buildAchievements({
    pets: overview.pets,
    inventory,
    evidence: overview.achievementEvidence,
    unlockedSkills: Object.values(skills).flat().filter(skill => skill.unlocked).length,
  }) : [], [overview, inventory, skills])
  const summary = achievementSummary(achievements)
  const activePet = overview?.pets.find(pet => pet.active) ?? overview?.pets[0]
  const visiblePets = overview?.pets.filter(pet => filter === '全部' || (filter === '出战中' && pet.active) || (filter === '已转职' && pet.career) || (filter === '需照看' && petStatusName(pet) !== '状态良好')) ?? []
  const visibleLedger = ledger.filter(entry => ledgerKind === '全部' || entry.kind === ledgerKind)
  const visibleCharacters = characterCatalog.filter(character =>
    (realmFilter === '全部' || character.realm === realmFilter)
    && `${character.name}${character.subject}${character.content}${character.ultimate ?? ''}`.toLowerCase().includes(characterQuery.trim().toLowerCase()),
  )
  const activeChapter = loreChapters.find(chapter => chapter.id === chapterId) ?? loreChapters[0]
  const modelPet = modelPets.find(pet => pet.resource_id === modelPetId) ?? modelPets[0]
  const modelSkill = modelSkills.find(skill => skill.resource_id === modelSkillId) ?? modelSkills[0]
  const modelSkillLod = { lod: 0 as const, root_node: modelSkill.root_node, geometry_ratio: 1, triangles: modelSkill.triangles, bytes: modelSkill.bytes, bounds_gltf_m: modelSkill.bounds_gltf_m, url: modelSkill.url }

  const loadMoreLedger = () => {
    if (loadingMore || !ledger.length) return
    setLoadingMore(true)
    const ticket = ++sequence.current
    void gameBackend.listGameLedger(ledger[ledger.length - 1].id, 50)
      .then(older => {
        if (disposed.current || ticket !== sequence.current) return
        setLedger(current => [...current, ...older.filter(entry => !current.some(existing => existing.id === entry.id))])
        setLedgerExhausted(older.length < 50)
      })
      .catch(error => reportBackendError(error))
      .finally(() => setLoadingMore(false))
  }

  return <div className="page collection-page"><GameWorkspaceNav current="collection" onNavigate={onNavigate} />
    <GamePageHeading title="图鉴与成就" description="每一次收集都对应真实学习与挑战记录；成就按当前存档即时推导。" currencies={overview?.currencies} actions={<Button variant="secondary" size="sm" onClick={() => { void load(); notify('已重新读取当前存档') }}><RefreshCw size={15} />刷新存档</Button>} />
    {error && <div className="form-error" role="alert"><CircleAlert size={16} /><span>{error}</span><Button variant="ghost" size="sm" onClick={() => void load()}>重新读取</Button></div>}
    {!overview && !error && <div className="page-loading" role="status"><LoaderCircle size={22} className="spin" />正在打开伙伴图鉴与真实账本…</div>}
    {overview && <>
      <section className="collection-hero surface">
        {activePet && <div className="collection-active-pet"><PetStage line={activePet.line} level={activePet.level} career={activePet.career} appearance={activePet.appearance ?? {}} mood={derivePetMood(activePet)} size="lg" /><div><Badge tone="green">当前出战</Badge><h2>{petLineNames[activePet.line]}伙伴 · Lv.{activePet.level}</h2><p>{activePet.career ? `已晋升 ${activePet.career} 职业线` : '预大学成长形态'} · {petStatusName(activePet)}</p><Button size="sm" onClick={() => onNavigate('nursery')}>进入方舟培育舱</Button></div></div>}
        <div className="collection-progress"><span>学习成就<strong>{summary.unlocked}<small> / {summary.total}</small></strong></span><ProgressBar value={summary.percent} srLabel={`学习成就 ${summary.unlocked} / ${summary.total}`} /><p>成就不另造解锁时间，只解释当前存档中已经发生的事实。</p></div>
      </section>
      <GameTabs items={tabs} value={tab} onChange={setTab} label="图鉴、成就与账本" />

      {tab === '伙伴图鉴' && <section className="collection-section">
        <div className="collection-toolbar"><SectionHeader title="九领域伙伴" description={`${visiblePets.length} 只可见 · 点击卡片进入养成`} /><div className="filter-row">{['全部', '出战中', '已转职', '需照看'].map(item => <button key={item} className={filter === item ? 'active' : ''} aria-pressed={filter === item} onClick={() => setFilter(item)}>{item}</button>)}</div></div>
        {visiblePets.length ? <div className="pet-collection-grid">{visiblePets.map(pet => {
          const petSkills = skills[pet.line] ?? []
          const unlocked = petSkills.filter(skill => skill.unlocked).length
          const cap = levelCap(pet)
          return <button className={`pet-collection-card ${pet.active ? 'is-active' : ''}`} key={pet.line} onClick={() => onNavigate('nursery')}>
            <div className="pet-collection-visual"><PetStage line={pet.line} level={pet.level} career={pet.career} appearance={pet.appearance ?? {}} mood={derivePetMood(pet)} size="lg" />{pet.active && <Badge tone="green">出战</Badge>}</div>
            <div className="pet-collection-copy"><div><h2>{petLineNames[pet.line]}伙伴</h2><strong>Lv.{pet.level}<small> / {cap}</small></strong></div><p>{pet.career ?? petStatusName(pet)}</p><ProgressBar value={pet.level / cap * 100} srLabel={`${petLineNames[pet.line]}伙伴等级 ${pet.level} / ${cap}`} /><div className="pet-collection-facts"><span>技能 {unlocked}/{petSkills.length}</span><span>携带 {petSkills.filter(skill => skill.carried).length}/4</span><span>饱食 {pet.hunger}</span><span>心情 {pet.mood}</span></div></div>
          </button>
        })}</div> : <EmptyState title="当前筛选没有伙伴" description="切换筛选条件，或先进入培育舱照看需要关注的伙伴。" action={<Button onClick={() => setFilter('全部')}>查看全部伙伴</Button>} />}
      </section>}

      {tab === '人物卡与谱系' && <section className="collection-section">
        <SectionHeader title="学科灵宠人物卡" description="幼年五宠 → 初中五宠 → 高中十一宠，共 21 张设定卡。点击查看完整谱系、三档技能、生活辅助、弱点与联动。" />
        <div className="realm-rule-grid">{realmRules.map(rule => <article key={rule.realm}><Badge tone="blue">{rule.realm} · {rule.stage}</Badge><strong>平均效能预算 {rule.budget}</strong><p>{rule.description}</p></article>)}</div>
        <div className="setting-note lore-boundary-note"><BookOpen size={17} /><span>人物卡 v2 是独立的学段与对战设定，不是当前伙伴等级。现行九领域技能、13 门类职业线与双货币保持不变；信息技术、艺术、掌握度技能、联动与终结技尚未接入真实养成或战斗。大学融合形态按原文冻结。</span></div>
        <details className="lore-rulebook">
          <summary><BookOpen size={17} /><span>设定总纲、课标、联动与参考来源</span><Badge tone="neutral">{loreChapters.length} 章</Badge></summary>
          <div className="lore-rulebook-content">
            <label className="lore-chapter-picker">选择设定章节<select value={chapterId} onChange={event => setChapterId(event.target.value)}>{loreChapters.map(chapter => <option key={chapter.id} value={chapter.id}>{chapter.title}</option>)}</select></label>
            <p className="form-help">第三至五章在此处显示学段与课标总表，具体灵宠条目请在下方人物卡中查看。</p>
            <LoreMarkdown source={activeChapter.content} />
          </div>
        </details>
        <div className="inventory-toolbar"><div className="search-field"><BookOpen size={16} /><input value={characterQuery} onChange={event => setCharacterQuery(event.target.value)} placeholder="搜索人物、学科或技能…" aria-label="搜索人物卡" /></div><div className="filter-row">{(['全部', '蒙启境', '精进境', '通达境'] as const).map(item => <button key={item} className={realmFilter === item ? 'active' : ''} aria-pressed={realmFilter === item} onClick={() => setRealmFilter(item)}>{item}</button>)}</div></div>
        {visibleCharacters.length ? <div className="character-grid">{visibleCharacters.map(character => {
          const currentPet = character.playableLine ? overview.pets.find(pet => pet.line === character.playableLine) : null
          const visualLine = character.playableLine ?? (character.id === 'it-lightfox' ? 'math' : character.id === 'art-peacock' ? 'english' : character.group === '理数组' ? 'physics' : 'chinese')
          const counts = characterSkillCounts(character)
          return <button className="character-card" key={character.id} onClick={() => setSelectedCharacter(character)}>
            <div className="character-visual"><PetStage line={visualLine} level={currentPet?.level ?? 1} career={currentPet?.career ?? null} appearance={{}} mood={currentPet ? derivePetMood(currentPet) : 'neutral'} size="lg" /><span>谱系示意</span></div>
            <div className="character-copy"><Badge tone={character.realm === '通达境' ? 'amber' : 'blue'}>{character.realm}</Badge><h2>{character.name}</h2><p>{character.role}</p><div className="character-facts"><span>对战 {counts.battle} · 生活 {counts.life}</span><span>{character.group}</span>{character.ultimate && <span>终结技</span>}{currentPet ? <strong>当前养成 Lv.{currentPet.level}</strong> : <span>设定谱系</span>}</div></div>
          </button>
        })}</div> : <EmptyState title="没有匹配的人物卡" description="尝试搜索“光鳞狐”“彩羽孔雀”“递归回滚”，或切换境界。" action={<Button onClick={() => { setCharacterQuery(''); setRealmFilter('全部') }}>清空筛选</Button>} />}
      </section>}

      {tab === '模型资源' && <section className="collection-section">
        <SectionHeader title="学科伙伴 · GLB 模型资源" description="直接读取青雀与银狐接入清单中的 resource_id、路径、面数、包围盒与人物卡说明。18 个宠物 LOD 与 42 个独立技能均为本地真实 GLB，不使用预览图冒充三维模型。" />
        <div className="model-resource-grid">
          <div className="model-resource-item">
            <label>伙伴阶段<select value={modelPetId} onChange={event => setModelPetId(event.target.value)}><optgroup label="语文 · 青雀">{qingquePets.map(pet => <option key={pet.resource_id} value={pet.resource_id}>{pet.display_name} · {pet.height_m.toFixed(2)} 米</option>)}</optgroup><optgroup label="数学 · 银狐">{yinhuPets.map(pet => <option key={pet.resource_id} value={pet.resource_id}>{pet.display_name} · {pet.height_m.toFixed(2)} 米</option>)}</optgroup></select></label>
            <GLBModel title={modelPet.display_name} resourceId={modelPet.resource_id} heightM={modelPet.height_m} lods={modelPet.lods} fallback={<img className="model-cover" src={modelCoverFor(modelPet.resource_id) ?? undefined} alt={`${modelPet.display_name}静态封面`} />} />
            <div className="model-resource-facts">{modelPet.lods.map(lod => <span key={lod.lod}>LOD{lod.lod} · {lod.triangles.toLocaleString()} 三角面 · {Math.round(lod.geometry_ratio * 100)}% 几何</span>)}</div>
          </div>
          <div className="model-resource-item">
            <label>独立技能<select value={modelSkillId} onChange={event => setModelSkillId(event.target.value)}><optgroup label="语文 · 青雀">{qingqueSkills.map(skill => <option key={skill.resource_id} value={skill.resource_id}>{skill.resource_id} · {skill.skill_name}</option>)}</optgroup><optgroup label="数学 · 银狐">{yinhuSkills.map(skill => <option key={skill.resource_id} value={skill.resource_id}>{skill.resource_id} · {skill.skill_name}</option>)}</optgroup></select></label>
            <GLBModel title={`技能 · ${modelSkill.skill_name}`} resourceId={modelSkill.resource_id} heightM={modelSkill.bounds_gltf_m.max[1] - modelSkill.bounds_gltf_m.min[1]} lods={[modelSkillLod]} allowTransform fallback={<img className="model-cover" src={modelCoverFor(modelSkill.resource_id) ?? undefined} alt={`${modelSkill.skill_name}静态封面`} />} />
            <div className="model-resource-facts"><span>{modelSkill.category} · {modelSkill.domain}</span><span>{modelSkill.triangles.toLocaleString()} 三角面 · 静态模型 · 可独立加载</span><span>{modelSkill.effect}</span></div>
          </div>
        </div>
        <details className="setting-note"><summary>坐标与资源接入规范</summary><p>glTF 2.0 Binary · 1 单位＝1 米 · +Y 向上 · +Z 为正面 · 原点位于底部中心。当前资源为静态模型，不含骨骼、动画或碰撞体；技能说明来自接入清单，不改变既有技能解锁、战斗判定或经济数值。预览图与资源总览保留在用户提供的原压缩包中，不作为运行时三维替代。</p></details>
      </section>}

      {tab === '学习成就' && <section className="collection-section"><SectionHeader title="真实学习里程碑" description="只奖励已经发生的学习与收集行为，不设置点击应用或无效日常任务。" />
        {achievements.length ? <div className="achievement-grid">{achievements.map(item => <article className={`achievement-card ${item.unlocked ? 'is-unlocked' : ''}`} key={item.id}>
          <div className="achievement-icon">{item.unlocked ? <CheckCircle2 size={22} /> : <Trophy size={22} />}</div><div><Badge tone={item.unlocked ? 'green' : 'neutral'}>{item.unlocked ? '已达成' : '进行中'}</Badge><h2>{item.title}</h2><p>{item.description}</p><ProgressBar value={item.progress / item.target * 100} srLabel={`${item.title} ${item.progress} / ${item.target}`} /><small>{item.proof} · 目标 {item.target}</small></div>
        </article>)}</div> : <EmptyState title="还没有可推导的成就" description="完成一次讲义、练习、复习或秘境后，这里会出现真实里程碑。" />}
      </section>}

      {tab === '经济账本' && <section className="collection-section"><SectionHeader title="源能与能量流水" description="正数来自学习或折算，负数用于养成、商店与祈愿；同一来源只入账一次。" action={<CurrencyBar currencies={overview.currencies} compact />} />
        <div className="economy-rules"><div><Sparkles size={18} /><strong>源能</strong><span>来自讲义与计划步骤，用于伙伴升级</span></div><div><Zap size={18} /><strong>能量</strong><span>来自练习、复习、专注、打卡和秘境，用于游戏消费</span></div><div><BookOpen size={18} /><strong>公平边界</strong><span>技能与装备不影响判分；无充值入口</span></div></div>
        <div className="collection-toolbar"><div className="filter-row">{[['全部', '全部'], ['essence', '源能'], ['vitality', '能量']].map(([id, label]) => <button key={id} className={ledgerKind === id ? 'active' : ''} aria-pressed={ledgerKind === id} onClick={() => setLedgerKind(id)}>{label}</button>)}</div><span className="form-help">已载入 {visibleLedger.length} 条</span></div>
        {visibleLedger.length ? <div className="ledger-list">{visibleLedger.map(entry => <div className="ledger-row" key={entry.id}><span className={`ledger-amount ${entry.amount >= 0 ? 'is-positive' : 'is-negative'}`}>{entry.amount >= 0 ? '+' : ''}{entry.amount}<small>{entry.kind === 'essence' ? '源能' : '能量'}</small></span><div><strong>{sourceName(entry.sourceType)}</strong><span>{new Date(entry.createdAt).toLocaleString('zh-CN')}</span></div><code title={entry.refId}>#{entry.id}</code></div>)}</div> : <EmptyState title="当前筛选没有流水" description="完成真实学习或游戏消费后，账本会在这里逐笔出现。" />}
        {!ledgerExhausted && <Button variant="secondary" disabled={loadingMore} onClick={loadMoreLedger}>{loadingMore ? '正在读取…' : '载入更早的 50 条'}</Button>}
      </section>}
    </>}
    <Modal open={Boolean(selectedCharacter)} onClose={() => setSelectedCharacter(null)} title={selectedCharacter?.name ?? '人物卡'} wide>
      {selectedCharacter && <div className="character-detail">
        <div className="character-detail-hero"><div><PetStage line={selectedCharacter.playableLine ?? (selectedCharacter.id === 'it-lightfox' ? 'math' : selectedCharacter.id === 'art-peacock' ? 'english' : selectedCharacter.group === '理数组' ? 'physics' : 'chinese')} level={overview?.pets.find(pet => pet.line === selectedCharacter.playableLine)?.level ?? 1} career={overview?.pets.find(pet => pet.line === selectedCharacter.playableLine)?.career ?? null} appearance={{}} mood="neutral" size="lg" /><span className="character-visual-caption">谱系示意，非独立实装形象</span></div><div><Badge tone="blue">{selectedCharacter.realm} · {selectedCharacter.group}</Badge><h2>{selectedCharacter.name}</h2><p>{selectedCharacter.role}</p><dl className="character-profile"><div><dt>动物类型</dt><dd>{selectedCharacter.animal}</dd></div><div><dt>蜕形与分化</dt><dd>{selectedCharacter.origin}</dd></div><div><dt>外貌</dt><dd>{selectedCharacter.appearance}</dd></div><div><dt>性格</dt><dd>{selectedCharacter.personality}</dd></div><div><dt>弱点</dt><dd>{selectedCharacter.weakness}</dd></div></dl>{selectedCharacter.playableLine ? <Badge tone="green">对应九领域真实养成线 · 不共享设定等级</Badge> : <Badge tone="neutral">设定集展示 · 未开放独立养成</Badge>}</div></div>
        <div className="character-skill-index" aria-label="本卡技能索引">{selectedCharacter.skills.map(skill => <span key={skill.name} className={skill.kind === '生活' ? 'is-life' : ''}><strong>{skill.name}</strong><small>{skill.kind} · {skill.type}</small></span>)}</div>
        {selectedCharacter.ultimate && <section className="character-ultimate"><h3>终结技 · 通达境通明阶设定</h3><p>{selectedCharacter.ultimate}</p><small>任一技能达到 Lv7 解锁；占用当回合全部能量，不占常驻技能位。此机制尚未接入当前秘境。</small></section>}
        <section className="character-full-lore"><h3>完整人物卡</h3><p className="form-help">以下为原文谱系、知识板块与初悟／熟稔／通明三档效果；不表示当前存档已经习得或解锁。</p><LoreMarkdown source={selectedCharacter.content} /></section>
        <p className="form-help">来源：note/人物卡全集.md v2（前端构建时校验同步）。技能掌握度驱动、境界试炼和战斗效果属于人物卡蓝图，不改变当前学习评分、游戏账本或职业转职。</p>
      </div>}
    </Modal>
  </div>
}
