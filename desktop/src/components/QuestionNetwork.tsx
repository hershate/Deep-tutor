import { useEffect, useMemo, useRef, useState } from 'react'
import * as THREE from 'three'
import { OrbitControls } from 'three/addons/controls/OrbitControls.js'
import { practiceBankBackend, type QuestionNetwork, type QuestionNetworkNode } from '../backend/practiceBank'
import { layout } from './questionNetworkLayout'
import { backendErrorMessage } from '../backend/client'
import { Badge, Button } from './UI'

type Target = { planId?: string; nodeId?: string; questionId?: number; bankItemId?: number; nonce?: number }
type SceneNode = { mesh: THREE.Mesh; node?: QuestionNetworkNode }


function color(node?: QuestionNetworkNode) {
  if (!node) return 0xf1c75b
  if (node.archived) return 0x4b5563
  if (node.status === 'mastered') return 0x2a9d8f
  if (node.status === 'learning') return 0x7c8794
  if (node.status === 'container') return 0x3b82f6
  return 0xb7c0ca
}

function label(text: string) {
  const canvas = document.createElement('canvas')
  canvas.width = 512; canvas.height = 96
  const context = canvas.getContext('2d')!
  context.fillStyle = 'rgba(248,250,252,0.94)'
  context.fillRect(0, 0, 512, 96)
  context.fillStyle = '#17243a'
  context.font = '500 34px sans-serif'
  context.textAlign = 'center'; context.textBaseline = 'middle'
  context.fillText(text.length > 18 ? `${text.slice(0, 17)}…` : text, 256, 48, 480)
  const texture = new THREE.CanvasTexture(canvas)
  const sprite = new THREE.Sprite(new THREE.SpriteMaterial({ map: texture, transparent: true, depthTest: false }))
  sprite.scale.set(2.5, 0.48, 1)
  return sprite
}

