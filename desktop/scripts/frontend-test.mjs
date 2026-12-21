#!/usr/bin/env node
// 前端回归测试：Markdown 预处理与主题缓存。
//
// 仓库前端此前没有自动化测试通道（make test 只跑 Rust 套件），P-129 的定界符
// 改写与 P-123 的主题缓存只靠临时探针验证，改动后没有兜底。本脚本用 Node 自带
// 的 test runner 补上这条通道，不新增任何依赖：
// - 公式部分直接加载 desktop/src/markdown/prepare.ts（Node 原生剥离类型），
//   并用应用同款插件链（remark-gfm + remark-math + rehype-katex）渲染成 HTML，
//   断言「渲染成公式」而不是只断言字符串改写结果；
// - 主题部分用最小的 localStorage/document 替身跑 desktop/src/theme.ts，
//   覆盖「缓存按账户分区」这条 P-123 返工口径。
//
// 运行：node desktop/scripts/frontend-test.mjs（make test 会执行）

import { test } from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync, readdirSync } from 'node:fs'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import ReactMarkdown from 'react-markdown'
import remarkGfm from 'remark-gfm'
import remarkMath from 'remark-math'
import rehypeKatex from 'rehype-katex'
import { prepareMarkdown } from '../src/markdown/prepare.ts'
import { applyAccountTheme, cacheTheme, readCachedTheme } from '../src/theme.ts'
import { readableErrorMessage } from '../src/errors.ts'
import { EMPTY_RATE_VALUES, editRateDraft, hasSavedRate, rateDisplayValues, rateDraftCommitted, savedRateValues } from '../src/usageRateDraft.ts'
import { deliversTo, pluginSetShrunk, subscriptionTargetsInternalNamespace } from '../src/pluginEventScope.ts'
import { guardAppSnapshot, SNAPSHOT_INCOMPATIBLE_MESSAGE } from '../src/backend/appSnapshot.ts'
import { decideTransientRetry, MAX_TRANSIENT_RETRIES, TRANSIENT_RETRY_DELAY_MS } from '../src/backend/transientRetry.ts'
import { gamePageIds, isNavigationPage, navigationForGameUI, primaryForPage, primaryNavigation, tutorSessionTitles, workspaceLandingPage, createNavigationContext, navigationContextForWorkspace } from '../src/navigation.ts'
import { achievementSummary, buildAchievements } from '../src/game/achievements.ts'
import { characterCatalog, characterLoreSource, characterSkillCounts, loreChapters, parseCharacterLore, realmRules } from '../src/game/characterCatalog.ts'
import { hasUsableProvider, isUsableProvider } from '../src/backend/providerGate.ts'
import { qingqueModelScale, qingqueViewMetrics } from '../src/game/qingqueScene.ts'
import { normalizeModelMetadata } from '../src/game/modelLoader.ts'
import { containsSecret, detectProviderPreset, parseOnboardingFields, redactSecrets, resolveOnboardingProvider } from '../src/backend/onboarding.ts'
import { layout } from '../src/components/questionNetworkLayout.ts'
import { changedSnapshotNamespaces, sameSnapshotVersions } from '../src/backend/snapshotChanges.ts'
import { snapshotStore } from '../src/backend/snapshotStore.ts'

/** 读取前端源文件（用于「行为只能靠源码断言」的场景） */
function readSource(relative) {
  return readFileSync(new URL(relative, import.meta.url), 'utf8')
}

/** 去掉行注释（源码断言不能被注释里的示例代码命中） */
function stripLineComments(source) {
  return source
    .split(/\r?\n/)
    .map(line => line.replace(/\/\/.*$/, ''))
    .join('\n')
}

test('分类调整与题库管理均使用真实后端命令', () => {
  const map = stripLineComments(readSource('../src/pages/KnowledgeMap.tsx'))
  const tree = stripLineComments(readSource('../src/components/KnowledgeTree.tsx'))
  const bank = stripLineComments(readSource('../src/components/BankPanel.tsx'))
  const practice = stripLineComments(readSource('../src/pages/Practice.tsx'))
  assert.ok(map.includes('backend.refineKnowledgeTaxonomy'))
  assert.ok(map.includes('backend.adjustKnowledgeNode'))
  assert.ok(map.includes('backend.undoKnowledgeAdjustment'))
  assert.ok(map.includes('backend.rollbackKnowledgeTree'))
  assert.ok(tree.includes('ConfirmDialog'))
  assert.ok(bank.includes('practiceBankBackend.registerSource'))
  assert.ok(bank.includes('practiceBankBackend.importFile'))
  assert.ok(bank.includes('practiceBankBackend.resolveDedup'))
  assert.ok(bank.includes('practiceBankBackend.resolveDedupItem'))
  assert.ok(bank.includes('practiceBankBackend.reviewDedupItem'))
  assert.ok(bank.includes('subjectiveIndependentReview'))
  assert.ok(bank.includes('semanticDedupReview'))
  assert.ok(bank.includes('保留此题'))
  assert.ok(bank.includes('丢弃此题'))
  assert.ok(bank.includes('practiceBankBackend.retireSource'))
  assert.ok(practice.includes('practiceBankBackend.createSet'))
  assert.ok(practice.includes('practiceBankBackend.promoteSet'))
})

test('知识地图：总览与网络双向恢复，分类管理按需开放且数据口径分轨', () => {
  const map = stripLineComments(readSource('../src/pages/KnowledgeMap.tsx'))
  const tree = stripLineComments(readSource('../src/components/KnowledgeTree.tsx'))
  const network = stripLineComments(readSource('../src/components/QuestionNetwork.tsx'))
  assert.ok(map.includes("useState<'overview' | 'network'>('overview')"))
  assert.ok(map.includes("overviewMode === 'tree' ? undefined : 'none'"))
  assert.ok(map.includes('management={manageMode}'))
  assert.ok(map.includes('历史测评掌握度'))
  assert.ok(map.includes('已测覆盖'))
  assert.ok(tree.includes('management &&'))
  assert.ok(tree.includes('onPracticeNode'))
  assert.ok(network.includes('返回分类树'))
})

test('三维题目网络布局稳定且全部坐标有限', () => {
  const network = {
    center: { id: 'q:1' },
    nodes: [
      { id: '1:subject', level: 1, title: '数学' },
      { id: '1:section', level: 2, title: '代数' },
      { id: '1:node', level: 3, title: '方程' },
      { id: '2:node', level: 3, title: '函数' },
    ],
    edges: [
      { from: '1:subject', to: '1:section', kind: 'contains' },
      { from: '1:section', to: '1:node', kind: 'contains' },
    ],
  }
  const first = layout(network)
  const second = layout(network)
  for (const [id, position] of first) {
    assert.deepEqual(position.toArray(), second.get(id).toArray())
    assert.ok(position.toArray().every(Number.isFinite), `${id} 坐标必须有限`)
  }
  assert.notDeepEqual(first.get('1:section').toArray(), first.get('1:node').toArray())
})

test('搜索展开祖先与一层子级，二维树保留未测/未掌握区分', () => {
  const network = stripLineComments(readSource('../src/components/QuestionNetwork.tsx'))
  const tree = stripLineComments(readSource('../src/components/KnowledgeTree.tsx'))
  assert.ok(network.includes("while (current)"))
  assert.ok(network.includes("edge.kind === 'contains' && edge.from === selectedId"))
  assert.ok(network.includes('entry.mesh.visible = expandedIds.has(id)'))
  assert.ok(network.includes('new THREE.WebGLRenderer'))
  assert.ok(network.includes('network-fallback-list'))
  assert.ok(tree.includes('node-dot mastered'))
  assert.ok(tree.includes('node-dot learning'))
  assert.ok(tree.includes('node-dot untested'))
  assert.ok(tree.includes('summary.masteryPercent'))
})

test('增量快照只选择 revision 变化的集合，并单独检测 drafts', () => {
  const current = { tasks: 1, notes: 2, resources: 3, projects: 4, preferences: 5, drafts: 6 }
  const next = { ...current, notes: 3, preferences: 7, drafts: 8 }
  assert.deepEqual(changedSnapshotNamespaces(current, next), ['notes', 'preferences'])
  assert.equal(sameSnapshotVersions(current, next), false)
  assert.equal(sameSnapshotVersions(current, { ...current }), true)
  assert.deepEqual(changedSnapshotNamespaces(current, { ...current, drafts: 9 }), [])
  assert.equal(sameSnapshotVersions(current, { ...current, drafts: 9 }), false)
})

test('稳态同步使用轻量版本回执，保留全量换代入口', () => {
  const source = stripLineComments(readSource('../src/backend/useBackendState.ts'))
  assert.ok(source.includes('backend.getAppStateVersions()'))
  assert.ok(source.includes('backend.getCollection<'))
  assert.ok(source.includes('applySnapshot(await backend.getAppState()'))
  assert.ok(source.includes('snapshotStore.set(next)'))
})

test('快照存储保留未变化集合引用，笔记更新不广播为新任务集合', () => {
  const original = snapshotStore.current
  let notifications = 0
  const unsubscribe = snapshotStore.subscribe(() => { notifications += 1 })
  try {
    const next = { ...original, notes: [...original.notes], lastEventId: original.lastEventId + 1 }
    snapshotStore.set(next)
    assert.equal(notifications, 1)
    assert.equal(snapshotStore.current.tasks, original.tasks)
    assert.notEqual(snapshotStore.current.notes, original.notes)
  } finally {
    snapshotStore.set(original)
    unsubscribe()
  }
})

test('三维模型在页面隐藏或离开视口时暂停动画循环', () => {
  const source = stripLineComments(readSource('../src/components/GLBModel.tsx'))
  assert.ok(source.includes("document.addEventListener('visibilitychange', onVisibility)"))
  assert.ok(source.includes('new IntersectionObserver'))
  assert.ok(source.includes('if (disposed || document.hidden || !inViewport) return'))
})

/** 前端源码根目录 */
const SRC_ROOT = new URL('../src/', import.meta.url)

/** 递归列出 src 下的前端源文件 */
function listSourceFiles(dir = SRC_ROOT) {
  const files = []
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const child = new URL(`${entry.name}${entry.isDirectory() ? '/' : ''}`, dir)
    if (entry.isDirectory()) files.push(...listSourceFiles(child))
    else if (/\.tsx?$/.test(entry.name)) files.push(child)
  }
  return files
}

/** 用应用同款插件链渲染预处理后的 Markdown */
function renderHtml(source) {
  return renderToStaticMarkup(createElement(
    ReactMarkdown,
    { remarkPlugins: [remarkGfm, remarkMath], rehypePlugins: [rehypeKatex] },
    prepareMarkdown(source),
  ))
}

/** 断言：渲染结果里出现 KaTeX 公式 */
function assertFormula(source, label) {
  const html = renderHtml(source)
  assert.ok(html.includes('katex'), `${label}：应渲染成公式，实际输出 ${html}`)
}

/** 断言：渲染结果里没有公式（保持字面量） */
function assertNoFormula(source, label) {
  const html = renderHtml(source)
  assert.ok(!html.includes('katex'), `${label}：不应渲染成公式，实际输出 ${html}`)
}

test('P-129：`\\[…\\]` 独占一行按块级显示公式改写', () => {
  assert.equal(prepareMarkdown('\\[x^2 + y^2 = z^2\\]'), '$$\nx^2 + y^2 = z^2\n$$')
  assertFormula('\\[x^2 + y^2 = z^2\\]', '单行块级写法')
})

test('P-129：`\\[…\\]` 跨行块级写法按块级显示公式改写', () => {
  assert.equal(prepareMarkdown('\\[\nx^2\n\\]'), '$$\nx^2\n$$')
  assertFormula('\\[\nx^2\n\\]', '跨行块级写法')
})

test('P-129：段落中间的 `\\[…\\]` 按行内公式改写', () => {
  assert.equal(prepareMarkdown('公式 \\[x^2\\] 结束'), '公式 $$x^2$$ 结束')
  assertFormula('公式 \\[x^2\\] 结束', '行内写法')
})

test('P-129：`\\(…\\)` 一律按行内公式改写', () => {
  assert.equal(prepareMarkdown('公式 \\(x^2\\) 结束'), '公式 $x^2$ 结束')
  assertFormula('公式 \\(x^2\\) 结束', '圆括号行内写法')
})

test('P-129 返工：内容没有公式信号的 `\\[…\\]` 保留 markdown 转义原样', () => {
  // 字面量方括号不能被改写成公式：`[0]` 原文必须保留
  assert.equal(prepareMarkdown('普通文本 a\\[0\\] 结束'), '普通文本 a\\[0\\] 结束')
  assertNoFormula('普通文本 a\\[0\\] 结束', '字面量方括号')
  const html = renderHtml('普通文本 a\\[0\\] 结束')
  assert.ok(html.includes('a[0]'), `字面量方括号应渲染为 a[0]，实际输出 ${html}`)
})

test('P-129 返工：引用块内的块级写法同样改写', () => {
  assert.equal(prepareMarkdown('> \\[\n> x^2\n> \\]'), '> $$\n> x^2\n> $$')
  assertFormula('> \\[\n> x^2\n> \\]', '引用块块级写法')
})

test('P-129：围栏代码块与行内代码内的定界符原样保留', () => {
  const fenced = '```\n\\[x^2\\]\n```'
  assert.equal(prepareMarkdown(fenced), fenced)
  assertNoFormula(fenced, '围栏代码块')
  const inline = '代码 `\\[x^2\\]` 原样'
  assert.equal(prepareMarkdown(inline), inline)
  assertNoFormula(inline, '行内代码')
})

