import { useEffect, useMemo, useState } from 'react'
import { backendErrorMessage, type KnowledgeTaxonomy, type KnowledgeTaxonomyNode } from '../backend/client'
import type { MasteryOverview } from '../backend/practiceBank'
import { Badge, Button, ConfirmDialog } from './UI'

export type KnowledgeFocus = { planId: string; nodeId: string; nonce: number; questionId?: number; bankItemId?: number; view?: 'tree' | 'network' }

type Props = {
  taxonomy: KnowledgeTaxonomy
  mastery: MasteryOverview
  plans?: { id: string; goal: string }[]
  focusTarget?: KnowledgeFocus | null
  onFocusConsumed?: () => void
  onOpenNetwork: (planId: string, nodeKey: string) => void
  management?: boolean
  onStudyNode?: (nodeKey: string) => void
  onPracticeNode?: (nodeKey: string) => void
  onAdjust: (nodeKey: string, changes: { title: string; summary?: string; parentKey?: string }) => Promise<void>
  onUndo: (adjustmentId: number) => Promise<void>
  onRollback: (snapshotId: number) => Promise<void>
  onMerge: (fromKeys: string[], toKey: string, title: string) => Promise<void>
  onSplit: (nodeKey: string, children: { nodeKey: string; title: string; weight?: number }[]) => Promise<void>
  onCopy: (targetPlanId: string) => Promise<void>
}

function masteryText(value: number | null | undefined) {
  if (value == null) return '未测'
  if (value < 0.95 && Math.round(value * 100) >= 95) return '约 95% · 尚未达到掌握判据'
  return `${Math.round(value * 100)}%`
}

