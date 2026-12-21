import { useEffect, useMemo, useRef, useState } from 'react'
import { ArrowRight, CalendarDays, Check, CheckCircle2, ChevronRight, Circle, FileUp, FolderKanban, GitBranch, Lightbulb, Plus, Rocket, Sparkles, Trophy } from '../components/icons'
import type { Project } from '../data'
import { Badge, Button, EmptyState, Modal, ProgressBar, SectionHeader } from '../components/UI'
import { backend, backendErrorMessage, onBackendEvent, reportBackendError, isCancelRace, deltaThrottle } from '../backend/client'
import type { LearningPlan, Material, WriteReceipt } from '../backend/client'
import { projectsBackend } from '../backend/projects'
import { localId } from '../ids'
import type { ProjectVersion } from '../backend/projects'
import { clampToBytes } from '../limits'

const statusNames: Record<string, string> = { running: '正在评价', cancelling: '正在取消', done: '已完成', failed: '评价失败', cancelled: '已取消', interrupted: '已中断' }
function deadline() {
  const date = new Date()
  date.setDate(date.getDate() + 30)
  return `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, '0')}-${String(date.getDate()).padStart(2, '0')}`
}
function withProgress(project: Project): Project {
  return { ...project, progress: project.milestones.length ? Math.round(project.milestones.filter(item => item.done).length / project.milestones.length * 100) : 0 }
}

