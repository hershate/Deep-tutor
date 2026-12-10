import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { clampToBytes, MAX_PROVIDER_MODELS } from '../limits'
import { Activity, CheckCircle2, CircleAlert, Cloud, Copy, Download, Eye, EyeOff, FileJson, Gauge, Link2, ListFilter, LoaderCircle, LockKeyhole, Network, Plus, RefreshCw, Route, Search, Server, Settings2, ShieldCheck, Square, SquareArrowOutUpRight, Trash2, Upload, Zap } from '../components/icons'
import { Badge, Button, ConfirmDialog, IconButton, Modal, RevealExport, SectionHeader } from '../components/UI'
import ProviderRouting, { AggregateModels, ProviderRouteLogs, emptyRouting } from '../components/ProviderRouting'
import SyncPanel from '../components/SyncPanel'
import UsagePanel from '../components/UsagePanel'
import { backend, backendErrorMessage, deltaThrottle, isCancelRace, onBackendEvent, reportBackendError } from '../backend/client'
import { openExternalUrl } from '../backend/shell'
import { statusName } from '../status'
import type { ProviderExport, ProviderKind, ProviderProfile, ProviderProfileInput, ProviderProtocol, ProviderRequest, ProviderTestResult, ProviderRouteLog, RoutingSettings, CircuitSnapshot } from '../backend/client'

type Preset = { name: string; preset: string; kind: ProviderKind; protocol: ProviderProtocol; baseUrl: string; models: string[]; defaultModel: string; docs?: string }
type EditorForm = { name: string; preset: string; kind: ProviderKind; protocol: ProviderProtocol; baseUrl: string; models: string[]; defaultModel: string; key: string; note: string }
type View = '智核档案' | '智核调度' | '故障接续' | '智核配置' | '智核消耗'

const presets: Preset[] = [
  { name: 'DeepSeek', preset: 'deepseek', kind: '官方', protocol: 'OpenAI Chat', baseUrl: 'https://api.deepseek.com/v1', models: ['deepseek-chat', 'deepseek-reasoner'], defaultModel: 'deepseek-chat', docs: 'https://api-docs.deepseek.com/' },
  { name: 'Moonshot Kimi', preset: 'moonshot', kind: '官方', protocol: 'OpenAI Chat', baseUrl: 'https://api.moonshot.cn/v1', models: ['moonshot-v1-128k', 'kimi-k2-0711-preview'], defaultModel: 'moonshot-v1-128k', docs: 'https://platform.moonshot.cn/docs' },
  { name: 'Anthropic', preset: 'anthropic', kind: '官方', protocol: 'Anthropic Messages', baseUrl: 'https://api.anthropic.com', models: ['claude-sonnet-4-20250514', 'claude-3-5-haiku-latest'], defaultModel: 'claude-sonnet-4-20250514', docs: 'https://docs.anthropic.com/en/api/messages' },
  { name: 'OpenAI', preset: 'openai', kind: '官方', protocol: 'OpenAI Responses', baseUrl: 'https://api.openai.com/v1', models: ['gpt-4.1', 'gpt-4o-mini', 'o4-mini'], defaultModel: 'gpt-4.1', docs: 'https://platform.openai.com/docs/api-reference' },
  { name: 'Google Gemini', preset: 'gemini', kind: '官方', protocol: 'Gemini Native', baseUrl: 'https://generativelanguage.googleapis.com/v1beta', models: ['gemini-2.5-pro', 'gemini-2.0-flash'], defaultModel: 'gemini-2.0-flash', docs: 'https://ai.google.dev/gemini-api/docs' },
  { name: '通义千问', preset: 'qwen', kind: '官方', protocol: 'OpenAI Chat', baseUrl: 'https://dashscope.aliyuncs.com/compatible-mode/v1', models: ['qwen-plus', 'qwen-max'], defaultModel: 'qwen-plus' },
  { name: '智谱 GLM', preset: 'zhipu', kind: '官方', protocol: 'OpenAI Chat', baseUrl: 'https://open.bigmodel.cn/api/paas/v4', models: ['glm-4-plus', 'glm-4-air'], defaultModel: 'glm-4-plus' },
  { name: 'OpenRouter', preset: 'openrouter', kind: '兼容服务', protocol: 'OpenAI Chat', baseUrl: 'https://openrouter.ai/api/v1', models: ['openrouter/auto', 'openai/gpt-4o-mini', 'anthropic/claude-sonnet-4'], defaultModel: 'openrouter/auto', docs: 'https://openrouter.ai/docs' },
  { name: 'SiliconFlow 硅基流动', preset: 'siliconflow', kind: '兼容服务', protocol: 'OpenAI Chat', baseUrl: 'https://api.siliconflow.cn/v1', models: ['deepseek-ai/DeepSeek-V3', 'Qwen/Qwen2.5-72B-Instruct'], defaultModel: 'deepseek-ai/DeepSeek-V3' },
  { name: 'Mistral AI', preset: 'mistral', kind: '官方', protocol: 'OpenAI Chat', baseUrl: 'https://api.mistral.ai/v1', models: ['mistral-large-latest', 'mistral-small-latest'], defaultModel: 'mistral-large-latest' },
  { name: 'xAI Grok', preset: 'xai', kind: '官方', protocol: 'OpenAI Chat', baseUrl: 'https://api.x.ai/v1', models: ['grok-3', 'grok-3-mini'], defaultModel: 'grok-3' },
  { name: 'Groq', preset: 'groq', kind: '兼容服务', protocol: 'OpenAI Chat', baseUrl: 'https://api.groq.com/openai/v1', models: ['llama-3.3-70b-versatile', 'llama-3.1-8b-instant'], defaultModel: 'llama-3.3-70b-versatile' },
  { name: 'Azure OpenAI', preset: 'azure', kind: '官方', protocol: 'OpenAI Chat', baseUrl: 'https://YOUR-RESOURCE.openai.azure.com/openai/v1', models: ['YOUR-DEPLOYMENT'], defaultModel: 'YOUR-DEPLOYMENT', docs: 'https://learn.microsoft.com/azure/ai-services/openai/' },
  { name: 'OpenAI 兼容网关', preset: 'compatible', kind: '兼容服务', protocol: 'OpenAI Chat', baseUrl: 'https://api.example.com/v1', models: ['custom-chat-model'], defaultModel: 'custom-chat-model' },
  { name: 'Anthropic 兼容网关', preset: 'anthropic-compatible', kind: '兼容服务', protocol: 'Anthropic Messages', baseUrl: 'https://api.example.com', models: ['custom-claude-model'], defaultModel: 'custom-claude-model' },
  { name: 'Ollama', preset: 'ollama', kind: '本地模型', protocol: 'OpenAI Chat', baseUrl: 'http://127.0.0.1:11434/v1', models: ['qwen2.5:7b', 'llama3.1:8b', 'deepseek-r1:7b'], defaultModel: 'qwen2.5:7b', docs: 'https://github.com/ollama/ollama/blob/main/docs/api.md' },
  { name: 'LM Studio', preset: 'lmstudio', kind: '本地模型', protocol: 'OpenAI Chat', baseUrl: 'http://127.0.0.1:1234/v1', models: ['local-model'], defaultModel: 'local-model' },
  { name: 'vLLM / 私有部署', preset: 'vllm', kind: '本地模型', protocol: 'OpenAI Chat', baseUrl: 'http://127.0.0.1:8000/v1', models: ['private-model'], defaultModel: 'private-model' },
]
const emptyForm: EditorForm = { name: '', preset: '', kind: '官方', protocol: 'OpenAI Chat', baseUrl: '', models: [], defaultModel: '', key: '', note: '' }
// P-119：草稿为空或非法时的回退值——清空输入不再回弹成 1（想输 2 会得到 12）
const DEFAULT_MAX_TOKENS = 256
const MAX_TOKENS_LIMIT = 16384