test('P-129：未闭合或内容为空的定界符原样保留', () => {
  assert.equal(prepareMarkdown('未闭合 \\[x^2'), '未闭合 \\[x^2')
  assert.equal(prepareMarkdown('空内容 \\[\\]'), '空内容 \\[\\]')
  assertNoFormula('未闭合 \\[x^2', '未闭合写法')
})

test('P-042：独占一行的单行 `$$…$$` 规范为多行块公式', () => {
  assert.equal(prepareMarkdown('$$x^2$$'), '$$\nx^2\n$$')
  assertFormula('$$x^2$$', '单行块公式')
})

/** 用最小的 localStorage / document 替身跑主题缓存模块 */
function withFakeStorage(run) {
  const store = new Map()
  const previousWindow = globalThis.window
  const previousDocument = globalThis.document
  globalThis.window = {
    localStorage: {
      getItem: key => (store.has(key) ? store.get(key) : null),
      setItem: (key, value) => { store.set(key, String(value)) },
      removeItem: key => { store.delete(key) },
    },
  }
  globalThis.document = { documentElement: { dataset: {} } }
  try {
    return run(store)
  } finally {
    globalThis.window = previousWindow
    globalThis.document = previousDocument
  }
}

test('P-123 返工：主题缓存按账户分区，账户之间互不串用', () => {
  withFakeStorage(() => {
    cacheTheme(1, 'dark')
    cacheTheme(2, 'light')
    assert.equal(readCachedTheme(1), 'dark')
    assert.equal(readCachedTheme(2), 'light')
    applyAccountTheme(1)
    assert.equal(globalThis.document.documentElement.dataset.theme, 'dark')
    applyAccountTheme(2)
    assert.equal(globalThis.document.documentElement.dataset.theme, 'light')
  })
})

test('P-123 返工：切换到未缓存的账户回落默认浅色', () => {
  withFakeStorage(() => {
    cacheTheme(1, 'dark')
    applyAccountTheme(9)
    assert.equal(globalThis.document.documentElement.dataset.theme, 'light')
  })
})

test('P-123 返工：旧版全局单键格式按活动账户兼容一次', () => {
  withFakeStorage(store => {
    store.set('deep-tutor.theme', 'dark')
    store.set('deep-tutor.theme.account', '7')
    assert.equal(readCachedTheme(7), 'dark')
  })
})

/**
 * 按 react-dom 生产版的错误构造器还原真实压缩串形态。
 * 仓库钉住 react-dom 18.3.1，其 cjs/react-dom.production.min.js 的 `function p(a)`
 * 生成：「Minified React error #<invariant>; visit <decoder>?invariant=<n>&args[]=<encoded> …」
 * （React 19 才改成 ?invocation=…，评审 NEW 指出旧夹具用的是 19 的形态）。
 */
function minifiedReactError(invariant, ...args) {
  let url = `https://reactjs.org/docs/error-decoder.html?invariant=${invariant}`
  for (const arg of args) url += `&args[]=${encodeURIComponent(arg)}`
  return `Minified React error #${invariant}; visit ${url} for the full message or use the non-minified dev environment for full errors and additional helpful warnings.`
}

test('P-130：生产版 React 压缩错误改写为中文说明并保留错误编号', () => {
  const raw = minifiedReactError(310, 'object with keys {bad}')
  const message = readableErrorMessage(new Error(raw))
  assert.ok(message.includes('#310'), `应保留错误编号，实际输出 ${message}`)
  assert.ok(!message.includes('reactjs.org'), `不应把外网链接原样展示，实际输出 ${message}`)
  assert.ok(!message.includes('Minified React error'), `不应原样展示压缩串，实际输出 ${message}`)
  assert.ok(/[\u4e00-\u9fff]/.test(message), `应给出中文说明，实际输出 ${message}`)
})

test('P-130 返工：夹具形态与仓库钉住的 react-dom 生产版压缩串一致', () => {
  const production = readSource('../node_modules/react-dom/cjs/react-dom.production.min.js')
  assert.ok(
    production.includes('error-decoder.html?invariant='),
    'react-dom 生产版应使用 ?invariant= 参数；夹具必须与实际产物同形态',
  )
  assert.ok(
    !production.includes('error-decoder.html?invocation='),
    '?invocation= 是 React 19 的形态，仓库钉住的是 18.3.1',
  )
  // 生产包构造器的三段模板都要与夹具生成器同形：前缀、参数拼接、尾句
  assert.ok(production.includes('"Minified React error #"'), '生产包应保留压缩串前缀')
  assert.ok(production.includes('"&args[]="+encodeURIComponent('), '生产包应按 args[] 逐个 URL 编码拼接')
  assert.ok(
    production.includes('for the full message or use the non-minified dev environment'),
    '生产包尾句应与夹具一致',
  )
  // 夹具生成器与生产包构造器同形：编号与参数都挂在 decoder URL 上
  const raw = minifiedReactError(310, 'object with keys {bad}')
  assert.ok(raw.includes('error-decoder.html?invariant=310'), `夹具应带 invariant 参数，实际 ${raw}`)
  assert.ok(raw.includes('&args[]=object%20with%20keys%20%7Bbad%7D'), `夹具应带编码后的 args[]，实际 ${raw}`)
})

test('P-130：非压缩错误原样透出', () => {
  assert.equal(readableErrorMessage(new TypeError('x is not a function')), 'x is not a function')
  assert.equal(readableErrorMessage('纯文本错误'), '纯文本错误')
})

test('P-130 返工：错误描述为空串时给出中文兜底文案，不返回空串', () => {
  const message = readableErrorMessage(new Error(''))
  assert.ok(message.length > 0, '空描述不得返回空串')
  assert.ok(/[\u4e00-\u9fff]/.test(message), `应给出中文说明，实际输出 ${message}`)
})

test('P-130：两级错误边界都经 readableErrorMessage 改写，不直接展示原始 message', () => {
  for (const file of ['../src/main.tsx', '../src/App.tsx']) {
    const source = readSource(file)
    assert.ok(
      source.includes('readableErrorMessage(error)'),
      `${file}：错误边界必须经 readableErrorMessage 改写，否则压缩串会原样显示`,
    )
    assert.ok(
      !source.includes('error instanceof Error ? error.message : String(error)'),
      `${file}：错误边界不得直接展示原始 error.message`,
    )
  }
})

test('P-130 返工：两级错误边界按独立失败标志决定是否渲染兜底页', () => {
  for (const file of ['../src/main.tsx', '../src/App.tsx']) {
    const source = readSource(file)
    assert.ok(source.includes('failed: true'), `${file}：捕获错误时必须置独立失败标志`)
    assert.ok(
      source.includes('if (this.state.failed)'),
      `${file}：兜底页判定必须依据失败标志，而不是文案真值`,
    )
    assert.ok(
      !source.includes('if (this.state.message)'),
      `${file}：不得用文案真值判定是否渲染兜底页（空描述会退回子树再次抛错）`,
    )
  }
})

test('P-007：运维面板不消费失败事件，避免体检失败自激循环', () => {
  const source = readSource('../src/components/MaintenancePanel.tsx')
  assert.ok(
    source.includes("if (event.kind === 'maintenance.failed') return"),
    '面板必须忽略 maintenance.failed——失败事件再拉报告会闭合回路',
  )
})

test('P-135：方案完成事件不得把已回退到输入步骤的用户拉回结果页', () => {
  const source = readSource('../src/pages/PlanGenerator.tsx')
  assert.ok(
    source.includes('if (next.result && stepRef.current === 2) setStep(3)'),
    '只有用户仍在生成步时才跳到结果页',
  )
})

test('P-167：入口引入 KaTeX copy-tex 扩展，复制公式得到 LaTeX 源码', () => {
  const source = readSource('../src/main.tsx')
  assert.ok(
    source.includes("import 'katex/contrib/copy-tex'"),
    '未引入 copy-tex 时复制公式得到视觉层与无障碍层拼接的重复乱码',
  )
})

test('P-099 返工：事件驱动的只读拉取失败不再在页面顶部钉住红色横幅', () => {
  const source = readSource('../src/pages/PlanGenerator.tsx')
  assert.ok(
    source.includes('throttledMaterials(() => void refreshMaterials(true))'),
    'material.* 事件触发的节流刷新必须走事件路径——瞬时争用由下一轮事件自愈',
  )
  assert.ok(
    source.includes('if (eventDriven) reportBackendError(cause)'),
    '事件驱动的资料刷新失败须走 reportBackendError，不得 setError 钉住页面横幅',
  )
  assert.ok(
    source.includes('if (ticket === selectSeq.current) reportBackendError(cause)'),
    'plan.started 事件触发的方案拉取失败须走 reportBackendError',
  )
})

// P-087：费率输入框回填已保存费率。
// 面板原先把输入框初值写死为 1/2，切换档案/模型时也不回填已保存费率，
// 点「保存真实费率」（upsert 语义）会用初始默认值静默覆盖已配置费率。
const SAVED_RATES = [
  { providerId: 'p1', model: 'model-a', inputPerMillion: 3, outputPerMillion: 15 },
  { providerId: 'p1', model: 'model-b', inputPerMillion: 0.5, outputPerMillion: 1.5 },
]

test('P-087：切到已保存费率的档案/模型组合时回填该组合的已保存费率', () => {
  const values = rateDisplayValues(null, SAVED_RATES, { providerId: 'p1', model: 'model-a' })
  assert.equal(values.input, '3')
  assert.equal(values.output, '15')
})

test('P-087：组合没有保存记录时显示空值，不沿用上一个组合的残留', () => {
  const draft = editRateDraft(null, SAVED_RATES, { providerId: 'p1', model: 'model-a' }, 'input', '9')
  const other = rateDisplayValues(draft, SAVED_RATES, { providerId: 'p2', model: 'model-c' })
  assert.equal(other.input, '')
  assert.equal(other.output, '')
  assert.equal(EMPTY_RATE_VALUES.input, '')
  assert.equal(EMPTY_RATE_VALUES.output, '')
})

test('P-087：尚无保存记录的组合不带默认值参与保存（不会静默写入 1/2）', () => {
  const selection = { providerId: 'p2', model: 'model-c' }
  assert.equal(hasSavedRate(SAVED_RATES, selection), false)
  const values = rateDisplayValues(null, SAVED_RATES, selection)
  // 空值经 Number() 会变成 0，但面板在留空时禁用保存按钮，落盘前不会提交
  assert.equal(values.input.trim(), '')
  assert.equal(values.output.trim(), '')
  assert.equal(hasSavedRate(SAVED_RATES, { providerId: 'p1', model: 'model-a' }), true)
})

test('P-087：用量面板对尚无保存记录的组合显式提示，且不留兜底初值', () => {
  const source = readSource('../src/components/UsagePanel.tsx')
  assert.ok(
    source.includes('尚无保存费率'),
    '没有保存记录的组合必须显式提示，不能让用户以为输入框里的值就是已保存费率',
  )
  const module = readSource('../src/usageRateDraft.ts')
  assert.ok(
    !/input:\s*'1'/.test(module) && !/output:\s*'2'/.test(module),
    '费率模块不得再内置 1/2 兜底初值——默认值会参与 upsert 建出错误费率记录',
  )
})

test('P-087：面板注释不再声称后端会按上限钳制费率', () => {
  const source = readSource('../src/components/UsagePanel.tsx')
  assert.ok(
    !source.includes('后端可能按上限钳制'),
    '后端对超区间费率是拒绝（invalid_usage_rate）而非钳制，注释口径必须一致',
  )
})

test('P-087：切换到另一个已配置组合时显示那个组合的费率，不串用草稿', () => {
  const draft = editRateDraft(null, SAVED_RATES, { providerId: 'p1', model: 'model-a' }, 'input', '9')
  const other = rateDisplayValues(draft, SAVED_RATES, { providerId: 'p1', model: 'model-b' })
  assert.equal(other.input, '0.5')
  assert.equal(other.output, '1.5')
})

test('P-087：正在编辑的草稿不被刷新覆盖，未编辑的字段沿用已保存费率', () => {
  const draft = editRateDraft(null, SAVED_RATES, { providerId: 'p1', model: 'model-a' }, 'output', '20')
  const values = rateDisplayValues(draft, SAVED_RATES, { providerId: 'p1', model: 'model-a' })
  assert.equal(values.input, '3')
  assert.equal(values.output, '20')
})

test('P-087：费率取值按档案与模型同时匹配，档案相同模型不同不算命中', () => {
  assert.equal(savedRateValues(SAVED_RATES, { providerId: 'p1', model: 'model-a' })?.input, '3')
  assert.equal(savedRateValues(SAVED_RATES, { providerId: 'p2', model: 'model-a' }), null)
  assert.equal(savedRateValues(SAVED_RATES, { providerId: 'p1', model: 'model-c' }), null)
})

test('P-087：草稿与已保存费率一致才算落定，编辑中与跨组合的草稿都不作废', () => {
  const selection = { providerId: 'p1', model: 'model-a' }
  const draft = editRateDraft(null, SAVED_RATES, selection, 'input', '9')
  assert.equal(rateDraftCommitted(draft, SAVED_RATES, selection), false)
  // 改回原值后草稿与已保存费率一致——可作废，显示值回到持久化事实
  const restored = editRateDraft(draft, SAVED_RATES, selection, 'input', '3')
  assert.equal(rateDraftCommitted(restored, SAVED_RATES, selection), true)
  // 草稿属于别的组合时不得作废当前组合的显示
  assert.equal(rateDraftCommitted(restored, SAVED_RATES, { providerId: 'p1', model: 'model-b' }), false)
})

