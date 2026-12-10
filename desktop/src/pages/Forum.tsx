import { useCallback, useEffect, useRef, useState } from 'react'
import { ArrowRight, Check, Heart, LoaderCircle, MessageCircle, Plus, Search, Send, ShieldCheck } from '../components/icons'
import type { PageId, Project } from '../data'
import { Badge, Button, EmptyState, Modal, SectionHeader } from '../components/UI'
import { backend, backendErrorMessage, onBackendEvent, reportBackendError } from '../backend/client'
import { communityBackend, type CommunityOverview, type PostKind } from '../backend/community'
import { clampToBytes } from '../limits'

const kindNames: Record<PostKind, string> = { discussion: '学习问答', peer_review: '作品互评', resource: '资源灯塔', dungeon: '秘境见闻' }
const tabs: { id: PostKind; label: string }[] = [
  { id: 'discussion', label: '学习问答' },
  { id: 'peer_review', label: '作品互评' },
  { id: 'resource', label: '资源灯塔' },
  { id: 'dungeon', label: '秘境见闻' },
]

export default function Forum({ notify, onNavigate }: { notify: (message: string) => void; onNavigate: (page: PageId) => void }) {
  const [data, setData] = useState<CommunityOverview | null>(null)
  const [projects, setProjects] = useState<Project[]>([])
  const [tab, setTab] = useState<PostKind>('discussion')
  const [query, setQuery] = useState('')
  const [debouncedQuery, setDebouncedQuery] = useState('')
  const [loadError, setLoadError] = useState('')
  const [expanded, setExpanded] = useState<number | null>(null)
  const [replyDrafts, setReplyDrafts] = useState<Record<number, string>>({})
  const [postOpen, setPostOpen] = useState(false)
  const [postTitle, setPostTitle] = useState('')
  const [postBody, setPostBody] = useState('')
  const [postKind, setPostKind] = useState<PostKind>('discussion')
  const [projectId, setProjectId] = useState<number | null>(null)
  const [busy, setBusy] = useState(false)
  const [rulesOpen, setRulesOpen] = useState(false)
  const sequence = useRef(0)
  const refreshRef = useRef<() => void>(() => {})

  useEffect(() => {
    const timer = window.setTimeout(() => setDebouncedQuery(query), 250)
    return () => window.clearTimeout(timer)
  }, [query])

  const refresh = useCallback(async () => {
    const ticket = ++sequence.current
    try {
      const [next, projectCollection] = await Promise.all([
        communityBackend.overview(tab, debouncedQuery),
        backend.getCollection<Project[]>('projects'),
      ])
      if (ticket !== sequence.current) return
      setData(next)
      setProjects(projectCollection.value)
      setLoadError('')
    } catch (cause) {
      if (ticket === sequence.current) setLoadError(backendErrorMessage(cause))
    }
  }, [tab, debouncedQuery])
  useEffect(() => { refreshRef.current = () => void refresh().catch(reportBackendError) }, [refresh])
  useEffect(() => { void refresh().catch(reportBackendError) }, [refresh])
  useEffect(() => {
    let active = true
    let stop: (() => void) | undefined
    void onBackendEvent(event => {
      if (active && event.kind.startsWith('community.')) refreshRef.current()
    }).then(unlisten => { if (active) stop = unlisten; else unlisten() }).catch(reportBackendError)
    return () => { active = false; stop?.() }
  }, [])

  const createPost = async () => {
    if (busy || !postTitle.trim() || !postBody.trim()) return
    setBusy(true)
    try {
      await communityBackend.createPost({ title: postTitle, body: postBody, kind: postKind, projectId })
      setPostTitle(''); setPostBody(''); setProjectId(null); setPostOpen(false)
      setTab(postKind)
      await refresh()
      notify('内容已保存到本机知海论坛')
    } catch (cause) { reportBackendError(cause, 'write') } finally { setBusy(false) }
  }
  const reaction = async (id: number, kind: 'like' | 'bookmark') => {
    if (busy) return
    setBusy(true)
    try { await communityBackend.reaction(id, kind); await refresh() }
    catch (cause) { reportBackendError(cause, 'write') } finally { setBusy(false) }
  }
  const addReply = async (postId: number) => {
    const draft = replyDrafts[postId] ?? ''
    if (!draft.trim() || busy) return
    setBusy(true)
    try {
      await communityBackend.reply(postId, draft)
      setReplyDrafts(current => ({ ...current, [postId]: '' }))
      await refresh()
      notify('回复已保存，可继续讨论或标记采纳')
    } catch (cause) { reportBackendError(cause, 'write') } finally { setBusy(false) }
  }
  const accept = async (id: number, accepted: boolean) => {
    if (busy) return
    setBusy(true)
    try { await communityBackend.acceptReply(id, accepted); await refresh() }
    catch (cause) { reportBackendError(cause, 'write') } finally { setBusy(false) }
  }

  return <div className="page community-page forum-page">
    <div className="page-heading"><div><h1>知海论坛</h1><p>沉淀可检索的学习问答、作品互评、资源与秘境见闻；当前内容保存在本机，不虚构公共在线用户。</p></div><Button onClick={() => { setPostKind(tab); setPostOpen(true) }}><Plus size={18} />发布新内容</Button></div>
    {data && loadError && <div className="form-error" role="alert"><span>论坛刷新失败，当前显示上次读取结果：{loadError}</span><Button variant="secondary" size="sm" onClick={() => void refresh()}>重试</Button></div>}
    <div className="community-layout"><main>
      <div className="community-toolbar"><div className="library-tabs">{tabs.map(item => <button key={item.id} className={tab === item.id ? 'active' : ''} aria-pressed={tab === item.id} onClick={() => setTab(item.id)}>{item.label}</button>)}</div><div className="search-field"><Search size={16} /><input value={query} onChange={event => setQuery(clampToBytes(event.target.value, 200))} aria-label="搜索知海论坛" placeholder="搜索本栏目的真实内容…" /></div></div>
      <div className="post-list">
        {data && data.posts.length > 100 && <p className="form-help">内容较多，当前显示前 100 条；可使用搜索缩小范围。</p>}
        {data?.posts.slice(0, 100).map(post => <article className="post-card" key={post.id}>
          <div className="post-author"><span>本</span><div><strong>{post.author}</strong><small>{new Date(post.createdAt).toLocaleString()}</small></div><Badge tone="neutral">{kindNames[post.kind]}</Badge></div>
          <h2>{post.title}</h2>{post.projectTitle && <Badge tone="blue">关联真实项目：{post.projectTitle}</Badge>}<p>{post.body}</p>
          <div className="post-actions"><button aria-pressed={post.liked} disabled={busy} onClick={() => void reaction(post.id, 'like')}><Heart size={17} />{post.likes} 有帮助</button><button aria-expanded={expanded === post.id} aria-controls={`post-${post.id}-replies`} onClick={() => setExpanded(expanded === post.id ? null : post.id)}><MessageCircle size={17} />{post.replies.length} 条回复</button><button aria-pressed={post.bookmarked} disabled={busy} onClick={() => void reaction(post.id, 'bookmark')}>{post.bookmarked ? '取消收藏' : '收藏'}</button></div>
          {expanded === post.id && <div className="community-replies" id={`post-${post.id}-replies`}>{post.replies.map(item => <div key={item.id}><p>{item.body}</p><small>{item.author} · {new Date(item.createdAt).toLocaleString()}</small><button disabled={busy} onClick={() => void accept(item.id, !item.accepted)}>{item.accepted ? <><Check size={14} />已采纳，点击取消</> : '采纳这条回复'}</button></div>)}<form className="reply-composer" onSubmit={event => { event.preventDefault(); void addReply(post.id) }}><textarea rows={3} value={replyDrafts[post.id] ?? ''} onChange={event => setReplyDrafts(current => ({ ...current, [post.id]: clampToBytes(event.target.value, 10000) }))} placeholder="写下基于实际学习、项目或秘境内容的回复" aria-label={`回复：${post.title}`} /><Button type="submit" disabled={busy || !(replyDrafts[post.id] ?? '').trim()}>保存回复<Send size={15} /></Button></form></div>}
        </article>)}
        {!data && loadError && <div className="form-error" role="alert"><span>{loadError}</span><Button variant="secondary" onClick={() => void refresh()}>重试</Button></div>}
        {!data && !loadError && <div className="page-loading" role="status"><LoaderCircle size={20} className="spin" />正在读取真实论坛内容…</div>}
        {data && !data.posts.length && <EmptyState title={`「${kindNames[tab]}」还没有内容`} description="创建一条真实记录；这里不会出现虚构的社区动态。" action={<Button onClick={() => { setPostKind(tab); setPostOpen(true) }}>发布第一条</Button>} />}
      </div>
    </main><aside className="community-side">
      <section className="surface community-rules"><ShieldCheck size={21} /><h3>知海公约</h3><ul><li>讨论思路，不直接索要整套答案</li><li>互评对事不对人，指出具体依据</li><li>分享资料保留来源与版权信息</li><li>秘境见闻只展示真实挑战记录</li></ul><button aria-expanded={rulesOpen} onClick={() => setRulesOpen(!rulesOpen)}>{rulesOpen ? '收起完整约定' : '阅读完整约定'}<ArrowRight size={15} /></button>{rulesOpen && <p>内容只保存在本机，不会自动发布到公共社区。好友、实时聊天与远程管理需要另行接入真实服务。</p>}</section>
      <section className="surface peer-progress"><SectionHeader title="本机内容记录" />{data && <><div><strong>{data.stats.posts}</strong><span>条真实内容</span></div><div><strong>{data.stats.acceptedReplies}</strong><span>条已采纳回复</span></div><div><strong>{data.stats.bookmarks}</strong><span>条收藏</span></div></>}<Button variant="ghost" size="sm" onClick={() => onNavigate('community')}>进入同舟会<ArrowRight size={15} /></Button></section>
    </aside></div>
    <Modal open={postOpen} onClose={() => { if (!busy) setPostOpen(false) }} title="发布到知海论坛"><div className="form-stack">
      <label>标题<input value={postTitle} onChange={event => setPostTitle(clampToBytes(event.target.value, 200))} placeholder="具体描述问题、作品、资源或秘境经历" /></label>
      <label>内容栏目<select value={postKind} onChange={event => { const kind = event.target.value as PostKind; setPostKind(kind); if (kind !== 'peer_review') setProjectId(null) }}>{tabs.map(item => <option key={item.id} value={item.id}>{item.label}</option>)}</select></label>
      {postKind === 'peer_review' && <label>关联真实项目<select value={projectId ?? ''} onChange={event => setProjectId(Number(event.target.value) || null)}><option value="">选择项目</option>{projects.map(project => <option key={project.id} value={project.id}>{project.title}</option>)}</select></label>}
      <label>正文<textarea rows={7} value={postBody} onChange={event => setPostBody(clampToBytes(event.target.value, 20000))} placeholder="已经尝试过什么？具体依据、过程或卡点是什么？" /></label>
      <Button onClick={() => void createPost()} disabled={busy || !postTitle.trim() || !postBody.trim() || (postKind === 'peer_review' && !projectId)}><Send size={17} />保存到本机论坛</Button>
    </div></Modal>
  </div>
}