function importedProfiles(data: unknown): ProviderProfileInput[] {
  const items = Array.isArray(data) ? data : (data as { providers?: unknown })?.providers
  if (!Array.isArray(items) || items.length > 200) throw new Error('invalid providers')
  return items.map(item => {
    if (!item || typeof item !== 'object') throw new Error('invalid provider')
    const value = item as Record<string, unknown>
    if (typeof value.name !== 'string' || typeof value.baseUrl !== 'string' || typeof value.defaultModel !== 'string') throw new Error('missing provider fields')
    const kind = value.kind || '兼容服务'
    const protocol = value.protocol || 'OpenAI Chat'
    if (!['官方', '兼容服务', '本地模型'].includes(String(kind)) || !['OpenAI Chat', 'OpenAI Responses', 'Anthropic Messages', 'Gemini Native'].includes(String(protocol))) throw new Error('unsupported provider')
    if (!Array.isArray(value.models) || value.models.some(model => typeof model !== 'string')) throw new Error('invalid models')
    return {
      name: value.name,
      preset: typeof value.preset === 'string' ? value.preset : 'custom',
      kind: kind as ProviderKind,
      protocol: protocol as ProviderProtocol,
      baseUrl: value.baseUrl,
      models: value.models,
      defaultModel: value.defaultModel,
      enabled: typeof value.enabled === 'boolean' ? value.enabled : true,
      note: typeof value.note === 'string' ? value.note : null,
    }
  })
}

