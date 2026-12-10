import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import type { MutableRefObject } from 'react'
import { getCurrentWebview } from '@tauri-apps/api/webview'
import { AlertTriangle, ArrowLeft, ArrowRight, BookOpen, Brain, Check, CheckCircle2, ChevronRight, Circle, Clipboard, Clock3, CloudUpload, File, FileText, Globe2, Hash, LoaderCircle, RefreshCw, Route, ShieldCheck, Sparkles, Square, Trash2, Upload, Zap } from '../components/icons'
import type { PageId, GeneratorDraft } from '../data'
import { Badge, Button, ConfirmDialog, IconButton, Modal, ProgressBar, SectionHeader } from '../components/UI'
import SharePlanDialog from '../components/SharePlanDialog'
import ExportCenter from '../components/ExportCenter'
import { localShareUrl } from '../backend/sharing'
import { backend, backendErrorMessage, isCancelRace, onBackendEvent, deltaThrottle, reportBackendError } from '../backend/client'
import { importMaterialPaths, summarizeMaterialImport } from '../backend/materialImport'
import type { LearningCheckName, LearningGraph, LearningPlan, Material, ProviderRequest } from '../backend/client'
import { webBackend } from '../backend/web'
import { usageBackend } from '../backend/usage'
import { mediaBackend } from '../backend/media'
import { clampToBytes, utf8Bytes } from '../limits'
// P-107：资料状态色调与 Library 页同源——原先本页只区分 parsed/staged，
// failed/degraded/queued/parsing/cancelling 全落 neutral，与资料库的
// 红色失败口径不一致
import { materialTone } from '../status'

const phaseNames = ['辅助资料（可选）', '澄清目标', '实时生成', '确认方案']
const sourceTabs = ['文件上传', '纯文本', 'URL 抓取', '浏览器剪藏']
const regenerationNames: Record<number, string> = { 2: '知识图谱', 3: '阶段设计', 4: '资源检索', 5: '学习排期', 6: '五维校验' }
const validationNames: [LearningCheckName, string][] = [
  ['dependencyClosure', '依赖闭包'],
  ['difficultyStep', '难度阶梯'],
  ['cognitiveLoad', '认知负荷'],
  ['milestoneFeasibility', '里程碑可达'],
  ['gapAnalysis', '缺口分析'],
]
const statusNames: Record<string, string> = { pending: '等待', running: '处理中', done: '已完成', failed: '失败', cancelled: '已取消', interrupted: '已中断' }
const planStatusNames: Record<string, string> = { running: '正在生成', cancelling: '正在取消', done: '已生成', degraded: '降级交付', failed: '生成失败', cancelled: '已取消', interrupted: '已中断' }
const parsedStatuses = ['parsed', 'degraded']
const materialStatusNames: Record<string, string> = { staged: '已暂存', queued: '等待解析', parsing: '解析中', parsed: '已解析', degraded: '部分解析', failed: '解析失败', cancelling: '正在取消', cancelled: '已取消', metadata_only: '仅元数据' } // 78#1：与 Library/后端状态表统一叫法 // 66#1：补 cancelling（Library 页同表完备）

function localDeadline() {
  const date = new Date()
  date.setDate(date.getDate() + 30)
  return `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, '0')}-${String(date.getDate()).padStart(2, '0')}`
}

// P-085：本地今天——日期输入的 min 下界与提交前校验共用同一口径，
// 过去日期不再静默放行（排期从今天起算，过去截止日必然生成降级方案）
function localToday() {
  const date = new Date()
  return `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, '0')}-${String(date.getDate()).padStart(2, '0')}`
}