export default function Projects({ projects, setProjects, onNavigateMap, notify }: { projects: Project[]; setProjects: (projects: Project[] | ((current: Project[]) => Project[])) => Promise<WriteReceipt>; onNavigateMap: (planId: string) => void; notify: (message: string) => void }) {
  const [selected, setSelected] = useState(projects[0]?.id || 0)
  const [versions, setVersions] = useState<ProjectVersion[]>([])
  // 101#8：损坏被跳过的版本行数——「最新版本消失」需有解释
  const [skippedVersions, setSkippedVersions] = useState(0)
  // P-086：「已评价成果」计数取后端全表统计——原先在 200 行版本窗口内数
  // done 行，被挤出窗口的完成版本不再计入，计数停增甚至回落
  const [evaluatedVersions, setEvaluatedVersions] = useState(0)
  const [plans, setPlans] = useState<LearningPlan[]>([])
  const [materials, setMaterials] = useState<Material[]>([])
  const [selectedVersionId, setSelectedVersionId] = useState<number | null>(null)
  const [liveOutput, setLiveOutput] = useState('')
  const [error, setError] = useState('')
  const [busy, setBusy] = useState('')
  const [createOpen, setCreateOpen] = useState(false)
  const [submitOpen, setSubmitOpen] = useState(false)
  const [milestoneOpen, setMilestoneOpen] = useState(false)
  const [noteOpen, setNoteOpen] = useState(false)
  const [title, setTitle] = useState('')
  const [description, setDescription] = useState('')
  const [due, setDue] = useState(deadline)
  const [tag, setTag] = useState('个人项目')
  const [planId, setPlanId] = useState('')
  const [milestoneText, setMilestoneText] = useState('定义项目成果与评价标准\n完成第一个可验证版本\n撰写项目复盘')
  const [milestoneTitle, setMilestoneTitle] = useState('')
  const [submission, setSubmission] = useState('')
  const [submissionMilestone, setSubmissionMilestone] = useState('')
  const [materialId, setMaterialId] = useState('')
  const [note, setNote] = useState('')
  const project = projects.find(item => item.id === selected) || projects[0]
  const projectVersions = useMemo(() => versions.filter(item => item.projectId === project?.id), [versions, project?.id])
  const currentVersion = projectVersions.find(item => item.id === selectedVersionId) || projectVersions[0]
  const running = projectVersions.find(item => ['running', 'cancelling'].includes(item.status))
  const feedback = currentVersion?.feedback
  // P-030：迭代笔记的门禁与后端一致——评价结果真实存在即可保存；仍在
  // 评价中的版本不开放（结果未出，旧评价可能过期）
  const evaluating = Boolean(currentVersion && ['running', 'cancelling'].includes(currentVersion.status))
  const linkedPlan = plans.find(item => item.id === project?.planId)
  const completedMilestones = projects.reduce((total, item) => total + item.milestones.filter(milestone => milestone.done).length, 0)

  // 51#9：事件监听只挂载一次——原先依赖 running?.requestId，评估版本状态一变
  // 就先注销再异步重挂，间隙到达的 project.*/chat_delta 事件被丢弃；改经 ref 取
  const runningRequestIdRef = useRef<string | null>(null)
  useEffect(() => { runningRequestIdRef.current = running?.requestId ?? null })
  // 60#3：upstream→logical 映射（StudyRoom 51#5 同型）——failover 后 delta
  // 携带 {R}-f1 上游 id，严格相等失配会让直播停在 failover 前最后一帧
  const routeUpstreamsRef = useRef<Record<string, string>>({})
  // P-068 复核：get_provider_chat 改为 async 后并发拉取不再按发起顺序返回——
  // 旧输出后到会盖掉新输出（评估直播文本回退）。delta 节流读取与请求切换时
  // 的一次性读取共用同一序号，只有最后一次发起的读取可写入
  const liveChatSeq = useRef(0)
  useEffect(() => {
    let active = true
    let stop: (() => void) | undefined
    // 76#8：序号守卫（51#2 家族补齐）——effect 内 load 与 project.* 事件并发时旧响应不回写
    const loadSeq = { current: 0 }
    const load = async () => {
      const ticket = ++loadSeq.current
      try {
        const [workspace, allPlans, allMaterials] = await Promise.all([projectsBackend.workspace(), backend.listLearningPlans(), backend.listMaterials()])
        if (!active || ticket !== loadSeq.current) return
        setVersions(workspace.versions)
        setSkippedVersions(workspace.skippedVersions)
        setEvaluatedVersions(workspace.evaluatedVersions)
        setPlans(allPlans.filter(item => item.adoptedProjectId !== null && item.result))
        setMaterials(allMaterials.filter(item => ['parsed', 'degraded'].includes(item.status) && item.textLength > 0))
        setError('')
        // 144#4：catch 补序号守卫（原先只有卸载守卫）——旧请求失败晚到不再覆盖新请求成功后的清错
      } catch (cause) { if (active && ticket === loadSeq.current) setError(backendErrorMessage(cause)) }
    }
    void load()
    const throttledFetch = deltaThrottle()
    // 150#5：资料列表跟随 material.* 事件刷新——全局拖放导入是全窗口入口，
    // 项目页驻留期间导入并解析完成的资料原先不进「关联已解析资料」下拉
    // （materials 只在 load() 里拉一次，而 load 不监听 material.*）
    const materialsSeq = { current: 0 }
    const refreshMaterials = async () => {
      const ticket = ++materialsSeq.current
      try {
        const allMaterials = await backend.listMaterials()
        if (!active || ticket !== materialsSeq.current) return
        setMaterials(allMaterials.filter(item => ['parsed', 'degraded'].includes(item.status) && item.textLength > 0))
      } catch (cause) { if (active && ticket === materialsSeq.current) setError(backendErrorMessage(cause)) }
    }
    // 32#17 同口径：批量导入时 material.* 逐文件事件合并为一次全量拉取
    const throttledMaterials = deltaThrottle()
    void onBackendEvent(event => {
      if (active && (event.kind.startsWith('project.') || event.kind === 'security.session_started' || (event.kind === 'state.changed' && event.payload.namespace === 'projects'))) void load()
      if (active && event.kind.startsWith('material.')) throttledMaterials(() => void refreshMaterials())
      if (active && event.kind === 'provider.route_attempt' && typeof event.payload.requestId === 'string' && typeof event.payload.upstreamRequestId === 'string' && event.payload.requestId === runningRequestIdRef.current) {
        // 15#6：以上游 id 为 key、逻辑 id 为 value，方向写反会 failover 后必 miss
        routeUpstreamsRef.current[event.payload.upstreamRequestId] = event.payload.requestId
      }
      const requestId = runningRequestIdRef.current
      if (active && requestId && event.kind === 'provider.chat_delta' && typeof event.payload.requestId === 'string') {
        const logicalId = routeUpstreamsRef.current[event.payload.requestId] ?? event.payload.requestId
        if (logicalId === requestId) {
          // 多条 delta 合并为一次全量拉取，长回答期间不再逐条重放
          // P-068 复核：读命令异步化后两次拉取可能乱序返回——序号守卫只放行
          // 最后一次，旧输出不得回写
          throttledFetch(() => {
            const ticket = ++liveChatSeq.current
            void backend.getProviderChat(logicalId).then(request => {
              if (!active || ticket !== liveChatSeq.current) return
              setLiveOutput(request.output)
            }).catch(reportBackendError)
          })
        }
      }
    }).then(unlisten => { if (active) stop = unlisten; else unlisten() }).catch(reportBackendError)
    // 113#1：cancel 原先排在 return 之后是不可达死代码——76#7 声称的
    // 「卸载取消」自引入起从未生效，移入 cleanup 生效
    return () => { active = false; stop?.(); throttledFetch.cancel(); throttledMaterials.cancel() }
  }, [])
  useEffect(() => { setSelectedVersionId(null); setLiveOutput('') }, [project?.id])
  useEffect(() => {
    const requestId = running?.requestId
    setLiveOutput('')
    // 70#7：映射仅对当前请求有意义（route_attempt 已按 runningRequestId 过滤），
    // 请求切换即整表作废——原先只增不清，长驻高频请求下单调增长
    routeUpstreamsRef.current = {}
    if (requestId) {
      // P-068 复核：与 delta 节流读取共用序号——旧响应不得回写直播文本
      const ticket = ++liveChatSeq.current
      void backend.getProviderChat(requestId).then(request => {
        if (ticket !== liveChatSeq.current) return
        setLiveOutput(request.output)
      }).catch(reportBackendError)
    }
  }, [running?.requestId])

  // 43#3：在途翻转集——勾选立即按目标态渲染，在途时二次点击忽略
  //（原先连点两次经串行化相互抵消且期间控件无任何视觉响应）
  const [pendingToggles, setPendingToggles] = useState<Set<number>>(() => new Set())
  useEffect(() => { setPendingToggles(new Set()) }, [project?.id])
  const toggleMilestone = (id: number) => {
    if (!project || pendingToggles.has(id)) return
    setPendingToggles(current => new Set(current).add(id))
    void setProjects(current => current.map(item => item.id === project.id ? withProgress({ ...item, milestones: item.milestones.map(milestone => milestone.id === id ? { ...milestone, done: !milestone.done } : milestone) }) : item))
      .catch(toggleError => reportBackendError(toggleError, 'write'))
      .finally(() => setPendingToggles(current => { const next = new Set(current); next.delete(id); return next }))
  }
  const createProject = async () => {
    // P-101：里程碑标题后端限 500 字节（store.rs 的 projects 校验）——
    // 文本框只对整体做 50000 字节钳制，单行超长会让整批里程碑被拒且
    // 错误不指明字段，这里逐行按同界截断
    const milestones = milestoneText.split('\n').map(item => clampToBytes(item.trim(), 500)).filter(Boolean).map((title, index) => ({ id: index + 1, title, done: false }))
    if (!title.trim() || !tag.trim() || !due || !milestones.length || busy) return
    setBusy('create')
    try {
      const item: Project = { id: localId(), title: title.trim(), description: description.trim(), due, progress: 0, tag: tag.trim(), planId: planId || null, milestones }
      await setProjects(current => [...current, item])
      setSelected(item.id)
      setTitle(''); setDescription(''); setTag('个人项目'); setPlanId(''); setCreateOpen(false)
      notify(`项目及 ${milestones.length} 个里程碑已保存`)
    } catch (cause) { setError(backendErrorMessage(cause)) } finally { setBusy('') }
  }
  const addMilestone = async () => {
    if (!project || !milestoneTitle.trim() || busy) return
    setBusy('milestone')
    try {
      await setProjects(current => current.map(item => item.id === project.id ? withProgress({ ...item, milestones: [...item.milestones, { id: localId(), title: milestoneTitle.trim(), done: false }] }) : item))
      setMilestoneTitle(''); setMilestoneOpen(false)
      notify('里程碑已保存')
    } catch (cause) { setError(backendErrorMessage(cause)) } finally { setBusy('') }
  }
  const submit = async () => {
    if (!project || !submission.trim() || busy) return
    setBusy('submit'); setError('')
    try {
      const result = await projectsBackend.submit({ projectId: project.id, content: submission, milestoneId: submissionMilestone ? Number(submissionMilestone) : null, materialId: materialId ? Number(materialId) : null })
      setVersions(result.versions)
      setEvaluatedVersions(result.evaluatedVersions)
      setSelectedVersionId(result.versions.find(item => item.projectId === project.id)?.id ?? null)
      setSubmission(''); setSubmitOpen(false)
      notify('真实成果已保存，模型评价任务已开始')
    } catch (cause) { setError(backendErrorMessage(cause)) } finally { setBusy('') }
  }
  const cancel = async () => {
    if (!running || busy) return
    setBusy('cancel')
    try {
      const result = await projectsBackend.cancel(running.id)
      setVersions(result.versions)
      setEvaluatedVersions(result.evaluatedVersions)
      notify('已请求取消，最终状态由原生后端保存')
    } catch (cause) { if (!isCancelRace(cause)) setError(backendErrorMessage(cause)) } finally { setBusy('') }
  }
  const resume = async () => {
    if (!currentVersion || busy) return
    setBusy('resume')
    try {
      const result = await projectsBackend.resume(currentVersion.id)
      setVersions(result.versions)
      setEvaluatedVersions(result.evaluatedVersions)
      notify('已从原提交恢复真实评价，不重复已完成请求')
    } catch (cause) { if (!isCancelRace(cause)) setError(backendErrorMessage(cause)) } finally { setBusy('') }
  }
  const saveNote = async () => {
    if (!currentVersion || !note.trim() || busy) return
    setBusy('note')
    try {
      await projectsBackend.saveNote(currentVersion.id, note)
      setNote(''); setNoteOpen(false)
      notify('迭代笔记已保存到笔记库')
    } catch (cause) { setError(backendErrorMessage(cause)) } finally { setBusy('') }
  }
  const score = (value: number | undefined) => value === undefined ? '未评价' : `${value}%`

  return <div className="page projects-page">
    <div className="page-heading"><div><h1>项目与作品</h1><p>把「我学过」变成「我能做出」，留下可验证的能力证据。</p></div><Button onClick={() => setCreateOpen(true)}><Plus size={18} />新建项目</Button></div>
    {error && <div className="form-error" role="alert">{error}<Button variant="ghost" size="sm" onClick={() => setError('')}>关闭</Button></div>}
    {/* 113#2：损坏行跳过数是工作区级计数——挂在单项目区块时，损坏行属其他
    项目或尚无选中项目则不可见，归属误导；上移到工作区级列表头部 */}
    {skippedVersions > 0 && <p className="form-error" role="status">工作区内有 {skippedVersions} 个历史版本记录损坏已跳过（数据仍在库中），未计入各项目的版本列表。</p>}
    <div className="project-stats"><div><FolderKanban size={21} /><strong>{projects.filter(item => item.progress < 100).length}</strong><span>进行中项目</span></div><div><CheckCircle2 size={21} /><strong>{completedMilestones}</strong><span>已完成里程碑</span></div><div><Trophy size={21} /><strong>{evaluatedVersions}</strong><span>已评价成果</span></div><p><Sparkles size={17} />量规只评估真实提交内容，不代替你完成作品或声称运行代码。</p></div>
    <div className="project-journey" aria-label="项目实践路径"><span className={!currentVersion ? 'active' : ''}>里程碑</span><i>›</i><span className={currentVersion && !feedback ? 'active' : ''}>提交与评价</span><i>›</i><span className={feedback ? 'active' : ''}>反馈与迭代</span><small>只展示真实提交产生的评价，不代替你完成作品。</small></div>
    {project ? <div className="projects-layout">
      <aside className="project-list"><div className="project-list-head"><span>我的项目</span><Badge tone="neutral">{projects.length}</Badge></div>{projects.map(item => <button key={item.id} className={project.id === item.id ? 'active' : ''} aria-current={project.id === item.id ? 'true' : undefined} onClick={() => setSelected(item.id)}><div><Badge tone="neutral">{item.tag}</Badge><span>{item.due}</span></div><h2>{item.title}</h2><p>{item.description || '尚未填写项目说明。'}</p><ProgressBar value={item.progress} srLabel={`项目进度 ${Math.round(item.progress)}%`} /><small>{item.progress}% · {item.milestones.filter(milestone => milestone.done).length}/{item.milestones.length} 个里程碑</small></button>)}</aside>
      <main className="project-detail">
        <div className="project-cover"><div className="cover-grid" aria-hidden="true" /><div><Badge tone="green">{project.tag} · 实践项目</Badge><h2>{project.title}</h2><p>{project.description || '尚未填写项目说明。'}</p></div><div className="project-cover-progress"><strong>{project.progress}%</strong><span>里程碑进度</span></div></div>
        <div className="project-meta"><span><CalendarDays size={17} />截止 {project.due}</span><span><GitBranch size={17} />{currentVersion ? `版本 v${currentVersion.versionNumber} · 第 ${currentVersion.attempt} 次评价` : '尚未提交版本'}</span><Button variant="secondary" size="sm" disabled={Boolean(running) || busy === 'submit'} onClick={() => { setSubmissionMilestone(''); setMaterialId(''); setSubmitOpen(true) }}><FileUp size={16} />提交阶段成果</Button></div>
        {running && <section className="surface"><span className="visually-hidden" aria-live="polite">{statusNames[running.status]}</span><SectionHeader title="实时原生评价" description={`版本 v${running.versionNumber} · ${statusNames[running.status]} · 请求 ${running.requestId}`} action={<Button variant="secondary" size="sm" disabled={running.status === 'cancelling' || busy === 'cancel'} onClick={() => void cancel()}>请求取消</Button>} /><pre className="streaming-output">{liveOutput || '等待模型返回真实评价…'}</pre></section>}
        <div className="project-detail-grid"><section className="surface milestone-checklist"><SectionHeader title="项目里程碑" description="每完成一步，项目进度按真实勾选重新计算。" /><div>{project.milestones.map(milestone => { const shownDone = milestone.done !== pendingToggles.has(milestone.id); return <button key={milestone.id} onClick={() => toggleMilestone(milestone.id)} aria-pressed={shownDone} aria-label={`${shownDone ? '已完成，点击改为未完成' : '未完成，点击标记完成'}：${milestone.title}`} className={shownDone ? 'done' : ''}><span>{shownDone ? <Check size={16} /> : <Circle size={16} />}</span><strong>{milestone.title}</strong><ChevronRight size={16} /></button> })}</div><button className="text-action" onClick={() => setMilestoneOpen(true)}>＋ 添加里程碑</button></section><aside className="surface project-rubric"><SectionHeader title="评价量规" description={currentVersion ? `来自版本 v${currentVersion.versionNumber} 的真实模型评价` : '提交成果后才会生成评价'} /><div><span>概念应用</span><strong>{score(feedback?.concept)}</strong><ProgressBar value={feedback?.concept ?? 0} srLabel={`概念应用 ${Math.round(feedback?.concept ?? 0)}%`} /></div><div><span>实现质量</span><strong>{score(feedback?.implementation)}</strong><ProgressBar value={feedback?.implementation ?? 0} srLabel={`实现质量 ${Math.round(feedback?.implementation ?? 0)}%`} /></div><div><span>验证与反思</span><strong>{score(feedback?.verification)}</strong><ProgressBar value={feedback?.verification ?? 0} tone="amber" srLabel={`验证与反思 ${Math.round(feedback?.verification ?? 0)}%`} /></div><p><Lightbulb size={16} />{feedback?.suggestions[0] || (currentVersion?.error ? `${currentVersion.error.code}：${currentVersion.error.message}` : '暂无真实改进建议，不显示预设结论。')}</p></aside></div>
        <section className="surface project-feedback"><div><span className="agent-mark"><Sparkles size={18} /></span><div><h3>知舟的项目反馈</h3><p>{currentVersion ? `版本 v${currentVersion.versionNumber} · ${statusNames[currentVersion.status]} · ${currentVersion.providerId}` : '尚未提交阶段成果'}</p></div><Badge tone={feedback ? 'green' : 'neutral'}>{feedback ? `${feedback.suggestions.length} 条建议` : '无预设评价'}</Badge></div>{feedback ? <><blockquote>{feedback.summary}</blockquote><ul>{feedback.suggestions.map((suggestion, index) => <li key={index}>{suggestion}</li>) /* 148#4：建议文本可重复，key 用序号 */}</ul></> : <p>{currentVersion?.error ? `${currentVersion.error.code}：${currentVersion.error.message}` : '提交真实成果后，后端会保存版本并返回模型评价；失败不会生成替代反馈。'}</p>}<div><Button variant="secondary" disabled={!linkedPlan} onClick={() => { if (project.planId) onNavigateMap(project.planId) }}>学习相关概念<ArrowRight size={16} /></Button><Button variant="ghost" disabled={!feedback || evaluating} onClick={() => { setNote(feedback?.suggestions.join('\n') || ''); setNoteOpen(true) }}>记录迭代想法</Button>{currentVersion && ['failed', 'cancelled', 'interrupted'].includes(currentVersion.status) && <Button variant="secondary" disabled={busy === 'resume'} onClick={() => void resume()}>恢复真实评价</Button>}</div>{currentVersion && <details><summary>查看本次提交与历史版本</summary><pre style={{ whiteSpace: 'pre-wrap', overflowWrap: 'anywhere' }}>{currentVersion.content}</pre>{/* 147#18 */}<div className="practice-history-list">{projectVersions.map(item => <button key={item.id} onClick={() => setSelectedVersionId(item.id)}><span>版本 v{item.versionNumber}<small>{item.milestoneTitle || '阶段成果'} · {new Date(item.createdAt).toLocaleString()}</small></span><Badge tone={item.status === 'done' ? 'green' : item.status === 'failed' ? 'red' : 'neutral'}>{statusNames[item.status]}</Badge></button>)}</div></details>}{!linkedPlan && <p className="form-help">未关联已采用的学习方案；可在新建项目时选择真实关联目标。</p>}</section>
      </main>
    </div> : <EmptyState title="还没有实践项目" description="创建真实项目与里程碑，提交成果后才会出现版本和评价。" action={<Button onClick={() => setCreateOpen(true)}>创建第一个项目</Button>} />}

    <Modal open={createOpen} onClose={() => setCreateOpen(false)} title="创建实践项目"><div className="form-stack"><label>项目名称<input value={title} onChange={event => setTitle(clampToBytes(event.target.value, 500))} placeholder="例如：做一个递归算法可视化工具" /></label><label>想验证的能力<textarea rows={4} value={description} onChange={event => setDescription(clampToBytes(event.target.value, 10000))} placeholder="我想通过这个项目学会…" /></label><div className="form-grid"><label>目标日期<input type="date" value={due} onChange={event => setDue(event.target.value)} /></label><label>项目分类<input value={tag} onChange={event => setTag(clampToBytes(event.target.value, 100))} /></label></div><label>关联学习目标<select value={planId} onChange={event => setPlanId(event.target.value)}><option value="">不关联学习方案</option>{plans.map(item => <option value={item.id} key={item.id}>{item.goal}</option>)}</select></label><label>初始里程碑（每行一个，可编辑）<textarea rows={5} value={milestoneText} onChange={event => setMilestoneText(clampToBytes(event.target.value, 50000))} /></label><p className="form-help">每行一个里程碑，单个标题最多 500 字节，超出部分自动截断。</p><Button onClick={() => void createProject()} disabled={!title.trim() || !tag.trim() || !due || !milestoneText.trim() || busy === 'create'}><Rocket size={17} />{busy === 'create' ? '正在保存…' : '创建并保存里程碑'}</Button></div></Modal>
    <Modal open={milestoneOpen} onClose={() => setMilestoneOpen(false)} title="添加项目里程碑"><div className="form-stack"><label>里程碑名称<input autoFocus value={milestoneTitle} onChange={event => setMilestoneTitle(clampToBytes(event.target.value, 500))} placeholder="输入可检查的实际成果" /></label><p className="form-help">里程碑名称最多 500 字节，超出部分自动截断。</p><Button disabled={!milestoneTitle.trim() || busy === 'milestone'} onClick={() => void addMilestone()}>保存里程碑</Button></div></Modal>
    <Modal open={submitOpen} onClose={() => setSubmitOpen(false)} title="提交真实阶段成果" wide><div className="form-stack"><label>成果正文<textarea rows={10} value={submission} onChange={event => setSubmission(clampToBytes(event.target.value, 100000))} placeholder="描述实际完成的内容、验证过程、结果与遇到的问题。不要粘贴演示文本。" /></label><div className="form-grid"><label>关联里程碑<select value={submissionMilestone} onChange={event => setSubmissionMilestone(event.target.value)}><option value="">不指定里程碑</option>{project?.milestones.map(item => <option key={item.id} value={item.id}>{item.title}</option>)}</select></label><label>关联已解析资料<select value={materialId} onChange={event => setMaterialId(event.target.value)}><option value="">不附加资料</option>{materials.map(item => <option key={item.id} value={item.id}>{item.title}</option>)}</select></label></div><p className="form-help">提交后保存独立版本与原文。模型只评价所提交的内容，不声称执行代码；评价过程可通过原生事件实时查看、取消与恢复。</p><Button disabled={!submission.trim() || busy === 'submit'} onClick={() => void submit()}>{busy === 'submit' ? '正在保存并启动…' : '保存版本并开始真实评价'}</Button></div></Modal>
    <Modal open={noteOpen} onClose={() => setNoteOpen(false)} title="记录真实迭代想法"><div className="form-stack"><label>笔记内容<textarea rows={7} value={note} onChange={event => setNote(clampToBytes(event.target.value, 100000))} /></label><p className="form-help">保存到当前用户的笔记库，并关联项目「{project?.title}」与版本 v{currentVersion?.versionNumber}。</p><Button disabled={!note.trim() || busy === 'note'} onClick={() => void saveNote()}>保存迭代笔记</Button></div></Modal>
  </div>
}
