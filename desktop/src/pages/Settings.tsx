import { lazy, Suspense, useEffect, useRef, useState } from 'react'
import { Brain, Check, ChevronRight, Keyboard, LockKeyhole, Moon, ShieldCheck, Sparkles, Sun, Trash2, UserRound, Users } from '../components/icons'
import { Badge, Button, Modal, SectionHeader, Toggle } from '../components/UI'
import BackupPanel from '../components/BackupPanel'
import DataDirectoryPanel from '../components/DataDirectoryPanel'
import SecurityPanel from '../components/SecurityPanel'
import { backendErrorMessage, onBackendEvent, reportBackendError } from '../backend/client'
import { engagementBackend } from '../backend/engagement'
import { clampToBytes } from '../limits'
import type { LearningProfile, ProactiveOverview } from '../backend/engagement'
import type { AppSnapshot, WriteReceipt } from '../backend/client'

const ProviderHub = lazy(() => import('./ProviderHub'))
const Integrations = lazy(() => import('./Integrations'))
const BankPanel = lazy(() => import('../components/BankPanel'))

export type Preferences = {
  proactive: boolean
  hintsOnly: boolean
  notifications: boolean
  weeklyReport: boolean
  highContrast: boolean
  reducedMotion: boolean
  largeText: boolean
  gameUIEnabled: boolean
  proactiveGeneration: boolean
  subjectiveIndependentReview?: boolean
  semanticDedupReview?: boolean
  theme: 'light' | 'dark'
}

const settingNav = [
  { label: '学习偏好', icon: UserRound, group: 0, target: 0 },
  { label: '模型与工具', icon: Sparkles, group: 1, target: 4 },
  { label: '数据与备份', icon: LockKeyhole, group: 2, target: 6 },
  { label: '账户与安全', icon: Users, group: 3, target: 7 },
]
const learningStyles = ['案例与练习结合', '先系统阅读，再集中练习', '以项目实践为主']
const explanationStyles = ['先追问，再针对讲解', '直接给出完整讲解', '苏格拉底式引导']

