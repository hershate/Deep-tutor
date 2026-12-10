import { useCallback, useEffect, useRef, useState } from 'react'
import { ArrowUp, BookOpen, Check, ChevronRight, CircleAlert, FileText, History, Search, ShieldCheck, Trash2 } from './icons'
import type { Resource } from '../data'
import { Badge, Button, ConfirmDialog, EmptyState, Modal } from './UI'
import { clampToBytes } from '../limits'
import { statusName, materialStateLabel, materialFullyParsed } from '../status'
import { backend, backendErrorMessage, onBackendEvent, reportBackendError, type MaterialDetail, isCancelRace, deltaThrottle } from '../backend/client'
import { knowledgeBackend, type KnowledgeCitation, type KnowledgeHit, type KnowledgeSession } from '../backend/knowledge'

// 150#4：引用范围由 Library 页持有并传入——本组件随「Wiki 问答」页签
// 条件渲染，组件内 state 会随卸载丢失并静默重置为最老两份已解析资料
export default function WikiPanel({ resources, notify, selected, onSelectedChange, aiEnabled = true, onAsk }: { resources: Resource[]; notify: (message: string) => void; selected: number[]; onSelectedChange: (next: number[]) => void; aiEnabled?: boolean; onAsk?: (question: string, materialIds: number[]) => void }) {
  const [question, setQuestion] = useState('')
  const [sessions, setSessions] = useState<KnowledgeSession[]>([])
  const [current, setCurrent] = useState<KnowledgeSession | null>(null)
  const [output, setOutput] = useState('')
  const [busy, setBusy] = useState(false)
  const [query, setQuery] = useState('')
  const [hits, setHits] = useState<KnowledgeHit[]>([])
  const [searching, setSearching] = useState(false)
  // 62#2：记录产出当前命中的检索词——输入改词后旧结果仍挂在新词下方，
  // 视觉上是新词的结果；标注实际检索词区分三态
  const [searched, setSearched] = useState('')
  const [reading, setReading] = useState<{ citation: KnowledgeCitation | null; detail: MaterialDetail } | null>(null)
  const [noteHit, setNoteHit] = useState<KnowledgeHit | null>(null)
  const currentId = useRef<number | null>(null)
  // 115#6：读取失败态——原先 sessions 恒 []，侧栏把「读取失败」陈述成
  // 「尚无问答历史」的假空态；失败给横幅+重试，事件刷新恢复后自动清除
  const [historyError, setHistoryError] = useState('')
  // 144#4：补序号守卫（51#2 家族）——原先成功与失败分支均无守卫，旧请求
  // 失败晚到会覆盖新请求成功后的清错；清错/报错内聚进 refresh 统一带守卫，
  // get 段沿用 32#23 的 id 复查
  const refreshSeq = useRef(0)
  const refresh = useCallback(async () => {
    const ticket = ++refreshSeq.current
    try {
      const items = await knowledgeBackend.list()
      if (ticket !== refreshSeq.current) return
      setSessions(items)
      setHistoryError('')
      // 32#23：get 在途期间用户可能已切到其他会话——按请求时的 id 复查再 set
      if (currentId.current) {
        const requested = currentId.current
        const next = await knowledgeBackend.get(requested)
        if (ticket === refreshSeq.current && currentId.current === requested) setCurrent(next)
      }
    } catch (error) {
      if (ticket === refreshSeq.current) { setHistoryError(backendErrorMessage(error)); reportBackendError(error) }
    }
  }, [])
  useEffect(() => {
    void refresh()
    let unlisten: (() => void) | undefined
    // 32#5：晚解析守卫——卸载早于 listen() resolve 时立即注销
    let disposed = false
    onBackendEvent(event => {
      if (event.kind.startsWith('knowledge.')) void refresh()
    }).then(stop => { if (disposed) stop(); else unlisten = stop }).catch(reportBackendError)
    return () => { disposed = true; unlisten?.() }
  }, [refresh])
  useEffect(() => {
    const requestId = current?.requestId
    if (!requestId || !current || !['running', 'cancelling'].includes(current.status)) { setOutput(''); return }
    let active = true
    // P-068 复核：读命令异步化后两次拉取可能乱序返回——序号守卫只放行最后
    // 一次，旧输出不得回写（Wiki 生成直播文本回退）
    let liveChatSeq = 0
    const update = () => {
      const ticket = ++liveChatSeq
      void backend.getProviderChat(requestId).then(request => { if (active && ticket === liveChatSeq) setOutput(request.output) }).catch(error => {
        if (typeof error !== 'object' || error === null || !('code' in error) || error.code !== 'not_found') reportBackendError(error)
      })
    }
    update()
    let unlisten: (() => void) | undefined
    // 32#5：晚解析守卫——卸载早于 listen() resolve 时立即注销
    let disposed = false
    // failover 后 delta 携带 {requestId}-fN 上游 id：记录 route_attempt 映射再对齐逻辑 id
    const upstreams = new Map<string, string>()
    // 每条 delta 不再各拉一次全量输出：150ms 窗口内合并为一次
    const throttledUpdate = deltaThrottle()
    onBackendEvent(event => {
      if (event.kind === 'provider.route_attempt' && typeof event.payload.requestId === 'string' && typeof event.payload.upstreamRequestId === 'string' && event.payload.requestId === requestId) upstreams.set(event.payload.upstreamRequestId, requestId)
      if (event.kind === 'provider.chat_delta' && typeof event.payload.requestId === 'string' && (event.payload.requestId === requestId || upstreams.get(event.payload.requestId) === requestId)) throttledUpdate(update)
    }).then(stop => { if (disposed) stop(); else unlisten = stop }).catch(reportBackendError)
    // 117 轮 C5：cancel 移入 cleanup——113#1 修复的 Projects 同款死代码
    // 模式（原先排在 return 之后永不出执行），切会话/离页签时 150ms 窗口
    // 内武装的定时器不再泄漏尾部 IPC
    return () => { active = false; disposed = true; unlisten?.(); throttledUpdate.cancel() }
  }, [current?.requestId, current?.status])

  const choose = (session: KnowledgeSession) => {
    currentId.current = session.id
    setCurrent(session)
  }
  const ask = async () => {
    if (!aiEnabled || busy || !question.trim() || !selected.length) return
    if (onAsk) {
      onAsk(question.trim(), selected)
      setQuestion('')
      notify('问题与所选资料范围已转入方舟老师问学对话')
      return
    }
    setBusy(true)
    try {
      choose(await knowledgeBackend.ask(question.trim(), selected))
      setQuestion('')
      await refresh()
      notify('问答任务已保存，等待真实模型输出')
    } catch (error) { reportBackendError(error) } finally { setBusy(false) }
  }
  const cancel = async () => {
    if (!current || busy) return
    setBusy(true)
    try { choose(await knowledgeBackend.cancel(current.id)); notify('已请求取消，原始问题与资料范围已保留') }
    catch (error) { if (!isCancelRace(error)) reportBackendError(error) } finally { setBusy(false) }
  }
  const resume = async () => {
    if (!current || busy) return
    setBusy(true)
    try { choose(await knowledgeBackend.resume(current.id)); notify('已从保存的问答状态恢复') }
    // 29#2：answer_active 为"已在恢复"的窄窗口竞态码
    catch (error) { if (!isCancelRace(error)) reportBackendError(error) } finally { setBusy(false) }
  }
  const remove = async (id: number) => {
    // 32#10：busy 守卫——refresh 完成前二次命中会弹 not_found 伪错误
    if (busy) return
    setBusy(true)
    try {
      await knowledgeBackend.remove(id)
      if (currentId.current === id) { currentId.current = null; setCurrent(null) }
      await refresh()
      notify('这条真实问答历史已删除')
    } catch (error) { reportBackendError(error, 'write') } finally { setBusy(false) }
  }
  // 20#5：清空问答历史不可恢复——补确认
  const [clearOpen, setClearOpen] = useState(false)
  // 43#6：单条删除同为不可恢复操作（历史侧栏 13px 小图标紧邻会话切换按钮，
  // 误触即丢整条问答）——与清空历史同护栏
  const [removeTarget, setRemoveTarget] = useState<KnowledgeSession | null>(null)
  const clear = async () => {
    try {
      await knowledgeBackend.clearHistory()
      currentId.current = null; setCurrent(null); setSessions([])
      notify('Wiki 历史已由原生后端清空')
    } catch (error) { reportBackendError(error, 'write') }
  }
  const search = async () => {
    if (searching || !query.trim()) return
    setSearching(true)
    try { setHits(await knowledgeBackend.search(query)); setSearched(query) }
    catch (error) { reportBackendError(error) } finally { setSearching(false) }
  }
  const openCitation = async (citation: KnowledgeCitation) => {
    try {
      const detail = await backend.getMaterial(citation.materialId)
      if (!detail.text?.includes(citation.quote)) throw new Error('引用已无法在当前解析文本中定位')
      setReading({ citation, detail })
    } catch (error) { reportBackendError(error) }
  }
  const openHit = async (hit: KnowledgeHit) => {
    if (hit.kind === 'note') { setNoteHit(hit); return }
    if (hit.citation) { await openCitation(hit.citation); return }
    if (hit.materialId) {
      try { setReading({ citation: null, detail: await backend.getMaterial(hit.materialId) }) }
      catch (error) { reportBackendError(error) }
    }
  }

  return <div className="wiki-layout"><aside className="wiki-docs"><div className="wiki-docs-head"><div><BookOpen size={18} /><strong>引用范围</strong></div><Badge tone="neutral">{selected.length} 份</Badge></div><p>仅使用选中的已解析资料（最多 8 份；解析中、已取消的资料不可选）；每次问答会保存实际范围。</p>{/* 115#13：空资料库给指引而非零条目死端——资料导入就在同页「资料库」页签 */}{!resources.length && <p className="form-help">资料库还没有资料——先在本页上方的「资料库」页签导入并等待解析完成，再回来提问。</p>}{resources.map(resource => <label key={resource.id} className={selected.includes(resource.id) ? 'selected' : ''}><input type="checkbox" disabled={!selected.includes(resource.id) && (!materialFullyParsed(resource.status, resource.progress) || selected.length >= 8)} checked={selected.includes(resource.id)} onChange={() => onSelectedChange(selected.includes(resource.id) ? selected.filter(id => id !== resource.id) : [...selected, resource.id])} /><FileText size={17} /><div><strong>{resource.title}</strong><span>{resource.type} · {materialStateLabel(resource.status, resource.progress)}</span></div></label>)}<div className="wiki-policy"><ShieldCheck size={16} />模型引用必须能逐字定位到所选资料，否则不会保存为有效回答。</div></aside><main className="wiki-qa">
    <form className="wiki-search" onSubmit={event => { event.preventDefault(); void search() }}><Search size={17} /><input value={query} onChange={event => setQuery(clampToBytes(event.target.value, 200))} placeholder="检索真实笔记标题、正文与资料解析文本" aria-label="检索知识库" /><Button size="sm" disabled={searching || !query.trim()}>检索</Button></form>
    {searching && <div className="knowledge-search-results" role="status"><p className="form-help">正在检索「{query.trim()}」…</p></div>}
    {!searching && searched && <div className="knowledge-search-results"><p className="form-help">{searched === query ? `「${searched}」的检索结果` : `以下是「${searched}」的检索结果；输入词已修改，重新点检索可更新`}</p>{hits.length ? hits.map(hit => <button key={`${hit.kind}-${hit.id}`} onClick={() => void openHit(hit)}><Badge tone="neutral">{hit.kind === 'material' ? '资料' : '笔记'}</Badge><div><strong>{hit.title}</strong><p>{hit.excerpt || '标题匹配，尚未产生解析正文。'}</p><small>实际匹配 {hit.score} 次{hit.citation ? ` · 第 ${hit.citation.line} 行` : ''}</small></div><ChevronRight size={16} /></button>) : <p className="form-help">没有匹配的笔记或资料解析文本，可更换关键词再试。</p>}</div>}
    <div className="wiki-answer-area">{current ? <article className="wiki-answer"><Badge tone={current.sufficient === false ? 'amber' : 'green'}>{current.status === 'done' ? current.sufficient === false ? '资料不足' : '库内引用回答' : '真实问答任务'}</Badge><h2>{current.question}</h2>
      {['running', 'cancelling'].includes(current.status) && <><pre className="streaming-output">{output || '问题与资料范围已保存，等待真实模型输出…'}</pre><Button variant="secondary" onClick={() => void cancel()} disabled={busy || current.status === 'cancelling'}>取消问答</Button></>}
      {['failed', 'cancelled', 'interrupted'].includes(current.status) && <div className="answer-feedback is-wrong"><CircleAlert size={20} /><p>{current.error ? backendErrorMessage(current.error) : '问答尚未完成'}</p><Button onClick={() => void resume()} disabled={busy || !aiEnabled}>恢复问答</Button></div>}
      {current.status === 'done' && <><p style={{ whiteSpace: 'pre-wrap' }}>{current.answer}</p>{current.warning && <p className="setting-note">{current.warning}</p>}<div className="wiki-citations">{current.citations.map((citation, index) => <button key={`${citation.materialId}-${citation.charStart}`} onClick={() => void openCitation(citation)}><span>[{index + 1}]</span><div><strong>{citation.title}</strong><small>第 {citation.line} 行 · 字符 {citation.charStart}–{citation.charEnd}</small><p>{citation.quote}</p></div><ChevronRight size={15} /></button>)}</div><div className="wiki-answer-note"><Check size={15} />{current.citations.length ? `${current.citations.length} 条引用均已定位到实际解析文本` : '本次回答没有可定位引用，请核对资料是否足够。'}</div></>}
      <div className="row-actions"><span>实际范围：{current.sources.map(source => source.title).join('、')}</span><Button variant="ghost" size="sm" onClick={() => setRemoveTarget(current)} disabled={['running', 'cancelling'].includes(current.status)}><Trash2 size={14} />删除此条</Button></div>
    </article> : <EmptyState title="向你的真实知识库提问" description="选择已解析资料，再输入问题。回答、引用位置与历史都由原生后端保存。" />}</div>
    <form className="wiki-composer" onSubmit={event => { event.preventDefault(); void ask() }}><textarea rows={3} disabled={!aiEnabled} value={question} onChange={event => setQuestion(clampToBytes(event.target.value, 8000))} placeholder="选择资料后提问；新的问题会进入方舟老师问学对话" aria-label="向知识库提问" /><div><span>{selected.length ? `基于 ${selected.length} 份实际资料作答` : '请至少选择一份资料'}</span><Button type="submit" disabled={!aiEnabled || busy || !question.trim() || !selected.length}><ArrowUp size={17} />提问</Button></div></form>
  </main><aside className="wiki-history"><div><History size={17} /><strong>真实问答历史</strong></div>{sessions.map(item => <div key={item.id}><button onClick={() => choose(item)}><strong>{item.question}</strong><span>{item.citations.length} 条引用 · 第 {item.attempt} 次尝试 · {statusName(item.status)}</span></button><button aria-label={`删除问答 ${item.question}`} onClick={() => setRemoveTarget(item)} disabled={['running', 'cancelling'].includes(item.status)}><Trash2 size={13} /></button></div>)}{historyError && !sessions.length && <div className="form-error" role="alert"><span>问答历史读取失败：{historyError}</span><Button variant="ghost" size="sm" onClick={() => { void refresh() }}>重新读取</Button></div>}{/* 117 轮 C6：已有历史时读取失败也给精简提示（对齐 Integrations staleBanner），不再静默停留旧数据 */}{historyError && sessions.length > 0 && <p className="form-error" role="status">问答历史刷新失败，当前显示的是上次读取的结果；<button className="text-action" onClick={() => { void refresh() }}>重新读取</button></p>}{!sessions.length && !historyError && <p className="form-help">尚无问答历史；提问后会保存在本地。</p>}{sessions.length > 0 && <Button variant="ghost" size="sm" onClick={() => setClearOpen(true)}><Trash2 size={15} />清空历史</Button>}<ConfirmDialog open={clearOpen} onClose={() => setClearOpen(false)} onConfirm={() => { setClearOpen(false); void clear() }} title="清空问答历史？" description="将删除全部 Wiki 问答会话与引用记录；此操作不可恢复。" confirmLabel="确认清空" /><ConfirmDialog open={removeTarget !== null} onClose={() => setRemoveTarget(null)} onConfirm={() => { const target = removeTarget; setRemoveTarget(null); if (target) void remove(target.id) }} title="删除这条问答？" description={`「${removeTarget?.question ?? ''}」的回答与引用定位记录将一并删除；此操作不可恢复。`} confirmLabel="确认删除" busy={busy} /></aside>

    <Modal open={reading !== null} onClose={() => setReading(null)} title={reading?.detail.title ?? '资料原文'} wide>{reading && <div><p className="form-help">{reading.citation ? `第 ${reading.citation.line} 行 · 字符 ${reading.citation.charStart}–${reading.citation.charEnd}` : '实际解析文本'} · SHA-256 {reading.detail.sha256}</p><pre className="citation-source-text">{reading.citation ? reading.detail.text?.split(reading.citation.quote).map((part, index, parts) => <span key={index}>{part}{index < parts.length - 1 && <mark>{reading.citation!.quote}</mark>}</span>) : reading.detail.text ?? '尚未产生解析文本。'}</pre></div>}</Modal>
    <Modal open={noteHit !== null} onClose={() => setNoteHit(null)} title={noteHit?.title ?? '笔记检索结果'}><p>{noteHit?.excerpt}</p><p className="form-help">来自笔记 #{noteHit?.noteId} · 实际匹配 {noteHit?.score} 次</p></Modal>
  </div>
}
