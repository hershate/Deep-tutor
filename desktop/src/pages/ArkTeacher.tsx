import { lazy, Suspense, useCallback, useEffect, useRef, useState } from 'react'
import { Blocks, Brain, ChevronRight, LoaderCircle, Plus, RefreshCw, ShieldCheck, Sparkles } from '../components/icons'
import { Badge, Button, Modal } from '../components/UI'
import { clampToBytes } from '../limits'
import { localId } from '../ids'
import type { TeacherRequest } from './AgentCenter'
import { backendErrorMessage, onBackendEvent, reportBackendError } from '../backend/client'
import type { PageId, Note, Resource } from '../data'
import type { WriteReceipt } from '../backend/client'
import type { ProviderGate } from '../backend/useProviderGate'
import { pluginBackend, type PluginOverview } from '../backend/plugins'

const AgentCenter = lazy(() => import('./AgentCenter'))
const Library = lazy(() => import('./Library'))
const ProviderHub = lazy(() => import('./ProviderHub'))
const Integrations = lazy(() => import('./Integrations'))

type Props = {
  page: PageId
  gate: ProviderGate
  onNavigate: (page: PageId) => void
  notify: (message: string) => void
  notes: Note[]
  setNotes: (notes: Note[] | ((current: Note[]) => Note[])) => Promise<WriteReceipt>
  resources: Resource[]
  onImportNotes: (path: string) => Promise<number>
  onboarding: boolean
  onProactiveGenerationChange: (enabled: boolean) => Promise<unknown>
}