test('P-087：用量面板的费率输入框经回填函数取值，不再写死初值 1/2', () => {
  const source = readSource('../src/components/UsagePanel.tsx')
  assert.ok(
    source.includes('rateDisplayValues'),
    '费率输入框必须按当前档案/模型回填已保存费率',
  )
  assert.ok(
    source.includes('value={rateValues.input}') && source.includes('value={rateValues.output}'),
    '费率输入框的显示值必须绑定回填结果',
  )
  assert.ok(
    !source.includes('setInputRate') && !source.includes('setOutputRate'),
    '费率输入框不能保留写死初值 1/2 的独立状态',
  )
})

test('P-028：全局摘要刷新订阅 study.progress_changed', () => {
  const source = readSource('../src/App.tsx')
  const anchor = source.indexOf('engagementBackend.dashboard()')
  assert.ok(anchor > 0, '未找到全局摘要加载点')
  const section = source.slice(anchor, anchor + 1500)
  assert.ok(
    section.includes("'study.progress_changed'"),
    '摘要刷新前缀表必须包含 study.progress_changed——勾选阶段完成只发这一条事件，漏配会让「今日」页持续推荐已完成阶段',
  )
})

test('P-072：IME 组字期间的 Esc 不关闭弹层', () => {
  const ui = readSource('../src/components/UI.tsx')
  const modal = ui.slice(ui.indexOf('export function Modal'))
  assert.ok(
    modal.includes("event.key !== 'Escape' || event.isComposing"),
    'Modal 的 Esc 监听必须带 isComposing 守卫——组字时按 Esc 是取消候选词',
  )
  const app = readSource('../src/App.tsx')
  assert.ok(
    app.includes("event.key === 'Escape' && !event.isComposing"),
    'App 级 Esc 仲裁必须带 isComposing 守卫',
  )
})

test('P-091：ProgressRing 的描边与环内文本取钳位值', () => {
  const source = readSource('../src/components/UI.tsx')
  const ring = source.slice(source.indexOf('export function ProgressRing'))
  assert.ok(!ring.includes('1 - value / 100'), 'strokeDashoffset 不得使用未钳位的原始 value')
  assert.ok(
    ring.includes('strokeDashoffset={circumference * (1 - clamped / 100)}'),
    'strokeDashoffset 必须使用钳位值',
  )
  assert.ok(!ring.includes('{value}%'), '环内百分比文本必须使用钳位值')
})

test('P-161：全局搜索的 ↑↓ 高亮对读屏可见', () => {
  const source = readSource('../src/App.tsx')
  const layer = source.slice(source.indexOf('function SearchLayer'))
  for (const marker of [
    'role="combobox"',
    'aria-activedescendant=',
    "role={results.length ? 'listbox' : undefined}",
    'role="option"',
    'aria-selected={index === activeIndex}',
  ]) {
    assert.ok(layer.includes(marker), `全局搜索缺少 ${marker}——↑↓ 高亮只有视觉底色，读屏感知不到当前选中项`)
  }
  assert.ok(
    layer.includes('aria-live="polite"') && layer.includes('当前选中'),
    'live region 必须播报当前选中项',
  )
})

test('P-164：装饰性图标统一经包装层补 aria-hidden', () => {
  const wrapper = stripLineComments(readSource('../src/components/icons.tsx'))
  const body = wrapper.slice(wrapper.indexOf('function decorative'))
  assert.ok(
    !/aria-hidden="true"\s*\{\.\.\./.test(body),
    '图标包装层不得用「默认值在前、props 展开在后」的写法——调用方传 aria-hidden={undefined} 会把默认值覆盖掉',
  )
  assert.ok(
    body.includes('aria-hidden={ariaHidden ?? true}'),
    '图标包装层必须显式合并 aria-hidden：undefined/null 落回装饰模式，false/' + "'false'" + ' 退出装饰模式',
  )
  assert.ok(
    body.indexOf('aria-hidden={ariaHidden ?? true}') > body.indexOf('{...rest}'),
    '合并后的 aria-hidden 必须写在 props 展开之后，否则仍会被静默覆盖',
  )
  const direct = listSourceFiles()
    .filter(file => readFileSync(file, 'utf8').includes("from 'lucide-react'"))
    .map(file => file.href.slice(SRC_ROOT.href.length))
  assert.deepEqual(
    direct,
    ['components/icons.tsx'],
    `只有图标包装层可以从 lucide-react 取图标，实际：${direct.join('、')}`,
  )
})

test('P-164：图标包装层的「退出装饰模式」开关不被 undefined 覆盖', () => {
  const wrapper = stripLineComments(readSource('../src/components/icons.tsx'))
  const body = wrapper.slice(wrapper.indexOf('function decorative'))
  const merged = body.match(/aria-hidden=\{([^}]+)\}/)
  assert.ok(merged, '未找到包装层的 aria-hidden 合并表达式')
  assert.ok(
    /\?\?/.test(merged[1]) && !/\|\|/.test(merged[1]),
    '合并必须用 ??——|| 会把调用方显式传的 false 变成 true，等于关掉退出装饰模式的开关',
  )
  // 用包装层里真实的合并表达式求值：undefined/null 落回 true，显式 false/'false' 退出装饰模式
  const merge = new Function('ariaHidden', `return ${merged[1]}`)
  assert.equal(merge(undefined), true, 'aria-hidden={undefined} 必须落回装饰模式')
  assert.equal(merge(null), true, 'aria-hidden={null} 必须落回装饰模式')
  assert.equal(merge(false), false, 'aria-hidden={false} 必须能退出装饰模式')
  assert.equal(merge('false'), 'false', "aria-hidden='false' 必须能退出装饰模式")
})

test('P-164：带 aria-label 的图标必须声明 role="img"', () => {
  const offenders = []
  for (const file of listSourceFiles()) {
    const source = readFileSync(file, 'utf8')
    // 只查图标包装层导出的图标（按本地别名解析），不查 Button 等 UI 组件
    const iconNames = new Set()
    for (const match of source.matchAll(/import\s*\{([^}]*)\}\s*from\s*'[^']*icons'/g)) {
      for (const raw of match[1].split(',')) {
        const parts = raw.trim().split(/\s+as\s+/)
        const local = (parts[1] ?? parts[0]).trim()
        if (local) iconNames.add(local)
      }
    }
    for (const match of source.matchAll(/<([A-Z][A-Za-z0-9]*)\b([^>]*aria-label[^>]*)>/g)) {
      const [, name, attrs] = match
      if (!iconNames.has(name)) continue
      if (!attrs.includes('role="img"')) {
        offenders.push(`${file.href.slice(SRC_ROOT.href.length)} → <${name}>`)
      }
    }
  }
  assert.deepEqual(
    offenders,
    [],
    `带 aria-label 的图标必须同时声明 role="img"，否则读屏播报的是无角色节点：${offenders.join('、')}`,
  )
})

test('P-164：图标包装层覆盖全部在用图标', () => {
  const wrapper = readSource('../src/components/icons.tsx')
  const missing = []
  for (const file of listSourceFiles()) {
    if (file.href === new URL('components/icons.tsx', SRC_ROOT).href) continue
    const source = readFileSync(file, 'utf8')
    for (const match of source.matchAll(/import(\s+type)?\s*\{([^}]*)\}\s*from\s*'([^']*icons)'/g)) {
      if (match[1]) continue
      for (const raw of match[2].split(',')) {
        const name = raw.trim().split(/\s+as\s+/)[0].trim()
        if (!name) continue
        if (!wrapper.includes(`export const ${name} =`)) missing.push(`${file.href.slice(SRC_ROOT.href.length)} → ${name}`)
      }
    }
  }
  assert.deepEqual(missing, [], `图标包装层缺少导出：${missing.join('、')}`)
})

test('P-011：笔记预览经 memo 组件渲染，击键不再触发整篇 Markdown/KaTeX 重解析', () => {
  const source = readSource('../src/pages/Library.tsx')
  assert.ok(
    source.includes('const MemoMarkdown = memo('),
    '笔记预览必须用 memo 化的 Markdown 组件——未 memo 时每次击键都重建插件数组并整篇重解析',
  )
  assert.ok(
    source.includes('<MemoMarkdown text={previewText'),
    '预览区必须渲染 memo 组件',
  )
  assert.ok(
    !source.includes('<article className="note-preview"><ReactMarkdown'),
    '预览区不得直接渲染未 memo 的 ReactMarkdown',
  )
})

test('P-013：空标签按「未分类」落库，不再被后端必填校验整批拒收', () => {
  const source = readSource('../src/pages/Library.tsx')
  assert.ok(
    source.includes('const noteTagValue = noteTag.trim() ? noteTag : DEFAULT_NOTE_TAG'),
    '保存与草稿必须用归一化后的标签——后端要求标签非空',
  )
  assert.ok(
    source.includes("const DEFAULT_NOTE_TAG = '未分类'"),
    '无标签时的落库值必须与打开笔记时的默认标签同口径',
  )
  assert.ok(
    source.includes('tag: noteTagValue'),
    '笔记落库必须使用归一化后的标签',
  )
})

// P-025：读取历史版本时后端只回传被读版本，前端据此丢失「返回当前版本」
// 入口，并把旧版的 done 误当当前状态（force 误判重复生成与计费、生成中
// 取消入口消失）。
test('P-025：讲义读历史版本时按当前版本判定生成态并保留返回入口', () => {
  const source = readSource('../src/pages/StudyRoom.tsx')
  assert.ok(
    source.includes('const currentStatus = lecture?.currentStatus ?? lecture?.status'),
    '生成态必须按当前版本状态判定——读历史版本时响应的 status 是被读版本的 done',
  )
  assert.ok(
    source.includes('const running = currentStatus === \'running\' || currentStatus === \'cancelling\''),
    '取消入口与弹窗可关性必须跟当前版本的生成态走',
  )
  assert.ok(
    source.includes('backend.generateLecture(plan.id, stageId, currentStatus === \'done\')'),
    'force 必须取当前版本状态——按被读版本判定会重复生成并计费',
  )
  assert.ok(
    source.includes('{readingOldVersion && <Button variant="ghost" size="sm" onClick={() => void refreshLecture()}>返回当前版本'),
    '读历史版本时必须给出「返回当前版本」入口',
  )
  assert.ok(
    !source.includes("lecture.status === 'done' && lecture.version > 1"),
    '不得再用被读版本的 version/status 判定是否存在当前版本',
  )
})

// P-030：取消交叠保留的评价（终态 cancelled，评价结果照存）此前被后端按
// status == 'done' 必拒，前端按钮却只看 feedback 是否存在，用户看着完整
// 量规却存不了笔记。
test('P-030：迭代笔记按钮的门禁与后端一致（评价结果存在即可保存）', () => {
  const source = readSource('../src/pages/Projects.tsx')
  assert.ok(
    source.includes('disabled={!feedback || evaluating}'),
    '按钮门禁必须与后端一致：有真实评价结果且不在评价中才可保存',
  )
  assert.ok(
    source.includes("const evaluating = Boolean(currentVersion && ['running', 'cancelling'].includes(currentVersion.status))"),
    '评价中的版本不得开放迭代笔记',
  )
})

// P-033：/models 返回超过 200 个模型的供应商此前整单提交必被后端拒收，
// 且编辑器没有任何删减模型的手段。
test('P-033：模型列表超上限时按上限截断并提供删减入口', () => {
  const source = readSource('../src/pages/ProviderHub.tsx')
  assert.ok(
    source.includes('models.length > MAX_PROVIDER_MODELS'),
    '超过单档案上限时必须截断而非整单提交',
  )
  assert.ok(
    source.includes('trimmed.length < models.length'),
    '截断后必须如实告知未保存的条数',
  )
  assert.ok(
    source.includes('removeModel(model)'),
    '模型区必须提供删减入口',
  )
  assert.ok(
    source.includes('aria-label={`删除模型 ${model}`}'),
    '删减按钮须有可读标签',
  )
  const limits = readSource('../src/limits.ts')
  assert.ok(
    limits.includes('export const MAX_PROVIDER_MODELS = 200'),
    '前端上限常量必须与后端档案校验同值',
  )
})

// P-024：后端 plugins::matches 已对 state/draft/application 三个内部命名空间
// 提前返回 false（内部事件不对插件开放），前端原先仍把 `*` 视为命中任意
// kind——口径分叉使 state.changed（打字保存的高频写路径）继续触发全量刷新，
// 且页面注释声称「与后端同口径」失真。
test('P-024：前端投递判定与后端 plugins::matches 同口径（内部事件不命中通配订阅）', () => {
  const wildcard = [{ enabled: true, subscriptions: ['*'] }]
  for (const kind of ['state.changed', 'draft.saved', 'draft.deleted', 'application.reset']) {
    assert.equal(
      deliversTo(wildcard, kind),
      false,
      `通配订阅不得命中内部事件 ${kind}——后端 matches 对 state/draft/application 提前返回 false`,
    )
  }
  assert.equal(deliversTo(wildcard, 'practice.graded'), true, '通配订阅必须命中业务事件')
  assert.equal(deliversTo(wildcard, 'plan.created'), true, '通配订阅必须命中业务事件')
  const scoped = [{ enabled: true, subscriptions: ['practice.*'] }]
  assert.equal(deliversTo(scoped, 'practice.graded'), true, '命名空间订阅必须命中本命名空间事件')
  assert.equal(deliversTo(scoped, 'plan.created'), false, '命名空间订阅不得命中其他命名空间事件')
  assert.equal(deliversTo(scoped, 'practice'), false, '命名空间订阅不得命中不带后缀的事件')
  assert.equal(
    deliversTo([{ enabled: false, subscriptions: ['*'] }], 'practice.graded'),
    false,
    '停用的插件不得被判为命中',
  )
  const source = readSource('../src/pages/Integrations.tsx')
  assert.ok(
    /import \{[^}]*\bdeliversTo\b[^}]*\} from '\.\.\/pluginEventScope'/.test(source),
    '集成页必须使用与后端同口径的判据实现',
  )
  assert.ok(
    !/function\s+deliversTo\s*\(/.test(source),
    '集成页不得再内联一份与后端分叉的投递判定',
  )
})