export default function ProviderHub({ notify, embedded = false }: { notify: (message: string) => void; embedded?: boolean }) {
  const [profiles, setProfiles] = useState<ProviderProfile[]>([])
  const [activeId, setActiveId] = useState<string | null>(null)
  const [routing, setRouting] = useState<RoutingSettings>(emptyRouting)
  const [routeLogs, setRouteLogs] = useState<ProviderRouteLog[]>([])
  const [circuits, setCircuits] = useState<CircuitSnapshot[]>([])
  const [requestModel, setRequestModel] = useState('')
  const [loading, setLoading] = useState(true)
  const [pageError, setPageError] = useState('')
  const [view, setView] = useState<View>('智核档案')
  const [usageProviderId, setUsageProviderId] = useState('')
  const [usageModel, setUsageModel] = useState('')
  const [query, setQuery] = useState('')
  const [filter, setFilter] = useState('全部')
  const [editorOpen, setEditorOpen] = useState(false)
  const [editorStep, setEditorStep] = useState(0)
  const [editingId, setEditingId] = useState<string | null>(null)
  const [form, setForm] = useState<EditorForm>(emptyForm)
  const [formError, setFormError] = useState('')
  const [showKey, setShowKey] = useState(false)
  const [clearKey, setClearKey] = useState(false)
  // 134#4：编辑器未保存守卫——打开/保存时记录表单快照，关闭前比对（82#3
  // 范式）；API Key 输入框是最敏感长文本，误触遮罩/Esc 即整表单丢失
  const [formSnapshot, setFormSnapshot] = useState(JSON.stringify(emptyForm))
  const [discardOpen, setDiscardOpen] = useState(false)
  // 134#10：脱敏配置导出落盘路径——供「在资源管理器中显示」定位
  const [configExportPath, setConfigExportPath] = useState('')
  const [busy, setBusy] = useState('')
  const [testingId, setTestingId] = useState('')
  const [testingAll, setTestingAll] = useState(false)
  const stopAllRef = useRef(false)
  const [testStage, setTestStage] = useState('')
  const [importPreview, setImportPreview] = useState<ProviderProfileInput[] | null>(null)
  const [deepLinkOpen, setDeepLinkOpen] = useState(false)
  const [deepLink, setDeepLink] = useState('')
  const [configPreview, setConfigPreview] = useState<ProviderExport | null>(null)
  const [prompt, setPrompt] = useState('请用一句话说明贝叶斯定理。')
  // P-119：最大输出 tokens 改字符串草稿——原先是受控数字，每次 onChange 即时
  // Number() 并回写：清空输入时 Number('')=0 被 || 1 归一为 1 并立刻弹回「1」，
  // 继续键入会拼成 12/123（115#2 的预算与费率输入是同款修法：解析推迟到提交时）
  const [maxTokensDraft, setMaxTokensDraft] = useState('256')
  const [liveRequest, setLiveRequest] = useState<ProviderRequest | null>(null)
  const [streamBusy, setStreamBusy] = useState(false)
  const [streamError, setStreamError] = useState('')
  const requestIdRef = useRef('')
  const upstreamRequestIdRef = useRef('')
  const importRef = useRef<HTMLInputElement>(null)
  // 实际发请求用的 tokens 上限：草稿在提交时解析并钳制到 1..16384，
  // 清空草稿回落到默认值 256（不是 1）——避免输出被静默压到最小值
  const maxTokens = Math.max(1, Math.min(MAX_TOKENS_LIMIT, Math.floor(Number(maxTokensDraft) || DEFAULT_MAX_TOKENS)))

  // 76#8：次级面板序号守卫（51#2 家族补齐）——保存档案的在途刷新与
  // provider.* 事件触发的刷新并发时，旧响应后到不再拉回旧列表
  const refreshSeq = useRef(0)
  const refresh = useCallback(async () => {
    const ticket = ++refreshSeq.current
    try {
      const [items, active, settings, logs, circuitStates] = await Promise.all([backend.listProviderProfiles(), backend.getActiveProvider(), backend.getRoutingSettings(), backend.listProviderRouteLogs(), backend.listProviderCircuits()])
      if (ticket !== refreshSeq.current) return
      setProfiles(items)
      setActiveId(active)
      setRouting(settings)
      setRouteLogs(logs)
      setCircuits(circuitStates)
      setPageError('')
    } catch (error) {
      // 144#4：catch 补序号守卫（成功分支同款）——旧请求失败晚到不再覆盖
      // 新请求成功后的清错，数据已是新的却显示「读取失败」
      if (ticket === refreshSeq.current) setPageError(backendErrorMessage(error))
    } finally {
      setLoading(false)
    }
  }, [])

  const saveRouting = useCallback(async (settings: RoutingSettings): Promise<boolean> => {
    setBusy('routing')
    try {
      setRouting(await backend.saveRoutingSettings(settings))
      await refresh()
      return true
    } catch (error) {
      setPageError(backendErrorMessage(error))
      return false
    } finally { setBusy('') }
  }, [refresh])
  const changeMode = (mode: RoutingSettings['mode']) => {
    let next = { ...routing, mode }
    if (mode === 'aggregate' && !next.aggregateProviderIds.length) {
      const fallback = profiles.find(profile => profile.id === activeId && profile.enabled) ?? profiles.find(profile => profile.enabled)
      if (!fallback) { notify('请先添加并启用一个供应商档案'); return }
      next = { ...next, aggregateProviderIds: [fallback.id], aggregateDefault: fallback.id }
    }
    if (mode === 'aggregate' && !next.aggregateDefault) next.aggregateDefault = next.aggregateProviderIds[0]
    void saveRouting(next).then(saved => { if (saved) notify(mode === 'direct' ? '已启用当前供应商直连' : mode === 'routing' ? '已启用进程内任务路由，不监听 HTTP 端口' : '已启用聚合模型选择，不自动故障转移') })
  }

  useEffect(() => {
    void refresh()
    let disposed = false
    let unlisten: (() => void) | undefined
    // 03#4：每条 delta 都全量重放是 O(n²)——150ms 窗口内合并为一次拉取
    const throttledChatRefresh = deltaThrottle()
    // P-068 复核：读命令异步化后两次拉取可能乱序返回——序号守卫只放行最后
    // 一次，旧输出与旧错误都不再落到直播视图上
    let liveChatSeq = 0
    void onBackendEvent(event => {
      if (disposed) return
      if (event.kind === 'provider.route_attempt' && event.payload.requestId === requestIdRef.current && typeof event.payload.upstreamRequestId === 'string') upstreamRequestIdRef.current = event.payload.upstreamRequestId
      if (event.kind.startsWith('provider.') && !event.kind.startsWith('provider.chat_')) void refresh()
      if (event.kind.startsWith('provider.chat_')) {
        const requestId = event.payload.requestId
        if (typeof requestId === 'string' && (requestId === requestIdRef.current || requestId === upstreamRequestIdRef.current)) {
          throttledChatRefresh(() => {
            const ticket = ++liveChatSeq
            void backend.getProviderChat(requestId).then(request => {
              if (ticket !== liveChatSeq) return
              setLiveRequest(request)
            }).catch(error => { if (ticket === liveChatSeq) setStreamError(backendErrorMessage(error)) })
          })
        }
      }
    }).then(remove => {
      if (disposed) remove()
      else unlisten = remove
    }).catch(reportBackendError)
    // 136#2：订阅链补 .catch，不留 unhandled rejection；
    // 113#1 同款：cancel 原先排在 return 之后是不可达死代码——76#7 声称的
    // 「卸载取消」自引入起从未生效，移入 cleanup 生效
    return () => { disposed = true; unlisten?.(); throttledChatRefresh.cancel() }
  }, [refresh])

  // 预览键覆盖实际导出的全部非敏感字段；编辑地址、协议、模型名或路由后必须重读。
  const configKey = JSON.stringify({ view, activeId, routing, profiles })
  useEffect(() => {
    if (view !== '智核配置') return
    let current = true
    void backend.exportProviderConfig().then(config => { if (current) setConfigPreview(config) }).catch(error => { if (current) setPageError(backendErrorMessage(error)) })
    return () => { current = false }
  }, [configKey, view])

  const filtered = useMemo(() => profiles.filter(profile => (filter === '全部' || profile.kind === filter) && `${profile.name}${profile.baseUrl}${profile.models.join(' ')}`.toLowerCase().includes(query.toLowerCase())), [profiles, filter, query])
  const activeProfile = profiles.find(profile => profile.id === activeId)
  const requestModels = useMemo(() => {
    if (routing.mode === 'aggregate') return profiles.filter(profile => profile.enabled && routing.aggregateProviderIds.includes(profile.id)).flatMap(profile => profile.models)
    const provider = profiles.find(profile => profile.id === routing.routes.agent?.providerId && profile.enabled) ?? activeProfile
    return provider?.models ?? []
  }, [profiles, routing, activeProfile])
  useEffect(() => { setRequestModel(current => current && !requestModels.includes(current) ? '' : current) }, [requestModels])
  const canSend = routing.mode === 'aggregate'
    ? routing.aggregateProviderIds.length > 0
    : routing.mode === 'routing'
      ? Boolean(routing.routes.agent?.providerId || activeId)
      : Boolean(activeId)
  const toggleAggregate = (id: string) => {
    const included = routing.aggregateProviderIds.includes(id)
    if (included && routing.aggregateDefault === id) { notify('聚合默认供应商不能移出，请先更换默认项'); return }
    const aggregateProviderIds = included ? routing.aggregateProviderIds.filter(item => item !== id) : [...routing.aggregateProviderIds, id]
    void saveRouting({ ...routing, aggregateProviderIds, aggregateDefault: routing.aggregateDefault ?? aggregateProviderIds[0] ?? null })
  }
  const openAdd = () => {
    setEditingId(null)
    setEditorStep(0)
    setForm(emptyForm)
    setFormSnapshot(JSON.stringify(emptyForm))
    setFormError('')
    setTestStage('')
    setClearKey(false)
    setEditorOpen(true)
  }
  const choosePreset = (preset: Preset) => {
    setForm({ name: preset.name, preset: preset.preset, kind: preset.kind, protocol: preset.protocol, baseUrl: preset.baseUrl, models: preset.models, defaultModel: preset.defaultModel, key: '', note: '' })
    setFormError('')
    setEditorStep(1)
  }
  const openEdit = (profile: ProviderProfile) => {
    setEditingId(profile.id)
    setEditorStep(1)
    const next = { name: profile.name, preset: profile.preset, kind: profile.kind, protocol: profile.protocol, baseUrl: profile.baseUrl, models: profile.models, defaultModel: profile.defaultModel, key: '', note: profile.note || '' }
    setForm(next)
    setFormSnapshot(JSON.stringify(next))
    setFormError('')
    setTestStage('')
    setClearKey(false)
    setEditorOpen(true)
  }
  const openClone = (profile: ProviderProfile) => {
    setEditingId(null)
    setEditorStep(1)
    const next = { name: `${profile.name} · 副本`, preset: profile.preset, kind: profile.kind, protocol: profile.protocol, baseUrl: profile.baseUrl, models: profile.models, defaultModel: profile.defaultModel, key: '', note: profile.note || '' }
    setForm(next)
    setFormSnapshot(JSON.stringify(next))
    setFormError('')
    setTestStage('复制档案不会携带原密钥；请重新输入 API Key 后保存。')
    setClearKey(false)
    setEditorOpen(true)
  }
  const toggleProfileEnabled = async (profile: ProviderProfile) => {
    if (profile.id === activeId && profile.enabled) { notify('当前默认档案不能直接停用，请先切换默认档案；任务路由或聚合成员还须先移除引用'); return }
    setBusy(`enabled-${profile.id}`)
    try {
      await backend.upsertProviderProfile({ id: profile.id, name: profile.name, preset: profile.preset, kind: profile.kind, protocol: profile.protocol, baseUrl: profile.baseUrl, models: profile.models, defaultModel: profile.defaultModel, enabled: !profile.enabled, note: profile.note })
      await refresh()
      notify(profile.enabled ? '档案已停用，历史配置与用量保留' : '档案已启用，可用于后续请求')
    } catch (error) { notify(backendErrorMessage(error)) } finally { setBusy('') }
  }
  // 134#4：脏即确认——关闭入口（遮罩/Esc/关闭按钮）统一走这里
  const requestCloseEditor = () => {
    if (JSON.stringify(form) !== formSnapshot || (clearKey && editingId !== null)) setDiscardOpen(true)
    else setEditorOpen(false)
  }

  const saveProfile = async (close = true): Promise<ProviderProfile | null> => {
    if (!form.name.trim() || !form.baseUrl.trim() || !form.defaultModel.trim()) {
      setFormError('请填写档案名称、Base URL 与默认模型。')
      return null
    }
    if (clearKey && form.key) {
      setFormError('输入新密钥与清除原密钥不能同时执行。')
      return null
    }
    setBusy('save')
    setFormError('')
    const apiKey = clearKey ? '' : form.key || undefined
    try {
      const saved = await backend.upsertProviderProfile({ id: editingId || undefined, name: form.name, preset: form.preset || 'custom', kind: form.kind, protocol: form.protocol, baseUrl: form.baseUrl, models: form.models, defaultModel: form.defaultModel, enabled: profiles.find(profile => profile.id === editingId)?.enabled ?? true, note: form.note || null, apiKey })
      setEditingId(saved.id)
      setClearKey(false)
      setForm(current => ({ ...current, models: saved.models, key: '' }))
      // 134#4：保存成功即更新快照——保存后关闭不再弹「未保存」确认
      setFormSnapshot(JSON.stringify({ ...form, models: saved.models, key: '' }))
      setEditorOpen(!close)
      if (close) notify('供应商档案已保存；密钥由系统密钥库保管')
      await refresh()
      return saved
    } catch (error) {
      setFormError(backendErrorMessage(error))
      return null
    } finally {
      setBusy('')
    }
  }

  const testProfile = async (id: string, realRequest: boolean): Promise<ProviderTestResult | null> => {
    setTestingId(id)
    setTestStage(realRequest ? '正在发送最小真实模型请求…' : '正在读取上游 /models…')
    try {
      const result = await backend.testProvider(id, realRequest)
      setTestStage(result.kind === 'models' ? `真实 /models 返回 ${result.models?.length || 0} 个模型 · ${result.latencyMs} ms` : `真实模型请求已返回 · ${result.latencyMs} ms`)
      notify(result.kind === 'models' ? '模型列表读取成功；这不代表真实模型请求已验证' : '真实模型请求成功，端点、凭据与模型名均已验证')
      await refresh()
      return result
    } catch (error) {
      const message = backendErrorMessage(error)
      setTestStage(message)
      notify(message)
      await refresh()
      return null
    } finally {
      setTestingId('')
    }
  }
  const testAll = async () => {
    // 82#10：串行检测可中止——再点一次「全部检测」即停止剩余档案，
    // 原先 testingId 使按钮在整轮期间禁用，用户只能等全部跑完
    if (testingAll) { stopAllRef.current = true; return }
    stopAllRef.current = false
    setTestingAll(true)
    for (const profile of profiles) {
      if (stopAllRef.current) break
      await testProfile(profile.id, false)
    }
    stopAllRef.current = false
    setTestingAll(false)
  }
  const switchProvider = async (id: string) => {
    setBusy(`active-${id}`)
    try {
      await backend.setActiveProvider(id)
      await refresh()
      notify(routing.mode === 'direct' ? '当前供应商已切换；后续直连请求使用新档案' : '默认档案已切换；显式任务路由与聚合成员配置保持不变')
    } catch (error) { notify(backendErrorMessage(error)) } finally { setBusy('') }
  }
  // 20#5：删除档案连带清除系统密钥库凭据，不可恢复——补确认对话框
  const [deleteId, setDeleteId] = useState<string | null>(null)
  const deleteProvider = async (id: string) => {
    setBusy(`delete-${id}`)
    try {
      await backend.deleteProviderProfile(id)
      await refresh()
      setDeleteId(null)
      notify('档案及其系统密钥库凭据已删除；学习数据未改变')
    } catch (error) { notify(backendErrorMessage(error)) } finally { setBusy('') }
  }
  const fetchModels = async () => {
    const saved = await saveProfile(false)
    if (!saved) return
    const result = await testProfile(saved.id, false)
    const models = result?.models
    if (!models?.length) return
    setBusy('models')
    try {
      const defaultModel = models.includes(saved.defaultModel) ? saved.defaultModel : models[0]
      // P-033：/models 返回超过单档案上限时不再整单提交——后端硬性拒收
      // 且错误文案把数量超限与空项混在一句里，用户看不到真实原因。保留
      // 默认模型，其余按返回顺序截断，并如实告知未保存的条数
      const trimmed = models.length > MAX_PROVIDER_MODELS
        ? [defaultModel, ...models.filter(item => item !== defaultModel).slice(0, MAX_PROVIDER_MODELS - 1)]
        : models
      const updated = await backend.upsertProviderProfile({ ...saved, models: trimmed, defaultModel })
      setForm(current => ({ ...current, models: updated.models, defaultModel: updated.defaultModel }))
      setTestStage(trimmed.length < models.length
        ? `/models 返回 ${models.length} 个模型，超过单档案 ${MAX_PROVIDER_MODELS} 项上限：已保存 ${trimmed.length} 个（含默认模型），其余 ${models.length - trimmed.length} 个未保存；可在下方删减模型后重新获取`
        : `已保存 /models 返回的 ${updated.models.length} 个模型；请重新检测以验证更新后的配置`)
      await refresh()
    } catch (error) { setFormError(backendErrorMessage(error)) } finally { setBusy('') }
  }
  // P-033：模型区此前只有默认模型单选项，没有任何删减手段——/models 返回
  // 超过单档案上限时用户既无法保存也无法删减，功能对该类供应商完全不可用
  const removeModel = (model: string) => {
    setForm(current => {
      const models = current.models.filter(item => item !== model)
      // 删掉的若是默认模型，默认落到首个剩余模型；列表清空时保留原默认，
      // 免得档案因默认模型为空而无法保存
      const defaultModel = current.defaultModel === model
        ? (models[0] ?? current.defaultModel)
        : current.defaultModel
      return { ...current, models, defaultModel }
    })
  }
  const testFromEditor = async (realRequest: boolean) => {
    setEditorStep(2)
    const saved = await saveProfile(false)
    if (saved) await testProfile(saved.id, realRequest)
  }
  const applyImport = async (file: File) => {
    try {
      if (file.size > 1024 * 1024) throw new Error('file too large')
      setImportPreview(importedProfiles(JSON.parse(await file.text())))
    } catch { notify('导入失败：需要不超过 1 MB 且包含有效 providers 数组的 JSON 配置') }
  }
  const confirmImport = async () => {
    if (!importPreview) return
    setBusy('import')
    // 125#2：逐档案 upsert 失败时回滚本次已导入项——原先前 N-1 条各自
    // 提交留下「部分新档案」且无撤销入口（94#2 在 sync 恢复路径修掉的
    // 同型问题）；导入的档案均为新追加（id: None），删除即恢复原状
    const imported: string[] = []
    try {
      for (const profile of importPreview) {
        const saved = await backend.upsertProviderProfile(profile)
        if (saved?.id) imported.push(saved.id)
      }
      setImportPreview(null)
      await refresh()
      notify('脱敏档案已追加导入；密钥字段未读取，请逐档案配置')
    } catch (error) {
      let rolledBack = 0
      for (const id of imported) { try { await backend.deleteProviderProfile(id); rolledBack += 1 } catch { /* 回滚尽力而为：残留项可手动删除 */ } }
      notify(rolledBack === imported.length
        ? `导入失败已回滚（${backendErrorMessage(error)}）`
        : `导入失败，已回滚 ${rolledBack}/${imported.length} 项，其余请手动删除（${backendErrorMessage(error)}）`)
      await refresh()
    } finally { setBusy('') }
  }
  const importDeepLink = async () => {
    setBusy('deep-link')
    try {
      await backend.importProviderDeepLink(deepLink)
      setDeepLink('')
      setDeepLinkOpen(false)
      await refresh()
      notify('Deep Link 已导入；任何密钥参数均未保存')
    } catch (error) { notify(backendErrorMessage(error)) } finally { setBusy('') }
  }
  // 74#10：导出族唯一漏配的连点守卫（43#2）——双击叠开两个系统保存对话框
  const exportConfig = async () => {
    if (busy === 'export') return
    setBusy('export')
    try {
      // 37#5：与其他导出一致——原生保存对话框选位置，由后端落盘
      const destination = await backend.saveMaterialFile('DeepTutor-provider-config', 'json')
      if (!destination) return
      const result = await backend.exportProviderConfigFile(destination)
      // 134#10：记录落盘路径供 reveal 定位（后端已登记回执）
      setConfigExportPath(destination)
      setConfigPreview(await backend.exportProviderConfig())
      notify(`已从原生数据层导出脱敏配置（${result.bytes.toLocaleString()} 字节），不包含 API Key`)
    } catch (error) { notify(backendErrorMessage(error)) } finally { setBusy('') }
  }
  const startChat = async () => {
    if (!canSend || !prompt.trim() || streamBusy) return
    const requestId = `manual-${crypto.randomUUID()}`
    requestIdRef.current = requestId
    upstreamRequestIdRef.current = requestId
    setLiveRequest(null)
    setStreamError('')
    setStreamBusy(true)
    try {
      setLiveRequest(await backend.routeProviderChat(requestId, 'agent', activeId, requestModel || null, [{ role: 'user', content: prompt.trim() }], maxTokens))
    } catch (error) { setStreamError(backendErrorMessage(error)) } finally { setStreamBusy(false) }
  }
  const cancelChat = async () => {
    if (!requestIdRef.current) return
    // 03#5：流已结束但 invoke 未返回时点取消会报 no_active_request——
    // 请求实际已正常完成，按取消竞态静默处理
    try { await backend.cancelProviderChat(requestIdRef.current) } catch (error) { if (!isCancelRace(error)) setStreamError(backendErrorMessage(error)) }
  }

  return <div className={embedded ? 'provider-hub is-embedded' : 'page provider-hub'}>
    {!embedded && <div className="page-heading"><div><h1>方舟智核</h1><p>原生管理供应商档案、系统凭据与真实模型请求。预设只是配置模板，不代表账号已经接入。</p></div><div className="heading-actions"><Button variant="secondary" onClick={() => void exportConfig()}><Download size={17} />导出脱敏配置</Button>{configExportPath && <RevealExport path={configExportPath} />}<Button onClick={openAdd}><Plus size={18} />接入智核</Button></div></div>}
    <div className="provider-view-tabs">{(['智核档案', '智核调度', '故障接续', '智核消耗', '智核配置'] as View[]).map(item => <button key={item} className={view === item ? 'active' : ''} aria-pressed={view === item} onClick={() => setView(item)}>{item === '智核档案' ? <Cloud size={17} /> : item === '智核调度' ? <Route size={17} /> : item === '故障接续' ? <Network size={17} /> : item === '智核消耗' ? <Activity size={17} /> : <Settings2 size={17} />}{item}</button>)}</div>
    {pageError && <div className="form-error" role="alert"><CircleAlert size={16} />{pageError}<Button variant="ghost" size="sm" onClick={() => void refresh()}>重新读取</Button></div>}

    {view === '智核档案' && <>
      <div className="provider-mode-bar"><div className="segmented" aria-label="接入模式">{([['direct', '直连模式'], ['routing', '本地路由'], ['aggregate', '聚合模式']] as const).map(([mode, label]) => <button key={mode} className={routing.mode === mode ? 'active' : ''} aria-pressed={routing.mode === mode} disabled={busy === 'routing'} onClick={() => changeMode(mode)}>{label}</button>)}</div><div className={`mode-description mode-${routing.mode}`}><span>{routing.mode === 'direct' ? `当前供应商直连：${activeProfile?.name ?? '尚未配置'}；不启动本地网络服务。` : routing.mode === 'routing' ? '任务路由在应用进程内执行，按任务选择真实上游，不监听 HTTP 端口。' : `${requestModels.length} 个上游模型已合并；按模型名选择供应商，不自动故障转移。`}</span>{routing.mode !== 'direct' && <Button variant="ghost" size="sm" onClick={() => setView('智核调度')}>配置路由</Button>}</div></div>
      {routing.mode === 'aggregate' && <AggregateModels settings={routing} profiles={profiles} onSave={saveRouting} saving={busy === 'routing'} />}
      <section className="surface native-chat-panel">
        <SectionHeader title="真实模型流式请求" description={`${routing.mode === 'direct' ? '当前供应商直连' : routing.mode === 'routing' ? '原生任务路由' : '聚合模型选择'} · 实际协议由上游档案决定`} action={<Badge tone={liveRequest?.status === 'done' ? 'green' : 'neutral'}>{liveRequest ? `原生状态：${statusName(liveRequest.status)}` : '尚未请求'}</Badge>} />
        <label>请求内容<textarea rows={3} maxLength={16000} value={prompt} onChange={event => setPrompt(event.target.value)} /></label>
        <div className="form-grid"><label>请求模型<select value={requestModel} onChange={event => setRequestModel(event.target.value)}><option value="">使用路由与默认模型</option>{[...new Set(requestModels)].map(model => <option key={model} value={model}>{model}</option>)}</select></label><label>最大输出 tokens<input type="number" min={1} max={MAX_TOKENS_LIMIT} value={maxTokensDraft} onChange={event => setMaxTokensDraft(event.target.value)} /></label><div className="editor-actions"><Button variant="secondary" onClick={() => void cancelChat()} disabled={!streamBusy}><Square size={15} />取消请求</Button><Button onClick={() => void startChat()} disabled={!canSend || !prompt.trim() || streamBusy}>{streamBusy ? <LoaderCircle size={16} className="spin" /> : <Zap size={16} />}发送真实请求</Button></div></div>
        {streamError && <div className="form-error" role="alert"><CircleAlert size={16} />{streamError}</div>}
        {liveRequest && <><pre className="native-chat-output">{liveRequest.output || (liveRequest.status === 'running' ? '等待上游返回文本…' : '没有已保存的文本输出')}</pre><div className="provider-health-summary"><span>实际上游：{profiles.find(profile => profile.id === liveRequest.providerId)?.name ?? liveRequest.providerId}</span><span>模型：{liveRequest.model}</span><span>实际尝试：{liveRequest.attempts} 次</span><span>{liveRequest.usage ? `输入 ${liveRequest.usage.inputTokens ?? '未报告'} · 输出 ${liveRequest.usage.outputTokens ?? '未报告'} tokens` : '上游未报告用量'}</span><span>{liveRequest.latencyMs === null ? '等待终态' : `${liveRequest.latencyMs} ms`}</span></div>{liveRequest.error && <div className="form-error" role="alert"><CircleAlert size={16} />{liveRequest.error.code}：{liveRequest.error.message}</div>}</>}
      </section>
      <div className="provider-toolbar"><div className="search-field"><Search size={17} /><input value={query} onChange={event => setQuery(event.target.value)} aria-label="搜索供应商" placeholder="搜索已保存的供应商、地址或模型…" /></div><div className="filter-row">{['全部', '官方', '兼容服务', '本地模型'].map(item => <button key={item} className={filter === item ? 'active' : ''} aria-pressed={filter === item} onClick={() => setFilter(item)}>{item}</button>)}</div><Button variant="secondary" size="sm" onClick={() => void testAll()} disabled={!profiles.length}>{testingAll ? <Square size={16} /> : <Gauge size={16} />}{testingAll ? '停止检测' : '全部检测'}</Button><IconButton label="导入 JSON 配置" onClick={() => importRef.current?.click()}><Upload size={17} /></IconButton><IconButton label="从 Deep Link 导入" onClick={() => setDeepLinkOpen(true)}><Link2 size={17} /></IconButton>{/* P-163：.visually-hidden 只裁剪不脱离 Tab 序——文件输入仍可聚焦，
        全局 :focus-visible 描边又画在 1px 裁剪区之外，焦点无视觉反馈；输入
        退出 Tab 序（可访问路径是上方「导入 JSON 配置」按钮），并补可访问名，
        读屏不再只播报浏览器默认的「选择文件 按钮」 */}
<input ref={importRef} type="file" accept=".json" className="visually-hidden" tabIndex={-1} aria-label="导入 JSON 配置文件" onChange={event => { const file = event.target.files?.[0]; if (file) void applyImport(file); event.target.value = '' }} /></div>
      <div className="provider-health-summary"><span><CheckCircle2 size={16} />{profiles.filter(profile => profile.health === 'healthy').length} 个档案最近检测正常</span><span><CircleAlert size={16} />{profiles.filter(profile => profile.health === 'error').length} 个需要处理</span><span><LockKeyhole size={16} />密钥只存在系统密钥库，不进入档案或导出</span></div>
      {loading ? <div className="provider-empty"><LoaderCircle size={25} className="spin" /><h2>正在读取原生供应商档案</h2></div> : <div className="provider-card-list">{filtered.map(profile => { const active = profile.id === activeId; const testing = testingId === profile.id; return <article className={`provider-card ${active ? 'is-active' : ''} ${!profile.enabled ? 'is-disabled' : ''}`} key={profile.id}>
        <div className="provider-card-main"><span className={`provider-monogram kind-${profile.kind}`}>{profile.name.slice(0, 1)}</span><div className="provider-identity"><div><h2>{profile.name}</h2>{active && routing.mode !== 'aggregate' && <Badge tone="green">当前使用</Badge>}{routing.mode === 'aggregate' && routing.aggregateDefault === profile.id && <Badge tone="green">聚合默认</Badge>}<Badge tone="neutral">{profile.kind}</Badge></div><p title={profile.baseUrl || undefined}><code>{profile.baseUrl}</code></p><div className="provider-model-line"><span>{profile.protocol}</span><strong>{profile.defaultModel}</strong><span>{profile.models.length} 个模型</span></div></div></div>
        <div className="provider-health"><span className={`health-${testing ? 'testing' : profile.health}`}>{testing ? <LoaderCircle size={15} className="spin" /> : profile.health === 'healthy' ? <CheckCircle2 size={15} /> : profile.health === 'error' ? <CircleAlert size={15} /> : <Activity size={15} />}{testing ? '检测中' : profile.health === 'healthy' ? `${profile.latencyMs ?? '已测'} ms` : profile.health === 'error' ? '最近检测失败' : '未检测'}</span><small>{profile.note || (profile.hasKey ? '凭据已存入系统密钥库' : profile.kind === '本地模型' ? '本地服务可留空密钥' : '未配置密钥')}</small></div>
        <div className="provider-card-actions">{routing.mode === 'aggregate' ? <><Button variant={routing.aggregateProviderIds.includes(profile.id) ? 'secondary' : 'primary'} size="sm" disabled={!profile.enabled || busy === 'routing'} onClick={() => toggleAggregate(profile.id)}>{routing.aggregateProviderIds.includes(profile.id) ? '移出聚合' : '加入聚合'}</Button>{routing.aggregateProviderIds.includes(profile.id) && <Button variant="ghost" size="sm" disabled={routing.aggregateDefault === profile.id || busy === 'routing'} onClick={() => void saveRouting({ ...routing, aggregateDefault: profile.id })}>{routing.aggregateDefault === profile.id ? '聚合默认' : '设为默认'}</Button>}</> : <Button variant={active ? 'secondary' : 'primary'} size="sm" onClick={() => void switchProvider(profile.id)} disabled={active || !profile.enabled || Boolean(busy)}>{active ? '正在使用' : '切换使用'}</Button>}<Button variant="secondary" size="sm" onClick={() => void testProfile(profile.id, false)} disabled={Boolean(testingId)}><Gauge size={15} />检测</Button><Button variant="ghost" size="sm" onClick={() => void testProfile(profile.id, true)} disabled={Boolean(testingId)}>真实请求</Button><Button variant="ghost" size="sm" onClick={() => { setUsageProviderId(profile.id); setUsageModel(profile.defaultModel); setView('智核消耗') }}>查看消耗</Button><Button variant="ghost" size="sm" onClick={() => openEdit(profile)}>编辑</Button><Button variant="ghost" size="sm" onClick={() => openClone(profile)}>复制档案</Button><Button variant="ghost" size="sm" disabled={Boolean(busy)} onClick={() => void toggleProfileEnabled(profile)}>{profile.enabled ? '停用' : '启用'}</Button><IconButton label={`删除${profile.name}`} onClick={() => setDeleteId(profile.id)} disabled={Boolean(busy)}><Trash2 size={16} /></IconButton></div>
      </article>})}{!filtered.length && <div className="provider-empty"><Search size={25} /><h2>{profiles.length ? '没有匹配的档案' : '尚未配置供应商'}</h2><p>{profiles.length ? '清除搜索或切换类型。' : '选择一个预设或添加自定义档案；预设不会自动生成健康账号。'}</p><Button onClick={openAdd}><Plus size={16} />接入智核</Button></div>}</div>}
      <div className="provider-security-note"><ShieldCheck size={17} /><p><strong>密钥处理：</strong>API Key 通过一次性 IPC 参数交给 Rust，写入当前用户的系统密钥库。界面不显示密钥掩码，数据库、事件、导出与日志均不保存密钥明文。</p></div>
    </>}

    {view === '智核调度' && <ProviderRouting settings={routing} profiles={profiles} activeId={activeId} onSave={saveRouting} saving={busy === 'routing'} />}
    {view === '故障接续' && <ProviderRouteLogs logs={routeLogs} settings={routing} profiles={profiles} circuits={circuits} onSave={saveRouting} saving={busy === 'routing'} />}
    {view === '智核消耗' && <UsagePanel notify={notify} scopeProviderId={usageProviderId} scopeModel={usageModel} onClearScope={() => { setUsageProviderId(''); setUsageModel('') }} />}
    {view === '智核配置' && <div className="provider-config-layout"><main className="surface config-preview"><SectionHeader title="原生脱敏配置" description="内容直接来自 SQLite 中的真实档案；hasKey 只表示系统密钥库中是否存在凭据。" action={<div className="heading-actions"><Button variant="ghost" size="sm" disabled={!configPreview} onClick={() => { if (!configPreview) return; void navigator.clipboard.writeText(JSON.stringify(configPreview, null, 2)).then(() => notify('脱敏配置已复制')).catch(() => notify('复制失败，请使用下载')) }}><Copy size={15} />复制</Button><Button variant="secondary" size="sm" onClick={() => void exportConfig()}><Download size={15} />下载</Button></div>} /><pre>{configPreview ? JSON.stringify(configPreview, null, 2) : '正在读取原生脱敏配置…'}</pre><div className="config-import-actions"><Button variant="secondary" onClick={() => importRef.current?.click()}><Upload size={16} />导入并预演</Button><Button variant="ghost" onClick={() => setDeepLinkOpen(true)}><Link2 size={16} />从 Deep Link 添加</Button></div></main><aside><section className="surface config-safety"><ShieldCheck size={21} /><h2>原生数据处理</h2><ul><li>档案与事件保存在应用 SQLite 数据库</li><li>密钥写入系统密钥库，不进入备份</li><li>导入仅追加白名单中的非敏感字段</li><li>当前供应商须先切换才能删除</li></ul></section><SyncPanel notify={notify} /></aside></div>}

    <ConfirmDialog open={deleteId !== null} onClose={() => setDeleteId(null)} onConfirm={() => { const id = deleteId; if (id !== null) void deleteProvider(id) }} title="删除这个供应商档案？" description="将同时删除系统密钥库中的 API Key 凭据；学习数据不受影响。此操作不可恢复。" confirmLabel="确认删除" busy={Boolean(busy)} />
    <ConfirmDialog open={discardOpen} onClose={() => setDiscardOpen(false)} onConfirm={() => { setDiscardOpen(false); setEditorOpen(false) }} title="放弃未保存的修改？" description="表单中的名称、连接与 API Key 等输入尚未保存，关闭后将全部丢失。" confirmLabel="放弃修改" />
    <Modal open={editorOpen} onClose={requestCloseEditor} title={editingId ? '编辑供应商档案' : '接入智核'} wide>
      <div className="provider-editor"><div className="editor-step-line">{['选择预设', '连接配置', '检测与完成'].map((name, index) => <span key={name} className={editorStep >= index ? 'active' : ''}>{index + 1} · {name}</span>)}</div>
        {editorStep === 0 && <><div className="preset-search"><ListFilter size={17} /><span>预设只填充连接字段，不创建账号、不伪造凭据或健康状态。</span></div><div className="preset-grid">{presets.map(preset => <button key={preset.preset} onClick={() => choosePreset(preset)}><span className={`provider-monogram kind-${preset.kind}`}>{preset.name.slice(0, 1)}</span><div><strong>{preset.name}</strong><small>{preset.protocol}</small></div><Badge tone="neutral">{preset.kind}</Badge></button>)}</div></>}
        {editorStep === 1 && <div className="provider-form"><div className="form-grid"><label>档案名称<input value={form.name} onChange={event => setForm({ ...form, name: clampToBytes(event.target.value, 100) })} placeholder="例如：DeepSeek · 工作账号" /></label><label>接入类型<select value={form.kind} onChange={event => setForm({ ...form, kind: event.target.value as ProviderKind })}><option>官方</option><option>兼容服务</option><option>本地模型</option></select></label></div><div className="form-grid"><label>上游协议<select value={form.protocol} onChange={event => setForm({ ...form, protocol: event.target.value as ProviderProtocol })}><option>OpenAI Chat</option><option>OpenAI Responses</option><option>Anthropic Messages</option><option>Gemini Native</option></select></label><label>默认模型<input value={form.defaultModel} onChange={event => setForm({ ...form, defaultModel: clampToBytes(event.target.value, 200) })} placeholder="model-name" /></label></div><label>Base URL<input value={form.baseUrl} onChange={event => setForm({ ...form, baseUrl: clampToBytes(event.target.value, 900) })} placeholder="https://api.example.com/v1" /></label>{presets.find(preset => preset.preset === form.preset)?.docs && <a className="provider-doc-link" href={presets.find(preset => preset.preset === form.preset)?.docs} /* 37#8：target=_blank 在 Tauri WebView2 内走 NewWindowRequested 未定义行为——改为显式调系统默认浏览器 */ onClick={event => { event.preventDefault(); const docs = presets.find(preset => preset.preset === form.preset)?.docs; if (docs) void openExternalUrl(docs).catch(cause => notify(backendErrorMessage(cause))) }}>查看官方接入文档<SquareArrowOutUpRight size={14} /></a>}<label>API Key{form.kind === '本地模型' && <span className="optional-label">本地服务通常留空</span>}<div className="secret-input"><input type={showKey ? 'text' : 'password'} value={form.key} onChange={event => setForm({ ...form, key: clampToBytes(event.target.value, 1200) })} autoComplete="new-password" placeholder={editingId ? '留空保留原密钥；输入新值则替换' : '仅本次传给原生系统密钥库'} /><IconButton label={showKey ? '隐藏密钥' : '显示密钥'} onClick={() => setShowKey(!showKey)}>{showKey ? <EyeOff size={17} /> : <Eye size={17} />}</IconButton></div></label>{editingId && <label><input type="checkbox" checked={clearKey} onChange={event => setClearKey(event.target.checked)} /> 删除系统密钥库中的现有凭据</label>}<div className="model-fetch-row"><div><strong>可用模型</strong><span>{form.models.length ? `${form.models.length} 个 · 默认 ${form.defaultModel} · 单档案上限 ${MAX_PROVIDER_MODELS} 项` : '尚未读取真实模型列表'}</span></div><Button variant="secondary" size="sm" onClick={() => void fetchModels()} disabled={Boolean(testingId) || Boolean(busy)}><RefreshCw size={15} />保存并获取模型</Button></div><div className="model-check-list">{form.models.map(model => <label key={model}>{/* 48#6：默认模型是单选语义——checkbox 会让读屏播报为可多选的复选框组，勾选一个悄悄取消另一个 */}<input type="radio" name="provider-default-model" aria-label={`默认模型 ${model}`} checked={form.defaultModel === model} onChange={() => setForm({ ...form, defaultModel: model })} /><span>{model}</span>{form.defaultModel === model && <Badge tone="green">默认</Badge>}{/* P-033：模型区补删减入口——超上限的供应商此前只能整单保存失败，无从删减 */}<button type="button" className="model-remove" aria-label={`删除模型 ${model}`} title="从档案中移除该模型" onClick={event => { event.preventDefault(); event.stopPropagation(); removeModel(model) }}><Trash2 size={13} /></button></label>)}</div><label>备注<textarea rows={2} value={form.note} onChange={event => setForm({ ...form, note: clampToBytes(event.target.value, 1000) })} placeholder="账号用途、部署区域或兼容注意事项…" /></label><div className="modal-callout"><Server size={17} />远程档案要求 HTTPS 与公网地址；本地 HTTP 仅允许回环或私网服务。OpenAI Chat、OpenAI Responses、Anthropic Messages 与 Gemini Native 均已接入原生流式请求和工具调用；实际可用性取决于端点、模型与凭据。</div>{formError && <div className="form-error" role="alert"><CircleAlert size={16} />{formError}</div>}<div className="editor-actions"><Button variant="secondary" onClick={() => editingId ? requestCloseEditor() : setEditorStep(0)}>{editingId ? '关闭' : '返回预设'}</Button><div><Button variant="ghost" onClick={() => setEditorStep(2)}>检测与完成</Button><Button onClick={() => void saveProfile()} disabled={Boolean(busy)}>{busy === 'save' ? <LoaderCircle size={15} className="spin" /> : null}保存档案</Button></div></div></div>}
        {editorStep === 2 && <div className="connection-check"><div className="connection-summary"><span className={`provider-monogram kind-${form.kind}`}>{form.name.slice(0, 1) || 'M'}</span><div><h3>{form.name}</h3><code>{form.baseUrl}</code><p>{form.protocol} · {form.defaultModel}</p></div></div><div className="check-explainer"><Gauge size={20} /><div><strong>两种检测验证的内容不同</strong><p>读取 /models 只验证端点与模型列表；真实模型请求还验证凭据、模型名与协议。检测前会保存当前档案，结果来自实际上游响应。</p></div></div><div className="connection-test-actions"><Button variant="secondary" onClick={() => void testFromEditor(false)} disabled={Boolean(testingId) || Boolean(busy)}><Gauge size={16} />读取模型列表</Button><Button onClick={() => void testFromEditor(true)} disabled={Boolean(testingId) || Boolean(busy)}><Zap size={16} />发送真实测试请求</Button></div>{testStage && <div className="test-stage" aria-live="polite">{testingId ? <LoaderCircle size={17} className="spin" /> : <Activity size={17} />}<span>{testStage}</span></div>}{formError && <div className="form-error" role="alert"><CircleAlert size={16} />{formError}</div>}<div className="local-cors-note"><Server size={17} /><p>请求由 Tauri 原生后端发送，不使用浏览器跨域访问。远程服务必须使用 HTTPS；本地服务不应暴露到公网。</p></div><div className="editor-actions"><Button variant="secondary" onClick={() => setEditorStep(1)}>返回配置</Button><Button onClick={() => void saveProfile()} disabled={Boolean(busy)}>保存并关闭</Button></div></div>}
      </div>
    </Modal>
    <Modal open={Boolean(importPreview)} onClose={() => setImportPreview(null)} title="导入预演 · 脱敏供应商配置"><div className="import-provider-preview"><div className="modal-callout"><FileJson size={18} />检测到 {importPreview?.length || 0} 个供应商。仅追加白名单中的非敏感字段，不读取或导入任何密钥。</div>{importPreview?.map((profile, index) => <div key={`${profile.name}-${index}`}><Cloud size={17} /><div><strong>{profile.name}</strong><code>{profile.baseUrl}</code></div><Badge tone="neutral">{profile.protocol}</Badge></div>)}<div className="confirm-actions"><Button variant="secondary" onClick={() => setImportPreview(null)}>取消</Button><Button onClick={() => void confirmImport()} disabled={busy === 'import'}>{busy === 'import' ? '正在写入…' : '确认追加导入'}</Button></div></div></Modal>
    <Modal open={deepLinkOpen} onClose={() => setDeepLinkOpen(false)} title="从 Deep Link 接入智核"><div className="form-stack"><label>Deep Link<textarea rows={4} value={deepLink} onChange={event => setDeepLink(event.target.value)} placeholder="deeptutor://provider?name=My%20API&baseUrl=https%3A%2F%2Fapi.example.com%2Fv1&protocol=OpenAI%20Chat&model=custom-model" /></label><p className="form-help">原生后端只读取 name、baseUrl、protocol、model；链接中的密钥参数会被忽略。请勿在链接中放置 API Key。</p><Button onClick={() => void importDeepLink()} disabled={!deepLink.trim() || busy === 'deep-link'}><Link2 size={16} />解析并添加</Button></div></Modal>
  </div>
}