export default function ArkTeacher({ page, gate, onNavigate, notify, notes, setNotes, resources, onImportNotes, onboarding, onProactiveGenerationChange }: Props) {
  const [plugins, setPlugins] = useState<PluginOverview | null>(null)
  const [pluginError, setPluginError] = useState('')
  const [pluginBusy, setPluginBusy] = useState('')
  const [conversationDraft, setConversationDraft] = useState('')
  const [teacherRequest, setTeacherRequest] = useState<TeacherRequest | null>(null)
  const requestNonce = useRef(0)
  const [noteDraft, setNoteDraft] = useState<{ title: string; tag: string; content: string } | null>(null)
  const [noteBusy, setNoteBusy] = useState(false)
  const [noteError, setNoteError] = useState('')
  const requestTeacher = useCallback((content: string) => {
    requestNonce.current += 1
    setTeacherRequest({ nonce: requestNonce.current, content })
    onNavigate('agent')
  }, [onNavigate])
  const consumeTeacherRequest = useCallback(() => setTeacherRequest(null), [])
  const saveTeacherNote = useCallback((content: string) => {
    setNoteError('')
    setNoteDraft({ title: '方舟老师共学笔记', tag: '方舟老师', content })
  }, [])
  const refreshPlugins = useCallback(async () => {
    try {
      setPlugins(await pluginBackend.overview())
      setPluginError('')
    } catch (cause) { setPluginError(backendErrorMessage(cause)) }
  }, [])

  useEffect(() => {
    void refreshPlugins()
    let active = true
    let stop: (() => void) | undefined
    void onBackendEvent(event => {
      if (active && (event.kind.startsWith('plugin.') || event.kind === 'security.session_started')) void refreshPlugins()
    }).then(unlisten => { if (active) stop = unlisten; else unlisten() }).catch(reportBackendError)
    return () => { active = false; stop?.() }
  }, [refreshPlugins])

  const togglePlugin = (id: string, enabled: boolean) => {
    if (pluginBusy) return
    setPluginBusy(id)
    void pluginBackend.setEnabled(id, enabled)
      .then(() => refreshPlugins())
      .then(() => notify(enabled ? '机能已启用，订阅任务开始生效' : '机能已停用，历史任务仍保留'))
      .catch(cause => setPluginError(backendErrorMessage(cause)))
      .finally(() => setPluginBusy(''))
  }

  const saveNote = async () => {
    if (!noteDraft || noteBusy || !noteDraft.title.trim() || !noteDraft.content.trim()) return
    setNoteBusy(true)
    setNoteError('')
    try {
      const title = noteDraft.title.trim()
      const content = noteDraft.content.trim()
      const tag = noteDraft.tag.trim() || '方舟老师'
      await setNotes(current => [{ id: localId(), title, content, excerpt: content.slice(0, 90), tag, updated: new Date().toISOString() }, ...current])
      setNoteDraft(null)
      notify('回答已由用户确认并保存为共学笔记')
    } catch (cause) {
      setNoteError(backendErrorMessage(cause))
    } finally { setNoteBusy(false) }
  }

  const activeProfile = gate.profiles.find(profile => profile.id === gate.activeId && profile.enabled)
    ?? gate.profiles.find(profile => profile.enabled)
    ?? null
  const aiReady = gate.ready && !gate.loading

  const content = page === 'providers'
    ? <ProviderHub notify={notify} embedded />
    : page === 'integrations'
      ? <Integrations notify={notify} embedded />
      : page === 'library' || page === 'wiki'
        ? <Library notes={notes} setNotes={setNotes} resources={resources} onImportNotes={onImportNotes} notify={notify} initialTab={page === 'wiki' ? 'Wiki 问答' : '笔记'} aiEnabled={aiReady} onAskTeacher={requestTeacher} />
        : <AgentCenter notify={notify} onNavigate={onNavigate} aiEnabled={aiReady} draft={conversationDraft} onDraftChange={setConversationDraft} request={teacherRequest} onRequestConsumed={consumeTeacherRequest} onSaveNote={saveTeacherNote} onboarding={onboarding} onProactiveGenerationChange={onProactiveGenerationChange} />

  return <div className="teacher-page">
    <header className="teacher-header">
      <div className="teacher-identity"><span className="teacher-mark"><Brain size={22} /></span><div><h1>方舟老师</h1><p>方舟上的人工智能老师，引导学习成长与伙伴共育。</p></div></div>
      <div className="teacher-header-actions"><Badge tone={aiReady ? 'green' : 'amber'}>{aiReady ? '智核已就绪' : '需要先配置智核'}</Badge><Button size="sm" onClick={() => onNavigate('generator')}><Plus size={16} />生成共育航线</Button></div>
    </header>
    <nav className="teacher-tabs" aria-label="方舟老师内部栏目">
      {[['agent', '问学对话'], ['library', '共学笔记'], ['wiki', '资料与 Wiki']].map(([target, label]) => <button key={target} className={page === target ? 'active' : ''} aria-current={page === target ? 'page' : undefined} onClick={() => onNavigate(target as PageId)}>{label}</button>)}
      <button className={page === 'providers' ? 'active' : ''} aria-current={page === 'providers' ? 'page' : undefined} onClick={() => onNavigate('providers')}>方舟智核</button>
      <button className={page === 'integrations' ? 'active' : ''} aria-current={page === 'integrations' ? 'page' : undefined} onClick={() => onNavigate('integrations')}>方舟工坊</button>
    </nav>
    {!aiReady && (page === 'agent' || page === 'wiki') && <div className="setting-note teacher-gate-note"><ShieldCheck size={17} /><span>{gate.loading ? '正在读取真实智核状态…' : '当前可查看历史与本地内容；配置并启用智核后，才能发起新的 AI 提问或生成共育航线。'}</span><Button variant="secondary" size="sm" onClick={() => onNavigate('providers')}>前往方舟智核</Button></div>}
    {gate.error && <div className="form-error" role="alert">{gate.error}<Button variant="ghost" size="sm" onClick={() => void gate.refresh()}>重新读取</Button></div>}
    <div className="teacher-layout">
      <div className="teacher-main"><Suspense fallback={<div className="page-loading" role="status"><LoaderCircle size={22} className="spin" />正在打开方舟老师工作台…</div>}>{content}</Suspense></div>
      <aside className="teacher-utilities" aria-label="智核与机能快捷栏目">
        <section className="teacher-utility">
          <div className="teacher-utility-title"><Sparkles size={18} /><h2>智核调度</h2><Badge tone={aiReady ? 'green' : 'neutral'}>{gate.profiles.filter(profile => profile.enabled).length} 个启用</Badge></div>
          {activeProfile ? <div className="teacher-utility-body">
            <label>当前智核<select value={activeProfile.id} disabled={gate.busy !== ''} onChange={event => { void gate.switchProvider(event.target.value).then(ok => notify(ok ? '后续直连请求将使用新智核' : '智核切换失败，请查看真实原因')) }}>{gate.profiles.filter(profile => profile.enabled).map(profile => <option key={profile.id} value={profile.id}>{profile.name}</option>)}</select></label>
            <label>默认模型<select value={activeProfile.defaultModel} disabled={gate.busy !== ''} onChange={event => { void gate.switchModel(activeProfile, event.target.value).then(ok => notify(ok ? '默认模型已保存，后续请求使用新模型' : '模型切换失败，请查看真实原因')) }}>{activeProfile.models.map(model => <option key={model} value={model}>{model}</option>)}</select></label>
            <small>{activeProfile.protocol} · {activeProfile.health === 'healthy' ? '检测正常' : activeProfile.health === 'error' ? '检测异常' : '尚未确认连通性'}</small>
          </div> : <p className="form-help">尚未启用智核。完成接入后即可提问和生成航线。</p>}
          <div className="teacher-utility-links"><Button variant="ghost" size="sm" onClick={() => onNavigate('providers')}>管理方舟智核<ChevronRight size={14} /></Button><Button variant="ghost" size="sm" onClick={() => onNavigate('providers')}>智核档案与消耗<ChevronRight size={14} /></Button></div>
        </section>
        <section className="teacher-utility">
          <div className="teacher-utility-title"><Blocks size={18} /><h2>机能扩展</h2><Badge tone="neutral">{plugins?.enabledCount ?? 0} 个启用</Badge></div>
          {pluginError && <div className="form-error" role="alert">{pluginError}<Button variant="ghost" size="sm" onClick={() => void refreshPlugins()}>重试</Button></div>}
          <div className="teacher-plugin-list">{plugins?.plugins.map(plugin => <div key={plugin.id}><div><strong>{plugin.name}</strong><small>{plugin.subscriptions.length} 项订阅 · {plugin.eventCount} 条真实任务</small></div><Button variant={plugin.enabled ? 'secondary' : 'ghost'} size="sm" disabled={pluginBusy !== ''} onClick={() => togglePlugin(plugin.id, !plugin.enabled)}>{plugin.enabled ? '停用' : '启用'}</Button></div>)}{plugins && !plugins.plugins.length && <p className="form-help">尚未装配机能，可前往方舟工坊审查并安装 JSON 清单。</p>}{!plugins && !pluginError && <p className="form-help">正在读取真实机能状态…</p>}</div>
          <div className="teacher-utility-links"><Button variant="ghost" size="sm" onClick={() => onNavigate('integrations')}>进入方舟工坊<ChevronRight size={14} /></Button><Button variant="ghost" size="sm" disabled={!plugins} onClick={() => void refreshPlugins()}><RefreshCw size={14} />刷新任务状态</Button></div>
        </section>
      </aside>
    </div>
    <Modal open={noteDraft !== null} onClose={() => { if (!noteBusy) setNoteDraft(null) }} title="保存为共学笔记" wide>
      {noteDraft && <div className="form-stack">
        <p className="form-help">回答先进入预览，不会自动覆盖已有笔记。确认标题、标签与正文后才写入本地知识库。</p>
        <label>笔记标题<input value={noteDraft.title} disabled={noteBusy} onChange={event => setNoteDraft(current => current ? { ...current, title: clampToBytes(event.target.value, 500) } : current)} /></label>
        <label>笔记标签<input value={noteDraft.tag} disabled={noteBusy} onChange={event => setNoteDraft(current => current ? { ...current, tag: clampToBytes(event.target.value, 100) } : current)} /></label>
        <label>Markdown 正文<textarea rows={14} value={noteDraft.content} disabled={noteBusy} onChange={event => setNoteDraft(current => current ? { ...current, content: clampToBytes(event.target.value, 1000000) } : current)} /></label>
        {noteError && <div className="form-error" role="alert">{noteError}</div>}
        <div className="editor-actions"><Button variant="secondary" disabled={noteBusy} onClick={() => setNoteDraft(null)}>取消</Button><Button onClick={() => void saveNote()} disabled={noteBusy || !noteDraft.title.trim() || !noteDraft.content.trim()}>{noteBusy ? '正在保存…' : '确认保存新笔记'}</Button></div>
      </div>}
    </Modal>
  </div>
}