// P-027：任意一次 overview 刷新都无条件清空「加载更早事件」的分页缓存，
// 用户已翻页的历史投递记录会无故消失。判据是「已安装插件 id 集合减少」，
// 本轮把判据下沉到纯函数并补上回归测试——原先无任何测试固化，重构把
// 无条件清空改回去也不会被 CI 发现。
test('P-027：「更早投递」分页缓存只在插件集减少时清空', () => {
  assert.equal(pluginSetShrunk(['a', 'b'], ['a', 'b']), false, '插件集不变时不得清空分页缓存')
  assert.equal(pluginSetShrunk(['a', 'b'], ['a', 'b', 'c']), false, '新增插件不得清空分页缓存')
  assert.equal(pluginSetShrunk(['a', 'b'], ['a']), true, '插件被卸载时必须清空分页缓存')
  assert.equal(pluginSetShrunk(['a', 'b'], []), true, '插件全部卸载时必须清空分页缓存')
  assert.equal(pluginSetShrunk([], ['a']), false, '首次记录快照不算减少')
  const source = readSource('../src/pages/Integrations.tsx')
  assert.ok(
    source.includes('if (pluginSetShrunk(installedIds.current, nextIds)) {'),
    '刷新成功分支必须以插件集减少为条件清空分页缓存',
  )
  assert.ok(
    source.includes('installedIds.current = nextIds'),
    '刷新成功后必须记录本次已安装插件 id 快照',
  )
  assert.ok(
    /if \(pluginSetShrunk\(installedIds\.current, nextIds\)\) \{\s*setEarlier\(current => current\.length \? \[\] : current\)\s*setEarlierDone\(false\)\s*\}/.test(source),
    '清空动作必须落在插件集减少的守卫内，不得无条件执行',
  )
})

// P-034：下载配置的实际落盘发生在后台任务里（sync/mod.rs atomic_export），
// 面板原先在选定保存位置后立刻渲染「在资源管理器中显示」——落盘尚未发生、
// reveal 回执也未登记，点击必然被 reveal 白名单拒绝。
test('P-034：「在资源管理器中显示」按钮只在下载任务落盘完成后出现', () => {
  const source = readSource('../src/components/SyncPanel.tsx')
  assert.ok(
    source.includes('if (kind === \'download\') setDownloadJobId(accepted.id)'),
    '发起下载时只记住任务 id，不得在落盘前记下目标路径',
  )
  assert.ok(
    source.includes("item.id === downloadJobId && item.status === 'done' && item.localPath"),
    '定位目标必须取自已完成且带落盘路径的下载任务',
  )
  assert.ok(
    !source.includes('setDownloadTarget('),
    '不得在任务受理时直接登记定位目标',
  )
  assert.ok(
    source.includes('{downloadTarget && <RevealExport path={downloadTarget} />}'),
    '定位按钮仍需按目标路径渲染',
  )
})

// P-090 返工：快照守卫此前只在 useBackendState 内，且对 null/undefined
// 抛 TypeError（"Cannot read properties of null"）——守卫的价值正在于
// 形状漂移时给出可定位错误，用户看到的却是运行时崩溃提示。
/** 临时静音守卫的错误日志（守卫按设计要 console.error） */
function withSilencedConsoleError(run) {
  const original = console.error
  console.error = () => {}
  try {
    return run()
  } finally {
    console.error = original
  }
}

/** 构造形状完整的快照（守卫的正例夹具） */
function validSnapshot() {
  return {
    tasks: [],
    notes: [],
    resources: [],
    projects: [],
    preferences: { theme: 'light' },
    versions: { tasks: 0, notes: 0, resources: 0, projects: 0, preferences: 0, drafts: 0 },
    lastEventId: 0,
    workspaceId: 0,
  }
}

test('P-090 返工：快照守卫对 null/undefined 抛可读错误，不抛 TypeError', () => {
  for (const value of [null, undefined]) {
    withSilencedConsoleError(() => {
      assert.throws(
        () => guardAppSnapshot(value, '备份导入'),
        (error) => {
          assert.ok(error instanceof Error, '必须抛 Error')
          assert.notEqual(error.name, 'TypeError', `不得抛 TypeError，实际 ${error.name}: ${error.message}`)
          assert.equal(error.message, SNAPSHOT_INCOMPATIBLE_MESSAGE)
          assert.ok(
            !/Cannot read properties of/.test(error.message),
            `不得出现 "Cannot read properties of"，实际 ${error.message}`,
          )
          return true
        },
      )
    })
  }
})

test('P-090 返工：快照守卫对非对象入参（数组/数字/字符串）同样给可读错误', () => {
  for (const value of [[], 42, 'x', true]) {
    withSilencedConsoleError(() => {
      assert.throws(
        () => guardAppSnapshot(value, '笔记导入'),
        (error) => {
          assert.equal(error.message, SNAPSHOT_INCOMPATIBLE_MESSAGE)
          return true
        },
      )
    })
  }
})

test('P-090 返工：快照守卫对键形漂移抛可读错误，对完整快照原样放行', () => {
  withSilencedConsoleError(() => {
    const drifted = validSnapshot()
    delete drifted.workspaceId
    assert.throws(
      () => guardAppSnapshot(drifted, '备份导入'),
      (error) => {
        assert.equal(error.message, SNAPSHOT_INCOMPATIBLE_MESSAGE)
        return true
      },
    )
    const snapshot = validSnapshot()
    assert.equal(guardAppSnapshot(snapshot, '备份导入'), snapshot, '形状完整的快照必须原样放行')
  })
})

test('P-090 返工：importBackup 与 importNotes 两条路径同走 guardAppSnapshot 快照守卫', () => {
  const source = readSource('../src/backend/useBackendState.ts')
  assert.ok(
    source.includes("guardAppSnapshot(next, '备份导入')"),
    '备份导入必须过守卫——键漂移时导入「成功」却渲染空白',
  )
  assert.ok(
    source.includes("guardAppSnapshot(result.state, '笔记导入')"),
    '笔记导入必须过守卫——import_notes 的 state 同样是后端自由 Value',
  )
})

// P-089 返工：瞬态 database_busy 的重试策略此前只存在于 useBackendState
// 的闭包内，改回即无测试发现。
test('P-089 返工：database_busy 瞬态失败最多静默重试 5 次，第 6 次落错误页', () => {
  for (let retries = 0; retries < MAX_TRANSIENT_RETRIES; retries += 1) {
    const decision = decideTransientRetry(retries)
    assert.equal(decision.kind, 'retry', `第 ${retries + 1} 次失败必须静默重试`)
    assert.equal(decision.attempt, retries + 1)
    assert.equal(decision.delayMs, TRANSIENT_RETRY_DELAY_MS)
  }
  assert.equal(
    decideTransientRetry(MAX_TRANSIENT_RETRIES).kind,
    'error-page',
    '重试用尽后必须落错误页（24#1 承诺的「连续 5 次仍失败才视为持续故障」）',
  )
})

test('P-089 返工：useBackendState 的 database_busy 重试回调不再被 settled 短路，成功同步与卸载撤销待触发 transientTimer', () => {
  const source = readSource('../src/backend/useBackendState.ts')
  const start = source.indexOf('transientTimer = window.setTimeout(')
  assert.ok(start > 0, '未找到瞬态重试定时器')
  const end = source.indexOf('requestSync()', start)
  assert.ok(end > start, '瞬态重试定时器内未调用 requestSync')
  const body = stripLineComments(source.slice(start, end))
  assert.ok(
    !body.includes('settled'),
    '重试回调不得以 settled 短路——settled 在 bootstrap 成功后恒为 true，静默延迟重试永不发生',
  )
  assert.ok(body.includes('alive()'), '重试回调必须判存活')
  assert.ok(
    body.includes('generation.current !== expectedGeneration'),
    '重试回调必须判代际——换代后的旧重试不得再拉快照',
  )
  const clears = source.match(/window\.clearTimeout\(transientTimer\)/g) || []
  assert.ok(
    clears.length >= 3,
    `成功同步（bootstrap/事件）与卸载都要撤销待触发的重试，实际 ${clears.length} 处`,
  )
})

test('P-086：已评价成果数取后端全库计数，不在 200 行版本窗口内自行统计', () => {
  const source = readSource('../src/pages/Projects.tsx')
  assert.ok(
    source.includes('setEvaluatedVersions(workspace.evaluatedVersions)'),
    '工作区加载必须取后端全库计数',
  )
  assert.ok(
    source.includes('setEvaluatedVersions(result.evaluatedVersions)'),
    '提交/取消/恢复三处都必须取后端返回值',
  )
  assert.ok(
    !source.includes("versions.filter(item => item.status === 'done').length"),
    '不得在 200 行版本窗口内自行统计已评价数——被挤出窗口的完成版本不再计入',
  )
})


test('P-137：练习、测评、主观题三个历史列表都有空态', () => {
  const practice = readSource('../src/pages/Practice.tsx')
  assert.ok(
    practice.includes('还没有练习记录'),
    '真实练习历史为空时必须给出空态——原先只剩标题，用户无从判断是没练过还是列表坏了',
  )
  const exam = readSource('../src/components/ExamWorkspace.tsx')
  assert.ok(
    exam.includes('还没有测评记录'),
    '真实测评历史为空时必须给出空态',
  )
  const subjective = readSource('../src/components/SubjectivePractice.tsx')
  assert.ok(
    subjective.includes('还没有主观题记录'),
    '主观题历史为空时必须给出空态',
  )
})

test('P-138：报告页方案卡片打开的是所点方案，排期写操作落在同一方案', () => {
  const reportViews = readSource('../src/components/ReportViews.tsx')
  assert.ok(
    reportViews.includes('onOpenPlan(plan.id)'),
    '按方案统计的卡片必须携带方案 id——原先只跳页，落地页显示的是当前采用方案',
  )
  const plan = readSource('../src/pages/Plan.tsx')
  assert.ok(
    plan.includes('planningBackend.overview(target, viewPlanIdRef.current ?? undefined)'),
    '计划页必须按查看目标取数',
  )
  assert.ok(
    plan.includes('assignTaskDate(selectedTask.taskId, taskDate, viewPlanId ?? undefined)'),
    '排期写操作必须落到所查看方案，不能写到当前采用方案',
  )
  assert.ok(
    plan.includes('applyIntensity(intensity, weekStart, viewPlanId ?? undefined)'),
    '强度切换必须落到所查看方案',
  )
})

test('P-133 返工：排期日期上限等于后端可表示的最后一个日期', () => {
  const cargo = readSource('../src-tauri/Cargo.toml')
  const timeLine = cargo.split(/\r?\n/).find(line => /^\s*time\s*=/.test(line))
  assert.ok(timeLine, 'Cargo.toml 必须声明 time 依赖——排期日期上限据此推导')
  assert.ok(
    !timeLine.includes('large-dates'),
    '本测试按未启用 large-dates 推导上限（MAX_YEAR=9999）；启用后必须同步更新本测试与 SCHEDULE_MAX_DATE',
  )
  // time 未启用 large-dates 时可表示的最大日期是 9999-12-31；后端 week_bounds
  // 要求「归一后的周一 + 7 天」仍可表示——最后一个可用周的周一必须满足
  // 周一 + 7 天 <= 最大日期，该周的最后一天才是最后一个可用日期。
  const dayMs = 86400000
  const maxDay = Date.UTC(9999, 11, 31)
  const iso = timestamp => {
    const date = new Date(timestamp)
    const pad = value => String(value).padStart(2, '0')
    return `${date.getUTCFullYear()}-${pad(date.getUTCMonth() + 1)}-${pad(date.getUTCDate())}`
  }
  const mondayOf = timestamp => {
    const weekday = new Date(timestamp).getUTCDay()
    return timestamp - ((weekday + 6) % 7) * dayMs
  }
  const lastUsable = iso(mondayOf(maxDay - 7 * dayMs) + 6 * dayMs)
  assert.equal(lastUsable, '9999-12-26')
  const plan = readSource('../src/pages/Plan.tsx')
  const declared = plan.match(/const SCHEDULE_MAX_DATE = '([^']+)'/)
  assert.ok(declared, '计划页必须声明排期日期上限')
  assert.equal(
    declared[1],
    lastUsable,
    '排期日期上限必须等于后端可表示的最后一个日期——放得越界，用户能选出提交后必然被后端拒绝的日期',
  )
  assert.ok(
    !plan.includes('9999-12-30'),
    '不得再把 9999-12-30 当作最后一个可用日期——该日所在周起点 +7 天越过 9999-12-31',
  )
})