export default function PlanGenerator({ onNavigate, notify, draftRef, aiEnabled = true }: { onNavigate: (page: PageId) => void; notify: (message: string) => void; draftRef: MutableRefObject<GeneratorDraft | null>; aiEnabled?: boolean }) {
  // 150#7：草稿槽（App 持有）——「前往方舟智核」离页再回来时按此恢复
  // 输入，避免用户重写目标/基础与重勾资料
  const savedDraft = draftRef.current
  const restoredStep = savedDraft && savedDraft.step <= 1 ? savedDraft.step : null
  // 草稿恢复了输入步骤时，方案列表加载不得把步骤改回第 0 步或历史方案视图
  const restoredStepRef = useRef(restoredStep !== null)
  const [step, setStep] = useState(restoredStep ?? 0)
  const [materials, setMaterials] = useState<Material[]>([])
  const [selectedIds, setSelectedIds] = useState<number[]>(savedDraft?.selectedIds ?? [])
  const [plans, setPlans] = useState<LearningPlan[]>([])
  const [plan, setPlan] = useState<LearningPlan | null>(null)
  const [sourceTab, setSourceTab] = useState('文件上传')
  const [text, setText] = useState('')
  const [textTitle, setTextTitle] = useState('')
  const [url, setUrl] = useState('')
  const [goal, setGoal] = useState(savedDraft?.goal ?? '')
  const [level, setLevel] = useState(savedDraft?.level ?? '')
  const [minutes, setMinutes] = useState(savedDraft?.minutes ?? 45)
  const [deadline, setDeadline] = useState(() => savedDraft?.deadline || localDeadline())
  const [milestone, setMilestone] = useState(savedDraft?.milestone ?? '')
  const [milestoneDate, setMilestoneDate] = useState(savedDraft?.milestoneDate ?? '')
  const [error, setError] = useState('')
  const [busy, setBusy] = useState('')
  // 133#8：批量导入的进行中计数（按钮文案「正在导入 N/M…」）
  const [importCount, setImportCount] = useState('')
  const [lastEventId, setLastEventId] = useState<number | null>(null)
  const [liveRequest, setLiveRequest] = useState<ProviderRequest | null>(null)
  const [regenOpen, setRegenOpen] = useState(false)
  // 150#6：局部重生成的失败提示下沉到弹窗内——页面级横幅的层级低于
  // 打开中的模态遮罩（z-index 70），用户在弹窗里看不到任何反馈
  const [regenError, setRegenError] = useState('')
  const [regenScope, setRegenScope] = useState(3)
  const [shareOpen, setShareOpen] = useState(false)
  const [exportOpen, setExportOpen] = useState(false)
  // 37#3：拖入悬停时高亮 dropzone——导入本身由 App 全局拖放监听执行
  const [dragOver, setDragOver] = useState(false)
  // 37#2：删除资料同 Library 页口径——不可恢复操作，确认后再执行
  const [pendingDelete, setPendingDelete] = useState<number | null>(null)
  const planRef = useRef<LearningPlan | null>(null)
  // P-135：当前步骤 ref——事件回调里据此判断「用户是否已离开生成/结果步」。
  // 32#3 的守卫只按方案 id 过滤过期响应，未考虑用户主动回退到第 0/1 步
  // 填写新方案的情况
  const stepRef = useRef(step)
  const routeUpstreams = useRef<Record<string, string>>({})
  // P-059 复核：get_learning_plan 与 get_provider_chat 改为 async 后（命令体在
  // 阻塞线程执行），同一参数的并发读取不再按发起顺序返回——旧快照可能后到并
  // 覆盖新快照。两路读取各用一次序号，只有最后一次发起的读取可写入状态
  const planEventSeq = useRef(0)
  const liveChatSeq = useRef(0)
  const autoAdoptKey = useRef('')
  useEffect(() => { planRef.current = plan }, [plan])
  // 35#9 同款：useLayoutEffect 在提交后同步刷新——passive effect 有微任务
  // 窗口，步骤回退与事件到达交错时守卫会读到旧步骤
  useLayoutEffect(() => { stepRef.current = step }, [step])
  useEffect(() => {
    if (step !== 0 || sourceTab !== '文件上传') { setDragOver(false); return }
    let disposed = false
    let unlisten: (() => void) | undefined
    void getCurrentWebview().onDragDropEvent(event => {
      if (disposed) return
      setDragOver(event.payload.type === 'enter' || event.payload.type === 'over')
    }).then(remove => { if (disposed) remove(); else unlisten = remove })
      .catch(() => { /* 监听不可用时无高亮，导入不受影响 */ })
    return () => { disposed = true; unlisten?.() }
  }, [step, sourceTab])
  // 局部重生成上限由用量设置决定（默认 2，可配 1–3），与后端 regeneration_limit 一致。
  // 91#5：读取失败原先静默回退默认 2——配 3 的用户被提前禁用按钮、配 1 的
  // 用户看到剩余 2 点击才被后端拒绝；失败时禁用按钮并提供显式重试
  const [regenLimit, setRegenLimit] = useState(2)
  const [regenLimitFailed, setRegenLimitFailed] = useState(false)
  // 148#8：供应商前置提示——未配置档案时原先要到点「开始生成方案」才收到
  // provider_not_configured，导入/填表的前置成本已付出
  const [noProvider, setNoProvider] = useState(false)
  // 104#6：重试期间按钮禁用——原先无 busy 态可连点发出多个只读请求
  const [limitBusy, setLimitBusy] = useState(false)
  const loadRegenLimit = useCallback(() => {
    let active = true
    setLimitBusy(true)
    usageBackend.overview().then(data => { if (active) { setRegenLimit(data.settings.regenerationLimit); setRegenLimitFailed(false) } }).catch(() => { if (active) setRegenLimitFailed(true) }).finally(() => { if (active) setLimitBusy(false) })
    return () => { active = false }
  }, [])
  useEffect(() => { const dispose = loadRegenLimit(); return dispose }, [loadRegenLimit])
  useEffect(() => {
    let active = true
    void Promise.all([backend.getActiveProvider(), backend.getRoutingSettings()]).then(([activeId, settings]) => {
      if (!active) return
      const unavailable = settings.mode === 'aggregate'
        ? settings.aggregateDefault === null
        : settings.mode === 'routing'
          ? !settings.routes.plan?.providerId && activeId === null
          : activeId === null
      setNoProvider(unavailable)
    }).catch(() => {})
    return () => { active = false }
  }, [])

  // P-099 同型：事件驱动的只读拉取失败不得在页面顶部钉住红色横幅——
  // material.* 事件触发的节流刷新与 plan.started 触发的方案拉取都是
  // 只读路径，瞬时 database_busy/store_busy 由下一轮事件自愈
  // （与本页 :201/:215 的 getLearningPlan/getProviderChat 同口径）。
  // eventDriven=true 只用于事件路径；写操作后的刷新失败仍页面内提示，
  // 用户已付出操作成本，不能只留一条 toast
  const refreshMaterials = useCallback(async (eventDriven = false) => {
    try {
      const items = await backend.listMaterials()
      setMaterials(items)
      setSelectedIds(current => current.filter(id => items.some(material => material.id === id)))
    } catch (cause) {
      if (eventDriven) reportBackendError(cause)
      else setError(backendErrorMessage(cause))
    }
  }, [])
  const refreshPlans = useCallback(async () => {
    try {
      const items = await backend.listLearningPlans()
      setPlans(items)
      setPlan(current => current ? items.find(item => item.id === current.id) || null : items[0] || null)
      // 150#7：草稿恢复了输入步骤时不再回退到第 0 步
      if (!items.length && !restoredStepRef.current) setStep(0)
      return items
    } catch (cause) {
      setError(backendErrorMessage(cause))
      return []
    }
  }, [])
  // 51#8：用户切换历史方案同样需要序号守卫——事件路径已有 planRef（32#3），
  // 但快速选 A 再选 B 时两次 getLearningPlan 并发，A 后到仍会覆盖 setPlan+setStep
  const selectSeq = useRef(0)
  const selectPlan = useCallback(async (id: string) => {
    const ticket = ++selectSeq.current
    try {
      const next = await backend.getLearningPlan(id)
      if (ticket !== selectSeq.current) return
      setPlan(next)
      setStep(next.result ? 3 : 2)
      setLiveRequest(null)
      setError('')
    } catch (cause) {
      // P-099 同型：plan.started 事件与用户切换方案共用本读取路径——瞬时
      // database_busy/store_busy 不在页面顶部钉住红色横幅
      if (ticket === selectSeq.current) reportBackendError(cause)
    }
  }, [])

  useEffect(() => {
    void refreshMaterials()
    // 150#7：草稿恢复了输入步骤时保留该步骤，不跳到历史方案视图
    void refreshPlans().then(items => {
      if (restoredStepRef.current) { restoredStepRef.current = false; return }
      if (items[0]) setStep(items[0].result ? 3 : 2)
    })
    let disposed = false
    let unlisten: (() => void) | undefined
    const throttledFetch = deltaThrottle()
    // 32#17：批量导入时 material.* 逐文件事件合并为一次全量拉取
    const throttledMaterials = deltaThrottle()
    void onBackendEvent(event => {
      if (disposed) return
      if (event.kind.startsWith('material.')) throttledMaterials(() => void refreshMaterials(true))
      if (event.kind.startsWith('plan.')) {
        const id = event.payload.planId
        if (typeof id !== 'string') return
        if (!planRef.current && event.kind === 'plan.started') void selectPlan(id)
        if (planRef.current?.id === id) {
          setLastEventId(event.id)
          // P-059 复核：读命令异步化后并发响应可能乱序——序号守卫挡掉旧快照
          const ticket = ++planEventSeq.current
          void backend.getLearningPlan(id).then(next => {
            // 32#3：响应返回时用户可能已手动切换到历史方案——过期响应
            // 不得覆盖当前选择或强行拉回第 3 步
            if (disposed || ticket !== planEventSeq.current || planRef.current?.id !== next.id) return
            setPlan(next)
            // P-135：用户已回退到第 0/1 步填写新方案时，不得把视图拉回旧
            // 方案的结果页——草稿仍在组件状态里，但正在输入的视图被切走
            if (next.result && stepRef.current === 2) setStep(3)
          // P-099：事件驱动的只读拉取失败走 reportBackendError——瞬时
          // database_busy/store_busy 属争用，下一轮事件自愈，不在页面
          // 顶部钉住红色横幅（与 Practice/Projects 的同款 delta 拉取同口径）
          }).catch(reportBackendError)
        }
      }
      if (event.kind === 'provider.route_attempt' && typeof event.payload.requestId === 'string' && typeof event.payload.upstreamRequestId === 'string') {
        // failover 后 delta 携带 {requestId}-fN 上游 id：记录映射再对齐步骤的逻辑 id
        routeUpstreams.current[event.payload.upstreamRequestId] = event.payload.requestId
      }
      if (event.kind === 'provider.chat_delta') {
        const requestId = event.payload.requestId
        const logicalId = typeof requestId === 'string' ? routeUpstreams.current[requestId] ?? requestId : undefined
        const active = planRef.current?.steps.some(item => item.requestId === logicalId && item.status === 'running')
        if (active && typeof logicalId === 'string') {
          setLastEventId(event.id)
          // 多条 delta 合并为一次全量拉取，避免长回答期间逐条重放
          // P-068 复核：get_provider_chat 异步化后两次拉取可能乱序返回，
          // 旧输出会盖掉新输出（直播预览回退）——序号守卫只放行最后一次
          throttledFetch(() => {
            const ticket = ++liveChatSeq.current
            void backend.getProviderChat(logicalId).then(next => {
              if (ticket !== liveChatSeq.current) return
              setLiveRequest(next)
            }).catch(reportBackendError)
          })
        }
      }
    }).then(remove => { if (disposed) remove(); else unlisten = remove }).catch(reportBackendError)
    // 136#2：订阅链补 .catch，不留 unhandled rejection；
    // 113#1 同款：cancel 原先排在 return 之后是不可达死代码，移入 cleanup 生效
    return () => { disposed = true; unlisten?.(); throttledMaterials.cancel(); throttledFetch.cancel() }
  }, [refreshMaterials, refreshPlans, selectPlan])

  // 150#7：输入变化即写回 App 侧草稿槽——ref 写入不触发 App 重渲染，
  // 离页（「前往方舟智核」）再回来时按草稿恢复输入与资料勾选
  useEffect(() => {
    draftRef.current = { step, selectedIds, goal, level, minutes, deadline, milestone, milestoneDate }
  }, [draftRef, step, selectedIds, goal, level, minutes, deadline, milestone, milestoneDate])

  const selected = useMemo(() => materials.filter(material => selectedIds.includes(material.id) && mediaBackend.isText(material.kind)), [materials, selectedIds])
  const ready = selected.every(material => parsedStatuses.includes(material.status))
  const running = plan?.status === 'running' || plan?.status === 'cancelling'
  const graph: LearningGraph | undefined = plan?.artifacts.step2?.graph || plan?.result?.graph
  const totalTokens = plan?.steps.reduce((sum, item) => sum + (item.usage?.inputTokens || 0) + (item.usage?.outputTokens || 0), 0) || 0
  const currentRequestId = plan?.steps.find(item => item.status === 'running' && item.requestId)?.requestId || plan?.steps.filter(item => item.requestId).at(-1)?.requestId
  const liveOutput = liveRequest?.requestId === currentRequestId ? liveRequest : null
  const result = plan?.result || null

  const toggleMaterial = (id: number) => {
    const material = materials.find(item => item.id === id)
    if (!material) return
    if (!mediaBackend.isText(material.kind)) {
      notify('音视频与图片仅支持原件预览，不能作为文字模型的方案资料')
      return
    }
    if (selectedIds.includes(id)) { setSelectedIds(current => current.filter(item => item !== id)); return }
    if (selectedIds.length >= 8) { notify('每个方案最多选择 8 份资料'); return }
    // 51#8：updater 形态追加——导入循环逐个追加 selectedIds 期间勾选，不再以
    // 渲染闭包旧快照展开（原先会把刚导入的 id 抹掉、8 份额度被重置）
    setSelectedIds(current => current.includes(id) || current.length >= 8 ? current : [...current, id])
  }
  const selectImported = (id: number, warn = true) => {
    if (warn && !selectedIds.includes(id) && selectedIds.length >= 8) notify('方案最多选择 8 份资料；新增资料已保留在暂存列表，可取消部分选择后再选')
    setSelectedIds(current => current.includes(id) || current.length >= 8 ? current : [...current, id])
  }
  const importFiles = async () => {
    setBusy('files')
    setError('')
    try {
      const paths = await backend.openMaterialFiles()
      if (!paths) return
      // 19#5：分批与 ZIP 逐包口径收敛到共享导入通道（与资料库页/拖放一致）；
      // 133#8：按钮带 N/M 计数——大批量导入不再静默
      const { outcomes, skipped } = await importMaterialPaths(paths, (processed, total) => setImportCount(`${processed}/${total}`))
      // 154#8：统一摘要与页面内首个错误分别承载计数和修正依据。
      const addedIds = new Set(outcomes.flatMap(outcome => outcome.material && mediaBackend.isText(outcome.material.kind) && !selectedIds.includes(outcome.material.id) ? [outcome.material.id] : []))
      if (addedIds.size > 8 - selectedIds.length) notify('新增资料超过方案选择上限；仅选择前 8 份，其余资料保留在暂存列表')
      for (const outcome of outcomes) {
        if (outcome.material && mediaBackend.isText(outcome.material.kind)) selectImported(outcome.material.id, false)
      }
      const failures = outcomes.filter(outcome => outcome.error)
      const firstFailure = failures[0]
      notify(summarizeMaterialImport({ outcomes, skipped }))
      if (firstFailure?.error) {
        setError(`${firstFailure.fileName}：${firstFailure.error.code}：${firstFailure.error.message}${failures.length > 1 ? `；另有 ${failures.length - 1} 份失败，可在统一摘要中确认总数` : ''}`)
      }
      await refreshMaterials()
    } catch (cause) { setError(backendErrorMessage(cause)) } finally { setBusy(''); setImportCount('') }
  }
  const importText = async () => {
    if (!text.trim()) return
    setBusy('text')
    try {
      const result = await backend.importMaterialText(textTitle.trim() || `文本资料_${materials.length + 1}`, text)
      selectImported(result.material.id)
      setText('')
      setTextTitle('')
      await refreshMaterials()
      notify(result.deduplicated ? '内容哈希相同，已复用现有资料' : '文本已暂存到原生资料库')
    } catch (cause) { setError(backendErrorMessage(cause)) } finally { setBusy('') }
  }
  const importUrl = async (source?: string) => {
    const target = (source ?? url).trim()
    if (!target || busy) return
    setBusy('url')
    setError('')
    try {
      const result = await webBackend.import(target)
      selectImported(result.material.id)
      setUrl('')
      await refreshMaterials()
      notify(result.deduplicated ? `内容相同，已复用「${result.material.title}」` : `已抓取「${result.material.title}」并保存真实正文与来源`)
    } catch (cause) { setError(backendErrorMessage(cause)) } finally { setBusy('') }
  }
  const parseSelected = async () => {
    setBusy('parse')
    try {
      for (const material of selected) {
        if (!parsedStatuses.includes(material.status)) await backend.enqueueMaterialParse(material.id)
      }
      await refreshMaterials()
    } catch (cause) { setError(backendErrorMessage(cause)) } finally { setBusy('') }
  }
  const removeMaterial = async (id: number) => {
    try {
      await backend.deleteMaterial(id)
      setSelectedIds(current => current.filter(item => item !== id))
      await refreshMaterials()
    } catch (cause) { setError(backendErrorMessage(cause)) }
  }
  const start = async () => {
    if (!aiEnabled) {
      setNoProvider(true)
      setError('请先在方舟智核中配置并启用一个可用模型，再生成共育航线。')
      return
    }
    if (!goal.trim() || !level.trim() || !deadline || !ready) {
      setError(selected.length ? '请等待所选资料完成解析，并填写目标、当前基础与截止日期。' : '请填写目标、当前基础与截止日期；资料不是必选项。')
      return
    }
    // P-085：过去日期在提交前拦下——排期从今天起算，过去截止日或里程碑
    // 必然生成带降级标记的方案，白耗一轮真实模型调用
    const today = localToday()
    if (deadline < today) {
      setError('希望完成日期不能早于今天。')
      return
    }
    if (milestoneDate && milestoneDate < today) {
      setError('硬里程碑日期不能早于今天。')
      return
    }
    setBusy('start')
    setError('')
    try {
      // 76#5：区间钳制移到提交——onChange 即钳使「4」变 10、「45」变 105，两位数目标无法直接键入
      const dailyMinutes = Math.max(10, Math.min(600, minutes || 10))
      const next = await backend.startLearningPlan({ goal: goal.trim(), level: level.trim(), dailyMinutes, deadline, materialIds: selectedIds, milestone: milestone.trim() || null, milestoneDate: milestoneDate || null })
      setPlan(next)
      setPlans(current => [next, ...current.filter(item => item.id !== next.id)])
      setLiveRequest(null)
      setStep(2)
    } catch (cause) { setError(backendErrorMessage(cause)) } finally { setBusy('') }
  }
  const cancel = async () => {
    if (!plan) return
    setBusy('cancel')
    try { setPlan(await backend.cancelLearningPlan(plan.id)) } catch (cause) { if (!isCancelRace(cause)) setError(backendErrorMessage(cause)) } finally { setBusy('') }
  }
  const resume = async () => {
    if (!aiEnabled) { setError('请先在方舟智核中启用模型，再恢复生成；已有进度保持不变。'); return }
    if (!plan) return
    setBusy('resume')
    try {
      setPlan(await backend.resumeLearningPlan(plan.id))
      setStep(2)
      await refreshPlans()
    } catch (cause) { if (!isCancelRace(cause)) setError(backendErrorMessage(cause)) } finally { setBusy('') }
  }
  // 120#3：手动重读通道——事件通道停滞（订阅重建窗口/emit 失败）时进度
  // 卡死无自愈入口，而文案宣称「重新读取不会重复执行已完成请求」；
  // 幂等只读直调，与 plan.* 事件路径同一拉取语义
  const reread = async () => {
    if (!plan) return
    setBusy('reread')
    // P-059 复核：读命令异步化后并发读取可能乱序——序号守卫只放行最后一次
    const ticket = ++planEventSeq.current
    try {
      const next = await backend.getLearningPlan(plan.id)
      // 32#3：响应返回时用户可能已切换到其他方案
      if (ticket !== planEventSeq.current || planRef.current?.id !== next.id) return
      setPlan(next)
      if (next.result) setStep(3)
      setError('')
    } catch (cause) { setError(backendErrorMessage(cause)) } finally { setBusy('') }
  }
  const regenerate = async () => {
    if (!aiEnabled) { setRegenError('请先在方舟智核中启用模型，再发起局部重生成。'); return }
    if (!plan) return
    setBusy('regenerate')
    setRegenError('')
    try {
      setPlan(await backend.regenerateLearningPlan(plan.id, regenScope))
      setRegenOpen(false)
      setStep(2)
      notify(`已开始重跑「${regenerationNames[regenScope]}」及其下游步骤`)
    } catch (cause) { setRegenError(backendErrorMessage(cause)) } finally { setBusy('') }
  }
  const adopt = async () => {
    if (!plan) return
    autoAdoptKey.current = `${plan.id}:${plan.version}`
    setBusy('adopt')
    try {
      await backend.adoptLearningPlan(plan.id)
      // P-059 复核：读命令异步化后并发读取可能乱序——序号守卫只放行最后一次
      const ticket = ++planEventSeq.current
      const next = await backend.getLearningPlan(plan.id)
      if (ticket === planEventSeq.current) setPlan(next)
      notify(next.adoptedProjectId !== null ? `方案已采用，已创建项目 #${next.adoptedProjectId} 与原生学习任务` : '方案已采用，已创建原生学习任务')
      onNavigate('plan')
    } catch (cause) { setError(backendErrorMessage(cause)) } finally { setBusy('') }
  }
  useEffect(() => {
    if (!plan || !result || !['done', 'degraded'].includes(plan.status) || plan.adoptedProjectId !== null || step < 2 || busy) return
    const key = `${plan.id}:${plan.version}`
    if (autoAdoptKey.current === key) return
    autoAdoptKey.current = key
    void adopt()
  }, [plan, result, step, busy])

  return <div className="page generator-page">
    <div className="page-heading"><div><h1>生成共育航线</h1><p>资料先暂存，目标再澄清；每一步都由原生后端执行并保存。</p></div><div className="heading-actions"><select aria-label="查看历史方案" value={plan?.id || ''} onChange={event => { if (event.target.value) void selectPlan(event.target.value); else { setPlan(null); setStep(0) } }}><option value="">新建方案</option>{plans.map(item => <option key={item.id} value={item.id}>{item.id} · {item.goal.slice(0, 36)} · v{item.version}</option>)}</select><Badge tone="green"><ShieldCheck size={14} />原生任务与事件</Badge></div></div>
    {error && <div className="form-error" role="alert"><AlertTriangle size={16} />{error}<Button variant="ghost" size="sm" onClick={() => setError('')}>关闭</Button></div>}
    <div className="generator-stepper">{phaseNames.map((name, index) => <button key={name} className={`${step === index ? 'active' : ''} ${step > index ? 'done' : ''}`} onClick={() => { if (index < step) { stepRef.current = index; setStep(index) } }} disabled={index > step}><span>{step > index ? <Check size={15} /> : index + 1}</span><strong>{name}</strong>{index < 3 && <ChevronRight size={15} />}</button>)}</div>

    {step === 0 && <div className="generator-source-layout"><main className="surface source-workspace"><SectionHeader title="辅助资料（可选）" description="可添加文件、纯文本或网页；没有资料也能仅根据目标与当前基础制定计划。" action={<Badge tone="neutral">{selected.length} / 8 份已选择</Badge>} /><div className="source-tabs">{sourceTabs.map(item => <button className={sourceTab === item ? 'active' : ''} key={item} onClick={() => setSourceTab(item)}>{item === '文件上传' ? <Upload size={16} /> : item === '纯文本' ? <FileText size={16} /> : item === 'URL 抓取' ? <Globe2 size={16} /> : <Clipboard size={16} />}{item}</button>)}</div>
      {sourceTab === '文件上传' && <button type="button" className={dragOver ? 'source-dropzone is-drag-over' : 'source-dropzone'} onClick={() => void importFiles()} disabled={Boolean(busy)} aria-label="选择本地学习资料文件"><CloudUpload size={28} /><strong>选择本地学习资料，或将文件拖入窗口</strong>{/* P-108：<button> 的内容模型只允许 phrasing content——原先的块级 <p> 属无效 HTML，改用带类的 <span>（样式沿用原 .source-dropzone > p 规则） */}<span className="dropzone-line">PDF / DOCX / PPTX / EPUB / TXT / Markdown，单文件不超过 50 MB</span><span>文档由原生文本解析；音视频与图片仅作原件预览，不提供 OCR 或内容识别。ZIP 由 Rust 预检后逐项暂存。</span>{/* P-108：整块拖放区此前只有 pointer 光标与「选择本地学习资料」文案，区域本身无点击处理——改为真正的按钮（区域即文件选择入口），内部动作标记降级为非交互的视觉元素，避免嵌套可交互控件与重复打开文件对话框 */}<span className="btn btn-primary btn-md" aria-live="polite">{busy === 'files' ? <LoaderCircle size={16} className="spin" /> : <Upload size={16} />}{busy === 'files' ? `正在导入${importCount ? ` ${importCount}` : ''}…` : '选择文件'}</span></button>}
      {sourceTab === '纯文本' && <div className="source-text-input"><label>资料标题<input value={textTitle} maxLength={200} onChange={event => setTextTitle(clampToBytes(event.target.value, 200))} placeholder={`文本资料_${materials.length + 1}`} /></label><textarea rows={8} value={text} onChange={event => setText(clampToBytes(event.target.value, 500000))} placeholder="粘贴教材章节、课程提纲或已有笔记…" aria-label="纯文本资料正文" /><div><span>{utf8Bytes(text).toLocaleString()} / 500,000 字节</span><Button onClick={() => void importText()} disabled={!text.trim() || Boolean(busy)}>加入暂存</Button></div></div>}
      {sourceTab === 'URL 抓取' && <div className="source-url-input"><label>公开网页地址<div><Globe2 size={17} /><input value={url} maxLength={900} onChange={event => setUrl(clampToBytes(event.target.value, 900))} placeholder="https://example.com/chapter" /></div></label><p>仅抓取公网 HTTP/HTTPS HTML 或纯文本（按页面声明编码自动转码为 UTF-8）；逐次校验重定向并限制内容大小。保存的是实际提取正文与最终来源，不执行网页脚本。</p><Button onClick={() => void importUrl()} disabled={!url.trim() || Boolean(busy)}>{busy === 'url' ? <LoaderCircle size={16} className="spin" /> : <Globe2 size={16} />}抓取并暂存</Button></div>}
      {sourceTab === '浏览器剪藏' && <div className="clipper-panel"><Clipboard size={25} /><h3>粘贴剪藏文字</h3><p>旧浏览器扩展已停用。可在用户点击后读取剪贴板文本，再按纯文本资料导入原生资料库。</p><div><Button variant="secondary" onClick={async () => { try { setText(await navigator.clipboard.readText()); setSourceTab('纯文本') } catch { notify('无法读取剪贴板，请直接粘贴文本') } }}><Clipboard size={16} />读取剪贴板</Button></div></div>}
      <div className="parse-options"><label>解析深度<select value="fast" disabled><option value="fast">fast · 原生文本解析</option></select></label><span><Hash size={15} />SHA-256 内容去重</span><Button variant="secondary" onClick={() => void parseSelected()} disabled={!selected.length || Boolean(busy)}>确认并解析所选资料</Button></div>
    </main><aside className="surface staging-panel"><SectionHeader title="暂存与解析" description="状态来自 SQLite 与原生任务事件" /><div className="source-list">{materials.map(material => <div className="source-item" key={material.id}><input type="checkbox" aria-label={`选择${material.title}`} checked={selectedIds.includes(material.id)} disabled={!material.originalAvailable || !mediaBackend.isText(material.kind)} title={!material.originalAvailable ? '原件不可用（已清理或丢失），不能参与生成' : !mediaBackend.isText(material.kind) ? '模型只处理文本类资料；音视频与图片不参与生成，仅作原件预览' : undefined} onChange={() => toggleMaterial(material.id)} /><span className="source-file-icon">{material.status === 'parsing' || material.status === 'queued' ? <LoaderCircle size={18} className="spin" /> : <File size={18} />}</span><div><strong>{material.title}</strong><span>{material.kind.toUpperCase()} · {material.size.toLocaleString()} 字节 · {material.progress}%</span><small>sha256:{material.sha256.slice(0, 16)}…</small>{material.sourceUrl && <small>来源：{material.sourceUrl}</small>}{material.warning && <small>{material.warning}</small>}</div><Badge tone={materialTone(material.status)}>{materialStatusNames[material.status] || material.status}</Badge><IconButton label={`删除${material.title}`} onClick={() => setPendingDelete(material.id)}><Trash2 size={15} /></IconButton></div>)}{!materials.length && <p>尚未添加资料。可直接继续填写目标，也可添加文件或粘贴文本。</p>}</div><div className="staging-bottom"><span>{selected.filter(material => parsedStatuses.includes(material.status)).length} / {selected.length} 份已就绪</span><Button onClick={() => setStep(1)} disabled={!ready}>{selected.length ? '继续澄清目标' : '无资料，直接制定计划'}<ArrowRight size={16} /></Button></div></aside></div>}

    {step === 1 && <div className="clarify-layout"><section className="surface clarify-form">{(!aiEnabled || noProvider) && <div className="capacity-warning" role="alert"><AlertTriangle size={18} /><div><strong>尚未选择可用模型供应商</strong><p>开始生成会真实调用模型。请先添加并启用供应商；首个启用档案会自动成为默认项。</p><Button variant="secondary" size="sm" onClick={() => onNavigate('providers')}>前往方舟智核</Button></div></div>}<SectionHeader title="先确认目标，再开始生成" description="这些结构化输入会直接覆盖模型对时间、水平与里程碑的猜测。" /><div className="form-stack"><label>我想学会什么？<textarea rows={3} maxLength={1000} value={goal} onChange={event => setGoal(clampToBytes(event.target.value, 1000))} placeholder="例如：掌握贝叶斯定理，并能应用到简单分类问题" /></label><label>我的当前基础<textarea rows={3} maxLength={1000} value={level} onChange={event => setLevel(clampToBytes(event.target.value, 1000))} placeholder="例如：会计算基本概率，但没接触过条件概率" /></label><div className="form-grid"><label>每日可投入（分钟）<input type="number" min={10} max={600} value={minutes} onChange={event => setMinutes(Math.round(Number(event.target.value) || 0))} /></label><label>希望完成日期<input type="date" min={localToday()} title="不能早于今天" value={deadline} onChange={event => setDeadline(event.target.value)} /></label></div><label>里程碑说明（可选）<input maxLength={1000} value={milestone} onChange={event => setMilestone(clampToBytes(event.target.value, 1000))} placeholder="例如：完成一次综合测验" /></label><label>硬里程碑日期（可选）<input type="date" min={localToday()} title="不能早于今天" value={milestoneDate} onChange={event => setMilestoneDate(event.target.value)} /></label><div className="clarify-summary"><Brain size={19} /><div><strong>排期与校验规则</strong><p>目标为 3–6 个渐进阶段，每阶段建议 3–6 个节点。设置硬里程碑日期后，最后阶段必须在此前完成，否则明确标记未满足。</p></div></div><div className="generator-actions"><Button variant="secondary" onClick={() => setStep(0)}><ArrowLeft size={16} />返回资料</Button><Button onClick={() => void start()} disabled={!aiEnabled || busy === 'start' || !ready}>{busy === 'start' ? <LoaderCircle size={16} className="spin" /> : <Sparkles size={17} />}开始生成方案</Button></div></div></section><aside className="surface clarify-side"><h3>实际执行方式</h3>{[['知识图谱', selected.length ? '真实模型生成，引用必须来自所选原文' : '依据目标与当前基础生成通用框架，不伪造资料引用'],['阶段设计','检查依赖、难度与节点覆盖'],['资源检索','公开检索逐条实际抓取验证，失败时仅保留本地资料'],['排期校验','Rust 确定性排期，硬约束不通过会降级显示']].map(([name, desc], index) => <div key={name}><span>0{index + 1}</span><p><strong>{name}</strong>{desc}</p></div>)}</aside></div>}

    {step === 2 && <div className="generation-layout"><section className="surface generation-live">{plan ? <><div className="generation-status" aria-live="polite"><div><span className="live-indicator"><i />{running ? '原生实时事件' : planStatusNames[plan.status]}</span><h2>{running ? '正在构建你的学习方案' : planStatusNames[plan.status]}</h2><p>{lastEventId ? `事件 #${lastEventId}` : `最近保存：${new Date(plan.updatedAt).toLocaleString()}`} · 重新读取不会重复执行已完成请求</p></div><strong>{plan.progress}%</strong></div><ProgressBar value={plan.progress} srLabel={`方案生成进度 ${Math.round(plan.progress)}%`} /><div className="tool-run-list">{plan.steps.map(item => <div className={item.status === 'done' ? 'done' : item.status === 'running' ? 'running' : ''} key={item.index}><span>{item.status === 'done' ? <Check size={15} /> : item.status === 'running' ? <LoaderCircle size={15} className="spin" /> : <Circle size={15} />}</span><strong>{item.name}</strong><small>{statusNames[item.status] || item.status} · 第 {item.attempt} 次</small>{item.usage ? <code>{item.usage.inputTokens ?? '?'} → {item.usage.outputTokens ?? '?'} tok</code> : <code>原生步骤</code>}{item.latencyMs !== null && <small>{item.latencyMs} ms</small>}</div>)}</div><div className="generation-controls">{running ? <Button variant="secondary" onClick={() => void cancel()} disabled={plan.status === 'cancelling' || busy === 'cancel'}><Square size={16} />{plan.status === 'cancelling' ? '正在取消' : '取消生成'}</Button> : ['failed', 'cancelled', 'interrupted'].includes(plan.status) ? <Button onClick={() => void resume()} disabled={!aiEnabled || busy === 'resume'}><RefreshCw size={16} />从已保存步骤恢复</Button> : plan.result ? <Button onClick={() => setStep(3)}>{/* 120#2：done/degraded 回退到本步后，采用/局部重生成/导出/分享只在第 3 步——补回第 3 步的入口（stepper 前进仍按步序禁用） */}查看方案结果<ArrowRight size={16} /></Button> : null}{/* 120#3：事件停滞时的手动重读入口（幂等只读） */}<Button variant="secondary" onClick={() => void reread()} disabled={busy === 'reread'} title="重新读取不会重复执行已完成请求">{busy === 'reread' ? <LoaderCircle size={16} className="spin" /> : <RefreshCw size={16} />}{busy === 'reread' ? '正在读取…' : '重新读取'}</Button>{plan.error && <div className="form-error"><AlertTriangle size={16} />{plan.error.code}：{plan.error.message}{plan.error.code === 'invalid_persisted_plan' && '。该方案数据不完整，无法从此处恢复——请返回第一步重新生成或新建方案。'}</div>}</div><section className="native-stream-preview"><h3>真实模型增量</h3>{liveOutput ? <><pre className="native-chat-output">{liveOutput.output || '等待模型返回答案…'}</pre>{liveOutput.reasoning && <details><summary>查看独立保存的推理内容</summary><pre className="native-chat-output">{liveOutput.reasoning}</pre></details>}</> : <p>等待当前模型步骤产生真实输出。</p>}</section></> : <div className="provider-empty"><Sparkles size={25} /><h2>尚未创建学习方案</h2><p>返回辅助资料与目标步骤，填写目标后开始；资料可选。</p><Button onClick={() => setStep(0)}>返回资料输入</Button></div>}</section><aside className="surface generation-preview"><SectionHeader title="部分方案预览" description="只展示已经持久化的产物。" /><div className="preview-metrics"><div><strong>{graph?.nodes.length || 0}</strong><span>知识节点</span></div><div><strong>{plan?.artifacts.step3?.stages.length || result?.stages.length || 0}</strong><span>学习阶段</span></div><div><strong>{totalTokens.toLocaleString()}</strong><span>真实 tokens</span></div></div>{plan?.artifacts.step3?.stages.map(stage => <div className="partial-outline" key={stage.id}><span>{stage.title}</span><p>{stage.nodeIds.map(id => graph?.nodes.find(node => node.id === id)?.title || id).join(' → ')}</p></div>)}{plan?.artifacts.step5 && <div className="cost-ledger"><Clock3 size={15} />{plan.artifacts.step5.schedule.startDate} 至 {plan.artifacts.step5.schedule.endDate} · 每日 {plan.dailyMinutes} 分钟</div>}<div className="cost-ledger"><Zap size={15} />Token 来自上游用量；不计算虚构费用，取消与失败也保留真实记录。</div></aside></div>}

    {step === 3 && result && plan && <div className="plan-result"><section className="result-banner"><div>{plan.status === 'done' ? <CheckCircle2 size={28} /> : <AlertTriangle size={28} />}<div><h2>{plan.status === 'done' ? '学习方案已生成，可以采用。' : '方案已生成，但存在需要复核的降级项。'}</h2><p>版本 v{plan.version} · {plan.adoptedProjectId ? `已采用到项目 #${plan.adoptedProjectId}` : '尚未采用'} · {plan.providerId} · 真实产物已落盘</p></div></div><Badge tone={plan.status === 'done' ? 'green' : 'amber'}>{planStatusNames[plan.status]}</Badge></section>{result.warnings.length > 0 && <div className="capacity-warning"><AlertTriangle size={18} /><div><strong>需要复核</strong>{result.warnings.map(warning => <p key={warning}>{warning}</p>)}</div></div>}<div className="result-grid"><main><section className="surface result-stages"><SectionHeader title="渐进学习路径" description={`${result.schedule.startDate} 至 ${result.schedule.endDate} · 每日 ${plan.dailyMinutes} 分钟`} action={<Button variant="secondary" size="sm" onClick={() => { if (regenLimitFailed) { loadRegenLimit(); return } setRegenError(''); setRegenOpen(true) }} disabled={plan.adoptedProjectId !== null || running || limitBusy || (plan.version > regenLimit && !regenLimitFailed)} title={regenLimitFailed ? '重生成配额读取失败，点击重试' : undefined}><RefreshCw size={15} className={limitBusy ? 'spin' : undefined} />{limitBusy ? '正在读取配额…' : regenLimitFailed ? '配额读取失败，点击重试' : `局部重生成（剩余 ${Math.max(0, regenLimit - plan.version + 1)} 次）`}</Button>} />{result.stages.map((stage, index) => <div className="result-stage" key={stage.id}><span className="stage-index">0{index + 1}</span><div><h3>{stage.title}</h3><p>{stage.nodeIds.map(id => result.graph.nodes.find(node => node.id === id)?.title || id).join('、')}</p><small>{stage.minutes} 分钟 · {stage.startDate} 至 {stage.endDate} · 难度 {stage.difficulty}/5</small></div><Badge tone="neutral">阶段 {index + 1}</Badge></div>)}</section><section className="surface validation-panel"><SectionHeader title="五维校验" description="结构检查由 Rust 执行；里程碑与缺口由真实模型判断，降级项不会自动变成通过。" /><div className="validation-grid">{validationNames.map(([key, name]) => { const check = result.validation[key]; return <div key={key}>{check.status === 'pass' ? <Check size={16} /> : <AlertTriangle size={16} />}<span>{name}</span><Badge tone={check.status === 'pass' ? 'green' : check.status === 'warn' ? 'amber' : 'red'}>{check.status === 'pass' ? '通过' : check.status === 'warn' ? '警告' : '未通过'}</Badge>{check.details && <small>{check.details}</small>}</div>})}</div>{result.validation.fixes.length > 0 && <div className="capacity-warning"><AlertTriangle size={18} /><div><strong>修复建议</strong>{result.validation.fixes.map(fix => <p key={fix}>{fix}</p>)}</div></div>}</section></main><aside><section className="surface result-resources"><SectionHeader title="筛选后的资源" description="本地资料与已实际抓取验证的公开网页。" />{result.resources.items.map(item => <button key={item.materialId} onClick={() => onNavigate('library')}><BookOpen size={17} /><div><strong>{item.title}</strong><span>本地资料 · 内容哈希已校验</span></div><ChevronRight size={15} /></button>)}{(result.resources.externalSearch.results ?? []).map(item => <button key={item.url} disabled={Boolean(busy)} onClick={() => void importUrl(item.url)}><Globe2 size={17} /><div><strong>{item.title}</strong><span>{item.url} · 已实际抓取验证{busy === 'url' ? ' · 正在导入' : ' · 点击导入'}</span></div><ChevronRight size={15} /></button>)}<p>{result.resources.externalSearch.reason}</p></section><section className="surface result-actions"><Button onClick={() => void adopt()} disabled={plan.adoptedProjectId !== null || busy === 'adopt'}>{plan.adoptedProjectId ? '已采用' : '采用此方案'}<ArrowRight size={16} /></Button><Button variant="secondary" onClick={() => setExportOpen(true)}>导出方案</Button><Button variant="ghost" onClick={() => setShareOpen(true)}>创建只读分享</Button></section></aside></div></div>}
    <Modal open={regenOpen} onClose={() => { setRegenError(''); setRegenOpen(false) }} title="局部重生成"><div className="form-stack"><p className="regen-description">保留已确认资料与目标，旧版本会保留。仅重跑所选步骤及其下游；已采用的方案不能直接改写。</p><label>重生成范围<select value={regenScope} onChange={event => setRegenScope(Number(event.target.value))}>{Object.entries(regenerationNames).map(([id, name]) => <option key={id} value={id}>{name}</option>)}</select></label><div className="modal-callout"><Route size={17} />「{regenerationNames[regenScope]}」及其下游将使用新的真实模型请求与排期。</div>{regenError && <div className="form-error" role="alert"><AlertTriangle size={16} />{regenError}</div>}<Button onClick={() => void regenerate()} disabled={!aiEnabled || busy === 'regenerate'}><RefreshCw size={16} />确认局部重生成</Button></div></Modal>
    <ExportCenter open={exportOpen} onClose={() => setExportOpen(false)} notify={notify} initialPlanId={plan?.id} />
    <SharePlanDialog open={shareOpen} onClose={() => setShareOpen(false)} notify={notify} initialPlanId={plan?.id} onPreview={token => { window.history.replaceState(null, '', localShareUrl(token)); setShareOpen(false); onNavigate('shared') }} />
    {/* 144#2：确认文案与后端真实行为一致（126#3 的 Library 修正漏了本入口）——
        两个入口调用同一 delete_material，被引用资料会被 material_in_use 拒绝，
        原先承诺「引用会失效」与实际结果相反 */}
    <ConfirmDialog open={pendingDelete !== null} onClose={() => setPendingDelete(null)} onConfirm={() => { const id = pendingDelete; setPendingDelete(null); if (id !== null) void removeMaterial(id) }} title="删除这份资料？" description="将同时删除资料记录与可用原件文件；若资料已被学习方案、Wiki 问答或项目版本引用，将无法删除（原文证据受保护）；未被引用时此操作不可恢复。" confirmLabel="确认删除" busy={false} />
  </div>
}
