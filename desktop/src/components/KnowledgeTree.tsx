import { useEffect, useMemo, useState } from 'react'
import type { KnowledgeTaxonomy, KnowledgeTaxonomyNode } from '../backend/client'
import type { MasteryOverview } from '../backend/practiceBank'
import { Badge, Button, ConfirmDialog } from './UI'

export type KnowledgeFocus = { planId: string; nodeId: string; nonce: number; questionId?: number; bankItemId?: number; view?: 'tree' | 'network' }

type Props = {
  taxonomy: KnowledgeTaxonomy
  mastery: MasteryOverview
  focusTarget?: KnowledgeFocus | null
  onFocusConsumed?: () => void
  onOpenNetwork: (planId: string, nodeKey: string) => void
  onAdjust: (nodeKey: string, title: string) => Promise<void>
  onUndo: (adjustmentId: number) => Promise<void>
  onRollback: (snapshotId: number) => Promise<void>
}

function statusOf(node: KnowledgeTaxonomyNode, mastery: MasteryOverview) {
  const estimate = mastery.nodes.find(item => item.nodeKey === node.nodeKey)
  if (node.status === 'pending_review') return 'pending'
  if (!estimate || estimate.evidenceCount === 0) return 'untested'
  return estimate.status
}

export default function KnowledgeTree({ taxonomy, mastery, focusTarget, onFocusConsumed, onOpenNetwork, onAdjust, onUndo, onRollback }: Props) {
  const roots = taxonomy.nodes.filter(node => node.level === 1)
  const sections = taxonomy.nodes.filter(node => node.level === 2)
  const leaves = taxonomy.nodes.filter(node => node.level === 3)
  const [expanded, setExpanded] = useState<Set<string>>(() => new Set(roots.map(node => node.nodeKey)))
  const [selectedKey, setSelectedKey] = useState('')
  const [query, setQuery] = useState('')
  const [editTitle, setEditTitle] = useState('')
  const [rollbackId, setRollbackId] = useState(0)
  const [confirmRollback, setConfirmRollback] = useState(false)
  const selected = leaves.find(node => node.nodeKey === selectedKey)
  const selectedEstimate = mastery.nodes.find(node => node.nodeKey === selectedKey)
  useEffect(() => { setEditTitle(selected?.title ?? '') }, [selectedKey, selected?.title])
  const latestAdjustment = taxonomy.adjustments?.find(item => item.nodeKey === selectedKey && !item.revertedAt)
  const matches = useMemo(() => {
    const normalized = query.trim().toLowerCase()
    if (!normalized) return []
    return [...taxonomy.nodes].filter(node => `${node.title} ${node.summary} ${node.nodeKey}`.toLowerCase().includes(normalized)).slice(0, 12)
  }, [query, taxonomy.nodes])

  useEffect(() => {
    if (!focusTarget) return
    const target = leaves.find(node => node.nodeKey === focusTarget.nodeId)
    if (target) {
      setSelectedKey(target.nodeKey)
      if (target.parentKey) setExpanded(current => new Set([...current, target.parentKey!]))
    }
    onFocusConsumed?.()
  }, [focusTarget?.nonce])

  const toggle = (key: string) => setExpanded(current => {
    const next = new Set(current)
    if (next.has(key)) next.delete(key); else next.add(key)
    return next
  })
  const focusNode = (node: KnowledgeTaxonomyNode) => {
    setSelectedKey(node.nodeKey)
    if (node.parentKey) setExpanded(current => new Set([...current, node.parentKey!]))
  }

  return <section className="surface knowledge-tree-surface">
    <div className="knowledge-tree-toolbar"><div><h2>知识分类树</h2><p>仅展开学科与大板块标题；圆点保留真实知识节点，未测不计入掌握分母。</p></div><label className="graph-search">搜索节点<input value={query} onChange={event => setQuery(event.target.value)} placeholder="标题、别名或节点标识" /></label></div>
    {query && <div className="graph-search-results">{matches.length ? matches.map(node => <button key={`${node.level}-${node.nodeKey}`} onClick={() => focusNode(node)}><span>{node.level === 1 ? '学科' : node.level === 2 ? '板块' : '知识点'}</span><strong>{node.title}</strong><small>{node.nodeKey}</small></button>) : <p>没有匹配节点，当前树未改变。</p>}</div>}
    <div className="knowledge-tree-legend"><span><i className="node-dot mastered" />已掌握</span><span><i className="node-dot learning" />已测未掌握</span><span><i className="node-dot untested" />未测</span><span><i className="node-dot pending" />待归位</span></div>
    {roots.map(root => <div className="tree-subject" key={root.nodeKey}>
      <button className="tree-subject-title" onClick={() => toggle(root.nodeKey)} aria-expanded={expanded.has(root.nodeKey)}><span className="tree-branch-icon">⌘</span><strong>{root.title}</strong><small>{sections.filter(section => section.parentKey === root.nodeKey).length} 个大板块</small></button>
      {expanded.has(root.nodeKey) && <div className="tree-section-grid">{sections.filter(section => section.parentKey === root.nodeKey).map(section => {
        const children = leaves.filter(node => node.parentKey === section.nodeKey)
        const summary = mastery.sections.find(item => item.nodeKey === section.nodeKey)
        return <article className={`tree-section ${selected?.parentKey === section.nodeKey ? 'selected' : ''}`} key={section.nodeKey}>
          <button className="tree-section-heading" onClick={() => toggle(section.nodeKey)} aria-expanded={expanded.has(section.nodeKey)}><strong>{section.title}</strong><span>{section.title === '拾贝' ? `待归位 ${summary?.pendingCount ?? children.length} 个` : summary?.masteryPercent === null || !summary ? '未测' : `${summary.masteryPercent}%`}</span><small>{section.title !== '拾贝' && summary ? `已测 ${summary.measuredCount}/${summary.totalCount}` : '等待分类'}</small></button>
          {expanded.has(section.nodeKey) && <div className="tree-leaf-cluster">{children.map(node => <button key={node.nodeKey} className={`node-dot ${statusOf(node, mastery)} ${selectedKey === node.nodeKey ? 'selected' : ''}`} title={`${node.title} · 点击查看详情`} aria-label={`查看知识点 ${node.title}`} aria-pressed={selectedKey === node.nodeKey} onClick={() => focusNode(node)} />)}{!children.length && <p className="form-help">该板块暂无三级知识点。</p>}</div>}
        </article>
      })}</div>}
    </div>)}
    {selected && <aside className="knowledge-node-drawer"><div className="node-detail-top"><Badge tone={selectedEstimate?.status === 'mastered' ? 'green' : selectedEstimate?.status === 'learning' ? 'amber' : 'neutral'}>{selectedEstimate?.status === 'mastered' ? '已掌握' : selectedEstimate?.status === 'learning' ? '已测未掌握' : selected.status === 'pending_review' ? '待归位' : '未测'}</Badge><Button variant="ghost" size="sm" onClick={() => setSelectedKey('')}>关闭</Button></div><h2>{selected.title}</h2><p className="tree-node-path">{roots.find(root => root.nodeKey === sections.find(section => section.nodeKey === selected.parentKey)?.parentKey)?.title} / {sections.find(section => section.nodeKey === selected.parentKey)?.title}</p><p>{selected.summary || '暂无节点摘要。'}</p><div className="node-evidence-grid"><span>掌握估计<strong>{selectedEstimate?.mastery === null || !selectedEstimate ? '未测' : `${Math.round(selectedEstimate.mastery * 100)}%`}</strong></span><span>有效证据<strong>{selectedEstimate?.evidenceCount ?? 0} 条</strong></span><span>来源<strong>{selected.source}</strong></span></div><p className="form-help">掌握估计只基于新作答，不代表永久不忘或能解出所有难题。</p><Button size="sm" onClick={() => onOpenNetwork(taxonomy.planId, selected.nodeKey)}>展开题目网络</Button><details className="taxonomy-editor"><summary>调整与回滚</summary><label>节点标题<input value={editTitle} onChange={event => setEditTitle(event.target.value)} /></label><Button size="sm" disabled={!editTitle.trim() || editTitle === selected.title} onClick={() => void onAdjust(selected.nodeKey, editTitle.trim())}>保存调整</Button>{latestAdjustment && <Button variant="ghost" size="sm" onClick={() => void onUndo(latestAdjustment.id)}>撤销最近调整</Button>}{taxonomy.snapshots?.length ? <><label>历史快照<select value={rollbackId} onChange={event => setRollbackId(Number(event.target.value))}><option value={0}>选择要恢复的状态</option>{taxonomy.snapshots.map(snapshot => <option key={snapshot.id} value={snapshot.id}>v{snapshot.version} · {new Date(snapshot.createdAt).toLocaleString()}</option>)}</select></label><Button variant="secondary" size="sm" disabled={!rollbackId} onClick={() => setConfirmRollback(true)}>回滚到所选快照</Button></> : null}</details></aside>}
    <ConfirmDialog open={confirmRollback} onClose={() => setConfirmRollback(false)} onConfirm={() => { setConfirmRollback(false); void onRollback(rollbackId) }} title="回滚整棵知识树？" description="将直接恢复所选快照，之后的分类调整会被替换；当前状态会先另存为快照，原始作答证据不会改变。" confirmLabel="确认回滚" />
  </section>
}