// P-150：自动同步帮助文案与真实调度口径不一致——调度器每 60 秒检查一次到期
// 任务，成功后 24 小时、失败后 1 小时短退避重试（scheduler.rs 的 due()）；
// 面板原文案只写「每 24 小时检查到期任务」，失败后的短退避在界面上完全
// 不可见，且凭据被清除后徽章仍显示「原生同步」，用户只能等任务失败才发现。
test('P-150：自动同步文案按真实调度口径写，面板消费凭据状态', () => {
  const source = readSource('../src/components/SyncPanel.tsx')
  assert.ok(
    !source.includes('自动同步开启后每 24 小时检查到期任务'),
    '不得再写「每 24 小时检查到期任务」——调度器每分钟检查一次，24 小时只是成功后的间隔',
  )
  assert.ok(
    source.includes('上次失败后 1 小时内自动重试'),
    '失败后的 1 小时短退避必须在面板文案里可见',
  )
  assert.ok(
    source.includes('label="自动同步"'),
    '开关标签不得只表达 24 小时口径',
  )
  assert.ok(
    source.includes('hasCredentials'),
    '面板必须消费后端契约字段 hasCredentials——凭据被清除后徽章不得仍显示「原生同步」',
  )
  assert.ok(
    source.includes("missingCredentials ? '缺少凭据'"),
    '凭据缺失时徽章必须给出可区分的提示',
  )
  assert.ok(
    source.includes("自动同步{config?.autoSync ? '已开启' : '未开启'}"),
    '主面板必须展示自动同步开关状态——该开关原先只在配置弹窗内可见',
  )
  // 残余（NEW 1）：面板原先用 overview.jobs 里的首个 upload 推导锚点，
  // 而后端 overview 只返回最近 50 条 job、调度器锚点取全表最新 upload 行
  // （从未上传过时退回 config.updated_at）——两者分叉时面板显示的下次同步
  // 时刻与真实调度不一致。锚点改由后端按调度器同源口径给出。
  assert.ok(
    source.includes('nextAutoSyncAt'),
    '面板必须消费后端给出的 nextAutoSyncAt——自行从 job 列表推导锚点会与调度器口径分叉',
  )
  assert.ok(
    !source.includes("overview?.jobs.find(job => job.kind === 'upload')"),
    '面板不得再从 job 列表推导调度锚点——该列表只含最近 50 条，与调度器的全表锚点不同源',
  )
  const syncTypes = readSource('../src/backend/sync.ts')
  assert.ok(
    syncTypes.includes('nextAutoSyncAt'),
    '前端契约类型必须声明 nextAutoSyncAt——后端 overview 已返回该字段',
  )
})

// NEW 4：内部事件命名空间（state/draft/application）不对插件开放——后端
// plugins::matches 提前返回 false，显式订阅（如 draft.*）同样不投递。存量
// 插件若订阅了这些命名空间，其「真实投递」计数不再增长；集成页原先只有
// 「只允许下列真实命名空间」一句，未提示旧订阅失效。
test('NEW 4：集成页对内部命名空间的存量订阅给出可见提示', () => {
  // 判定本身先验一遍：显式订阅内部命名空间确实不再投递，通配与业务命名空间不受影响
  for (const pattern of ['state.*', 'draft.saved', 'application.reset']) {
    assert.equal(
      subscriptionTargetsInternalNamespace(pattern),
      true,
      `${pattern} 指向内部命名空间——后端 matches 提前返回 false，不会投递`,
    )
  }
  assert.equal(subscriptionTargetsInternalNamespace('*'), false, '通配订阅不指向单个内部命名空间')
  assert.equal(subscriptionTargetsInternalNamespace('practice.*'), false, '业务命名空间订阅不得被判为内部订阅')
  const scope = readSource('../src/pluginEventScope.ts')
  assert.ok(
    scope.includes('export function subscriptionTargetsInternalNamespace'),
    '必须提供判定「订阅是否指向内部命名空间」的纯函数——页面与回归测试共用同一份实现',
  )
  const integrations = readSource('../src/pages/Integrations.tsx')
  assert.ok(
    integrations.includes('subscriptionTargetsInternalNamespace'),
    '集成页必须消费该判定，标出不再投递的存量订阅',
  )
  assert.ok(
    integrations.includes('内部命名空间，不投递'),
    '内部命名空间的订阅必须有可见标注——否则订阅静默失效',
  )
  assert.ok(
    integrations.includes('state / draft / application'),
    '集成页必须说明内部命名空间既不被通配订阅命中、也不被显式订阅命中',
  )
  assert.ok(
    /plugin\.subscriptions\.filter\(pattern => !subscriptionTargetsInternalNamespace\(pattern\)\)/.test(integrations),
    '「有效事件订阅」计数必须排除指向内部命名空间的订阅——后端不再投递，计入即失真',
  )
})

// P-156：资料库概览的事件订阅无去抖——批量导入每 32 个文件一批调用后端
// stage，每份文件各发一条 material.staged，入队解析再各发 material.queued
// 与解析进度事件；原先每条匹配事件直发一次全量 overview 重拉（读整份
// notes 并逐条正文算 SHA-256，全程持 store 锁）。
test('P-156：资料库概览的事件重拉必须去抖合并', () => {
  const raw = readSource('../src/pages/Library.tsx')
  const source = stripLineComments(raw)
  assert.ok(
    source.includes('const throttledLoad = deltaThrottle()'),
    '概览重拉必须经节流合并——事件风暴下每条事件触发一次全量 overview 读取',
  )
  assert.ok(
    source.includes('throttledLoad(() => void load())'),
    '事件回调必须走合并后的重拉入口',
  )
  assert.ok(
    !source.includes("))) void load()"),
    '事件回调不得再直发 load()——批量导入期间数百条事件各触发一次重叠的全量重拉',
  )
  assert.ok(
    raw.includes('deltaThrottle'),
    'Library 必须引入 deltaThrottle',
  )
})

// P-160：亮色主题 .progress-amber 填充取 --warning（= --amber-500
// oklch(0.73 0.13 75)），对亮色轨道 --border（oklch(0.88 0.015 120)）只有
// 1.70:1，低于 WCAG 2.1 成功准则 1.4.11（非文字对比）的 3:1——填充与轨道
// 近乎同色，进度值目视不可辨。本测试按 OKLCH → sRGB → WCAG 相对亮度实测
// 两套主题的对比度，改回旧值即失败。
/** OKLCH → 线性 sRGB */
function oklchToLinearSrgb(L, C, hDeg) {
  const h = (hDeg * Math.PI) / 180
  const a = C * Math.cos(h)
  const b = C * Math.sin(h)
  const l_ = L + 0.3963377774 * a + 0.2158037573 * b
  const m_ = L - 0.1055613458 * a - 0.0638541728 * b
  const s_ = L - 0.0894841775 * a - 1.291485548 * b
  const l = l_ * l_ * l_
  const m = m_ * m_ * m_
  const s = s_ * s_ * s_
  return [
    4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
    -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
    -0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s,
  ]
}

/** 线性 sRGB → 传输函数编码（0-1） */
function encodeSrgb(channel) {
  const c = Math.max(0, Math.min(1, channel))
  return c <= 0.0031308 ? 12.92 * c : 1.055 * Math.pow(c, 1 / 2.4) - 0.055
}

/** WCAG 相对亮度 */
function relativeLuminance(L, C, h) {
  const [r, g, b] = oklchToLinearSrgb(L, C, h).map(channel => {
    const value = encodeSrgb(channel)
    return value <= 0.04045 ? value / 12.92 : Math.pow((value + 0.055) / 1.055, 2.4)
  })
  return 0.2126 * r + 0.7152 * g + 0.0722 * b
}

/** 两组 OKLCH 颜色的 WCAG 对比度 */
function oklchContrast(first, second) {
  const a = relativeLuminance(...first)
  const b = relativeLuminance(...second)
  return (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05)
}

/** 从 CSS 块里取自定义属性值（var() 引用在同块内解析） */
function cssToken(block, name, depth = 0) {
  const match = block.match(new RegExp(`--${name}:\\s*([^;]+);`))
  if (!match) return ''
  const value = match[1].trim()
  const reference = value.match(/^var\((--[a-z0-9-]+)\)$/)
  if (reference && depth < 4) return cssToken(block, reference[1].slice(2), depth + 1)
  return value
}

/** 解析 oklch(L C H) 为三元组 */
function parseOklch(value) {
  const match = value.match(/oklch\(\s*([\d.]+)\s+([\d.]+)\s+([\d.]+)\s*\)/)
  assert.ok(match, `无法解析 OKLCH 取值：${value}`)
  return [Number(match[1]), Number(match[2]), Number(match[3])]
}

test('P-160：琥珀色进度条填充对轨道对比度不低于 3:1', () => {
  const css = readSource('../src/styles.css')
  const light = css.split(':root {')[1].split(':root[data-theme="dark"] {')[0]
  const dark = css.split(':root[data-theme="dark"] {')[1]
  for (const [theme, block] of [['亮色', light], ['暗色', dark]]) {
    const fill = parseOklch(cssToken(block, 'progress-amber'))
    const track = parseOklch(cssToken(block, 'border'))
    const ratio = oklchContrast(fill, track)
    assert.ok(
      ratio >= 3,
      `${theme}主题进度条填充对轨道的对比度须不低于 3:1，实际 ${ratio.toFixed(3)}:1`,
    )
  }
  assert.ok(
    !/\.progress-amber \{ background: var\(--warning\); \}/.test(css),
    '进度条填充不得再直接取 --warning——亮色值对轨道仅 1.70:1',
  )
})

// P-163：.visually-hidden 的文件输入仍在 Tab 序中且焦点圈被裁剪到不可见，
// ProviderHub 侧还缺可访问名（读屏只播报浏览器默认的「选择文件 按钮」）。
test('P-163：隐藏文件输入退出 Tab 序并带可访问名', () => {
  const hub = readSource('../src/pages/ProviderHub.tsx')
  assert.ok(
    /type="file"[^>]*tabIndex=\{-1\}/.test(hub),
    '模型接入中心的文件输入必须退出 Tab 序——焦点圈画在 1px 裁剪区外不可见',
  )
  assert.ok(
    /type="file"[^>]*aria-label="导入 JSON 配置文件"/.test(hub),
    '模型接入中心的文件输入必须带可访问名',
  )
  const integrations = readSource('../src/pages/Integrations.tsx')
  assert.ok(
    /type="file"[^>]*tabIndex=\{-1\}/.test(integrations),
    '插件安装的文件输入必须退出 Tab 序',
  )
  assert.ok(
    !integrations.includes('<label htmlFor="plugin-file"'),
    '插件安装的可访问路径不得由原生 label 承担——label 不可聚焦，键盘用户无法触发',
  )
  assert.ok(
    integrations.includes('pluginFileRef.current?.click()'),
    '插件安装必须由真实按钮触发文件选择器',
  )
})