export default function QuestionNetworkView({ target, onTargetConsumed, onOpenTree }: { target?: Target | null; onTargetConsumed?: () => void; onOpenTree?: () => void }) {
  const host = useRef<HTMLDivElement>(null)
  const sceneRef = useRef<{
    scene: THREE.Scene; camera: THREE.PerspectiveCamera; renderer: THREE.WebGLRenderer; controls: OrbitControls; nodes: Map<string, SceneNode>; positions: Map<string, THREE.Vector3>; network: QuestionNetwork; invalidate: () => void; goal: { position: THREE.Vector3; lookAt: THREE.Vector3 } | null; focusLabel?: THREE.Sprite
  } | null>(null)
  const [network, setNetwork] = useState<QuestionNetwork | null>(null)
  const [error, setError] = useState('')
  const [notice, setNotice] = useState('')
  const [relationBusy, setRelationBusy] = useState(false)
  const [refreshKey, setRefreshKey] = useState(0)
  const [selectedId, setSelectedId] = useState('')
  const [query, setQuery] = useState('')
  const [listMode, setListMode] = useState(false)
  const [loadingMore, setLoadingMore] = useState(false)
  const [childLimits, setChildLimits] = useState<Record<string, number>>({})
  const [reducedMotion] = useState(() => window.matchMedia('(prefers-reduced-motion: reduce)').matches)
  const selected = network?.nodes.find(node => node.id === selectedId)
  const selectedCenter = Boolean(network && selectedId === network.center.id)
  const selectedEdge = network?.edges.find(edge => edge.to === selectedId || edge.from === selectedId)
  const expandedIds = useMemo(() => {
    if (!network || !selectedId || selectedId === network.center.id) return new Set([network?.center.id, ...(network?.nodes.map(node => node.id) ?? [])].filter(Boolean))
    const visible = new Set<string>([network.center.id, selectedId])
    let current = selectedId
    while (current) {
      const parent = network.edges.find(edge => edge.kind === 'contains' && edge.to === current)
      if (!parent) break
      visible.add(parent.from)
      current = parent.from
    }
    network.edges.filter(edge => edge.kind === 'contains' && edge.from === selectedId).slice(0, childLimits[selectedId] ?? 24).forEach(edge => visible.add(edge.to))
    return visible
  }, [network, selectedId, childLimits])
  const matches = useMemo(() => network?.nodes.filter(node => `${node.title} ${node.nodeKey} ${node.planId} ${(node.path ?? []).join(' ')} ${(node.aliases ?? []).join(' ')}`.toLowerCase().includes(query.trim().toLowerCase())).slice(0, 12) ?? [], [network, query])

  useEffect(() => {
    let alive = true
    setError('')
    const targetParams = target?.questionId ? { questionId: target.questionId } : target?.bankItemId ? { bankItemId: target.bankItemId } : target?.planId && target.nodeId ? { focusPlanId: target.planId, focusNodeKey: target.nodeId } : {}
    void practiceBankBackend.questionNetwork({ ...targetParams, limit: 200 }).then(result => {
      if (!alive) return
      setNetwork(result)
      setSelectedId(target?.nodeId ? `${target.planId}:${target.nodeId}` : '')
      onTargetConsumed?.()
    }).catch(cause => { if (alive) setError(backendErrorMessage(cause)) })
    return () => { alive = false }
  }, [target?.nonce, target?.questionId, target?.bankItemId, target?.planId, target?.nodeId, refreshKey])

  useEffect(() => {
    if (!network || !host.current || listMode) return
    let disposed = false
    let frame = 0
    let inViewport = true
    let renderer: THREE.WebGLRenderer
    try { renderer = new THREE.WebGLRenderer({ antialias: true, alpha: true }) } catch { setListMode(true); return }
    renderer.setPixelRatio(Math.min(window.devicePixelRatio || 1, 2))
    renderer.setClearColor(0x071526, 1)
    host.current.appendChild(renderer.domElement)
    renderer.domElement.setAttribute('aria-label', '题目知识三维网络，拖动旋转，点击节点查看详情')
    renderer.domElement.tabIndex = 0
    const scene = new THREE.Scene()
    const camera = new THREE.PerspectiveCamera(42, 1, 0.1, 100)
    camera.position.set(0, 5, 12)
    const controls = new OrbitControls(camera, renderer.domElement)
    controls.enableDamping = !reducedMotion
    controls.dampingFactor = 0.1
    controls.minDistance = 3; controls.maxDistance = 30
    scene.add(new THREE.AmbientLight(0xffffff, 1.6))
    const light = new THREE.DirectionalLight(0xffffff, 2.4); light.position.set(4, 8, 6); scene.add(light)
    const positions = layout(network)
    const sceneNodes = new Map<string, SceneNode>()
    const center = new THREE.Mesh(new THREE.OctahedronGeometry(0.38), new THREE.MeshStandardMaterial({ color: 0xf1c75b, roughness: 0.5 }))
    center.userData.nodeId = network.center.id
    scene.add(center); sceneNodes.set(network.center.id, { mesh: center })
    const centerLabel = label(network.center.prompt)
    centerLabel.position.set(0, 0.7, 0); scene.add(centerLabel)
    for (const node of network.nodes) {
      const size = node.level === 1 ? 0.32 : node.level === 2 ? 0.23 : 0.15
      const geometry = node.level === 1 ? new THREE.OctahedronGeometry(size) : node.level === 2 ? new THREE.BoxGeometry(size, size, size) : node.status === 'untested' ? new THREE.TorusGeometry(size, 0.035, 8, 16) : new THREE.SphereGeometry(size, 18, 12)
      const mesh = new THREE.Mesh(geometry, new THREE.MeshStandardMaterial({ color: color(node), roughness: 0.58 }))
      mesh.position.copy(positions.get(node.id) ?? new THREE.Vector3())
      mesh.userData.nodeId = node.id
      scene.add(mesh); sceneNodes.set(node.id, { mesh, node })
      if (node.level <= 2) {
        const sprite = label(node.title)
        sprite.userData.nodeId = node.id
        sprite.position.copy(mesh.position).add(new THREE.Vector3(0, size + 0.34, 0))
        scene.add(sprite)
      }
    }
    for (const edge of network.edges) {
      const from = edge.from === network.center.id ? new THREE.Vector3() : positions.get(edge.from)
      const to = positions.get(edge.to)
      if (!from || !to) continue
      const geometry = new THREE.BufferGeometry().setFromPoints([from, to])
      const material = edge.verified === false
        ? new THREE.LineDashedMaterial({ color: 0x94a3b8, dashSize: 0.15, gapSize: 0.1, transparent: true, opacity: 0.65 })
        : new THREE.LineBasicMaterial({ color: edge.kind === 'assesses' || edge.kind === 'focus' ? 0xf1c75b : edge.kind === 'contains' ? 0x4f83a8 : 0x9b8afb, transparent: true, opacity: edge.kind === 'contains' ? 0.45 : 0.72 })
      const line = new THREE.Line(geometry, material)
      line.userData.edge = edge
      if (material instanceof THREE.LineDashedMaterial) line.computeLineDistances()
      scene.add(line)
    }
    const raycaster = new THREE.Raycaster()
    const pointer = new THREE.Vector2()
    const onPointer = (event: PointerEvent) => {
      const rect = renderer.domElement.getBoundingClientRect()
      pointer.set((event.clientX - rect.left) / rect.width * 2 - 1, -(event.clientY - rect.top) / rect.height * 2 + 1)
      raycaster.setFromCamera(pointer, camera)
      const hit = raycaster.intersectObjects([...sceneNodes.values()].map(entry => entry.mesh), false)[0]
      if (hit) setSelectedId(hit.object.userData.nodeId as string)
    }
    const invalidate = () => {
      if (disposed || document.hidden || !inViewport || frame !== 0) return
      frame = requestAnimationFrame(animate)
    }
    const animate = () => {
      frame = 0
      if (disposed || document.hidden || !inViewport) return
      const current = sceneRef.current
      let moving = controls.update()
      if (current?.goal) {
        camera.position.lerp(current.goal.position, reducedMotion ? 1 : 0.14)
        controls.target.lerp(current.goal.lookAt, reducedMotion ? 1 : 0.18)
        moving = true
        if (camera.position.distanceTo(current.goal.position) < 0.025) {
          camera.position.copy(current.goal.position); controls.target.copy(current.goal.lookAt); current.goal = null
        }
      }
      renderer.render(scene, camera)
      if (moving || current?.goal) invalidate()
    }
    const pause = () => { cancelAnimationFrame(frame); frame = 0 }
    const onVisibility = () => { if (document.hidden) pause(); else invalidate() }
    const onControlStart = () => { if (sceneRef.current) sceneRef.current.goal = null }
    const resize = () => {
      const width = Math.max(1, host.current!.clientWidth); const height = Math.max(1, host.current!.clientHeight)
      renderer.setSize(width, height, false); camera.aspect = width / height; camera.updateProjectionMatrix(); invalidate()
    }
    const onContextLost = (event: Event) => { event.preventDefault(); setListMode(true) }
    const observer = new ResizeObserver(resize); observer.observe(host.current)
    const intersection = new IntersectionObserver(entries => { inViewport = entries[0]?.isIntersecting ?? true; if (inViewport) invalidate(); else pause() }, { rootMargin: '60px' })
    intersection.observe(host.current)
    document.addEventListener('visibilitychange', onVisibility)
    controls.addEventListener('change', invalidate)
    controls.addEventListener('start', onControlStart)
    renderer.domElement.addEventListener('pointerdown', onPointer)
    renderer.domElement.addEventListener('webglcontextlost', onContextLost)
    sceneRef.current = { scene, camera, renderer, controls, nodes: sceneNodes, positions, network, invalidate, goal: null }
    resize()
    return () => {
      disposed = true; pause(); intersection.disconnect(); document.removeEventListener('visibilitychange', onVisibility)
      observer.disconnect(); controls.removeEventListener('change', invalidate); controls.removeEventListener('start', onControlStart); controls.dispose()
      renderer.domElement.removeEventListener('pointerdown', onPointer); renderer.domElement.removeEventListener('webglcontextlost', onContextLost)
      scene.traverse(object => {
        if (object instanceof THREE.Mesh || object instanceof THREE.Line || object instanceof THREE.Sprite) {
          object.geometry?.dispose()
          const materials = Array.isArray(object.material) ? object.material : [object.material]
          materials.forEach(material => { if (material.map) material.map.dispose(); material.dispose() })
        }
      })
      renderer.dispose(); renderer.forceContextLoss(); renderer.domElement.remove(); sceneRef.current = null
    }
  }, [network, listMode, reducedMotion])

  useEffect(() => {
    const current = sceneRef.current
    if (!current) return
    if (current.focusLabel) {
      current.scene.remove(current.focusLabel)
      current.focusLabel.geometry.dispose()
      current.focusLabel.material.map?.dispose()
      current.focusLabel.material.dispose()
      current.focusLabel = undefined
    }
    for (const [id, entry] of current.nodes) {
      entry.mesh.scale.setScalar(id === selectedId ? 1.65 : 1)
      entry.mesh.visible = expandedIds.has(id)
    }
    current.scene.traverse(object => {
      if (object instanceof THREE.Sprite && object.userData.nodeId) object.visible = expandedIds.has(object.userData.nodeId as string)
      if (object instanceof THREE.Line) {
        const edge = object.userData.edge as QuestionNetwork['edges'][number] | undefined
        if (!edge) return
        const inView = (edge.from === current.network.center.id || expandedIds.has(edge.from)) && expandedIds.has(edge.to)
        object.visible = inView && (!selectedId || edge.from === selectedId || edge.to === selectedId || edge.kind === 'contains')
      }
    })
    const position = selectedId === current.network.center.id ? new THREE.Vector3() : current.positions.get(selectedId)
    if (position) {
      const node = current.nodes.get(selectedId)?.node
      if (node?.level === 3) {
        const sprite = label(node.title)
        sprite.position.copy(position).add(new THREE.Vector3(0, 0.43, 0))
        current.scene.add(sprite); current.focusLabel = sprite
      }
      const offset = position.clone().normalize().multiplyScalar(4.2).add(new THREE.Vector3(0, 1.4, 0))
      current.goal = { position: position.clone().add(offset), lookAt: position.clone() }
      current.invalidate()
    }
  }, [selectedId, expandedIds])

  const resetCamera = () => {
    const current = sceneRef.current
    if (!current) return
    current.goal = { position: new THREE.Vector3(0, 5, 12), lookAt: new THREE.Vector3() }
    current.invalidate()
  }
  const loadMore = async () => {
    if (!network?.nextCursor || loadingMore) return
    setLoadingMore(true); setError('')
    try {
      const targetParams = target?.questionId ? { questionId: target.questionId } : target?.bankItemId ? { bankItemId: target.bankItemId } : target?.planId && target.nodeId ? { focusPlanId: target.planId, focusNodeKey: target.nodeId } : {}
      const next = await practiceBankBackend.questionNetwork({ ...targetParams, cursor: network.nextCursor, limit: 200 })
      setNetwork(current => {
        if (!current) return next
        const nodes = new Map(current.nodes.map(node => [node.id, node]))
        next.nodes.forEach(node => nodes.set(node.id, node))
        const edges = new Map(current.edges.map(edge => [`${edge.from}:${edge.to}:${edge.kind}`, edge]))
        next.edges.forEach(edge => edges.set(`${edge.from}:${edge.to}:${edge.kind}`, edge))
        return { ...next, nodes: [...nodes.values()], edges: [...edges.values()], totalRelations: Math.max(current.totalRelations, next.totalRelations) }
      })
    } catch (cause) { setError(backendErrorMessage(cause)) } finally { setLoadingMore(false) }
  }

  const updateRelation = async (verified: boolean) => {
    if (!network?.center.bankItemId || !selected || !selectedEdge || relationBusy) return
    setRelationBusy(true); setError(''); setNotice('')
    try {
      await practiceBankBackend.setRelationVerification(network.center.bankItemId, selected.planId, selected.nodeKey, verified)
      setNotice(verified ? '已确认题库关联；历史作答快照不变。' : '已移除题库关联；历史作答快照不变。')
      if (!verified) setSelectedId('')
      setRefreshKey(key => key + 1)
    } catch (cause) { setError(backendErrorMessage(cause)) } finally { setRelationBusy(false) }
  }

  return <section className="surface question-network-surface">
    <div className="knowledge-tree-toolbar"><div><h2>题目知识网络</h2><p>{network?.totalRelations ?? 0} 条关联 · 题目只显示题干与关系，不公开答案或解析。</p></div><div className="heading-actions">{onOpenTree && <Button variant="ghost" size="sm" onClick={onOpenTree}>返回分类树</Button>}<label className="graph-search">搜索节点<input value={query} onChange={event => setQuery(event.target.value)} placeholder="标题或节点标识" /></label><Button variant="secondary" size="sm" onClick={resetCamera}>复位视角</Button><Button variant="ghost" size="sm" onClick={() => setListMode(current => !current)}>{listMode ? '尝试三维' : '关系列表'}</Button></div></div>
    {query && <div className="graph-search-results">{matches.length ? matches.map(node => <button key={node.id} onClick={() => setSelectedId(node.id)}><span>{node.level === 1 ? '学科' : node.level === 2 ? '板块' : '知识点'}</span><strong>{node.title}</strong><small>{node.path?.join(' / ') || node.id}</small></button>) : <p>没有匹配节点，当前视角未改变。</p>}</div>}
    {error && <div className="form-error" role="alert">{error}<Button variant="ghost" size="sm" onClick={() => setError('')}>关闭</Button></div>}
    {notice && <p className="form-help" role="status">{notice}</p>}
    {!network && !error && <p className="form-help" role="status">正在读取真实题目关系…</p>}
    {network && <div className="knowledge-tree-legend"><span>金色：题目</span><span>蓝色：学科/板块</span><span>亮色：已掌握</span><span>实心灰：已测未掌握</span><span>空心：未测</span><span>虚线：低置信，仅展示</span></div>}
    {network && !listMode && <div className="question-network-canvas" ref={host} />}
    {network && listMode && <div className="network-fallback-list">{network.nodes.map(node => <button key={node.id} className={selectedId === node.id ? 'active' : ''} onClick={() => setSelectedId(node.id)}><span className={`node-dot ${node.status}`} /><strong>{node.title}</strong><small>{node.planId} · {node.status}</small></button>)}</div>}
    {network && selected && <aside className="knowledge-node-drawer"><div className="node-detail-top"><Badge tone={selected.status === 'mastered' ? 'green' : selected.status === 'learning' ? 'amber' : 'neutral'}>{selected.status === 'mastered' ? '已掌握' : selected.status === 'learning' ? '已测未掌握' : selected.status === 'untested' ? '未测' : selected.status === 'archived' ? '历史节点' : selected.status}</Badge><Button variant="ghost" size="sm" onClick={() => setSelectedId('')}>关闭</Button></div><h2>{selected.title}</h2><p className="tree-node-path">{selected.path?.join(' / ') || `${selected.planId} / ${selected.nodeKey}`}</p>{selected.summary && <p>{selected.summary}</p>}<div className="node-evidence-grid"><span>掌握估计<strong>{selected.mastery == null ? '未测' : selected.mastery < 0.95 && Math.round(selected.mastery * 100) >= 95 ? '约 95% · 尚未达到掌握判据' : `${Math.round(selected.mastery * 100)}%`}</strong></span><span>有效证据<strong>{selected.evidenceCount ?? 0} 条</strong></span>{selectedEdge && <span>关联权重<strong>{Math.round(selectedEdge.weight * 100)}%</strong></span>}</div>{selectedEdge?.relationSource && <p className="form-help">关系来源：{selectedEdge.relationSource}{selectedEdge.verified === false ? ' · 低置信，仅展示' : ''}</p>}{network.center.bankItemId && selectedEdge?.kind === 'assesses' && <div className="data-actions">{selectedEdge.verified === false && <Button variant="secondary" size="sm" disabled={relationBusy} onClick={() => void updateRelation(true)}>确认关联</Button>}<Button variant="ghost" size="sm" disabled={relationBusy} onClick={() => void updateRelation(false)}>移除关联</Button></div>}</aside>}
    {network && selectedCenter && <aside className="knowledge-node-drawer"><div className="node-detail-top"><Badge tone="green">{network.center.snapshot ? '题组关系快照' : '题库正本关系'}</Badge><Button variant="ghost" size="sm" onClick={() => setSelectedId('')}>关闭</Button></div><h2>{network.center.prompt}</h2><div className="node-evidence-grid"><span>题型<strong>{network.center.kind}</strong></span><span>难度<strong>{network.center.difficultyStar ? `${network.center.difficultyStar} 星` : '未标定'}</strong></span><span>难度来源<strong>{network.center.difficultySource ?? '题目快照'}</strong></span></div>{network.center.sourceRef && <p>来源：{network.center.sourceRef}</p>}{network.center.sourceLicense && <p>许可：{network.center.sourceLicense}</p>}<p className="form-help">这里只展示题干与关系，不公开答案或解析。{network.center.reviewStatus ? `复核状态：${network.center.reviewStatus}` : ''}</p></aside>}
    {network && selected && selected.level < 3 && network.edges.filter(edge => edge.kind === 'contains' && edge.from === selectedId).length > (childLimits[selectedId] ?? 24) && <Button variant="ghost" size="sm" onClick={() => setChildLimits(current => ({ ...current, [selectedId]: (current[selectedId] ?? 24) + 24 }))}>展开下级 +{network.edges.filter(edge => edge.kind === 'contains' && edge.from === selectedId).length - (childLimits[selectedId] ?? 24)}</Button>}
    {network && !selected && !selectedCenter && <div className="network-empty-hint"><Badge tone="neutral">点击节点查看详情</Badge><p className="form-help">搜索后放大目标并展开祖先与一层子节点；跨学科节点用完整方案 ID 区分。</p></div>}
    {network?.truncated && <div className="network-pagination"><p className="form-help">当前仅显示局部网络；继续展开会保留已查看的节点与关系。</p><Button variant="secondary" size="sm" disabled={!network.nextCursor || loadingMore} onClick={() => void loadMore()}>{loadingMore ? '正在读取…' : '继续展开'}</Button></div>}

  </section>
}
