import { memo, useEffect, useMemo, useRef, useState } from 'react'
import { clampToBytes, utf8Bytes } from '../limits'
import { BookOpen, Check, ChevronRight, Download, File, FileArchive, FileAudio, FileText, Film, Folder, Globe2, Link2, LoaderCircle, NotebookPen, Search, ShieldCheck, Tag, Trash2, Upload, X } from '../components/icons'
import ReactMarkdown from 'react-markdown'
import remarkGfm from 'remark-gfm'
import remarkMath from 'remark-math'
import rehypeKatex from 'rehype-katex'
import rehypeKatexError from '../markdown/rehypeKatexError'
import { prepareMarkdown } from '../markdown/prepare'
import type { Note, Resource } from '../data'
import { Badge, Button, ConfirmDialog, EmptyState, MarkdownLink, Modal, ProgressBar } from '../components/UI'
import { localId } from '../ids'
import WikiPanel from '../components/WikiPanel'
import { backend, backendErrorMessage, onBackendEvent, reportBackendError, isCancelRace, deltaThrottle } from '../backend/client'
import type { MaterialDetail, WriteReceipt } from '../backend/client'
import { exportBackend } from '../backend/export'
import { importMaterialPaths, summarizeMaterialImport } from '../backend/materialImport'
import { notesBackend } from '../backend/notes'
import type { LibraryOverview } from '../backend/notes'
import { mediaBackend } from '../backend/media'
import MediaPlayer from '../components/MediaPlayer'
import { materialTone, materialFullyParsed } from '../status'

const materialStatus: Record<string, string> = {
  staged: '已暂存', queued: '等待解析', parsing: '解析中', parsed: '已解析', degraded: '部分解析',
  failed: '解析失败', cancelling: '正在取消', cancelled: '已取消', metadata_only: '仅元数据',
}

// P-107：资料状态色调收敛到 status.ts 的单一来源——原先本页与方案生成器
// 各写一份，生成器只区分 parsed/staged，其余（failed/degraded/queued/
// parsing/cancelling）全落 neutral，与本页的红色失败口径不一致

// P-105：解析文本上限 5 MiB（后端 materials/parse.rs MAX_TEXT_BYTES）——
// 详情弹窗原先把整篇塞进单个 <pre> 文本节点，打开时秒级卡顿、滚动迟滞。
// 弹窗只渲染前 120000 字，完整文本走「导出文本」落到本地查看
const MATERIAL_PREVIEW_CHARS = 120000

// P-013：无标签时的落库值——后端要求标签非空，空标签按「未分类」保存
const DEFAULT_NOTE_TAG = '未分类'

// P-011：笔记预览 memo 化——每次击键触发 Library 整体重渲染，未 memo 的
// ReactMarkdown 每次都新建插件数组与 components 对象，React 按引用变化
// 判定需要更新，于是整篇 Markdown/KaTeX 同步重解析（正文 1 MB 时单次
// 解析可达秒级，WebView 主线程被独占）。防抖只推迟 previewText 写入，
// 拦不住重解析；讲义页已用同一 memo 范式修复（80#2），两处口径统一。
const MemoMarkdown = memo(function MemoMarkdown({ text }: { text: string }) {
  return <ReactMarkdown remarkPlugins={[remarkGfm, remarkMath]} rehypePlugins={[rehypeKatex, rehypeKatexError]} components={{ a: MarkdownLink }}>{prepareMarkdown(text)}</ReactMarkdown>
})

// 19#3：updated 字段渲染为相对时间——历史遗留的相对文案（如"刚刚"）原样展示
function formatUpdated(value: string) {
  const time = Date.parse(value)
  if (Number.isNaN(time)) return value
  const seconds = Math.floor((Date.now() - time) / 1000)
  if (seconds < 60) return '刚刚'
  if (seconds < 3600) return `${Math.floor(seconds / 60)} 分钟前`
  if (seconds < 86_400) return `${Math.floor(seconds / 3600)} 小时前`
  if (seconds < 2_592_000) return `${Math.floor(seconds / 86_400)} 天前`
  return new Date(time).toLocaleDateString()
}

