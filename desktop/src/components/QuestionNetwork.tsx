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

export default function QuestionNetworkView({ target, onTargetConsumed }: { target?: Target | null; onTargetConsumed?: () => void }) {
  const host = useRef<HTMLDivElement>(null)
  const sceneRef = useRef<{
    scene: THREE.Scene; camera: THREE.PerspectiveCamera; renderer: THREE.WebGLRenderer; controls: OrbitControls; nodes: Map<string, SceneNode>; positions: Map<string, THREE.Vector3>; network: QuestionNetwork
  } | null>(null)
  const [network, setNetwork] = useState<QuestionNetwork | null>(null)
  const [error, setError] = useState('')
  const [selectedId, setSelectedId] = useState('')
  const [query, setQuery] = useState('')
  const [listMode, setListMode] = useState(false)
  const [reducedMotion] = useState(() => window.matchMedia('(prefers-reduced-motion: reduce)').matches)
  const selected = network?.nodes.find(node => node.id === selectedId)
  const selectedEdge = network?.edges.find(edge => edge.to === selectedId || edge.from === selectedId)
  const expandedIds = useMemo(() => {
    if (!network || !selectedId) return new Set(network?.nodes.map(node => node.id) ?? [])
    const visible = new Set<string>([network.center.id, selectedId])
    let current = selectedId
    while (current) {
      const parent = network.edges.find(edge => edge.kind === 'contains' && edge.to === current)
      if (!parent) break
      visible.add(parent.from)
      current = parent.from
    }
    network.edges.filter(edge => edge.kind === 'contains' && edge.from === selectedId).forEach(edge => visible.add(edge.to))
    return visible
  }, [network, selectedId])
  const matches = useMemo(() => network?.nodes.filter(node => `${node.title} ${node.nodeKey}`.toLowerCase().includes(query.trim().toLowerCase())).slice(0, 12) ?? [], [network, query])

  useEffect(() => {
    let alive = true
    setError('')
    const targetParams = target?.questionId ? { questionId: target.questionId } : target?.bankItemId ? { bankItemId: target.bankItemId } : target?.planId && target.nodeId ? { focusPlanId: target.planId, focusNodeKey: target.nodeId } : {}
    void practiceBankBackend.questionNetwork({ ...targetParams, limit: 200 }).then(result => {
      if (!alive) return
      setNetwork(result)
      setSelectedId(target?.nodeId ? `${target.planId}:${target.nodeId}` : result.nodes[0]?.id ?? '')
      onTargetConsumed?.()
    }).catch(cause => { if (alive) setError(backendErrorMessage(cause)) })
    return () => { alive = false }
  }, [target?.nonce, target?.questionId, target?.bankItemId, target?.planId, target?.nodeId])

  useEffect(() => {
    if (!network || !host.current || listMode) return
    let disposed = false
    let frame = 0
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
    const centerGeometry = new THREE.SphereGeometry(0.34, 24, 16)
    const center = new THREE.Mesh(centerGeometry, new THREE.MeshStandardMaterial({ color: 0xf1c75b, roughness: 0.5 }))
    scene.add(center)
    const centerLabel = label(network.center.prompt)
    centerLabel.position.set(0, 0.7, 0); scene.add(centerLabel)
    for (const node of network.nodes) {
      const size = node.level === 1 ? 0.28 : node.level === 2 ? 0.21 : 0.14
      const mesh = new THREE.Mesh(new THREE.SphereGeometry(size, 18, 12), new THREE.MeshStandardMaterial({ color: color(node), roughness: 0.58 }))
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
      const from = edge.from === network.center.id ? new THREE.Vector3() : positions.get(edge.from)!

      const to = positions.get(edge.to)
      if (!to) continue
      const geometry = new THREE.BufferGeometry().setFromPoints([from, to])
      const material = edge.verified === false
        ? new THREE.LineDashedMaterial({ color: 0x94a3b8, dashSize: 0.15, gapSize: 0.1, transparent: true, opacity: 0.65 })
        : new THREE.LineBasicMaterial({ color: edge.kind === 'assesses' ? 0xf1c75b : edge.kind === 'contains' ? 0x4f83a8 : 0x9b8afb, transparent: true, opacity: edge.kind === 'contains' ? 0.45 : 0.72 })
      const line = new THREE.Line(geometry, material)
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
    renderer.domElement.addEventListener('pointerdown', onPointer)
    const resize = () => {
      const width = Math.max(1, host.current!.clientWidth); const height = Math.max(1, host.current!.clientHeight)
      renderer.setSize(width, height, false); camera.aspect = width / height; camera.updateProjectionMatrix()
    }
    const observer = new ResizeObserver(resize); observer.observe(host.current); resize()
    let inViewport = true
    const animate = () => {
      frame = 0
      if (disposed || document.hidden || !inViewport) return
      controls.update(); renderer.render(scene, camera); frame = requestAnimationFrame(animate)
    }
    const resume = () => { if (!disposed && !document.hidden && inViewport && frame === 0) frame = requestAnimationFrame(animate) }
    const pause = () => { cancelAnimationFrame(frame); frame = 0 }
    const onVisibility = () => { if (document.hidden) pause(); else resume() }
    const intersection = new IntersectionObserver(entries => { inViewport = entries[0]?.isIntersecting ?? true; if (inViewport) resume(); else pause() }, { rootMargin: '60px' })
    intersection.observe(host.current); document.addEventListener('visibilitychange', onVisibility); resume()
    sceneRef.current = { scene, camera, renderer, controls, nodes: sceneNodes, positions, network }
    return () => {
      disposed = true; pause(); intersection.disconnect(); document.removeEventListener('visibilitychange', onVisibility)
      observer.disconnect(); controls.dispose(); renderer.domElement.removeEventListener('pointerdown', onPointer)
      scene.traverse(object => {
        if (object instanceof THREE.Mesh || object instanceof THREE.Line || object instanceof THREE.Sprite) {
          object.geometry?.dispose()
          const materials = Array.isArray(object.material) ? object.material : [object.material]
          materials.forEach(material => { if (material.map) material.map.dispose(); material.dispose() })
        }
      })
      centerGeometry.dispose(); renderer.dispose(); renderer.forceContextLoss(); renderer.domElement.remove(); sceneRef.current = null
    }
  }, [network, listMode, reducedMotion])

  useEffect(() => {
    const current = sceneRef.current
    if (!current) return
    for (const [id, entry] of current.nodes) {
      entry.mesh.scale.setScalar(id === selectedId ? 1.65 : 1)
      entry.mesh.visible = expandedIds.has(id)
    }
    current.scene.traverse(object => { if (object instanceof THREE.Sprite && object.userData.nodeId) object.visible = expandedIds.has(object.userData.nodeId as string) })
    const position = current.positions.get(selectedId)
    if (position) {
      const offset = position.clone().normalize().multiplyScalar(4.2).add(new THREE.Vector3(0, 1.4, 0))
      if (reducedMotion) { current.camera.position.copy(position.clone().add(offset)); current.controls.target.copy(position) }
      else { current.camera.position.lerp(position.clone().add(offset), 0.45); current.controls.target.lerp(position, 0.55) }
      current.controls.update()
    }
  }, [selectedId, expandedIds])

  const resetCamera = () => {
    const current = sceneRef.current
    if (!current) return
    current.camera.position.set(0, 5, 12); current.controls.target.set(0, 0, 0); current.controls.update()
  }

  return <section className="surface question-network-surface">
    <div className="knowledge-tree-toolbar"><div><h2>题目知识网络</h2><p>{network?.totalRelations ?? 0} 条关联 · 题目只显示题干与关系，不公开答案或解析。</p></div><div className="heading-actions"><label className="graph-search">搜索节点<input value={query} onChange={event => setQuery(event.target.value)} placeholder="标题或节点标识" /></label><Button variant="secondary" size="sm" onClick={resetCamera}>复位视角</Button><Button variant="ghost" size="sm" onClick={() => setListMode(current => !current)}>{listMode ? '尝试三维' : '关系列表'}</Button></div></div>
    {query && <div className="graph-search-results">{matches.length ? matches.map(node => <button key={node.id} onClick={() => setSelectedId(node.id)}><span>{node.level === 1 ? '学科' : node.level === 2 ? '板块' : '知识点'}</span><strong>{node.title}</strong><small>{node.id}</small></button>) : <p>没有匹配节点，当前视角未改变。</p>}</div>}
    {error && <div className="form-error" role="alert">{error}<Button variant="ghost" size="sm" onClick={() => setError('')}>关闭</Button></div>}
    {!network && !error && <p className="form-help" role="status">正在读取真实题目关系…</p>}
    {network && !listMode && <div className="question-network-canvas" ref={host} />}
    {network && listMode && <div className="network-fallback-list">{network.nodes.map(node => <button key={node.id} className={selectedId === node.id ? 'active' : ''} onClick={() => setSelectedId(node.id)}><span className={`node-dot ${node.status}`} /><strong>{node.title}</strong><small>{node.planId} · {node.status}</small></button>)}</div>}
    {network && selected && <aside className="knowledge-node-drawer"><div className="node-detail-top"><Badge tone={selected.status === 'mastered' ? 'green' : selected.status === 'learning' ? 'amber' : 'neutral'}>{selected.status === 'mastered' ? '已掌握' : selected.status === 'learning' ? '已测未掌握' : selected.status === 'untested' ? '未测' : selected.status === 'archived' ? '历史节点' : selected.status}</Badge><Button variant="ghost" size="sm" onClick={() => setSelectedId('')}>关闭</Button></div><h2>{selected.title}</h2><p className="tree-node-path">{selected.planId} / {selected.nodeKey}</p>{selected.summary && <p>{selected.summary}</p>}<div className="node-evidence-grid"><span>掌握估计<strong>{selected.mastery == null ? '未测' : `${Math.round(selected.mastery * 100)}%`}</strong></span><span>有效证据<strong>{selected.evidenceCount ?? 0} 条</strong></span>{selectedEdge && <span>关联权重<strong>{Math.round(selectedEdge.weight * 100)}%</strong></span>}</div>{selectedEdge?.relationSource && <p className="form-help">关系来源：{selectedEdge.relationSource}{selectedEdge.verified === false ? ' · 低置信，仅展示' : ''}</p>}</aside>}
    {network && !selected && <div className="network-empty-hint"><Badge tone="neutral">点击节点查看详情</Badge><p className="form-help">搜索后放大目标并展开祖先与一层子节点；跨学科节点用完整方案 ID 区分。</p></div>}
    {network?.truncated && <p className="form-help">当前仅显示局部网络，可用游标继续展开，未隐藏掌握度分母。</p>}

  </section>
}