export default function Settings({ preferences, setPreferences, onImport, counts, onReset, notify, advancedTab }: { preferences: Preferences; setPreferences: (p: Preferences | ((current: Preferences) => Preferences)) => Promise<WriteReceipt>; onImport: (path: string) => Promise<AppSnapshot>; counts: { tasks: number; notes: number; resources: number; projects: number }; onReset: () => Promise<WriteReceipt>; notify: (message: string) => void; advancedTab?: 'providers' | 'integrations' }) {
  const [settingsGroup, setSettingsGroup] = useState(0)
  const [modelTab, setModelTab] = useState<'providers' | 'integrations'>(advancedTab ?? 'providers')
  useEffect(() => {
    if (!advancedTab) return
    setSettingsGroup(1)
    setModelTab(advancedTab)
    const frame = requestAnimationFrame(() => document.getElementById('setting-4')?.scrollIntoView({ block: 'start' }))
    return () => cancelAnimationFrame(frame)
  }, [advancedTab])
  const [resetOpen, setResetOpen] = useState(false)
  const [profile, setProfile] = useState<LearningProfile | null>(null)
  // 115#3：档案读取失败态（null + 错误文案时渲染横幅+重试）
  const [profileError, setProfileError] = useState('')
  const [draft, setDraft] = useState<LearningProfile | null>(null)
  const [profileOpen, setProfileOpen] = useState(false)
  const [proactiveOverview, setProactiveOverview] = useState<ProactiveOverview | null>(null)
  const [busy, setBusy] = useState(false)
  // 43#4：清除进行中的防抖（reset 秒级，期间可再次点击）
  const [resetting, setResetting] = useState(false)
  // 51#9：事件监听只挂载一次——原先依赖 profileOpen，弹窗每次开关都先注销再
  // 异步重挂，间隙到达的 security.*/state.changed 事件被丢弃；改经 ref 判定
  // 51#15：弹窗打开期间 session_started 也不覆盖编辑中草稿（原先只有
  // preferences 刷新被跳过，恰在他处切换会话时 setDraft 仍会冲掉草稿，28#10 同型）
  const profileOpenRef = useRef(false)
  useEffect(() => { profileOpenRef.current = profileOpen })
  // 60#2：弹窗打开期间到达的会话/偏好事件被 51#15 跳过——记录下来，
  // 关闭弹窗时补偿刷新，主区块不再滞留前一用户的档案与语言
  const pendingReloadRef = useRef(false)
  const reloadRef = useRef<() => void>(() => {})
  useEffect(() => {
    let active = true
    let stop: (() => void) | undefined
    // 76#8：序号守卫——打开设置与 security 事件触发的 load 并发时旧档案后到不回写
    const loadSeq = { current: 0 }
    const load = async () => {
      const ticket = ++loadSeq.current
      const next = await engagementBackend.profile()
      if (active && ticket === loadSeq.current) {
        // 115#3：成功才清错误——原先 load 开头无条件清，117 轮 C4：事件
        // 路径失败后 profileError 已被清空又不回填，横幅+重试降级为永久
        // 「正在读取学习档案…」
        setProfileError('')
        setProfile(next)
        setDraft(next)
        // 148#9：界面文本仅中文——语言偏好为 en-US 时写 lang="en" 会让读屏以
        // 英文发音规则朗读中文（失真）；偏好只存档案，不改文档语言
      }
    }
    const failLoad = (error: unknown) => {
      if (!active) return
      setProfileError(backendErrorMessage(error))
      reportBackendError(error)
    }
    reloadRef.current = () => void load().catch(failLoad)
    void load().catch(failLoad)
    void onBackendEvent(event => {
      if (!active) return
      if (event.kind === 'security.session_started' || (event.kind === 'state.changed' && event.payload.namespace === 'preferences')) {
        if (profileOpenRef.current) {
          pendingReloadRef.current = true
          return
        }
        // 117 轮 C4：事件路径同样接 failLoad（与挂载/重试路径一致）
        void load().catch(failLoad)
      }
    }).then(unlisten => { if (active) stop = unlisten; else unlisten() }).catch(reportBackendError)
    return () => { active = false; stop?.() }
  }, [])
  useEffect(() => {
    if (!profileOpen && pendingReloadRef.current) {
      pendingReloadRef.current = false
      reloadRef.current()
    }
  }, [profileOpen])
  useEffect(() => {
    let active = true
    const load = () => engagementBackend.proactiveOverview().then(next => { if (active) setProactiveOverview(next) }).catch(reportBackendError)
    void load()
    let stop: (() => void) | undefined
    void onBackendEvent(event => {
      if (active && ['plan.', 'lecture.', 'practice.', 'state.changed'].some(prefix => event.kind.startsWith(prefix))) void load()
    }).then(unlisten => { if (active) stop = unlisten; else unlisten() }).catch(reportBackendError)
    return () => { active = false; stop?.() }
  }, [])
  const update = <K extends keyof Preferences>(key: K, value: Preferences[K]) => {
    // 32#13：以 updater 形态提交——渲染闭包整对象在排队写入期间会被后续
    // 切换整体覆盖（replaceCollection 已支持 updater，24#5 正为此设计）
    void setPreferences(current => ({ ...current, [key]: value })).catch(error => reportBackendError(error, 'write'))
  }
  const saveProfile = async (input: LearningProfile, close: boolean) => {
    if (busy) return
    setBusy(true)
    try {
      const saved = await engagementBackend.saveProfile(input)
      setProfile(saved)
      setDraft(saved)
      if (close) setProfileOpen(false)
      notify('个人学习档案与导师偏好已保存')
    } catch (error) { reportBackendError(error, 'write') } finally { setBusy(false) }
  }
  const restart = async () => {
    if (busy) return
    setBusy(true)
    try {
      const next = await engagementBackend.restartDiagnostic()
      setProfile(next)
      setDraft(next)
      setProfileOpen(true)
      notify('已记录新的诊断开始时间，现有学习记录未删除')
    } catch (error) { reportBackendError(error, 'write') } finally { setBusy(false) }
  }
  const editDraft = <K extends keyof LearningProfile>(key: K, value: LearningProfile[K]) => {
    if (draft) setDraft({ ...draft, [key]: value })
  }
  // 13#1：语义修正——“全天不通知”= 全天静默（enabled + 00:00/00:00 命中
  // 后端 start==end 分支），另有显式“关闭免打扰”；原实现把“全天不通知”
  // 提交成 quietEnabled:false，实际效果恰是“关闭免打扰”
  const quietValue = !profile?.quietEnabled
    ? 'disabled'
    : profile.quietStart === '00:00' && profile.quietEnd === '00:00'
      ? 'allday'
      : `${profile.quietStart}-${profile.quietEnd}`
  return <div className="page settings-page">
    <div className="page-heading"><div><h1>设置与偏好</h1><p>决定导师如何参与、数据如何保存，以及界面如何适应你。</p></div><Badge tone="green"><Check size={14} />界面偏好由原生后端保存</Badge></div>
    <div className="settings-layout"><nav className="settings-nav" aria-label="设置分类">{settingNav.map(({ label, icon: Icon, group, target }) => <button key={label} className={settingsGroup === group ? 'active' : ''} aria-pressed={settingsGroup === group} onClick={() => {
      setSettingsGroup(group)
      requestAnimationFrame(() => {
        const systemReduced = window.matchMedia('(prefers-reduced-motion: reduce)').matches
        document.getElementById(`setting-${target}`)?.scrollIntoView({ behavior: preferences.reducedMotion || systemReduced ? 'auto' : 'smooth', block: 'start' })
      })
    }}><Icon size={18} /><span>{label}</span><ChevronRight size={15} /></button>)}</nav><main className="settings-content" data-active-group={settingsGroup}>
      <section className="surface setting-section" id="setting-0" data-settings-group="0"><SectionHeader title="个人学习档案" description="这些信息用于生成适合你的方案和讲解。" />{!profile && profileError && <div className="form-error" role="alert"><span>学习档案读取失败：{profileError}</span><Button variant="secondary" size="sm" onClick={() => reloadRef.current()}>重试</Button></div>}{!profile && !profileError && <p className="form-help" role="status">正在读取学习档案…</p>}{profile && <><div className="profile-block"><span>{profile.name.slice(0, 1)}</span><div><h3>{profile.name}</h3><p>{profile.role} · {profile.goal || '尚未设置学习目标'}</p></div><Button variant="secondary" size="sm" disabled={busy} onClick={() => setProfileOpen(true)}>编辑档案</Button><Button variant="ghost" size="sm" disabled={busy} onClick={() => void restart()}>重新学习诊断</Button></div><div className="form-grid"><label>语言偏好<select value={profile.language} disabled={busy} onChange={event => void saveProfile({ ...profile, language: event.target.value }, false)}><option value="zh-CN">简体中文</option><option value="en-US">English</option></select><p className="form-help">界面文本暂仅提供中文；此偏好保存在学习档案中。</p></label><label>每周可投入<select value={profile.weeklyHours} disabled={busy} onChange={event => void saveProfile({ ...profile, weeklyHours: Number(event.target.value) }, false)}><option value={8}>8 小时</option><option value={15}>15 小时</option><option value={25}>25 小时</option>{/* 20#11：存量任意值回退显示 */}{![8, 15, 25].includes(profile.weeklyHours) && <option value={profile.weeklyHours}>{profile.weeklyHours} 小时</option>}</select></label></div><label>偏好学习方式<select value={profile.learningStyle} disabled={busy} onChange={event => void saveProfile({ ...profile, learningStyle: event.target.value }, false)}>{learningStyles.map(style => <option key={style}>{style}</option>)}</select></label><p className="form-help">{profile.diagnosticStartedAt ? `上次诊断开始于 ${new Date(profile.diagnosticStartedAt).toLocaleString()}` : '尚未开始学习诊断。'}</p></>}</section>
      <section className="surface setting-section" id="setting-1" data-settings-group="0"><SectionHeader title="导师行为" description="控制 AI 的主动程度，以及何时展示答案。" /><Toggle checked={preferences.proactive} onChange={value => update('proactive', value)} label="主动提供学习建议" description="根据掌握度和计划风险推荐下一步，不自动修改计划。" /><Toggle checked={preferences.hintsOnly} onChange={value => update('hintsOnly', value)} label="练习时优先只给提示" description="除非你明确请求，否则不直接展示完整答案。" /><Toggle checked={preferences.proactiveGeneration === true} onChange={value => update('proactiveGeneration', value)} label="后台提前准备学习内容" description="按下一步提前生成讲义与练习，消耗自己的模型额度；每日最多 6 个讲义单元和 10 道练习题。" />{proactiveOverview && <div className="setting-note"><Sparkles size={17} /><span>今日提前生成：{proactiveOverview.usedLectureUnits} / {proactiveOverview.lectureUnitLimit} 个讲义单元 · {proactiveOverview.usedPracticeQuestions} / {proactiveOverview.practiceQuestionLimit} 道练习题。{proactiveOverview.limitations.length ? proactiveOverview.limitations.join('；') : proactiveOverview.jobs.length ? `当前 ${proactiveOverview.jobs.length} 项任务` : '当前没有待处理任务'}</span></div>}{profile && <label>默认讲解方式<select value={profile.explanationStyle} disabled={busy} onChange={event => void saveProfile({ ...profile, explanationStyle: event.target.value }, false)}>{explanationStyles.map(style => <option key={style}>{style}</option>)}</select></label>}<div className="setting-note"><Brain size={17} />全局导师与 Agent 使用已配置档案发起真实模型请求；可用性取决于供应商、凭据与网络。</div></section>
      <section className="surface setting-section" id="setting-2" data-settings-group="0"><SectionHeader title="通知与专注" description="让提醒服务于节奏，而不是制造焦虑。" /><Toggle checked={preferences.notifications} onChange={value => update('notifications', value)} label="学习任务与复习提醒" description="仅提醒已计划任务和到期复习。" /><Toggle checked={preferences.weeklyReport} onChange={value => update('weeklyReport', value)} label="每周学习复盘" description="每周日在通知中心提醒你做一次学习复盘。" />{profile && <label>免打扰时段<select value={quietValue} disabled={busy} onChange={event => { const value = event.target.value; void saveProfile(value === 'disabled' ? { ...profile, quietEnabled: false, quietStart: '00:00', quietEnd: '00:00' } : value === 'allday' ? { ...profile, quietEnabled: true, quietStart: '00:00', quietEnd: '00:00' } : { ...profile, quietEnabled: true, quietStart: value.split('-')[0], quietEnd: value.split('-')[1] }, false) }}><option value="22:00-08:00">22:00–次日 08:00</option><option value="23:00-07:00">23:00–次日 07:00</option><option value="allday">全天不通知</option><option value="disabled">关闭免打扰</option>{/* 20#11：备份导入/旧数据带来的非预设时段回退显示，避免下拉空选被误改 */}{!['disabled', 'allday', '22:00-08:00', '23:00-07:00'].includes(quietValue) && <option value={quietValue}>自定义 {profile.quietStart}–{profile.quietEnd}</option>}</select></label>}</section>
      <section className="surface setting-section" id="setting-3" data-settings-group="0"><SectionHeader title="外观与无障碍" description="设置由原生后端保存，并在提交成功后生效。" /><div className="theme-options"><button className={preferences.theme === 'light' ? 'active' : ''} aria-pressed={preferences.theme === 'light'} onClick={() => update('theme', 'light')}><Sun size={19} /><span>明亮</span><small>纸张色工作区</small></button><button className={preferences.theme === 'dark' ? 'active' : ''} aria-pressed={preferences.theme === 'dark'} onClick={() => update('theme', 'dark')}><Moon size={19} /><span>深色</span><small>低光环境阅读</small></button></div><Toggle checked={preferences.largeText} onChange={value => update('largeText', value)} label="增大正文字号" description="提升阅读与笔记正文尺寸。" /><Toggle checked={preferences.highContrast} onChange={value => update('highContrast', value)} label="增强对比度" description="加深辅助文字和控件边界。" /><Toggle checked={preferences.reducedMotion} onChange={value => update('reducedMotion', value)} label="减少动态效果" description="关闭翻卡与界面过渡动画。" /><Toggle checked={preferences.gameUIEnabled === true} onChange={value => update('gameUIEnabled', value)} label="显示激励层入口" description="默认隐藏宠物、秘境、祈愿与图鉴入口；只改变界面，不删除存档，也不停止学习奖励入账。" /><div className="keyboard-help"><Keyboard size={18} /><div><strong>键盘快捷键</strong><p>⌘ / Ctrl + K 全局搜索 · Esc 关闭弹窗 · Enter 发送导师消息</p></div></div></section>
      <section className="surface setting-section" id="setting-4" data-settings-group="1"><SectionHeader title="模型与扩展" description="方舟智核与方舟工坊统一在设置中管理；切换入口不复制档案、任务或插件数据。" /><div className="segmented settings-model-tabs"><button className={modelTab === 'providers' ? 'active' : ''} aria-pressed={modelTab === 'providers'} onClick={() => setModelTab('providers')}>方舟智核</button><button className={modelTab === 'integrations' ? 'active' : ''} aria-pressed={modelTab === 'integrations'} onClick={() => setModelTab('integrations')}>方舟工坊</button></div><Suspense fallback={<p className="form-help" role="status">正在读取模型与扩展工作区…</p>}>{modelTab === 'providers' ? <ProviderHub notify={notify} embedded /> : <Integrations notify={notify} embedded />}</Suspense></section>
      <div data-settings-group="1"><Suspense fallback={<p className="form-help" role="status">正在读取题库…</p>}><BankPanel preferences={preferences} setPreferences={setPreferences} /></Suspense></div>
      <section className="surface setting-section" id="setting-6" data-settings-group="2"><SectionHeader title="隐私、备份与数据" description="管理本地数据位置，导出当前已接入的数据，预览追加导入及其覆盖面。" /><DataDirectoryPanel /><BackupPanel onImport={onImport} counts={counts} notify={notify} /><div className="data-actions"><Button variant="ghost" onClick={() => setResetOpen(true)}><Trash2 size={17} />清除本地学习数据</Button></div><div className="privacy-line"><ShieldCheck size={16} />本地状态由 Tauri 原生后端保存，不使用浏览器存储充当数据库。</div></section>
      <section className="surface setting-section" id="setting-7" data-settings-group="3"><SectionHeader title="成员与访问安全" description="多用户、个人访问令牌、资源配额与认证链管理。" /><SecurityPanel notify={notify} /></section>
    </main></div>
    <Modal open={resetOpen} onClose={() => setResetOpen(false)} title="清除本地学习数据？"><div className="confirm-dialog"><p>这会清空任务、笔记、资料、项目、草稿并恢复默认偏好。此操作无法撤销，建议先导出备份。</p><div><Button variant="secondary" disabled={resetting} onClick={() => setResetOpen(false)}>取消</Button><Button disabled={resetting} onClick={() => { setResetting(true); void onReset().then(() => setResetOpen(false)).catch((error: unknown) => reportBackendError(error, 'write')).finally(() => setResetting(false)) }}>{resetting ? '正在清除…' : '确认清除'}</Button></div></div></Modal>
    <Modal open={profileOpen && Boolean(draft)} onClose={() => setProfileOpen(false)} title="编辑个人学习档案">{draft && <div className="form-stack"><label>显示名称<input value={draft.name} onChange={event => editDraft('name', clampToBytes(event.target.value, 80))} /></label><label>学习者描述<input value={draft.role} onChange={event => editDraft('role', clampToBytes(event.target.value, 100))} placeholder="例如：自学者" /></label><label>学习目标<input value={draft.goal} onChange={event => editDraft('goal', clampToBytes(event.target.value, 200))} placeholder="例如：计算机考研" /></label><label>语言偏好<select value={draft.language} onChange={event => editDraft('language', event.target.value)}><option value="zh-CN">简体中文</option><option value="en-US">English</option></select><p className="form-help">界面文本暂仅提供中文；此偏好保存在学习档案中。</p></label><label>每周可投入<select value={draft.weeklyHours} onChange={event => editDraft('weeklyHours', Number(event.target.value))}><option value={8}>8 小时</option><option value={15}>15 小时</option><option value={25}>25 小时</option>{/* 48#4：存量任意值回退显示（主区块 20#11 同款）——否则 select 空显且保存必被 invalid_profile 拒 */}{![8, 15, 25].includes(draft.weeklyHours) && <option value={draft.weeklyHours}>{draft.weeklyHours} 小时</option>}</select></label><label>偏好学习方式<select value={draft.learningStyle} onChange={event => editDraft('learningStyle', event.target.value)}>{learningStyles.map(style => <option key={style}>{style}</option>)}</select></label><div className="modal-callout"><Brain size={17} />重新诊断只记录新的开始时间，不会删除已有计划、笔记、练习或复习记录。</div><Button disabled={busy || !draft.name.trim()} onClick={() => void saveProfile(draft, true)}>{busy ? '正在保存…' : '保存学习档案'}</Button></div>}</Modal>
  </div>
}