export default function Library({ notes, setNotes, resources, onImportNotes, notify, initialTab = '笔记', wikiScope, onWikiScopeChange, aiEnabled = true, onAskTeacher }: { notes: Note[]; setNotes: (notes: Note[] | ((current: Note[]) => Note[])) => Promise<WriteReceipt>; resources: Resource[]; onImportNotes: (path: string) => Promise<number>; notify: (message: string) => void; initialTab?: string; wikiScope?: number[] | null; onWikiScopeChange?: (value: number[] | null) => void; aiEnabled?: boolean; onAskTeacher?: (content: string) => void }) {
  const [tab, setTab] = useState(initialTab)
  const [query, setQuery] = useState('')
  const [filter, setFilter] = useState('全部')
  // 150#4：Wiki 引用范围默认由本页持有；老师工作区可上提保存，跨对话/资料切换不丢。
  // null 表示用户尚未显式选择（沿用默认范围），显式选择后跨页签保留
  const [internalWikiSelection, setInternalWikiSelection] = useState<number[] | null>(null)
  const wikiSelection = wikiScope === undefined ? internalWikiSelection : wikiScope
  const setWikiSelection = (value: number[] | null) => {
    if (wikiScope === undefined) setInternalWikiSelection(value)
    onWikiScopeChange?.(value)
  }
  // REVIEW：默认范围在「Wiki 问答」页签打开时取一次并固定——原先随
  // resources 变化重算，资料顺序一变，用户未做选择也会被静默换范围
  // （原为 WikiPanel 挂载时固定一次）。资料被删除时按原口径剔除
  const [wikiDefault, setWikiDefault] = useState<number[]>([])
  // P-113：默认范围只取完整解析的资料——原先按 progress===100 判定，
  // 取消交叠终态（已取消，保留部分解析结果）也被算作「已解析」并预选
  const seedWikiScope = () => setWikiDefault(resources.filter(resource => materialFullyParsed(resource.status, resource.progress)).slice(0, 2).map(resource => resource.id))
  useEffect(() => {
    setTab(initialTab)
    setFilter('全部')
    if (initialTab === 'Wiki 问答') seedWikiScope()
  }, [initialTab])
  const [noteOpen, setNoteOpen] = useState(false)
  const [activeNote, setActiveNote] = useState<Note | null>(null)
  const [noteTitle, setNoteTitle] = useState('')
  const [noteContent, setNoteContent] = useState('')
  // 80#4：预览渲染防抖（350ms，与草稿自动保存同窗口）——正文上限 1MB，
  // 原先每击键全文 Markdown/KaTeX 重解析，长笔记编辑可感卡顿
  const [previewText, setPreviewText] = useState('')
  useEffect(() => {
    const timer = window.setTimeout(() => setPreviewText(noteContent), 350)
    return () => window.clearTimeout(timer)
  }, [noteContent])
  // 74#11：笔记工具栏作用于光标/选区——原先一律文末追加固定模板，与「加粗」名义不符
  const noteAreaRef = useRef<HTMLTextAreaElement>(null)
  const [noteTag, setNoteTag] = useState(DEFAULT_NOTE_TAG)
  const [dirty, setDirty] = useState(false)
  const [discardOpen, setDiscardOpen] = useState(false)
  const [conflictOpen, setConflictOpen] = useState(false)
  const [draftRestored, setDraftRestored] = useState(false)
  const [activeMaterial, setActiveMaterial] = useState<MaterialDetail | null>(null)
  const [openingMaterial, setOpeningMaterial] = useState<number | null>(null)
  // 82#2：资料详情读取序号——用户在读取在途时关闭弹窗后，迟到的响应
  // 不再强制回显（原 Modal open 条件含 openingMaterial 但 onClose 只清
  // activeMaterial，慢盘下弹窗关不掉且关闭后被重新填上）
  const materialSeqRef = useRef(0)
  const [importing, setImporting] = useState(false)
  // 133#8：批量导入的进行中计数（按钮文案「正在导入 N/M…」）
  const [importCount, setImportCount] = useState('')
  const [materialBusy, setMaterialBusy] = useState(false)
  const [resourceTab, setResourceTab] = useState('解析文本')
  const [libraryOverview, setLibraryOverview] = useState<LibraryOverview | null>(null)
  const [libraryError, setLibraryError] = useState('')
  const [libraryReloadKey, setLibraryReloadKey] = useState(0)
  const [checkOpen, setCheckOpen] = useState(false)
  const draftWrite = useRef<Promise<unknown>>(Promise.resolve())
  const draftBlocked = useRef(false)
  // 75#4：草稿期望版本——双窗口并发保存时后到方收到 revision_conflict，
  // 不再静默覆盖先保存内容；保存成功后从写回执同步（111#7：108#3 之后
  // 不再读 versions.drafts 快照，此处以回执为准）
  const draftRevisionRef = useRef<number | null>(null)
  const [saving, setSaving] = useState(false)
  const noteTags = useMemo(() => Array.from(new Set([...notes.map(note => note.tag), noteTag].filter(Boolean))), [notes, noteTag])
  // P-105：解析全文可达 5 MiB——预览按字符截断（截断标记由长度差判定，
  // 不额外编码全文），memo 依赖正文，资料未变时不重复截断
  const materialText = activeMaterial?.text ?? ''
  const materialPreview = useMemo(() => ({
    text: materialText.length > MATERIAL_PREVIEW_CHARS ? materialText.slice(0, MATERIAL_PREVIEW_CHARS) : materialText,
    truncated: materialText.length > MATERIAL_PREVIEW_CHARS,
  }), [materialText])
  // 80#5：搜索词去抖 250ms（社区帖同款）——原先每击键对全部笔记
  // 标题+摘要+正文全文拼接小写化，500×50KB≈每击键 25MB 分配
  const [debouncedQuery, setDebouncedQuery] = useState('')
  useEffect(() => {
    const timer = window.setTimeout(() => setDebouncedQuery(query), 250)
    return () => window.clearTimeout(timer)
  }, [query])
  // 108#2：过滤基元化——快照每次刷新都产生新的 notes 数组身份，原先
  // memo 依赖身份即对全部正文重新拼接+小写化（1000×50KB≈50MB/次分配）。
  // 以内容签名（id/updated/tag/长度，不读正文）作语料重建键，正文未变时
  // 小写语料直接复用；编辑路径必更新 updated 字段，签名随之变化
  const corpusKey = useMemo(() => notes.map(n => `${n.id}:${n.updated}:${n.tag}:${n.title.length}:${n.excerpt.length}:${n.content.length}`).join('|'), [notes])
  const corpus = useMemo(() => {
    const map = new Map<number, string>()
    for (const note of notes) map.set(note.id, `${note.title}${note.excerpt}${note.content}`.toLowerCase())
    return map
    // eslint-disable-next-line react-hooks/exhaustive-deps -- corpusKey 只在内容真正变化时改变，此时 notes 闭包即最新
  }, [corpusKey])
  useEffect(() => { setVisibleNotesLimit(VISIBLE_NOTES_LIMIT) }, [debouncedQuery, filter])
  const filteredNotes = useMemo(() => {
    const needle = debouncedQuery.toLowerCase()
    return notes.filter(n => (filter === '全部' || n.tag === filter) && (corpus.get(n.id) ?? '').includes(needle))
  }, [notes, corpus, debouncedQuery, filter])
  // 108#1：overview.notes 预建 Map——原先每卡片对全表做两次线性 find
  //（O(N²)/渲染，1000 条≈每击键 2×10⁶ 次比较）
  const overviewLinks = useMemo(() => new Map((libraryOverview?.notes ?? []).map(item => [item.noteId, item.links.length])), [libraryOverview])
  // 108#1：渲染封顶——notes-grid 原先是全仓唯一无封顶的大列表（口径
  // 上限 10000 条会全量驻留 DOM），与 Dashboard 100/错题 500 的封顶口径对齐
  // 113#3：封断上限改可递增——原先固定 200 无「显示更多」，更老的匹配
  // 只能靠缩小搜索触达；每点击一次再放 200 条，搜索/标签变化时重置
  const VISIBLE_NOTES_LIMIT = 200
  const [visibleNotesLimit, setVisibleNotesLimit] = useState(VISIBLE_NOTES_LIMIT)
  const filteredResources = useMemo(() => resources.filter(r => (filter === '全部' || r.type === filter) && r.title.toLowerCase().includes(query.toLowerCase())), [resources, query, filter])
  // 150#4：实际引用范围——未显式选择时取最老两份已解析资料；显式选择后
  // 只剔除已被删除的资料，其余保持用户原样
  // REVIEW：未显式选择时用固定下来的默认范围（页签打开时取一次），
  // 不再随 resources 变化重算——用户未做选择时范围不得被静默换掉
  const wikiSelected = useMemo(() => {
    const scope = wikiSelection === null ? wikiDefault : wikiSelection
    return scope.filter(id => resources.some(resource => resource.id === id))
  }, [resources, wikiSelection, wikiDefault])
  const draftKey = `deep-tutor-draft-${activeNote?.id || 'new'}`
  // P-013：标签非空是后端口径（空标签整批保存被拒）——清空输入框时按
  // 「未分类」落库，与打开笔记时的默认标签同口径；不这样做则保存必失败，
  // 且每次停顿的草稿自动保存都重复报错
  const noteTagValue = noteTag.trim() ? noteTag : DEFAULT_NOTE_TAG

  const enqueueDraft = (force = false) => {
    if (draftBlocked.current && !force) return draftWrite.current
    const write = draftWrite.current.catch(() => {}).then(() => backend.saveDraft(draftKey, { title: noteTitle, content: noteContent, tag: noteTagValue, savedAt: Date.now() }, draftRevisionRef.current ?? undefined)).then(snapshot => {
      if (typeof snapshot?.versions?.drafts === 'number') draftRevisionRef.current = snapshot.versions.drafts
    }).catch(error => {
      // 75#4：并发冲突停止后续自动保存（防 350ms 循环反复报错），
      // 错误经 reportBackendError 提示用户；重开笔记时重置期望版本
      // 109#4：record_too_large 同置 blocked——正文钳制兜底后理论不可达，
      // 异常路径（如旧草稿恢复后立即超限）不再每停顿报一次错
      // P-013：invalid_field 同置 blocked——载荷本身不合法（如标签为空）
      // 时每次停顿重试都只会重复报错刷屏，停止自动保存并由用户修正
      if (typeof error === 'object' && error !== null && ['revision_conflict', 'record_too_large', 'invalid_field'].includes((error as { code?: string }).code ?? '')) draftBlocked.current = true
      throw error
    })
    draftWrite.current = write
    return write
  }
  useEffect(() => {
    if (!noteOpen || !dirty || saving) return
    const timer = window.setTimeout(() => {
      if (!draftBlocked.current) enqueueDraft().catch(reportBackendError)
    }, 350)
    return () => window.clearTimeout(timer)
  }, [noteOpen, dirty, saving, noteTitle, noteContent, noteTag, draftKey])
  useEffect(() => {
    // 134#7：离开确认的口径——beforeunload 只覆盖窗口关闭/刷新；SPA 内
    // hash 导航离开时组件连同 Modal 一起卸载、无确认。防丢由 350ms 草稿
    // 自动保存 + 后端草稿恢复（draftRestored 提示）兜底，最坏丢失窗口内
    // <350ms 的输入；为该边界接入跨组件导航拦截的收益不足以复杂化导航层
    const handler = (event: BeforeUnloadEvent) => { if (noteOpen && dirty) { event.preventDefault(); event.returnValue = '' } }
    window.addEventListener('beforeunload', handler); return () => window.removeEventListener('beforeunload', handler)
  }, [noteOpen, dirty])

  useEffect(() => {
    if (!activeMaterial) return
    let stopped = false
    let unlisten: (() => void) | undefined
    void onBackendEvent(event => {
      if (event.payload.materialId !== activeMaterial.id) return
      if (event.kind === 'material.deleted') { setActiveMaterial(null); return }
      if (!event.kind.startsWith('material.')) return
      // 126#13：解析中的进度事件只更新状态/进度数字（直接用事件载荷，
      // 零 IPC）——原先每个进度事件全量拉 detail（含 ≤5MB 解析中文本，
      // 每文档 ≤10 次 MB 级重复传输）；终态才拉全文与错误详情
      if (event.kind === 'material.parsing' || event.kind === 'material.queued') {
        if (!stopped && typeof event.payload.progress === 'number') {
          setActiveMaterial(current => current && current.id === activeMaterial.id
            ? { ...current, status: String(event.payload.status ?? current.status), progress: event.payload.progress as number }
            : current)
        }
        return
      }
      void backend.getMaterial(activeMaterial.id).then(detail => {
        if (!stopped) setActiveMaterial(detail)
      }).catch(reportBackendError)
    // 32#5：晚解析守卫——卸载早于 listen() resolve 时立即注销
    }).then(stop => { if (stopped) stop(); else unlisten = stop }).catch(reportBackendError)
    return () => { stopped = true; unlisten?.() }
  }, [activeMaterial?.id])

  useEffect(() => {
    let active = true
    let stop: (() => void) | undefined
    const fail = (cause: unknown) => {
      if (active) { setLibraryError(backendErrorMessage(cause)); reportBackendError(cause) }
    }
    const load = async () => {
      try {
        const next = await notesBackend.overview()
        if (active) { setLibraryOverview(next); setLibraryError('') }
      } catch (cause) { fail(cause) }
    }
    void load()
    // P-156：事件风暴下的 overview 重拉去抖——批量导入每 32 个文件一批调用
    // 后端 stage，每份文件各发一条 material.staged，入队解析再各发
    // material.queued 与解析进度事件；原先每条匹配事件直发一次 load
    // （overview 读整份 notes 并逐条正文算 SHA-256，全程持 store 锁），
    // 数百条事件即数百次重叠的全量重拉与重渲染。改用 deltaThrottle 合并
    // （PlanGenerator 同款），首帧读取仍立即执行
    const throttledLoad = deltaThrottle()
    void onBackendEvent(event => {
      if (active && (event.kind.startsWith('material.') || event.kind.startsWith('plan.') || event.kind === 'study.note_saved' || event.kind === 'security.session_started' || (event.kind === 'state.changed' && event.payload.namespace === 'notes'))) throttledLoad(() => void load())
    }).then(unlisten => { if (active) stop = unlisten; else unlisten() }).catch(fail)
    return () => { active = false; throttledLoad.cancel(); stop?.() }
  }, [libraryReloadKey])

  const importMaterials = async () => {
    if (importing) return
    setImporting(true)
    try {
      const paths = await backend.openMaterialFiles()
      if (!paths?.length) return
      // 133#8：导入中按钮带「N/M」计数——数百文件分钟级导入不再静默
      notify(summarizeMaterialImport(await importMaterialPaths(paths, (processed, total) => setImportCount(`${processed}/${total}`))))
    } catch (error) { reportBackendError(error, 'write') } finally { setImporting(false); setImportCount('') }
  }
  const openMaterial = async (id: number) => {
    if (openingMaterial !== null) return
    const seq = ++materialSeqRef.current
    setOpeningMaterial(id)
    setActiveMaterial(null)
    try {
      const detail = await backend.getMaterial(id)
      // 82#2：读取期间用户已关闭（序号推进）则丢弃，不再强制回显
      if (seq !== materialSeqRef.current) return
      setActiveMaterial(detail)
      setResourceTab('解析文本')
    } catch (error) { if (seq === materialSeqRef.current) reportBackendError(error) } finally { if (seq === materialSeqRef.current) setOpeningMaterial(null) }
  }
  // 82#2：关闭同时清在途标记并使序号作废——原先只清 activeMaterial，
  // openingMaterial 残留导致读取期间弹窗关不掉
  const closeMaterial = () => {
    materialSeqRef.current += 1
    setActiveMaterial(null)
    setOpeningMaterial(null)
  }
  const startParse = async (id: number) => {
    setMaterialBusy(true)
    try {
      const result = await backend.enqueueMaterialParse(id)
      setActiveMaterial(current => current?.id === id ? { ...current, ...result.material } : current)
      notify('原生解析任务已登记，进度将由后端实时推送')
    } catch (error) { reportBackendError(error, 'write') } finally { setMaterialBusy(false) }
  }
  const cancelParse = async (id: number) => {
    setMaterialBusy(true)
    try {
      const material = await backend.cancelMaterialParse(id)
      setActiveMaterial(current => current?.id === id ? { ...current, ...material } : current)
      notify('已请求取消，等待原生任务写入终态')
    } catch (error) {
      // 20#1：恰在点击瞬间任务已终态时 no_active_job 是竞态码——任务已正常
      // 结束，静默刷新即可（守卫原误放在不会返回该码的 startParse 上）
      if (!isCancelRace(error)) reportBackendError(error)
    } finally { setMaterialBusy(false) }
  }
  // 43#2：导出族补 busy——保存对话框关闭后的写盘期间按钮不再可点
  const [exportBusy, setExportBusy] = useState('')
  const exportOriginal = async () => {
    if (!activeMaterial || exportBusy) return
    setExportBusy('original')
    try {
      const destination = await backend.saveMaterialFile(activeMaterial.title, activeMaterial.kind.toLowerCase())
      if (!destination) return
      await backend.exportMaterialOriginal(activeMaterial.id, destination)
      notify('原件已校验并导出')
    } catch (error) { reportBackendError(error) } finally { setExportBusy('') }
  }
  const exportText = async () => {
    if (!activeMaterial?.text || exportBusy) return
    setExportBusy('text')
    try {
      const destination = await backend.saveMaterialFile(activeMaterial.title, 'txt')
      if (!destination) return
      await backend.exportMaterialText(activeMaterial.id, destination)
      notify('解析文本已由原生后端写入文件')
    } catch (error) { reportBackendError(error) } finally { setExportBusy('') }
  }
  // 20#5：删除资料/笔记为不可恢复操作，补确认对话框
  const [deleteMaterialOpen, setDeleteMaterialOpen] = useState(false)
  const [deleteNoteOpen, setDeleteNoteOpen] = useState(false)
  const deleteMaterial = async (id: number) => {
    setMaterialBusy(true)
    try {
      await backend.deleteMaterial(id)
      setActiveMaterial(null)
      setDeleteMaterialOpen(false)
      notify('资料记录及可用原件已删除')
    } catch (error) { reportBackendError(error, 'write') } finally { setMaterialBusy(false) }
  }

  // 51#4：打开序号守卫——快速连点笔记 A 再 B 时两次 getDraft 并发，A 后到
  // 会把整个编辑器覆盖回 A，用户在「以为是 B」的界面继续打字并保存进 A
  const openingNoteSeq = useRef(0)
  // 91#6：getDraft IPC 往返期间（慢盘数百 ms）卡片原先无任何响应外观，
  // 用户感知为「点了没反应」可能连点——按卡片显示 pending 态
  const [openingNoteId, setOpeningNoteId] = useState<number | 'new' | null>(null)
  const openNote = (note?: Note) => {
    const ticket = ++openingNoteSeq.current
    const key = `deep-tutor-draft-${note?.id || 'new'}`
    setOpeningNoteId(note?.id ?? 'new')
    backend.getDraft<{ title: string; content: string; tag: string }>(key).then(({ value: draft, revision }) => {
      // 156#2：ref 写入在序号守卫之后——旧响应后到不再污染 B 编辑器的
      // 版本基线（原先以 A 的 revision 提交触发假冲突冻结）
      if (ticket !== openingNoteSeq.current) return
      draftRevisionRef.current = revision
      setActiveNote(note || null); setDraftRestored(Boolean(draft))
      if (draft) { setNoteTitle(draft.title); setNoteContent(draft.content); setNoteTag(draft.tag); setDirty(true) }
      else { setNoteTitle(note?.title || ''); setNoteContent(note?.content || ''); setNoteTag(note?.tag || DEFAULT_NOTE_TAG); setDirty(false) }
      setNoteOpen(true); setOpeningNoteId(null)
    }).catch(error => {
      if (ticket !== openingNoteSeq.current) return
      reportBackendError(error)
      // 156#2：兜底路径重置版本基线——草稿读失败时不携带上一次打开的
      // revision（保存前忽略期望版本，由后端按真实版本判定）
      draftRevisionRef.current = null
      setActiveNote(note || null); setDraftRestored(false); setNoteTitle(note?.title || ''); setNoteContent(note?.content || ''); setNoteTag(note?.tag || DEFAULT_NOTE_TAG); setDirty(false); setNoteOpen(true); setOpeningNoteId(null)
    })
  }
  // 82#4：冲突冻结时给出明确出口——原先 draftBlocked 下 closeNote 直接
  // return，X/Esc/遮罩全部无声失效，编辑器「关不掉、无反馈」
  const closeNote = () => { if (draftBlocked.current) { setConflictOpen(true); return }; if (dirty) setDiscardOpen(true); else setNoteOpen(false) }

  // 74#11：在选区处插入/包裹——有选中文字时用前后缀包裹，否则在光标处
  // 插入前缀+后缀模板并落焦还原光标
  const insertAtSelection = (prefix: string, suffix = '') => {
    const area = noteAreaRef.current
    if (!area) { setNoteContent(noteContent + prefix + suffix); setDirty(true); return }
    const start = area.selectionStart
    const end = area.selectionEnd
    const selected = noteContent.slice(start, end)
    const next = noteContent.slice(0, start) + prefix + (selected || '') + suffix + noteContent.slice(end)
    setNoteContent(next)
    setDirty(true)
    requestAnimationFrame(() => {
      area.focus()
      const caret = start + prefix.length + (selected || '').length
      area.setSelectionRange(caret, caret)
    })
  }
  const saveNote = async () => {
    if (saving || !noteTitle.trim() || !noteContent.trim()) return
    draftBlocked.current = true
    setSaving(true)
    try {
      // 156#8：容忍已拒绝的草稿链（对齐 deleteNote）——冻结态/瞬时失败
      // 窗口下链尾 rejected 原先阻断笔记本体保存
      await draftWrite.current.catch(() => {})
      // 19#3：updated 持久化 ISO 时间戳，卡片渲染时格式化为相对时间；
      // 24#5：更新函数以最新集合为基准
      const stamp = new Date().toISOString()
      // 76#11：并发删除检测——map 不命中说明笔记已被其他窗口删除，
      // 原先零写入仍提示「已保存」误导用户
      let existed = true
      await setNotes(activeNote
        ? current => {
            const hit = current.some(n => n.id === activeNote.id)
            existed = hit
            return hit ? current.map(n => n.id === activeNote.id ? { ...n, title: noteTitle.trim(), content: noteContent.trim(), excerpt: noteContent.trim().slice(0, 90), tag: noteTagValue, updated: stamp } : n) : current
          }
        : current => [{ id: localId(), title: noteTitle.trim(), content: noteContent.trim(), excerpt: noteContent.trim().slice(0, 90), tag: noteTagValue, updated: stamp }, ...current])
      await backend.deleteDraft(draftKey)
      setDirty(false); setNoteOpen(false)
      if (activeNote && !existed) notify('这条笔记已在其他窗口被删除，本次修改未保存')
      else notify(activeNote ? '笔记修改已保存' : '新笔记已创建')
    } catch (error) { reportBackendError(error, 'write') } finally { draftBlocked.current = false; setSaving(false) }
  }
  const deleteNote = async () => {
    if (!activeNote || saving) return
    draftBlocked.current = true
    setSaving(true)
    try {
      await draftWrite.current.catch(() => {})
      await setNotes(current => current.filter(n => n.id !== activeNote.id))
      await backend.deleteDraft(draftKey)
      setDirty(false); setNoteOpen(false); notify('笔记已删除')
    } catch (error) { reportBackendError(error, 'write') } finally { draftBlocked.current = false; setSaving(false) }
  }
  const settleDraft = async (keep: boolean) => {
    if (saving) return
    draftBlocked.current = true
    setSaving(true)
    try {
      if (keep) await enqueueDraft(true)
      else {
        await draftWrite.current
        await backend.deleteDraft(draftKey)
      }
      setDirty(false); setDiscardOpen(false); setNoteOpen(false)
      if (keep) notify('草稿已由原生后端保存，下次打开可恢复')
    } catch (error) { reportBackendError(error, 'write') } finally { draftBlocked.current = false; setSaving(false) }
  }
  const exportNotes = async () => {
    if (exportBusy) return
    setExportBusy('notes')
    try {
      const destination = await backend.saveMaterialFile('DeepTutor-notes', 'zip')
      if (!destination) return
      const result = await exportBackend.notesArchive(destination)
      notify(`已由原生后端导出 ${result.count} 条 Markdown 笔记与清单（${result.bytes.toLocaleString()} 字节）`)
    } catch (error) { reportBackendError(error) } finally { setExportBusy('') }
  }
  const importNotes = async () => {
    if (importing) return
    setImporting(true)
    try {
      const selected = await notesBackend.openFiles()
      // 62#7：多选逐个导入（ZIP 归档单选一次即可含至多 1000 条）
      const paths = Array.isArray(selected) ? selected : selected ? [selected] : []
      if (!paths.length) return
      let imported = 0
      const failures: string[] = []
      for (const path of paths) {
        try { imported += await onImportNotes(path) }
        catch (error) { failures.push(`${path.split(/[\\\\/]/).pop() ?? path}：${backendErrorMessage(error)}`) }
      }
      if (imported) notify(`已由原生后端追加 ${imported} 条笔记，原有内容未覆盖`)
      if (failures.length) notify(`${failures.length} 个文件导入失败：${failures[0]}${failures.length > 1 ? ' 等' : ''}`)
    } catch (error) { reportBackendError(error, 'write') } finally { setImporting(false) }
  }
  return <div className="page library-page">
    <div className="page-heading"><div><h1>{tab === '笔记' ? '共学笔记' : tab === '资料库' ? '资料库' : '资料与 Wiki'}</h1><p>选择真实资料后提问，回答经你确认再保存为笔记；原始资料与引用保持可追溯。</p></div><div className="heading-actions">{tab === '笔记' && <Button variant="secondary" disabled={importing} onClick={() => { void importNotes() }}><FileArchive size={17} />{importing ? '正在导入…' : '批量导入'}</Button>}{tab === '笔记' ? <Button disabled={openingNoteId === 'new'} onClick={() => openNote()}><NotebookPen size={18} />{openingNoteId === 'new' ? '正在打开…' : '新建笔记'}</Button> : <Button disabled={importing} onClick={() => { void importMaterials() }}><Upload size={18} />{importing ? `正在导入${importCount ? ` ${importCount}` : ''}…` : '导入资料'}</Button>}</div></div>
    <div className="library-toolbar"><div className="library-tabs">{['笔记', '资料库', 'Wiki 问答'].map(item => <button key={item} className={tab === item ? 'active' : ''} aria-pressed={tab === item} onClick={() => { setTab(item); setFilter('全部'); if (item === 'Wiki 问答') seedWikiScope() }}>{item === '笔记' ? <NotebookPen size={17} /> : item === '资料库' ? <Folder size={17} /> : <BookOpen size={17} />}{item === 'Wiki 问答' ? '资料与 Wiki' : item}<span>{item === '笔记' ? notes.length : item === '资料库' ? resources.length : ''}</span></button>)}</div>{tab !== 'Wiki 问答' && <div className="search-field"><Search size={17} /><input value={query} onChange={e => setQuery(e.target.value)} placeholder={`搜索${tab}…`} aria-label={`搜索${tab}`} />{query && <button aria-label="清除搜索" onClick={() => setQuery('')}><X size={15} /></button>}</div>}</div>
    {tab !== 'Wiki 问答' && <div className="filter-row">{(tab === '笔记' ? ['全部', ...noteTags] : ['全部', 'PDF', '视频', '网页', '音频', '文件']).map(item => <button className={filter === item ? 'active' : ''} aria-pressed={filter === item} key={item} onClick={() => setFilter(item)}>{item}</button>)}<span />{tab === '笔记' && <Button variant="ghost" size="sm" disabled={exportBusy !== ''} onClick={() => { void exportNotes() }}>{exportBusy === 'notes' ? '正在等待选择保存位置…' : <><Download size={16} />ZIP 导出</>}</Button>}</div>}
    {tab === '笔记' && <>{filteredNotes.length ? <><div className="notes-grid">{filteredNotes.slice(0, visibleNotesLimit).map(note => { const links = overviewLinks.get(note.id) ?? 0; return <button className="note-card" key={note.id} disabled={openingNoteId === note.id} onClick={() => openNote(note)}><div className="note-card-top"><Badge tone="neutral">{note.tag}</Badge><span>{formatUpdated(note.updated)}</span></div><h2>{note.title}</h2><p>{note.excerpt}</p><div className="note-card-bottom"><span><Link2 size={14} />{openingNoteId === note.id ? '正在打开…' : links ? `关联 ${links} 个知识节点` : '未关联知识节点'}</span>{openingNoteId === note.id ? <LoaderCircle size={16} className="spin" /> : <ChevronRight size={17} />}</div></button> })}</div>{filteredNotes.length > visibleNotesLimit && <div className="notes-more"><p className="form-help">已显示前 {visibleNotesLimit} 条（共 {filteredNotes.length} 条匹配）。</p><Button variant="secondary" size="sm" onClick={() => setVisibleNotesLimit(current => current + VISIBLE_NOTES_LIMIT)}>显示更多笔记</Button></div>}</> : <EmptyState title="没有找到匹配的笔记" description="尝试清除搜索词或切换标签，也可以现在创建一条新笔记。" action={<Button disabled={openingNoteId === 'new'} onClick={() => openNote()}>{openingNoteId === 'new' ? '正在打开…' : '新建笔记'}</Button>} />}</>}
    {tab === '资料库' && <>{filteredResources.length ? <div className="resource-list">{filteredResources.map(resource => <button className="resource-row" key={resource.id} onClick={() => { void openMaterial(resource.id) }}><span className="resource-type">{resource.type === 'PDF' ? <FileText size={22} /> : resource.type === '视频' ? <Film size={22} /> : resource.type === '网页' ? <Globe2 size={22} /> : resource.type === '音频' ? <FileAudio size={22} /> : <File size={22} />}</span><div className="resource-copy"><div><Badge tone="neutral">{resource.type}</Badge><span>{resource.meta}</span></div><h3>{resource.title}</h3><ProgressBar value={resource.progress} srLabel={`资料解析进度 ${Math.round(resource.progress)}%`} /></div><span className="resource-percent">{resource.progress}%</span><ChevronRight size={18} /></button>)}</div> : <EmptyState title="这里还没有匹配的资料" description="通过原生文件选择器导入资料，原件暂存后可开始解析。" action={<Button disabled={importing} onClick={() => { void importMaterials() }}><Upload size={17} />导入资料</Button>} />}</>}
    {tab === 'Wiki 问答' && <WikiPanel resources={resources} notify={notify} selected={wikiSelected} onSelectedChange={setWikiSelection} aiEnabled={aiEnabled} onAsk={onAskTeacher ? (question, materialIds) => onAskTeacher(`【资料与 Wiki 问学】用户选择的资料 ID：${materialIds.join('、')}。请先用 knowledge.read 逐份读取这些真实资料；需要引用时用 knowledge.locate 逐字定位，不得使用未读取的来源。资料不足时明确说明。问题：${question}`) : undefined} />}
    <section className="library-bottom"><div><Tag size={18} /><span>资料库概览</span></div><p><strong>{notes.length + resources.length}</strong> 个条目 · <strong>{libraryOverview?.linkedNodes ?? 0}</strong> 个已关联知识节点 · 笔记、原件及解析文本由原生后端管理</p><button onClick={() => setCheckOpen(true)}>检查资料库<ShieldCheck size={16} /></button></section>

    <Modal open={checkOpen} onClose={() => setCheckOpen(false)} title="真实资料库检查" wide><div className="form-stack"><p className="form-help">检查当前用户的笔记关联、完全相同的正文、原件可用性和解析状态。不会自动删除笔记或原件。</p><div className="form-grid"><div><strong>{libraryOverview?.unlinkedNotes ?? '—'}</strong><p>未关联笔记</p></div><div><strong>{libraryOverview?.duplicateNoteGroups ?? '—'}</strong><p>重复正文组</p></div><div><strong>{libraryOverview?.missingOriginals ?? '—'}</strong><p>缺失原件</p></div><div><strong>{libraryOverview?.failedMaterials ?? '—'}</strong><p>解析失败</p></div></div><div className="milestone-list">{libraryOverview?.issues.map(issue => <div className="milestone-row" key={issue.id}><span className="milestone-marker"><Tag size={15} /></span><div><strong>{issue.title}</strong><p>{issue.detail}</p></div><Badge tone={issue.severity === 'error' ? 'red' : issue.severity === 'warning' ? 'amber' : 'neutral'}>{issue.severity === 'error' ? '失败' : issue.severity === 'warning' ? '需检查' : '提示'}</Badge>{issue.noteId && notes.some(note => note.id === issue.noteId) ? <Button variant="ghost" size="sm" onClick={() => { const note = notes.find(item => item.id === issue.noteId); if (note) { setCheckOpen(false); openNote(note) } }}>打开笔记</Button> : issue.materialId && resources.some(resource => resource.id === issue.materialId) ? <Button variant="ghost" size="sm" onClick={() => { setCheckOpen(false); void openMaterial(issue.materialId!) }}>打开资料</Button> : null}</div>)}{libraryOverview && !libraryOverview.issues.length && <EmptyState title="当前没有需要提示的条目" description="没有重复正文、未关联笔记、缺失原件或解析失败。此结果只描述上述真实检查范围。" />}{!libraryOverview && (libraryError ? <div className="form-error" role="alert"><p>{libraryError}</p><Button variant="secondary" size="sm" onClick={() => { setLibraryError(''); setLibraryReloadKey(current => current + 1) }}>重新检查</Button></div> : <p>正在读取真实笔记、关联和资料状态…</p>)}</div></div></Modal>
    <Modal open={noteOpen} onClose={closeNote} title={activeNote ? '编辑笔记' : '新建笔记'} wide><div className="note-editor"><div className="editor-meta"><input value={noteTitle} disabled={saving} onChange={e => { setNoteTitle(clampToBytes(e.target.value, 500)); setDirty(true) }} placeholder="笔记标题" aria-label="笔记标题" />{/* 82#5：标签改为可输入 combobox——原先 select 只有既有标签，词表被冻结无法新增 */}<><input list="note-tag-options" value={noteTag} disabled={saving} onChange={e => { setNoteTag(clampToBytes(e.target.value, 100)); setDirty(true) }} placeholder="输入或选择标签（留空按未分类保存）" aria-label="笔记标签" /><datalist id="note-tag-options">{noteTags.map(tag => <option key={tag} value={tag} />)}</datalist></></div>{draftRestored && <div className="draft-notice"><Check size={15} />已恢复未保存草稿；本地草稿与离开警告双重保护。</div>}<div className="editor-toolbar"><span>Markdown + GFM + LaTeX</span>{/* 60#5：51#14 的保存期锁定未覆盖工具栏——点击仍追加内容并置 dirty，不进本次保存载荷 */}<button disabled={saving} onClick={() => insertAtSelection('\n## ', '\n')}>H2</button><button disabled={saving} onClick={() => insertAtSelection('**', '**')}>加粗</button><button disabled={saving} onClick={() => insertAtSelection('\n- ', '')}>列表</button><button disabled={saving} onClick={() => insertAtSelection('\n```ts\n', '\n```\n')}>代码</button><button disabled={saving} onClick={() => insertAtSelection('\n$$\nP(A|B)=\\frac{P(B|A)P(A)}{P(B)}', '\n$$\n')}>公式</button></div>{/* 51#14：保存 IPC 在途期间禁用输入——原先窗口内继续打字的内容不进保存值即被丢弃 */}
<div className="note-editor-grid"><textarea ref={noteAreaRef} value={noteContent} disabled={saving} onChange={e => { setNoteContent(clampToBytes(e.target.value, 1000000)); setDirty(true) }} placeholder="用自己的话记录理解，而不只是摘抄…" aria-label="笔记 Markdown 正文" /><article className="note-preview"><MemoMarkdown text={previewText || '实时预览将在这里显示。'} /></article></div><div className="editor-footer"><span>{/* 109#4：后端按 UTF-8 字节限 1MB，原先按 UTF-16 码元计数——纯中文 33 万字即达上限而界面无从预判 */}{utf8Bytes(noteContent).toLocaleString()} / 1,000,000 字节{utf8Bytes(noteContent) > 950000 ? ' · 接近上限' : ''} · {dirty ? '草稿自动暂存中' : '已保存'}</span><div>{activeNote && onAskTeacher && <><Button variant="secondary" disabled={!aiEnabled || saving} onClick={() => onAskTeacher(`【共学笔记】请先用 knowledge.read 读取 note:${activeNote.id} 的真实内容，再围绕这篇笔记回答我的学习问题；不要声称读取了其他笔记。`)}>询问方舟老师</Button><Button variant="ghost" disabled={!aiEnabled || saving} onClick={() => onAskTeacher(`【共学笔记】请先用 knowledge.read 读取 note:${activeNote.id}，给出整理后的 Markdown 建议稿；只提供预览，不自动修改原笔记。`)}>整理建议</Button></>}{activeNote && <Button variant="ghost" disabled={saving} onClick={() => setDeleteNoteOpen(true)}><Trash2 size={16} />删除</Button>}<Button onClick={saveNote} disabled={saving || !noteTitle.trim() || !noteContent.trim()}>保存笔记</Button></div></div></div></Modal>
    {/* 126#3：确认文案与后端真实行为一致——被方案/Wiki/项目/Agent 产物引用的资料会被
        material_in_use 拒绝删除（65#6 防护），原先承诺「引用会失效」与结果相反；
        P-125：补第四域 Agent 产物——后端 154#7 起同样拦截产物内嵌的引用 */}
    <ConfirmDialog open={deleteMaterialOpen} onClose={() => setDeleteMaterialOpen(false)} onConfirm={() => { if (activeMaterial) void deleteMaterial(activeMaterial.id) }} title="删除这份资料？" description="将同时删除资料记录与可用原件文件；若资料已被学习方案、Wiki 问答、项目版本或 Agent 产物引用，将无法删除（原文证据受保护）；未被引用时此操作不可恢复。" confirmLabel="确认删除" busy={materialBusy || exportBusy !== ''} />
    <ConfirmDialog open={deleteNoteOpen} onClose={() => setDeleteNoteOpen(false)} onConfirm={() => { setDeleteNoteOpen(false); void deleteNote() }} title="删除这条笔记？" description="笔记正文与关联知识节点将一并移除；此操作不可恢复（可先保留草稿再删除）。" confirmLabel="确认删除" busy={saving} />
    <Modal open={discardOpen} onClose={() => { if (!saving) setDiscardOpen(false); else window.dispatchEvent(new CustomEvent('backend-notice', { detail: '正在等待原生后端写入草稿，弹窗保持打开；请稍候。' })) }} title="关闭但保留草稿？"><div className="confirm-dialog"><p>保留时会先等待原生后端写入；丢弃时会删除后端草稿。</p><div><Button variant="ghost" disabled={saving} onClick={() => { void settleDraft(false) }}>丢弃草稿</Button><Button disabled={saving} onClick={() => { void settleDraft(true) }}>保留草稿并关闭</Button></div></div></Modal>
    {/* 82#4：并发冲突冻结的关闭出口——放弃本地修改不动后端草稿 */}
    <Modal open={conflictOpen} onClose={() => setConflictOpen(false)} title="草稿已因并发修改冻结"><div className="confirm-dialog"><p>另一窗口已保存此笔记，自动保存已停止。本地未保存的修改无法再写入；关闭将放弃这些修改，已保存版本与后端草稿不受影响。</p><div><Button variant="secondary" onClick={() => setConflictOpen(false)}>继续编辑</Button><Button onClick={() => { setConflictOpen(false); draftBlocked.current = false; setDirty(false); setNoteOpen(false) }}>放弃本地修改并关闭</Button></div></div></Modal>
    <Modal open={Boolean(activeMaterial) || openingMaterial !== null} onClose={closeMaterial} title="资料管理" wide>{activeMaterial ? <div className="resource-detail"><div className="resource-detail-head"><FileText size={25} /><div><h2>{activeMaterial.title}</h2><p>{activeMaterial.kind} · {activeMaterial.size.toLocaleString()} 字节</p></div><Badge tone={materialTone(activeMaterial.status)}>{materialStatus[activeMaterial.status] || activeMaterial.status}</Badge></div><div className="library-tabs">{['解析文本', '原件信息'].map(item => <button className={resourceTab === item ? 'active' : ''} aria-pressed={resourceTab === item} key={item} onClick={() => setResourceTab(item)}>{item}</button>)}</div>{resourceTab === '解析文本' ? <div className="parsed-text"><div><span>{activeMaterial.textLength} 字 · {activeMaterial.parseMode || '尚未解析'}</span><Button variant="secondary" size="sm" disabled={!activeMaterial.text || exportBusy !== '' || materialBusy} onClick={() => { void exportText() }}><Download size={15} />{exportBusy === 'text' ? '正在等待选择保存位置…' : '导出文本'}</Button></div>{activeMaterial.warning && <p className="setting-note">{activeMaterial.warning}</p>}{activeMaterial.error && <p className="setting-note">{activeMaterial.error.code}：{activeMaterial.error.message}</p>}{activeMaterial.text ? <><pre style={{ whiteSpace: 'pre-wrap', overflowWrap: 'anywhere' }}>{materialPreview.text}</pre>{materialPreview.truncated && <p className="setting-note">解析全文共 {activeMaterial.textLength} 字，此处仅显示前 {MATERIAL_PREVIEW_CHARS} 字；完整文本请用「导出文本」保存到本地查看。</p>}</> : <p>{['queued', 'parsing', 'cancelling'].includes(activeMaterial.status) ? '正在等待原生后端写入解析结果。' : '当前没有已保存的解析文本。'}</p>}</div> : <div className="original-info">{mediaBackend.isMedia(activeMaterial.kind) && <MediaPlayer material={activeMaterial} />}<div><span>原件状态</span><strong>{activeMaterial.originalAvailable ? '可用，已通过导入校验' : '无可用原件'}</strong></div><div><span>解析状态</span><strong>{materialStatus[activeMaterial.status] || activeMaterial.status} · {activeMaterial.progress}%</strong></div><div><span>SHA-256</span><code style={{ overflowWrap: 'anywhere' }}>{activeMaterial.sha256 || '无原件哈希'}</code></div><div className="data-actions">{['queued', 'parsing', 'cancelling'].includes(activeMaterial.status) ? <Button variant="secondary" disabled={materialBusy || activeMaterial.status === 'cancelling'} onClick={() => { void cancelParse(activeMaterial.id) }}>请求取消</Button> : <Button disabled={!activeMaterial.originalAvailable || materialBusy || !mediaBackend.isText(activeMaterial.kind)} onClick={() => { void startParse(activeMaterial.id) }}>{mediaBackend.isText(activeMaterial.kind) ? activeMaterial.status === 'staged' ? '开始解析' : '重新解析' : '仅原件预览，不支持内容识别'}</Button>}<Button variant="secondary" disabled={!activeMaterial.originalAvailable || exportBusy !== '' || materialBusy} onClick={() => { void exportOriginal() }}>{exportBusy === 'original' ? '正在等待选择保存位置…' : '导出原件'}</Button><Button variant="ghost" disabled={materialBusy || exportBusy !== '' || ['queued', 'parsing', 'cancelling'].includes(activeMaterial.status)} onClick={() => setDeleteMaterialOpen(true)}><Trash2 size={16} />删除资料</Button></div></div>}</div> : <p>正在读取原生资料记录…</p>}</Modal>
  </div>
}