export default function KnowledgeTree(props: Props) {
  const { taxonomy, mastery, focusTarget, onFocusConsumed, management = false } = props
  const roots = taxonomy.nodes.filter(node => node.level === 1)
  const sections = taxonomy.nodes.filter(node => node.level === 2)
  const leaves = taxonomy.nodes.filter(node => node.level === 3 && !['merged', 'split', 'rejected'].includes(node.status))
  const byKey = useMemo(() => new Map(taxonomy.nodes.map(node => [node.nodeKey, node])), [taxonomy.nodes])
  const [expanded, setExpanded] = useState<Set<string>>(() => new Set(roots.map(node => node.nodeKey)))
  const [selectedKey, setSelectedKey] = useState('')
  const [query, setQuery] = useState('')
  const [editTitle, setEditTitle] = useState('')
  const [editSummary, setEditSummary] = useState('')
  const [editParent, setEditParent] = useState('')
  const [rollbackId, setRollbackId] = useState(0)
  const [confirmRollback, setConfirmRollback] = useState(false)
  const [confirmCopy, setConfirmCopy] = useState(false)
  const [copyPlanId, setCopyPlanId] = useState('')
  const [mergeOther, setMergeOther] = useState('')
  const [mergeTitle, setMergeTitle] = useState('')
  const [splitNames, setSplitNames] = useState('')
  const [splitDistribute, setSplitDistribute] = useState(true)
  const [childLimits, setChildLimits] = useState<Record<string, number>>({})
  const [busy, setBusy] = useState('')
  const [error, setError] = useState('')
  const selected = byKey.get(selectedKey)
  const selectedEstimate = mastery.nodes.find(node => node.nodeKey === selectedKey)
  const selectedSummary = mastery.sections.find(node => node.nodeKey === selectedKey)
  const latestAdjustment = taxonomy.adjustments?.find(item => item.nodeKey === selectedKey && !item.revertedAt && ['title', 'summary', 'parent_key'].includes(item.field))
  const matches = useMemo(() => {
    const normalized = query.trim().toLowerCase()
    if (!normalized) return []
    return taxonomy.nodes.filter(node => `${node.title} ${node.summary} ${node.nodeKey}`.toLowerCase().includes(normalized)).slice(0, 12)
  }, [query, taxonomy.nodes])
  useEffect(() => {
    setEditTitle(selected?.title ?? '')
    setEditSummary(selected?.summary ?? '')
    setEditParent(selected?.parentKey ?? '')
  }, [selectedKey, selected?.title, selected?.summary, selected?.parentKey])

  const ancestors = (node: KnowledgeTaxonomyNode) => {
    const keys: string[] = []
    let current: KnowledgeTaxonomyNode | undefined = node
    for (let depth = 0; current && depth < 3; depth += 1) {
      keys.push(current.nodeKey)
      current = current.parentKey ? byKey.get(current.parentKey) : undefined
    }
    return keys
  }
  const path = (node: KnowledgeTaxonomyNode) => ancestors(node).reverse().map(key => byKey.get(key)?.title ?? key).join(' / ')
  const focusNode = (node: KnowledgeTaxonomyNode) => {
    setSelectedKey(node.nodeKey)
    setExpanded(current => new Set([...current, ...ancestors(node)]))
  }
  useEffect(() => {
    if (!focusTarget) return
    const target = byKey.get(focusTarget.nodeId)
    if (target) focusNode(target)
    onFocusConsumed?.()
  }, [focusTarget?.nonce])
  const toggle = (key: string) => setExpanded(current => {
    const next = new Set(current)
    if (next.has(key)) next.delete(key); else next.add(key)
    return next
  })
  const run = async (name: string, action: () => Promise<void>) => {
    if (busy) return
    setBusy(name); setError('')
    try { await action() } catch (cause) { setError(backendErrorMessage(cause)) } finally { setBusy('') }
  }
  const saveAdjustment = () => {
    if (!selected || !editTitle.trim()) return
    void run('adjust', () => props.onAdjust(selected.nodeKey, {
      title: editTitle.trim(),
      ...(editSummary !== selected.summary ? { summary: editSummary } : {}),
      ...(selected.level > 1 && editParent !== selected.parentKey ? { parentKey: editParent } : {}),
    }))
  }
  const merge = () => {
    if (!selected || selected.level !== 3 || !mergeOther || !mergeTitle.trim()) return
    void run('merge', () => props.onMerge([selected.nodeKey, mergeOther], `merged-${Date.now().toString(36)}`, mergeTitle.trim()))
  }
  const split = () => {
    if (!selected || selected.level !== 3) return
    const titles = splitNames.split('\n').map(title => title.trim()).filter(Boolean)
    if (titles.length < 2 || titles.length > 8) return
    void run('split', () => props.onSplit(selected.nodeKey, titles.map((title, index) => ({
      nodeKey: `split-${Date.now().toString(36)}-${index + 1}`,
      title,
      ...(splitDistribute ? { weight: 1 / titles.length } : {}),
    }))))
  }

  return <section className="surface knowledge-tree-surface">
    <div className="knowledge-tree-toolbar"><div><h2>知识分类树</h2><p>学科与板块常驻标题；三级圆点保留真实节点，平均掌握估计与覆盖率并列。</p></div><label className="graph-search">搜索节点<input value={query} onChange={event => setQuery(event.target.value)} placeholder="标题、别名或节点标识" /></label></div>
    {query && <div className="graph-search-results">{matches.length ? matches.map(node => <button key={`${node.level}-${node.nodeKey}`} onClick={() => focusNode(node)}><span>{node.level === 1 ? '学科' : node.level === 2 ? '板块' : '知识点'}</span><strong>{node.title}</strong><small>{path(node)}</small></button>) : <p>没有匹配节点，当前树未改变。</p>}</div>}
    <div className="knowledge-tree-legend"><span><i className="node-dot mastered" />已掌握</span><span><i className="node-dot learning" />已测未掌握</span><span><i className="node-dot untested" />未测</span><span><i className="node-dot pending" />待归位</span></div>
    {roots.map(root => <div className="tree-subject" key={root.nodeKey}>
      <button className="tree-subject-title" onClick={() => { toggle(root.nodeKey); focusNode(root) }} aria-expanded={expanded.has(root.nodeKey)}><span className="tree-branch-icon">⌘</span><strong>{root.title}</strong><small>{sections.filter(section => section.parentKey === root.nodeKey).length} 个大板块</small></button>
      {expanded.has(root.nodeKey) && <div className="tree-section-grid">{sections.filter(section => section.parentKey === root.nodeKey).map(section => {
        const children = leaves.filter(node => node.parentKey === section.nodeKey)
        const summary = mastery.sections.find(item => item.nodeKey === section.nodeKey)
        const limit = childLimits[section.nodeKey] ?? 24
        return <article className={`tree-section ${selected?.parentKey === section.nodeKey ? 'selected' : ''}`} key={section.nodeKey}>
          <button className="tree-section-heading" onClick={() => { toggle(section.nodeKey); focusNode(section) }} aria-expanded={expanded.has(section.nodeKey)}><strong>{section.title}</strong><span>{section.title === '拾贝' ? `待归位 ${summary?.pendingCount ?? children.length} 个` : summary?.masteryPercent === null || !summary ? '未测' : `${summary.masteryPercent}%`}</span><small>{section.title !== '拾贝' && summary ? `已测 ${summary.measuredCount}/${summary.totalCount}` : '等待分类'}</small></button>
          {expanded.has(section.nodeKey) && <div className="tree-leaf-cluster">{children.slice(0, limit).map(node => <button key={node.nodeKey} className={`node-dot ${node.status === 'pending_review' ? 'pending' : !mastery.nodes.find(item => item.nodeKey === node.nodeKey)?.evidenceCount ? 'untested' : mastery.nodes.find(item => item.nodeKey === node.nodeKey)?.status} ${selectedKey === node.nodeKey ? 'selected' : ''}`} title={`${node.title} · 点击查看详情`} aria-label={`查看知识点 ${node.title}`} aria-pressed={selectedKey === node.nodeKey} onClick={() => focusNode(node)} />)}{children.length > limit && <Button variant="ghost" size="sm" onClick={() => setChildLimits(current => ({ ...current, [section.nodeKey]: limit + 24 }))}>+{children.length - limit} 个节点</Button>}{!children.length && <p className="form-help">该板块暂无现行三级知识点。</p>}</div>}
        </article>
      })}</div>}
    </div>)}
    {error && <div className="form-error" role="alert">{error}<Button variant="ghost" size="sm" onClick={() => setError('')}>关闭</Button></div>}
    {selected && <aside className="knowledge-node-drawer"><div className="node-detail-top"><Badge tone={selectedEstimate?.status === 'mastered' ? 'green' : selectedEstimate?.status === 'learning' ? 'amber' : 'neutral'}>{selected.level < 3 ? (selected.level === 1 ? '学科' : '板块') : selectedEstimate?.status === 'mastered' ? '已掌握' : selectedEstimate?.status === 'learning' ? '已测未掌握' : selected.status === 'pending_review' ? '待归位' : '未测'}</Badge><Button variant="ghost" size="sm" onClick={() => setSelectedKey('')}>关闭</Button></div><h2>{selected.title}</h2><p className="tree-node-path">{path(selected)}</p><p>{selected.summary || '暂无节点摘要。'}</p>{selected.needsAttention && <p className="form-help">自动分类或来源仍需核验；人工调整会保留，不自动覆盖。</p>}
      {selected.level === 3 ? <div className="node-evidence-grid"><span>掌握估计<strong>{masteryText(selectedEstimate?.mastery)}</strong></span><span>有效证据<strong>{selectedEstimate?.evidenceCount ?? 0} 条</strong></span><span>来源<strong>{selected.source}</strong></span></div> : <div className="node-evidence-grid"><span>平均掌握估计<strong>{selectedSummary?.masteryPercent == null ? '未测' : `${selectedSummary.masteryPercent}%`}</strong></span><span>已测覆盖<strong>{selectedSummary ? `${selectedSummary.measuredCount}/${selectedSummary.totalCount}` : '0/0'}</strong></span></div>}
      <p className="form-help">估计只基于新作答，不代表永久不忘或能解出所有难题。掌握判定使用原始值，不用整数摘要反推。</p>
      {selected.level === 3 && <div className="data-actions">{props.onStudyNode && <Button variant="secondary" size="sm" onClick={() => props.onStudyNode!(selected.nodeKey)}>学习此节点</Button>}{props.onPracticeNode && <Button size="sm" onClick={() => props.onPracticeNode!(selected.nodeKey)}>针对练习</Button>}<Button variant="ghost" size="sm" onClick={() => props.onOpenNetwork(taxonomy.planId, selected.nodeKey)}>展开题目网络</Button></div>}
      {management && selected.level > 0 && <details className="taxonomy-editor"><summary>调整与回滚</summary><label>节点标题<input value={editTitle} onChange={event => setEditTitle(event.target.value)} /></label><label>节点摘要<textarea value={editSummary} onChange={event => setEditSummary(event.target.value)} rows={3} /></label>{selected.level > 1 && <label>上级分类<select value={editParent} onChange={event => setEditParent(event.target.value)}>{(selected.level === 2 ? roots : sections).map(parent => <option key={parent.nodeKey} value={parent.nodeKey}>{parent.title}</option>)}</select></label>}<Button size="sm" disabled={busy !== '' || !editTitle.trim()} onClick={saveAdjustment}>保存调整</Button>{latestAdjustment && <Button variant="ghost" size="sm" onClick={() => void run('undo', () => props.onUndo(latestAdjustment.id))}>撤销最近调整</Button>}{taxonomy.snapshots?.length ? <><label>历史快照<select value={rollbackId} onChange={event => setRollbackId(Number(event.target.value))}><option value={0}>选择要恢复的状态</option>{taxonomy.snapshots.map(snapshot => <option key={snapshot.id} value={snapshot.id}>v{snapshot.version} · {new Date(snapshot.createdAt).toLocaleString()}</option>)}</select></label><Button variant="secondary" size="sm" disabled={!rollbackId} onClick={() => setConfirmRollback(true)}>回滚到所选快照</Button></> : null}</details>}
      {management && selected.level === 3 && <details className="taxonomy-editor"><summary>合并或拆分知识点</summary><label>与另一个知识点合并<select value={mergeOther} onChange={event => setMergeOther(event.target.value)}><option value="">选择源节点</option>{leaves.filter(node => node.nodeKey !== selected.nodeKey).map(node => <option value={node.nodeKey} key={node.nodeKey}>{path(node)}</option>)}</select></label><input aria-label="合并后名称" placeholder="合并后名称" value={mergeTitle} onChange={event => setMergeTitle(event.target.value)} /><Button size="sm" disabled={!mergeOther || !mergeTitle.trim() || busy !== ''} onClick={merge}>合并并迁移现行关联</Button><label>拆分为新知识点<textarea value={splitNames} onChange={event => setSplitNames(event.target.value)} rows={3} placeholder={'每行一个新知识点名称\n至少两个，最多八个'} /></label><label className="check-row"><input type="checkbox" checked={splitDistribute} onChange={event => setSplitDistribute(event.target.checked)} />将原题关联平均分配给新节点</label><p className="form-help">关闭分配时，原关系标为待处理；历史作答快照不变。</p><Button size="sm" disabled={busy !== ''} onClick={split}>拆分知识点</Button></details>}
    </aside>}
    {management && props.plans && <details className="taxonomy-editor"><summary>复制整树到其他方案</summary><label>目标方案<select value={copyPlanId} onChange={event => setCopyPlanId(event.target.value)}><option value="">选择目标方案</option>{props.plans.filter(plan => plan.id !== taxonomy.planId).map(plan => <option key={plan.id} value={plan.id}>{plan.goal}</option>)}</select></label><Button size="sm" disabled={!copyPlanId} onClick={() => setConfirmCopy(true)}>复制为独立知识树</Button></details>}
    {management && <ConfirmDialog open={confirmRollback} onClose={() => setConfirmRollback(false)} onConfirm={() => { setConfirmRollback(false); void run('rollback', () => props.onRollback(rollbackId)) }} title="回滚整棵知识树？" description={`将恢复所选快照，影响当前 ${taxonomy.nodes.length} 个节点及当时的题库关联；当前状态会先另存，原始作答证据不变。`} confirmLabel="确认回滚" />}
    {management && <ConfirmDialog open={confirmCopy} onClose={() => setConfirmCopy(false)} onConfirm={() => { setConfirmCopy(false); void run('copy', () => props.onCopy(copyPlanId)) }} title="复制整棵知识树？" description="目标树将被当前树替换；若仍有未匹配的题库引用，操作会拒绝而不删除关联。题目、掌握估计和历史报告不复制。" confirmLabel="确认复制" />}
  </section>
}