// S0-①（D-01/D-02 防复发，计划 §10.6）：game.ts 导出的每个命令封装必须被
// backend 目录之外的页面或组件引用——「命令在、入口无」这类问题由测试挡住
test('S0-①：game 客户端导出的每个封装都被页面或组件引用', () => {
  const clientSource = stripLineComments(readSource('../src/backend/game.ts'))
  const methods = [...clientSource.matchAll(/^  (\w+): \(/gm)].map(match => match[1])
  assert.ok(
    methods.length >= 20,
    `game.ts 应导出全部命令封装，实际解析到 ${methods.length} 个`,
  )
  // 调用可能跨行（`gameBackend\n  .activatePet(...)`）：去掉全部空白后再匹配
  const consumers = listSourceFiles()
    .filter(url => !url.pathname.endsWith('backend/game.ts'))
    .map(url => stripLineComments(readFileSync(url, 'utf8')).replace(/\s+/g, ''))
  for (const name of methods) {
    assert.ok(
      consumers.some(text => text.includes(`Backend.${name}`)),
      `game.ts 的 ${name} 没有任何页面或组件引用（D-01 类「命令在、入口无」）`,
    )
  }
})

test('1.2.0：一级导航顺序、功能归属与旧入口兼容使用同一映射', () => {
  assert.deepEqual(
    primaryNavigation.map(section => section.label),
    ['方舟老师', '今日', '学习', '成长', '知海论坛'],
  )
  assert.equal(primaryForPage('agent'), 'mentor')
  assert.equal(primaryForPage('library'), 'mentor')
  assert.equal(primaryForPage('wiki'), 'mentor')
  assert.equal(primaryForPage('providers'), null)
  assert.equal(primaryForPage('integrations'), null)
  assert.equal(primaryForPage('generator'), 'growth')
  assert.equal(primaryForPage('community'), 'growth')
  assert.equal(primaryForPage('settings'), null)
  assert.ok(isNavigationPage('forum'))
  assert.ok(isNavigationPage('wiki'))
  assert.ok(!isNavigationPage('settings'))
  const items = primaryNavigation.flatMap(section => section.groups.flatMap(group => group.items))
  assert.equal(new Set(items.map(item => item.page)).size, items.length, '主导航不得重复挂载同一页面')
  assert.deepEqual(tutorSessionTitles, ['方舟老师', '知舟导师'])
})

test('分层导航：主入口直接恢复工作区，并避开已隐藏的激励页', () => {
  const learning = primaryNavigation.find(section => section.id === 'learning')
  assert.equal(workspaceLandingPage(learning, 'practice'), 'practice')
  assert.equal(workspaceLandingPage(learning, 'review'), 'review')
  assert.equal(workspaceLandingPage(learning, 'study'), 'study')
  const growth = navigationForGameUI(false).find(section => section.id === 'growth')
  assert.equal(workspaceLandingPage(growth, 'dungeon'), 'plan')
  assert.equal(workspaceLandingPage(growth, 'reports'), 'reports')
  const mentor = primaryNavigation.find(section => section.id === 'mentor')
  assert.equal(workspaceLandingPage(mentor, 'wiki'), 'wiki')
})

test('学习导航上下文按工作区隔离，同工作区保留引用', () => {
  const app = stripLineComments(readSource('../src/App.tsx'))
  assert.ok(app.includes('key={`${workspaceId}:'))
  assert.ok(app.includes('generatorDraftRef.current = null'))
  assert.ok(app.includes('setNotifications(null)'))
  assert.ok(app.includes('setQuickTitle(\'\')'))
  assert.ok(app.includes('focusWorkspaceRef.current = workspaceId'))
  assert.ok(app.includes('setFocusSession(null)'))
  assert.ok(app.includes('setHomeSummary(null)'))
  assert.ok(app.includes('focusWorkspaceRef.current !== requestedWorkspace'))
  assert.ok(app.includes('[ready, loginRequired, summaryReload, workspaceId]'))
  const initial = createNavigationContext(1)
  const targeted = { ...initial, studyTarget: { planId: 'plan-1', stageId: 'stage-1', nonce: 1 }, mapPlanId: 'plan-1' }
  assert.strictEqual(navigationContextForWorkspace(1, targeted), targeted)
  const switched = navigationContextForWorkspace(2, targeted)
  assert.deepEqual(switched, createNavigationContext(2))
  assert.equal(switched.studyTarget, null)
  assert.equal(switched.mapPlanId, null)
})

test('界面整理：重复入口合并，模型扩展收进设置，今日统计迁入报告', () => {
  const app = stripLineComments(readSource('../src/App.tsx'))
  const settings = stripLineComments(readSource('../src/pages/Settings.tsx'))
  const dashboard = stripLineComments(readSource('../src/pages/Dashboard.tsx'))
  const reports = stripLineComments(readSource('../src/pages/Reports.tsx'))
  assert.ok(!app.includes('TutorPanel'))
  assert.ok(app.includes("providerGate.ready ? navigate('agent') : navigate('providers')"))
  assert.ok(app.includes('title="活动中心"'))
  assert.ok(app.includes('<AgentTaskCenter notify={notify} />'))
  assert.ok(app.includes('搜索与快速记录'))
  assert.ok(app.includes('onCommand={runCommandAction}'))
  assert.ok(app.includes('activity-inline-progress'))
  assert.ok(app.includes('activity-background'))
  assert.ok(app.includes('syncBackend.overview()'))
  assert.ok(app.includes('syncBackend.cancel(id)'))
  assert.ok(app.includes('navigationContextForWorkspace'))
  assert.ok(!app.includes('goal-switch'))
  assert.ok(app.includes('mobile-bottom-nav'))
  assert.ok(!app.includes('openMobilePrimary'))
  assert.ok(settings.includes("<ProviderHub notify={notify} embedded />"))
  assert.ok(settings.includes("<Integrations notify={notify} embedded />"))
  assert.ok(app.includes("case 'integrations': return renderSettings(page)"))
  assert.ok(!dashboard.includes('dashboard-lower'))
  assert.ok(!dashboard.includes('streak-panel'))
  assert.ok(reports.includes('report-activity-review'))
  assert.ok(reports.includes('activity.recommendation'))
})

test('1.2.0：智核前置使用真实完整且启用的档案，消耗入口只迁移不复制', () => {
  const profile = { id: 'p1', name: '本地', baseUrl: 'http://127.0.0.1:11434/v1', defaultModel: 'model', enabled: true }
  assert.ok(isUsableProvider(profile))
  assert.ok(hasUsableProvider([profile]))
  assert.ok(!isUsableProvider({ ...profile, enabled: false }))
  assert.ok(!isUsableProvider({ ...profile, defaultModel: '' }))
  assert.ok(!isUsableProvider({ ...profile, baseUrl: ' ' }))
  assert.ok(!hasUsableProvider([]))
  const providers = readSource('../src/pages/ProviderHub.tsx')
  const integrations = readSource('../src/pages/Integrations.tsx')
  assert.ok(providers.includes('查看消耗'))
  assert.ok(providers.includes("view === '智核消耗'"))
  assert.ok(providers.includes('scopeProviderId={usageProviderId}'))
  assert.ok(!integrations.includes('<UsagePanel'))
  assert.ok(integrations.includes("'航务任务'"))
  assert.ok(integrations.includes("'工坊图纸'"))
})


test('1.2.1：图鉴与成就页面进入成长导航和快捷搜索映射', () => {
  assert.equal(primaryForPage('collection'), 'growth')
  assert.ok(isNavigationPage('collection'))
  assert.ok(primaryNavigation.some(section => section.groups.some(group => group.items.some(item => item.page === 'collection' && item.label === '图鉴与成就'))))
})

test('1.2.1：成就只按真实存档事实推导并限制进度上限', () => {
  const pets = [
    { line: 'chinese', active: true, level: 60, hunger: 80, cleanliness: 80, mood: 80, career: 'engineering', weakenedSince: null, appearance: {} },
    { line: 'math', active: false, level: 12, hunger: 80, cleanliness: 80, mood: 80, career: null, weakenedSince: null, appearance: {} },
    { line: 'english', active: false, level: 10, hunger: 80, cleanliness: 80, mood: 80, career: null, weakenedSince: null, appearance: {} },
  ]
  const achievements = buildAchievements({
    pets,
    inventory: [{ id: 1, count: 3 }],
    evidence: { dungeonRuns: 8, completedDungeons: 3, fiveStarPulls: 2, essenceEarned: 35, vitalityEarned: 64 },
    unlockedSkills: 4,
  })
  const byId = Object.fromEntries(achievements.map(item => [item.id, item]))
  assert.equal(byId['first-essence'].unlocked, true)
  assert.equal(byId['first-vitality'].proof, '学习相关记录已产出 64 能量')
  assert.equal(byId['first-clear'].unlocked, true)
  assert.equal(byId['first-dungeon'].proof, '已记录 8 次秘境')
  assert.equal(byId['five-star'].unlocked, true)
  assert.equal(byId['five-star'].proof, '祈愿记录中有 2 件 5★')
  assert.equal(byId['polymath'].unlocked, true)
  assert.equal(byId['level-sixty'].progress, 60)
  assert.deepEqual(achievementSummary(achievements), { unlocked: 11, total: 11, percent: 100 })
  const empty = buildAchievements({ pets: [], inventory: [], evidence: { dungeonRuns: 0, completedDungeons: 0, fiveStarPulls: 0, essenceEarned: 0, vitalityEarned: 0 }, unlockedSkills: 0 })
  assert.equal(achievementSummary(empty).unlocked, 0)
})


test('1.2.1：人物卡完整覆盖三境 5／5／11 与信息技术和艺术', () => {
  assert.equal(characterCatalog.length, 21)
  assert.equal(new Set(characterCatalog.map(character => character.id)).size, 21)
  for (const [realm, count] of [['蒙启境', 5], ['精进境', 5], ['通达境', 11]]) {
    assert.equal(characterCatalog.filter(character => character.realm === realm).length, count)
  }
  assert.equal(characterCatalog.filter(character => character.realm === '通达境' && character.ultimate).length, 11)
  assert.equal(characterCatalog.filter(character => character.playableLine).length, 9)
  assert.ok(characterCatalog.every(character => character.skills.length >= 4 && character.lineage.length > 0 && character.lineage.every(row => row.stages.length === 3) && character.links.length && character.weakness))
  const lightfox = characterCatalog.find(character => character.id === 'it-lightfox')
  const peacock = characterCatalog.find(character => character.id === 'art-peacock')
  assert.deepEqual(lightfox?.skills.filter(skill => skill.kind === '对战').map(skill => skill.name), ['代码编译', '防火墙', '数据流扫描', '智能推演'])
  assert.equal(lightfox?.ultimate?.includes('递归回滚'), true)
  assert.deepEqual(peacock?.skills.filter(skill => skill.kind === '对战').map(skill => skill.name), ['审美开屏', '声色共鸣', '造型构图', '即兴表现'])
  assert.equal(peacock?.ultimate?.includes('万象艺境'), true)
  assert.equal(lightfox?.playableLine, undefined)
  assert.equal(peacock?.playableLine, undefined)
  assert.deepEqual(realmRules.map(rule => rule.budget), ['5U', '12U', '28U'])
})


test('1.2.1：人物卡与唯一原文逐字同步，九章规则完整保留', () => {
  const source = readFileSync(new URL('../../note/人物卡全集.md', import.meta.url), 'utf8')
  assert.equal(characterLoreSource, source, '前端人物卡不得停留在手工摘录或旧版本')
  assert.deepEqual(parseCharacterLore(source).cards.map(card => card.id), characterCatalog.map(card => card.id))
  assert.equal(loreChapters.length, 9)
  assert.ok(loreChapters.every(chapter => chapter.content.length > 0))
  assert.ok(loreChapters[5].content.includes('信息技术光鳞狐 × 英语云鹦鹉'))
  assert.ok(loreChapters[5].content.includes('艺术彩羽孔雀 × 化学晶蝶'))
  assert.ok(loreChapters[6].content.includes('全部十一宠的终结技'))
  assert.ok(`${loreChapters[7].title}${loreChapters[7].content}`.includes('本版冻结'))
  assert.ok(loreChapters[8].content.includes('https://www.ictr.edu.cn/'))
  for (const character of characterCatalog) {
    assert.ok(character.content.includes('**谱系一览'), `${character.name}缺少完整谱系`)
    for (const skill of character.skills) {
      assert.ok(character.content.includes(skill.name), `${character.name}缺少技能${skill.name}`)
      assert.ok(skill.effect, `${character.name}的${skill.name}缺少效能口径`)
    }
  }
})

test('1.2.1：三境全部对战技能保留三档且平均效能符合预算', () => {
  const budgets = { 蒙启境: 5, 精进境: 12, 通达境: 28 }
  for (const character of characterCatalog) {
    const skills = character.skills.filter(skill => skill.kind === '对战')
    const effects = skills.map(skill => {
      const match = /E = ([\d.]+)U/.exec(skill.effect)
      assert.ok(match, `${character.name}的${skill.name}缺少标准效能 E`)
      const start = character.content.indexOf(`**${skill.name}【`)
      const end = character.content.indexOf('\n**', start + 2)
      const body = character.content.slice(start, end < 0 ? undefined : end)
      for (const tier of ['Lv1–3 · 初悟', 'Lv4–6 · 熟稔', 'Lv7–9 · 通明']) {
        assert.ok(body.includes(tier), `${character.name}的${skill.name}缺少${tier}`)
      }
      return Number(match[1])
    })
    const average = effects.reduce((sum, value) => sum + value, 0) / effects.length
    const budget = budgets[character.realm]
    assert.ok(Math.abs(average - budget) <= budget * 0.05 + 1e-9, `${character.name}平均效能${average}超出${budget}±5%`)
    assert.ok(character.skills.some(skill => skill.kind === '生活'), `${character.name}缺少生活辅助`)
  }
})

test('1.2.1：艺术寄宿、信息缺环、生活辅助与完整表格真实渲染', () => {
  const chick = characterCatalog.find(character => character.id === 'qingque-chick')
  assert.deepEqual(characterSkillCounts(chick), { battle: 5, life: 2 })
  assert.deepEqual(chick.skills.filter(skill => skill.kind === '生活').map(skill => skill.name), ['童谣哼唱', '涂鸦小笺'])
  const lightfox = characterCatalog.find(character => character.id === 'it-lightfox')
  const peacock = characterCatalog.find(character => character.id === 'art-peacock')
  assert.ok(lightfox.content.includes('缺环：蒙启境无对应课程'))
  assert.ok(lightfox.content.includes('观察手账'))
  assert.ok(peacock.content.includes('寄宿环：涂鸦小笺'))
  assert.ok(peacock.content.includes('寄宿环：童谣跟唱'))
  assert.deepEqual(characterSkillCounts(peacock), { battle: 4, life: 1 })
  const html = renderToStaticMarkup(createElement(ReactMarkdown, { remarkPlugins: [remarkGfm] }, lightfox.content))
  assert.ok(html.includes('<table>'))
  assert.ok(html.includes('缺环：蒙启境无对应课程'))
  assert.ok(html.includes('Lv7–9 · 通明'))
  const sharedUi = readSource('../src/components/GameUI.tsx')
  assert.ok(sharedUi.includes('components={loreMarkdownComponents}'))
  assert.ok(sharedUi.includes('a: MarkdownLink'))
})

test('1.2.1：供应商档案支持复制与启停，复制不带密钥', () => {
  const source = readSource('../src/pages/ProviderHub.tsx')
  assert.match(source, /const openClone = \(profile: ProviderProfile\)/)
  assert.match(source, /name: `\$\{profile\.name\} · 副本`/)
  assert.match(source, /复制档案不会携带原密钥/)
  assert.match(source, /const toggleProfileEnabled = async \(profile: ProviderProfile\)/)
  assert.match(source, /enabled: !profile\.enabled/)
  assert.match(source, /当前默认档案不能直接停用/)
  assert.match(source, />复制档案</)
})


test('1.2.1：成就读取后端全量证据而非最近分页', () => {
  const achievements = readSource('../src/game/achievements.ts')
  const collection = readSource('../src/pages/Collection.tsx')
  assert.ok(achievements.includes('evidence.completedDungeons'))
  assert.ok(achievements.includes('evidence.dungeonRuns'))
  assert.ok(achievements.includes('evidence.fiveStarPulls'))
  assert.ok(!achievements.includes('dungeonHistory'))
  assert.ok(!achievements.includes('gachaHistory'))
  assert.ok(collection.includes('evidence: overview.achievementEvidence'))
  assert.ok(!collection.includes('gameBackend.dungeonState()'))
  assert.ok(!collection.includes('gameBackend.listGachaHistory('))
})

test('1.2.1：游戏写操作、刷新与轮询不被旧响应覆盖', () => {
  const nursery = readSource('../src/pages/Nursery.tsx')
  assert.ok(nursery.includes('careerLineRef.current = selectedLine'))
  assert.ok(nursery.includes('nurseryBackend.promoteCareer(line, id, localId())'))
  assert.ok(nursery.includes('ticket === skillSequence.current'))
  assert.ok(nursery.includes('selectedLineRef.current = line'))
  const dungeon = readSource('../src/pages/Dungeon.tsx')
  assert.ok(dungeon.includes('disposed.current = false'))
  assert.ok(dungeon.includes('ticket !== loadSequence.current'))
  assert.ok(dungeon.includes('activeSetId.current !== setId'))
  assert.ok(dungeon.includes('}, [detail?.set.id, hasGrading])'))
  assert.ok(!dungeon.includes('  }, [detail])'))
  assert.ok(dungeon.includes('attempts > 60'))
  assert.ok(dungeon.includes('if (effectDisposed) stop()'))
  assert.ok(!dungeon.includes('点击任意一条回到对应状态'))
  for (const page of ['Collection', 'GachaShop']) {
    const source = readSource(`../src/pages/${page}.tsx`)
    assert.ok(source.includes('older.filter(entry => !current.some(existing => existing.id === entry.id))'))
  }
  const shop = readSource('../src/pages/GachaShop.tsx')
  assert.ok(shop.includes('return loadAll()'))
  assert.ok(!shop.includes('return gameBackend.getShop()'))
})

test('1.2.2：31 个 GLB 的稳定 ID、根节点、LOD 与面数均匹配接入清单', () => {
  const manifestUrl = new URL('../src/assets/qingque/manifest.json', import.meta.url)
  const manifest = JSON.parse(readFileSync(manifestUrl, 'utf8'))
  assert.equal(manifest.schema_version, 1)
  assert.deepEqual(manifest.coordinate_system, {
    unit: 'meter', up_axis: '+Y', forward_axis: '+Z', pivot: 'bottom_center', format: 'glTF 2.0 Binary (GLB)',
  })
  assert.equal(manifest.pets.length, 3)
  assert.equal(manifest.skills.length, 22)
  const resources = [...manifest.pets.flatMap(pet => pet.lods.map(lod => ({ ...lod, resourceId: pet.resource_id, stageId: pet.stage_id }))), ...manifest.skills.map(skill => ({ ...skill, resourceId: skill.resource_id, stageId: skill.stage_id }))]
  assert.equal(resources.length, 31)
  assert.equal(new Set(manifest.pets.map(pet => pet.resource_id)).size, 3)
  assert.equal(new Set(manifest.skills.map(skill => skill.resource_id)).size, 22)
  assert.equal(new Set(resources.map(item => `${item.resourceId}:${item.path}`)).size, 31)
  for (const pet of manifest.pets) {
    assert.deepEqual(pet.lods.map(lod => lod.geometry_ratio), [1, 0.55, 0.25])
    assert.equal(pet.rigged, false)
    assert.deepEqual(pet.animations, [])
  }
  assert.deepEqual(manifest.pets.map(pet => pet.height_m), [0.18, 0.36, 0.6])

  for (const resource of resources) {
    const [directory, file] = resource.path.split('/')
    const target = directory === '宠物' ? 'pets' : 'skills'
    const bytes = readFileSync(new URL(`../src/assets/qingque/${target}/${file}`, import.meta.url))
    assert.equal(bytes.readUInt32LE(0), 0x46546c67, `${resource.path} 必须是 GLB`)
    assert.equal(bytes.readUInt32LE(4), 2, `${resource.path} 必须使用 glTF 2.0`)
    assert.equal(bytes.readUInt32LE(8), bytes.length, `${resource.path} 声明长度必须等于文件长度`)
    const jsonLength = bytes.readUInt32LE(12)
    assert.equal(bytes.readUInt32LE(16), 0x4e4f534a, `${resource.path} 首块必须是 JSON`)
    const json = JSON.parse(bytes.subarray(20, 20 + jsonLength).toString('utf8'))
    assert.ok(json.nodes.some(node => node.name === resource.root_node), `${resource.path} 缺少 ${resource.root_node}`)
    assert.ok(!json.animations?.length, `${resource.path} 应保持静态模型边界`)
    let triangles = 0
    for (const mesh of json.meshes ?? []) {
      for (const primitive of mesh.primitives ?? []) {
        const accessor = json.accessors[primitive.indices ?? primitive.attributes.POSITION]
        triangles += accessor.count / 3
      }
    }
    assert.equal(triangles, resource.triangles, `${resource.path} 面数必须与接入清单一致`)
    assert.ok(resource.bounds_gltf_m.min.every(Number.isFinite) && resource.bounds_gltf_m.max.every(Number.isFinite))
  }
  const component = readSource('../src/components/GLBModel.tsx')
  assert.ok(component.includes('new THREE.LOD()'))
  assert.ok(component.includes('lod.update(camera)'))
  assert.ok(component.includes('lod.position.set'))
  assert.ok(component.includes('lod.scale.setScalar'))
})

test('1.2.2：预览保留真实米制高度，并按模型尺寸适配取景和 LOD', () => {
  const manifest = JSON.parse(readFileSync(new URL('../src/assets/qingque/manifest.json', import.meta.url), 'utf8'))
  for (const pet of manifest.pets) {
    for (const lod of pet.lods) {
      const sourceHeight = lod.bounds_gltf_m.max[1] - lod.bounds_gltf_m.min[1]
      assert.ok(Math.abs(qingqueModelScale(pet.height_m, sourceHeight) - 1) < 1e-6, `${pet.display_name} 不得被统一放大`)
    }
  }
  for (const height of [0.1, 0.18, 0.36, 0.6]) {
    const view = qingqueViewMetrics(height)
    for (const [index, expected] of [0, 4.4 * height / 1.35, 7.5 * height / 1.35].entries()) {
      assert.ok(Math.abs(view.lodDistances[index] - expected) < 1e-12)
    }
    assert.ok(view.cameraPosition.every(Number.isFinite))
    assert.ok(view.near < view.minDistance)
    assert.ok(view.maxDistance > view.lodDistances[2])
    assert.ok(Math.abs(view.gridSize - 4 * height / 1.35) < 1e-12)
  }
  assert.throws(() => qingqueViewMetrics(0), /模型接入高度必须是正数/)
  const component = readSource('../src/components/GLBModel.tsx')
  assert.ok(component.includes('qingqueModelScale(heightM, size.y)'))
  assert.ok(component.includes('view.lodDistances[model.spec.lod]'))
  assert.ok(!component.includes('1.35 / Math.max(size.y'))
  const collection = readSource('../src/pages/Collection.tsx')
  assert.ok(collection.includes('heightM={modelSkill.bounds_gltf_m.max[1] - modelSkill.bounds_gltf_m.min[1]}'))
})

test('1.2.3：数学银狐 29 个 GLB、稳定 ID、米制高度与页面映射完整接入', () => {
  const manifest = JSON.parse(readFileSync(new URL('../src/assets/yinhu/manifest.json', import.meta.url), 'utf8'))
  assert.equal(manifest.schema_version, 1)
  assert.deepEqual(manifest.coordinate_system, {
    unit: 'meter', up_axis: '+Y', forward_axis: '+Z', pivot: 'bottom_center', format: 'glTF 2.0 Binary (GLB)',
  })
  assert.deepEqual(manifest.pets.map(pet => pet.resource_id), ['shuxue.yinhu.stage1', 'shuxue.yinhu.stage2', 'shuxue.yinhu.stage3'])
  assert.deepEqual(manifest.pets.map(pet => pet.height_m), [0.22, 0.45, 0.75])
  assert.equal(manifest.skills.length, 20)
  assert.equal(manifest.skill_summary.total, 20)
  const resources = [...manifest.pets.flatMap(pet => pet.lods.map(lod => ({ ...lod, resourceId: pet.resource_id, heightM: pet.height_m }))), ...manifest.skills.map(skill => ({ ...skill, resourceId: skill.resource_id }))]
  assert.equal(resources.length, 29)
  assert.equal(new Set(manifest.skills.map(skill => skill.resource_id)).size, 20)
  for (const pet of manifest.pets) {
    assert.deepEqual(pet.lods.map(lod => lod.geometry_ratio), [1, 0.55, 0.25])
    assert.equal(pet.rigged, false)
    assert.deepEqual(pet.animations, [])
  }
  for (const resource of resources) {
    const [directory, file] = resource.path.split('/')
    const target = directory === '宠物' ? 'pets' : directory === '技能' ? 'skills' : null
    assert.ok(target && file, `${resource.path} 路径必须受清单约束`)
    const bytes = readFileSync(new URL(`../src/assets/yinhu/${target}/${file}`, import.meta.url))
    assert.equal(bytes.length, resource.bytes)
    assert.equal(bytes.readUInt32LE(0), 0x46546c67)
    assert.equal(bytes.readUInt32LE(4), 2)
    assert.equal(bytes.readUInt32LE(8), bytes.length)
    const jsonLength = bytes.readUInt32LE(12)
    assert.equal(bytes.readUInt32LE(16), 0x4e4f534a)
    const gltf = JSON.parse(bytes.subarray(20, 20 + jsonLength).toString('utf8'))
    const roots = gltf.nodes.filter(node => node.name === resource.root_node)
    assert.equal(roots.length, 1, `${resource.path} 必须有唯一根节点`)
    assert.equal(roots[0].extras?.resource_id, resource.resourceId, `${resource.path} 节点稳定 ID 必须匹配清单`)
    assert.ok(!gltf.animations?.length, `${resource.path} 应保持静态模型边界`)
    let triangles = 0
    for (const mesh of gltf.meshes ?? []) {
      for (const primitive of mesh.primitives ?? []) {
        triangles += gltf.accessors[primitive.indices ?? primitive.attributes.POSITION].count / 3
      }
    }
    assert.equal(triangles, resource.triangles)
    assert.ok(resource.bounds_gltf_m.min.every(Number.isFinite) && resource.bounds_gltf_m.max.every(Number.isFinite))
    assert.ok(Math.abs(resource.bounds_gltf_m.min[1]) < 1e-6, `${resource.path} 原点必须贴地`)
    if (resource.heightM) {
      const sourceHeight = resource.bounds_gltf_m.max[1] - resource.bounds_gltf_m.min[1]
      assert.ok(Math.abs(qingqueModelScale(resource.heightM, sourceHeight) - 1) < 1e-6)
    }
  }
  const qingque = JSON.parse(readFileSync(new URL('../src/assets/qingque/manifest.json', import.meta.url), 'utf8'))
  const ids = [...qingque.pets, ...qingque.skills, ...manifest.pets, ...manifest.skills].map(item => item.resource_id)
  assert.equal(new Set(ids).size, ids.length, '跨学科 resource_id 不得冲突')
  const assets = readSource('../src/game/yinhuAssets.ts')
  assert.ok(assets.includes("if (line !== 'math') return null"))
  assert.ok(assets.includes("career ? 'tongda' : level >= 30 ? 'jingjin' : 'mengqi'"))
  const presentation = readSource('../src/game/presentation.tsx')
  assert.ok(presentation.includes('?? yinhuPetFor(props.line, props.level, props.career)'))
  assert.ok(presentation.includes('props.interactiveModel && model'))
  const collection = readSource('../src/pages/Collection.tsx')
  assert.ok(collection.includes('const modelPets = [...qingquePets, ...yinhuPets]'))
  assert.ok(collection.includes('const modelSkills = [...qingqueSkills, ...yinhuSkills]'))
  assert.ok(collection.includes('label="数学 · 银狐"'))
  assert.ok(collection.includes('不改变既有技能解锁、战斗判定或经济数值'))
})

test('1.2.3：字符串 pivot 不再污染三维坐标，48 张静态封面按稳定 ID 对应', () => {
  const numericPivot = [1, 2, 3]
  const metadata = { nodes: [{ extras: { pivot: 'bottom_center', resource_id: 'pet' } }, { extras: { pivot: numericPivot } }] }
  normalizeModelMetadata(metadata)
  assert.equal(metadata.nodes[0].extras.pivot, undefined)
  assert.equal(metadata.nodes[0].extras.pivot_name, 'bottom_center')
  assert.equal(metadata.nodes[0].extras.resource_id, 'pet')
  assert.equal(metadata.nodes[1].extras.pivot, numericPivot, '真正的数组 pivot 不得被删除')
  for (const family of ['qingque', 'yinhu']) {
    const covers = JSON.parse(readFileSync(new URL(`../src/assets/${family}/covers.json`, import.meta.url), 'utf8'))
    const manifest = JSON.parse(readFileSync(new URL(`../src/assets/${family}/manifest.json`, import.meta.url), 'utf8'))
    assert.deepEqual(Object.keys(covers.pets).sort(), manifest.pets.map(pet => pet.resource_id).sort())
    assert.deepEqual(Object.keys(covers.skills).sort(), manifest.skills.map(skill => skill.resource_id).sort())
    for (const relative of [...Object.values(covers.pets), ...Object.values(covers.skills)]) {
      assert.match(relative, /^(pets|skills)\/[^/]+\.png$/)
      const png = readFileSync(new URL(`../src/assets/${family}/previews/${relative}`, import.meta.url))
      assert.equal(png.subarray(0, 8).toString('hex'), '89504e470d0a1a0a')
      assert.ok(png.length > 1000)
    }
  }
  const component = readSource('../src/components/GLBModel.tsx')
  assert.ok(component.includes('createModelLoader()'))
  assert.ok(component.includes('renderer.render(scene, camera)\n      setLoading(false)'))
  assert.ok(component.includes('lods.length > 1 &&'), '单文件技能不得提供不存在的 LOD1/2')
  assert.ok(component.includes('{fallback}<span className="model-loading-note">'))
  assert.ok(component.includes('{fallback}<span>{error}</span>'))
})

test('1.2.3：伙伴卡片默认静态封面，选中详情不显示 LOD 工具栏', () => {
  const presentation = readSource('../src/game/presentation.tsx')
  assert.ok(presentation.includes('const staticStage = cover ? <img'))
  assert.ok(presentation.includes('if (props.interactiveModel && model)'))
  assert.ok(presentation.includes('lods={model.lods} compact className'))
  assert.ok(presentation.includes('return fallback'))
  const nursery = readSource('../src/pages/Nursery.tsx')
  assert.ok(nursery.includes('size="lg" interactiveModel'))
  const collection = readSource('../src/pages/Collection.tsx')
  assert.ok(collection.includes('modelCoverFor(modelPet.resource_id)'))
  assert.ok(collection.includes('modelCoverFor(modelSkill.resource_id)'))
  assert.ok(!collection.includes('enableModel='))
})

test('深入分析与管理：报告口径、项目阶段和计划工具渐进呈现', () => {
  const reports = stripLineComments(readSource('../src/pages/Reports.tsx'))
  const projects = stripLineComments(readSource('../src/pages/Projects.tsx'))
  const plan = stripLineComments(readSource('../src/pages/Plan.tsx'))
  assert.ok(reports.includes('<details className="report-method">'))
  assert.ok(projects.includes('project-journey'))
  assert.ok(projects.includes('反馈与迭代'))
  assert.ok(plan.includes('plan-tools'))
  assert.ok(plan.includes('setNewTaskDate(day.date)'))
  assert.ok(plan.includes('setAddOpen(true)'))
})

test('学习主线 M1：今日页唯一动作携带完整上下文并持久化报告已读', () => {
  const app = stripLineComments(readSource('../src/App.tsx'))
  const dashboard = stripLineComments(readSource('../src/pages/Dashboard.tsx'))
  const reports = stripLineComments(readSource('../src/pages/Reports.tsx'))
  const client = readSource('../src/backend/engagement.ts')
  assert.ok(client.includes("invoke<NextAction>('get_next_action')"))
  assert.ok(app.includes('engagementBackend.nextAction()'))
  assert.ok(app.includes('setStudyTarget({ planId: target.planId, stageId: target.stageId'))
  assert.ok(app.includes('setPracticeTarget({ planId: target.planId, stageId: target.stageId, nodeId: target.nodeId'))
  assert.ok(app.includes('setReportTarget({ planId: target.planId, stageId: target.stageId })'))
  assert.ok(dashboard.includes('onNextAction(nextAction)'))
  assert.ok(dashboard.includes("nextAction?.action === 'study'"))
  assert.ok(dashboard.includes('nextAction.reason'))
  assert.ok(!dashboard.includes('const nextPage'))
  assert.ok(!dashboard.includes('pet-actions'))
  assert.ok(!dashboard.includes('task-go'))
  assert.ok(!dashboard.includes('onFocus'))
  assert.ok(reports.includes('engagementBackend.markRead(id)'))
  assert.ok(reports.includes('stage-report:'))
  assert.ok(dashboard.includes('setTasks(current => current.map'))
  assert.ok(dashboard.includes('completedAt:'))
  assert.ok(dashboard.includes('开始到期复习'))
})

test('管理与激励：设置四分组保留八个功能区，激励页共享工作区导航', () => {
  const settings = stripLineComments(readSource('../src/pages/Settings.tsx'))
  const ui = stripLineComments(readSource('../src/components/UI.tsx'))
  const app = stripLineComments(readSource('../src/App.tsx'))
  const review = stripLineComments(readSource('../src/pages/Review.tsx'))
  assert.equal((settings.match(/data-settings-group=/g) ?? []).length, 8)
  for (const label of ['学习偏好', '模型与工具', '数据与备份', '账户与安全']) assert.ok(settings.includes(label))
  assert.ok(settings.includes('data-active-group={settingsGroup}'))
  assert.ok(ui.includes('GameWorkspaceNav'))
  for (const page of ['Dungeon', 'GachaShop', 'Collection', 'Nursery']) assert.ok(app.includes(`<${page} notify={notify} onNavigate={navigate}`))
  assert.ok(review.includes('review-history-summary'))
})

test('学习主线 M0：激励层默认隐藏且所有页面入口共用一个开关', () => {
  assert.deepEqual([...gamePageIds].sort(), ['collection', 'dungeon', 'gacha', 'nursery'])
  const hiddenItems = navigationForGameUI(false).flatMap(section => section.groups.flatMap(group => group.items))
  const visibleItems = navigationForGameUI(true).flatMap(section => section.groups.flatMap(group => group.items))
  assert.ok(!hiddenItems.some(item => gamePageIds.has(item.page)))
  assert.ok(hiddenItems.some(item => item.page === 'plan'))
  for (const page of gamePageIds) {
    assert.ok(visibleItems.some(item => item.page === page))
    assert.ok(isNavigationPage(page), '规范路由表必须保留隐藏页以进入说明态')
  }
  const app = stripLineComments(readSource('../src/App.tsx'))
  const dashboard = stripLineComments(readSource('../src/pages/Dashboard.tsx'))
  const plan = stripLineComments(readSource('../src/pages/Plan.tsx'))
  const settings = stripLineComments(readSource('../src/pages/Settings.tsx'))
  assert.ok(app.includes('navigationForGameUI('))
  assert.ok(app.includes('gamePageIds.has(page)'))
  assert.ok(app.includes('gameUIEnabled && rewardToasts.length > 0'))
  assert.ok(app.includes('!gamePageIds.has(result.page)'))
  assert.ok(dashboard.includes('gameUIEnabled && <section className="surface pet-panel"'))
  assert.ok(plan.includes('gameUIEnabled && <Button'))
  assert.ok(settings.includes("update('gameUIEnabled', value)"))
  const defaults = readSource('../src/backend/snapshotStore.ts')
  assert.ok(defaults.includes('gameUIEnabled: false'))
})

test('学习路径：学后练习先保存阅读状态，结果页保留学习与复习出口', () => {
  const app = stripLineComments(readSource('../src/App.tsx'))
  const study = stripLineComments(readSource('../src/pages/StudyRoom.tsx'))
  const practice = stripLineComments(readSource('../src/pages/Practice.tsx'))
  const review = stripLineComments(readSource('../src/pages/Review.tsx'))
  assert.ok(study.includes('if (markComplete && !currentReading.completed && !(await saveReading(true))) return'))
  assert.ok(study.includes('onPractice(plan.id, stageId, currentNode.id)'))
  assert.ok(app.includes("setPracticeTarget({ planId, stageId, nodeId, nonce: Date.now(), autoStart: true })"))
  assert.ok(practice.includes('返回学习'))
  assert.ok(practice.includes("onNavigate?.('review')"))
  assert.ok(practice.includes('主观专项'))
  assert.ok(practice.includes("setTab('subjective')"))
  assert.ok(practice.includes('practice-kind-switch'))
  assert.ok(review.includes('LearningPath'))
})

test('学习主线 M2：自动目标跳过配置并复用真实讲义与练习生成链', () => {
  const app = stripLineComments(readSource('../src/App.tsx'))
  const practice = stripLineComments(readSource('../src/pages/Practice.tsx'))
  const study = stripLineComments(readSource('../src/pages/StudyRoom.tsx'))
  assert.ok(app.includes('nonce: Date.now(), autoStart: true'))
  assert.ok(app.includes('questionId: target.questionId, questionKind: target.questionKind'))
  assert.ok(practice.includes('if (!target || target.autoStart) return'))
  assert.ok(practice.includes("count: target.questionId ? 3 : 5"))
  assert.ok(practice.includes("difficulty: 'adaptive'"))
  assert.ok(practice.includes("feedbackMode: 'immediate'"))
  assert.ok(practice.includes("['choice', 'fill', 'short', 'essay']"))
  assert.ok(practice.includes('variantOf: target.questionId ?? undefined'))
  assert.ok(practice.includes('void generate(automaticInput)'))
  assert.ok(practice.includes('setSetupOpen(false)'))
  assert.ok(study.includes('target?.autoStart'))
  assert.ok(study.includes("['empty', 'failed', 'cancelled', 'interrupted'].includes(lecture.currentStatus)"))
  assert.ok(study.includes('autoGeneratedTarget.current = targetKey'))
  assert.ok(study.includes('void generate()'))
})

test('学习主线 M4：完成方案自动采用且不侵入输入或失败状态', () => {
  const generator = stripLineComments(readSource('../src/pages/PlanGenerator.tsx'))
  assert.ok(generator.includes("['done', 'degraded'].includes(plan.status)"))
  assert.ok(generator.includes('plan.adoptedProjectId !== null'))
  assert.ok(generator.includes('step < 2'))
  assert.ok(generator.includes('const key = `${plan.id}:${plan.version}`'))
  assert.ok(generator.includes('autoAdoptKey.current = key'))
  assert.ok(generator.includes('void adopt()'))
  assert.ok(generator.includes('await backend.adoptLearningPlan(plan.id)'))
})

test('老师工作区：高级工具渐进展开，资料范围跨页保留且按工作区隔离', () => {
  const teacher = stripLineComments(readSource('../src/pages/ArkTeacher.tsx'))
  const library = stripLineComments(readSource('../src/pages/Library.tsx'))
  const app = stripLineComments(readSource('../src/App.tsx'))
  assert.ok(teacher.includes('teacher-utility-details'))
  assert.ok(teacher.includes('wikiScope={wikiScope}'))
  assert.ok(teacher.includes('key={workspaceId}'))
  assert.ok(teacher.includes('setWikiScope(null)'))
  assert.ok(library.includes('onWikiScopeChange?.(value)'))
  assert.ok(library.includes("tab === '资料库' ? '资料库'"))
  assert.ok(app.includes('workspaceId={workspaceId}'))
})

test('学习主线 M5：首次配置剔除密钥并复用供应商预设与真实目标结构', () => {
  const secret = 'sk-test-1234567890abcdef1234567890abcdef'
  const redacted = redactSecrets(`DeepSeek ${secret}，我想掌握贝叶斯定理`)
  assert.ok(!redacted.cleanText.includes(secret))
  assert.ok(redacted.cleanText.includes('我想掌握贝叶斯定理'))
  assert.ok(containsSecret(secret))
  assert.ok(containsSecret('密钥：abc1234567890defghij'))
  assert.ok(!containsSecret('我想学习 token 的概念'))
  assert.equal(detectProviderPreset('使用 DeepSeek').preset, 'deepseek')
  assert.equal(detectProviderPreset('https://api.anthropic.com').preset, 'anthropic')
  assert.equal(detectProviderPreset('Ollama 本地运行').preset, 'ollama')
  const resolved = resolveOnboardingProvider(`DeepSeek ${secret}，我想掌握贝叶斯定理`)
  assert.equal(resolved.profile.preset, 'deepseek')
  assert.equal(resolved.apiKey, secret)
  assert.ok(!resolved.cleanText.includes(secret))
  assert.equal(resolveOnboardingProvider('https://internal.example/v1 学习概率').profile.preset, 'compatible')
  const parsed = parseOnboardingFields('```json\n{"goal":"掌握贝叶斯定理","level":"了解基础概率","dailyMinutes":45,"deadline":"2099-01-01"}\n```')
  assert.equal(parsed.goal, '掌握贝叶斯定理')
  assert.equal(parsed.dailyMinutes, 45)
  assert.deepEqual(parsed.materialIds, [])
  assert.throws(() => parseOnboardingFields('{"goal":"","dailyMinutes":45}'))
  assert.throws(() => parseOnboardingFields('{"goal":"概率","dailyMinutes":5000}'))
  assert.throws(() => parseOnboardingFields('{"goal":"概率","dailyMinutes":45,"deadline":"2026-02-31"}'))
  const panel = readSource('../src/components/OnboardingPanel.tsx')
  assert.ok(panel.includes('backend.upsertProviderProfile'))
  assert.ok(panel.includes('backend.testProvider'))
  assert.ok(panel.includes('backend.startLearningPlan'))
  assert.ok(!panel.includes('localStorage'))
})

test('学习主线 M6：逐题显示与指标替代原始模型流', () => {
  const practice = stripLineComments(readSource('../src/pages/Practice.tsx'))
  const exam = stripLineComments(readSource('../src/components/ExamWorkspace.tsx'))
  const client = readSource('../src/backend/practice.ts')
  assert.ok(practice.includes('已校验 {detail.questions.length} / {detail.set.totalQuestions} 题'))
  assert.ok(practice.includes('partial-question-list'))
  assert.ok(practice.includes('firstLatency'))
  assert.ok(practice.includes('detail.metrics.firstPassQuestions'))
  assert.ok(!practice.includes('实时模型输出'))
  assert.ok(!practice.includes('getProviderChat'))
  assert.ok(!exam.includes('generationOutput'))
  assert.ok(exam.includes('已校验 {exam.questions.length} / {exam.set.totalQuestions} 题'))
  assert.ok(client.includes('PracticeGenerationMetrics'))
})

test('学习主线 M6：提前生成由事件与偏好驱动并在设置页显示真实用量', () => {
  const app = stripLineComments(readSource('../src/App.tsx'))
  const settings = stripLineComments(readSource('../src/pages/Settings.tsx'))
  const client = readSource('../src/backend/engagement.ts')
  assert.ok(client.includes("invoke<ProactiveOverview>('get_proactive_generation_overview')"))
  assert.ok(client.includes("invoke<ProactiveOverview>('run_proactive_generation')"))
  assert.ok(app.includes('engagementBackend.runProactiveGeneration()'))
  assert.ok(app.includes('preferences.proactiveGeneration'))
  assert.ok(app.includes("'plan.', 'study.progress_changed', 'lecture.', 'practice.'"))
  assert.ok(settings.includes("update('proactiveGeneration', value)"))
  assert.ok(settings.includes('proactiveOverview.usedLectureUnits'))
  assert.ok(settings.includes('proactiveOverview.usedPracticeQuestions'))
})
