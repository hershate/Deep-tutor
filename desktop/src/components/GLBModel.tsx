import { useEffect, useRef, useState } from 'react'
import type { ReactNode } from 'react'
import * as THREE from 'three'
import { OrbitControls } from 'three/addons/controls/OrbitControls.js'
import { createModelLoader } from '../game/modelLoader'
import type { QingqueLod } from '../game/qingqueAssets'
import { qingqueModelScale, qingqueViewMetrics } from '../game/qingqueScene'

type LodMode = 'auto' | 0 | 1 | 2
type Transform = { x: number; y: number; z: number; scale: number }

type Props = {
  title: string
  resourceId: string
  heightM: number
  lods: QingqueLod[]
  fallback?: ReactNode
  allowTransform?: boolean
  compact?: boolean
  className?: string
}

export default function GLBModel({ title, resourceId, heightM, lods, fallback, allowTransform = false, compact = false, className = '' }: Props) {
  const container = useRef<HTMLDivElement>(null)
  const controlsRef = useRef<OrbitControls | null>(null)
  const lodRef = useRef<THREE.LOD | null>(null)
  const modeRef = useRef<LodMode>('auto')
  const applyModeRef = useRef<() => void>(() => {})
  const transformRef = useRef<() => void>(() => {})
  const [loading, setLoading] = useState(true)
  const [error, setError] = useState('')
  const [mode, setMode] = useState<LodMode>('auto')
  const [currentLod, setCurrentLod] = useState<0 | 1 | 2>(0)
  const [visible, setVisible] = useState(true)
  const [transform, setTransform] = useState<Transform>({ x: 0, y: 0, z: 0, scale: 1 })
  const transformStateRef = useRef(transform)
  const visibleRef = useRef(visible)
  transformStateRef.current = transform
  visibleRef.current = visible

  useEffect(() => {
    const host = container.current
    if (!host) return
    let disposed = false
    let frame = 0
    let renderer: THREE.WebGLRenderer
    try {
      renderer = new THREE.WebGLRenderer({ antialias: true, alpha: true, powerPreference: 'high-performance' })
    } catch {
      setLoading(false)
      setError('当前环境无法创建 WebGL 渲染器，已保留静态封面。')
      return
    }
    setLoading(true)
    setError('')
    setMode('auto')
    modeRef.current = 'auto'
    setVisible(true)
    setTransform({ x: 0, y: 0, z: 0, scale: 1 })

    renderer.setPixelRatio(Math.min(window.devicePixelRatio || 1, 2))
    renderer.outputColorSpace = THREE.SRGBColorSpace
    renderer.toneMapping = THREE.ACESFilmicToneMapping
    renderer.toneMappingExposure = 1.05
    renderer.setClearColor(0x000000, 0)
    renderer.domElement.tabIndex = 0
    renderer.domElement.setAttribute('aria-label', `${title} 三维模型，可拖动旋转、滚轮缩放`)
    host.appendChild(renderer.domElement)

    const scene = new THREE.Scene()
    const view = qingqueViewMetrics(heightM)
    const camera = new THREE.PerspectiveCamera(38, 1, view.near, view.far)
    camera.position.set(...view.cameraPosition)
    const controls = new OrbitControls(camera, renderer.domElement)
    controls.enableDamping = true
    controls.dampingFactor = 0.08
    controls.minDistance = view.minDistance
    controls.maxDistance = view.maxDistance
    controls.target.set(0, view.targetY, 0)
    controls.listenToKeyEvents(renderer.domElement)
    controls.update()
    controls.saveState()
    controlsRef.current = controls

    scene.add(new THREE.HemisphereLight(0xdceeff, 0x1b2b3a, 2.2))
    const keyLight = new THREE.DirectionalLight(0xffffff, 2.8)
    keyLight.position.set(3, 5, 4)
    scene.add(keyLight)
    const rimLight = new THREE.DirectionalLight(0x8fc9f4, 1.5)
    rimLight.position.set(-4, 2, -3)
    scene.add(rimLight)
    const grid = new THREE.GridHelper(view.gridSize, 20, 0x7394ae, 0x9db8ca)
    ;(grid.material as THREE.Material).transparent = true
    ;(grid.material as THREE.Material).opacity = 0.22
    scene.add(grid)

    const lod = new THREE.LOD()
    lodRef.current = lod
    scene.add(lod)
    const applyMode = () => {
      lod.autoUpdate = modeRef.current === 'auto'
      if (modeRef.current !== 'auto') {
        lod.children.forEach((child, index) => { child.visible = index === modeRef.current })
        setCurrentLod(modeRef.current as 0 | 1 | 2)
      }
    }
    applyModeRef.current = applyMode
    const applyTransform = () => {
      const current = transformStateRef.current
      lod.position.set(current.x, current.y, current.z)
      lod.scale.setScalar(current.scale)
      lod.visible = visibleRef.current
    }
    transformRef.current = applyTransform
    applyTransform()

    const resize = () => {
      const width = Math.max(1, host.clientWidth)
      const height = Math.max(1, host.clientHeight)
      renderer.setSize(width, height, false)
      camera.aspect = width / height
      camera.updateProjectionMatrix()
    }
    const observer = new ResizeObserver(resize)
    observer.observe(host)
    resize()

    const animate = () => {
      frame = 0
      if (disposed || document.hidden || !inViewport) return
      controls.update()
      if (lod.autoUpdate) {
        lod.update(camera)
        const level = Math.max(0, lod.getCurrentLevel()) as 0 | 1 | 2
        setCurrentLod(current => current === level ? current : level)
      }
      renderer.render(scene, camera)
      frame = requestAnimationFrame(animate)
    }
    let inViewport = true
    const resume = () => {
      if (!disposed && !document.hidden && inViewport && frame === 0) frame = requestAnimationFrame(animate)
    }
    const pause = () => {
      cancelAnimationFrame(frame)
      frame = 0
    }
    const onVisibility = () => { if (document.hidden) pause(); else resume() }
    const intersection = new IntersectionObserver(entries => {
      inViewport = entries[0]?.isIntersecting ?? true
      if (inViewport) resume(); else pause()
    }, { rootMargin: '80px' })
    intersection.observe(host)
    document.addEventListener('visibilitychange', onVisibility)

    const loader = createModelLoader()
    Promise.all(lods.map(async spec => {
      const gltf = await loader.loadAsync(spec.url)
      const root = gltf.scene
      const bounds = new THREE.Box3().setFromObject(root)
      const size = bounds.getSize(new THREE.Vector3())
      const center = bounds.getCenter(new THREE.Vector3())
      const scale = qingqueModelScale(heightM, size.y)
      root.scale.setScalar(scale)
      root.position.set(-center.x * scale, -bounds.min.y * scale, -center.z * scale)
      root.traverse(object => {
        if (object instanceof THREE.Mesh) {
          object.castShadow = false
          object.receiveShadow = false
        }
      })
      return { spec, root }
    })).then(models => {
      if (disposed) {
        for (const model of models) disposeObject(model.root)
        return
      }
      for (const model of models.sort((a, b) => a.spec.lod - b.spec.lod)) {
        lod.addLevel(model.root, view.lodDistances[model.spec.lod])
      }
      applyMode()
      applyTransform()
      renderer.render(scene, camera)
      setLoading(false)
      resume()
    }).catch(cause => {
      if (!disposed) {
        setLoading(false)
        setError(`GLB 加载失败：${cause instanceof Error ? cause.message : String(cause)}`)
      }
    })

    return () => {
      disposed = true
      cancelAnimationFrame(frame)
      intersection.disconnect()
      document.removeEventListener('visibilitychange', onVisibility)
      observer.disconnect()
      controls.dispose()
      disposeObject(scene)
      renderer.dispose()
      renderer.forceContextLoss()
      renderer.domElement.remove()
      controlsRef.current = null
      lodRef.current = null
      applyModeRef.current = () => {}
      transformRef.current = () => {}
    }
  }, [resourceId])

  useEffect(() => { transformRef.current() }, [transform, visible])

  const chooseMode = (next: LodMode) => {
    modeRef.current = next
    setMode(next)
    applyModeRef.current()
  }

  return <div className={`model-component ${compact ? 'model-component-compact' : ''} ${className}`}>
    {!compact && <div className="model-toolbar">
      <div><strong>{title}</strong><code>{resourceId}</code></div>
      <div className="model-lod-buttons" aria-label="模型细节级别">
        {lods.length > 1 && (['auto', 0, 1, 2] as LodMode[]).map(item => <button key={item} type="button" className={mode === item ? 'active' : ''} aria-pressed={mode === item} onClick={() => chooseMode(item)}>{item === 'auto' ? '自动 LOD' : `LOD${item}`}</button>)}
        <button type="button" onClick={() => controlsRef.current?.reset()}>复位视角</button>
      </div>
    </div>}
    <div className="model-viewport" ref={container}>
      {loading && <div className="model-loading" role="status">{fallback}<span className="model-loading-note">三维预览加载中…</span></div>}
      {error && <div className="model-error" role="alert">{fallback}<span>{error}</span></div>}
    </div>
    {!compact && <div className="model-status"><span>{lods.length > 1 ? `当前 LOD${currentLod} · 滚轮缩放会触发自动切换` : '独立技能模型 · 静态资源'}</span><span>接入高度 {heightM.toFixed(2)} 米 · 原点底部中心 · +Y 向上 / +Z 正面</span></div>}
    {allowTransform && !compact && <div className="model-transform">
      <button type="button" className={!visible ? 'active' : ''} aria-pressed={!visible} onClick={() => setVisible(current => !current)}>{visible ? '隐藏技能模型' : '显示技能模型'}</button>
      {(['x', 'y', 'z'] as const).map(axis => <label key={axis}>{axis.toUpperCase()} 位移 {transform[axis].toFixed(2)}<input type="range" min="-1" max="1" step="0.01" value={transform[axis]} onChange={event => setTransform(current => ({ ...current, [axis]: Number(event.target.value) }))} /></label>)}
      <label>缩放 {transform.scale.toFixed(2)}×<input type="range" min="0.25" max="2.5" step="0.05" value={transform.scale} onChange={event => setTransform(current => ({ ...current, scale: Number(event.target.value) }))} /></label>
      <button type="button" onClick={() => { setVisible(true); setTransform({ x: 0, y: 0, z: 0, scale: 1 }) }}>复位变换</button>
    </div>}
  </div>
}

function disposeObject(root: THREE.Object3D) {
  const geometries = new Set<THREE.BufferGeometry>()
  const materials = new Set<THREE.Material>()
  const textures = new Set<THREE.Texture>()
  root.traverse(object => {
    if (!(object instanceof THREE.Mesh)) return
    geometries.add(object.geometry)
    const entries = Array.isArray(object.material) ? object.material : [object.material]
    for (const material of entries) {
      materials.add(material)
      for (const value of Object.values(material)) {
        if (value instanceof THREE.Texture) textures.add(value)
      }
    }
  })
  for (const texture of textures) texture.dispose()
  for (const material of materials) material.dispose()
  for (const geometry of geometries) geometry.dispose()
}
