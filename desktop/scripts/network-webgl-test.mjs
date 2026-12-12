#!/usr/bin/env node
import { spawn, execFile, spawnSync } from 'node:child_process'
import { existsSync } from 'node:fs'
import { mkdir, readFile, rm, writeFile } from 'node:fs/promises'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'
import { promisify } from 'node:util'
import { createServer } from 'node:net'

const root = resolve(dirname(fileURLToPath(import.meta.url)), '../..')
const temporary = join(root, 'TEMP', 'network-webgl')
let port
let debugPort
const cargoDirectory = process.env.DEEPTUTOR_CARGO_DIR ?? join(root, 'desktop', 'src-tauri')
const exec = promisify(execFile)
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms))
async function freePort() {
  return new Promise((resolve, reject) => {
    const server = createServer()
    server.on('error', reject)
    server.listen(0, '127.0.0.1', () => {
      const value = server.address().port
      server.close(() => resolve(value))
    })
  })
}
const children = []
let socket

function launch(command, args, options = {}) {
  const child = spawn(command, args, { detached: true, stdio: 'ignore', ...options })
  children.push(child)
  return child
}
function stop(child) {
  if (!child?.pid) return
  if (process.platform === 'win32') spawnSync('taskkill', ['/F', '/T', '/PID', String(child.pid)], { stdio: 'ignore' })
  else process.kill(-child.pid, 'SIGTERM')
}
async function fetchJson(url, attempts = 100, init = {}) {
  let last
  for (let index = 0; index < attempts; index += 1) {
    try {
      const response = await fetch(url, init)
      if (response.ok) return await response.json()
    } catch (error) { last = error }
    await sleep(100)
  }
  throw last ?? new Error(`无法读取 ${url}`)
}
async function waitForPage(url) {
  for (let index = 0; index < 100; index += 1) {
    try {
      const response = await fetch(url, { headers: { accept: 'text/html' } })
      const html = await response.text()
      if (response.ok && html.includes('id="root"') && html.includes('network-smoke.tsx')) return
      if (index === 99) console.error(html.slice(0, 1200))
    } catch {}
    await sleep(100)
  }
  throw new Error(`未等到 Vite 页面 ${url}`)
}
function browserPath() {
  const candidates = [process.env.EDGE_EXE,
    'C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe',
    'C:/Program Files/Microsoft/Edge/Application/msedge.exe',
    'C:/Program Files/Google/Chrome/Application/chrome.exe',
    'C:/Program Files (x86)/Google/Chrome/Application/chrome.exe'].filter(Boolean)
  const executable = candidates.find(candidate => existsSync(candidate))
  if (!executable) throw new Error('未找到本机 Edge/Chrome；请通过 EDGE_EXE 指定现有浏览器，不自动安装环境')
  return executable
}
async function connect(url) {
  const ws = new WebSocket(url)
  await new Promise((resolve, reject) => { ws.onopen = resolve; ws.onerror = reject })
  let nextId = 0
  const pending = new Map()
  const errors = []
  ws.onmessage = event => {
    const message = JSON.parse(event.data)
    if (message.id) {
      const handler = pending.get(message.id)
      if (!handler) return
      pending.delete(message.id)
      if (message.error) handler.reject(new Error(message.error.message)); else handler.resolve(message.result)
    }
    if (message.method === 'Runtime.exceptionThrown') errors.push(message.params.exceptionDetails.text)
    if (message.method === 'Runtime.consoleAPICalled' && message.params.type === 'error') errors.push(message.params.args.map(arg => arg.value ?? arg.description ?? '').join(' '))
  }
  return {
    errors,
    send(method, params = {}) {
      const id = ++nextId
      return new Promise((resolve, reject) => {
        pending.set(id, { resolve, reject })
        ws.send(JSON.stringify({ id, method, params }))
      })
    },
    close() { ws.close() },
  }
}
async function evaluate(client, expression) {
  const response = await client.send('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true })
  if (response.exceptionDetails) throw new Error(response.exceptionDetails.text)
  return response.result.value
}
async function waitFor(client, expression, timeout = 12000) {
  const started = Date.now()
  while (Date.now() - started < timeout) {
    if (await evaluate(client, `!!(${expression})`)) return
    await sleep(80)
  }
  const text = await evaluate(client, 'document.body?.innerText?.slice(0, 4000) ?? ""')
  throw new Error(`浏览器条件超时：${expression}\n页面文本：${text}\n异常：${client.errors.join('；')}`)
}

try {
  port = await freePort()
  debugPort = await freePort()
  await mkdir(temporary, { recursive: true })
  const { stdout } = await exec('cargo', ['test', '--release', '--locked', 'network_smoke_fixture', '--', '--ignored', '--nocapture'], {
    cwd: cargoDirectory, maxBuffer: 16 * 1024 * 1024,
    env: { ...process.env, TEMP: temporary, TMP: temporary },
  })
  const line = stdout.split(/\r?\n/).find(value => value.startsWith('NETWORK_FIXTURE='))
  if (!line) throw new Error('未读取到真实后端网络 DTO')
  const fixture = JSON.parse(line.slice('NETWORK_FIXTURE='.length))
  const instrumentation = `(() => {
    window.__drawCalls = 0; window.__contextsLost = 0; window.__smokeHidden = false;
    window.__frameDurations = []; window.__visibilityListeners = 0;
    const pending = new Set();
    const request = window.requestAnimationFrame.bind(window);
    const cancel = window.cancelAnimationFrame.bind(window);
    window.requestAnimationFrame = callback => { const id = request(time => { pending.delete(id); const started = performance.now(); callback(time); window.__frameDurations.push(performance.now() - started) }); pending.add(id); return id };
    const addListener = document.addEventListener.bind(document);
    const removeListener = document.removeEventListener.bind(document);
    document.addEventListener = (type, listener, options) => { if (type === 'visibilitychange') window.__visibilityListeners += 1; return addListener(type, listener, options) };
    document.removeEventListener = (type, listener, options) => { if (type === 'visibilitychange') window.__visibilityListeners = Math.max(0, window.__visibilityListeners - 1); return removeListener(type, listener, options) };
    window.cancelAnimationFrame = id => { pending.delete(id); cancel(id) };
    window.__rafPending = () => pending.size;
    for (const name of ['WebGLRenderingContext', 'WebGL2RenderingContext']) {
      const type = window[name]; if (!type) continue;
      const original = type.prototype.drawElements;
      type.prototype.drawElements = function(...args) { window.__drawCalls += 1; return original.apply(this, args) };
    }
    document.addEventListener('webglcontextlost', () => { window.__contextsLost += 1 }, true);
    Object.defineProperty(document, 'hidden', { configurable: true, get: () => window.__smokeHidden });
    window.__networkFixture = ${JSON.stringify(fixture).replace(/</g, '\\u003c')};
    let callbackId = 0;
    const callbacks = new Map();
    window.__TAURI_INTERNALS__ = {
      transformCallback: (callback, once = false) => {
        const id = ++callbackId;
        callbacks.set(id, { callback, once });
        window['_' + id] = payload => { const item = callbacks.get(id); if (!item) return; item.callback(payload); if (item.once) callbacks.delete(id) };
        return id;
      },
      invoke: async command => {
        if (command === 'get_question_knowledge_network') return window.__networkFixture;
        if (command.startsWith('plugin:event|')) return null;
        throw { code: 'unsupported_test_command', message: command };
      }
    };
  })()`
  console.log('网络验收入口', join(root, 'desktop', 'network-smoke.html'))
  launch(process.execPath, [join(root, 'desktop', 'node_modules', 'vite', 'bin', 'vite.js'), '--host', '127.0.0.1', '--port', String(port), '--strictPort'], { cwd: join(root, 'desktop') })
  await waitForPage(`http://127.0.0.1:${port}/network-smoke.html`)
  launch(browserPath(), ['--headless=new', `--remote-debugging-port=${debugPort}`, '--remote-allow-origins=*', `--user-data-dir=${join(temporary, 'profile')}`, '--no-first-run', '--no-default-browser-check', '--disable-background-networking', '--disable-component-update', '--use-angle=swiftshader', '--enable-unsafe-swiftshader', 'about:blank'])
  await fetchJson(`http://127.0.0.1:${debugPort}/json/version`)
  const tab = await fetchJson(`http://127.0.0.1:${debugPort}/json/new?${encodeURIComponent('about:blank')}`, 1, { method: 'PUT' })
  const client = await connect(tab.webSocketDebuggerUrl)
  socket = client
  await client.send('Page.enable')
  await client.send('Runtime.enable')
  await client.send('Page.addScriptToEvaluateOnNewDocument', { source: instrumentation })
  await client.send('Page.navigate', { url: `http://127.0.0.1:${port}/network-smoke.html` })
  await waitFor(client, `document.querySelector('.question-network-canvas canvas') && window.__drawCalls > 0`)
  await waitFor(client, `window.__rafPending() === 0`)
  const initialDraws = await evaluate(client, 'window.__drawCalls')
  console.log('实际 drawElements 调用次数', initialDraws)
  const focusStarted = Date.now()
  await evaluate(client, `(() => { const input = document.querySelector('.graph-search input'); Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(input, '方程'); input.dispatchEvent(new Event('input', { bubbles: true })); return true })()`)
  await waitFor(client, `document.querySelector('.graph-search-results button')`)
  await evaluate(client, `document.querySelector('.graph-search-results button').click()`)
  await waitFor(client, `document.querySelector('.knowledge-node-drawer') && document.querySelector('.knowledge-node-drawer').innerText.includes('掌握估计')`)
  const focusMs = Date.now() - focusStarted
  await waitFor(client, `window.__rafPending() === 0`)
  const section = fixture.nodes.find(node => node.level === 2)
  if (!section) throw new Error('真实 DTO 缺少板块节点，无法构造压力夹具')
  const extraNodes = Array.from({ length: 197 }, (_, index) => ({
    ...fixture.nodes.at(-1), id: `plan-1:stress-${index}`, planId: 'plan-1', nodeKey: `stress-${index}`,
    level: 3, title: `压力节点 ${index}`, summary: '渲染预算测量', mastery: null, rawMastery: null,
    evidenceCount: 0, status: 'untested', archived: false, path: ['数学', '代数', `压力节点 ${index}`], aliases: [],
  }))
  const extraEdges = extraNodes.flatMap((node, index) => [
    { from: section.id, to: node.id, kind: 'contains', weight: 1 },
    { from: fixture.center.id, to: node.id, kind: 'related', weight: 1 / 197, verified: true },
    ...(index < 3 ? [{ from: node.id, to: extraNodes[(index + 1) % 3].id, kind: 'related', weight: 0.2, verified: true }] : []),
  ])
  const largeFixture = { ...fixture, nodes: [...fixture.nodes, ...extraNodes], edges: [...fixture.edges, ...extraEdges], totalRelations: 197, nextCursor: 197, truncated: true }
  if (largeFixture.nodes.length !== 200 || largeFixture.edges.length !== 400) throw new Error('压力夹具尺寸不正确')
  const beforeLarge = await evaluate(client, 'window.__disposeCounts')
  await evaluate(client, 'window.__frameDurations = []; window.__smokeSetFixture(' + JSON.stringify(largeFixture) + ')')
  await waitFor(client, `window.__appliedNodes === 200 && window.__disposeCounts.geometry > ${beforeLarge.geometry} && window.__drawCalls > ${initialDraws}`)
  await waitFor(client, 'window.__rafPending() === 0')
  const initialFrameMs = await evaluate(client, 'window.__frameDurations')
  const largeFocusStarted = Date.now()
  await evaluate(client, `(() => { const input = document.querySelector('.graph-search input'); Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(input, '压力节点 196'); input.dispatchEvent(new Event('input', { bubbles: true })); window.__frameDurations = []; return true })()`)
  await waitFor(client, `document.querySelector('.graph-search-results button')`)
  await evaluate(client, `document.querySelector('.graph-search-results button').click()`)
  await waitFor(client, `document.querySelector('.knowledge-node-drawer') && document.querySelector('.knowledge-node-drawer').innerText.includes('压力节点 196')`)
  const largeFocusMs = Date.now() - largeFocusStarted
  await waitFor(client, 'window.__rafPending() === 0')
  const focusFrameMs = await evaluate(client, 'window.__frameDurations')
  const disposedLarge = await evaluate(client, 'window.__disposeCounts')
  await evaluate(client, 'window.__smokeSetFixture(' + JSON.stringify(fixture) + ')')
  await waitFor(client, `window.__appliedNodes === ${fixture.nodes.length} && window.__disposeCounts.geometry > ${disposedLarge.geometry}`)
  await waitFor(client, 'window.__rafPending() === 0')
  const afterRestore = await evaluate(client, 'window.__disposeCounts')
  const restoredDisposals = Object.fromEntries(Object.keys(afterRestore).map(key => [key, afterRestore[key] - disposedLarge[key]]))
  if (Object.values(restoredDisposals).some(value => value <= 0)) throw new Error('切换视图未释放全部几何体、材质或纹理')
  const summarize = values => {
    const sorted = [...values].sort((left, right) => left - right)
    if (!sorted.length) throw new Error('压力场景没有采集到 rAF 回调耗时')
    return { samples: sorted.length, medianMs: sorted[Math.floor((sorted.length - 1) * 0.5)], p95Ms: sorted[Math.floor((sorted.length - 1) * 0.95)], maxMs: sorted.at(-1) }
  }
  const initialFrames = summarize(initialFrameMs)
  const focusFrames = summarize(focusFrameMs)
  console.log('200/400 压力场景', JSON.stringify({ largeFocusMs, initialFrames, focusFrames, restoredDisposals }))
  await evaluate(client, 'window.__smokeHidden = true; document.dispatchEvent(new Event("visibilitychange"))')
  await sleep(200)
  const hiddenDraws = await evaluate(client, 'window.__drawCalls')
  const hiddenRaf = await evaluate(client, 'window.__rafPending()')
  await sleep(400)
  if (await evaluate(client, 'window.__drawCalls') !== hiddenDraws || hiddenRaf !== 0) throw new Error('页面隐藏后仍在绘制')
  await evaluate(client, 'window.__smokeHidden = false; document.dispatchEvent(new Event("visibilitychange"))')
  await waitFor(client, 'window.__drawCalls > ' + hiddenDraws)
  await evaluate(client, `document.querySelector('.question-network-canvas canvas').getContext('webgl2').getExtension('WEBGL_lose_context').loseContext()`)
  await waitFor(client, `document.querySelector('.network-fallback-list button')`)
  const fallbackButtons = await evaluate(client, `document.querySelectorAll('.network-fallback-list button').length`)
  await evaluate(client, 'window.__smokeUnmount()')
  await sleep(200)
  const unmountedRaf = await evaluate(client, 'window.__rafPending()')
  const contextsLost = await evaluate(client, 'window.__contextsLost')
  const visibilityListenersAfterUnmount = await evaluate(client, 'window.__visibilityListeners')
  if (unmountedRaf !== 0 || contextsLost < 1 || visibilityListenersAfterUnmount !== 0) throw new Error('卸载后 RAF、WebGL 上下文或可见性监听器未释放')
  if (client.errors.length) throw new Error(client.errors.join('\n'))
  const report = {
    scenario: '真实 Rust DTO + 派生 200/400 压力夹具 + 实际 QuestionNetwork 组件 + 无界面 Edge/SwiftShader',
    focusMs, nodes: fixture.nodes.length, edges: fixture.edges.length,
    largeScene: { nodes: largeFixture.nodes.length, edges: largeFixture.edges.length, focusMs: largeFocusMs, initialFrames, focusFrames, restoredDisposals },
    initialDraws, idleRaf: 0, hiddenDraws, hiddenRaf, fallbackButtons, unmountedRaf, contextsLost, visibilityListenersAfterUnmount,
    boundaries: ['仅验证真实绘制与生命周期，不验证视觉美观、人工可读性或交互安装', '浏览器 IPC 使用真实后端响应夹具，不替代原生端到端命令验收', '200/400 夹具按真实 DTO 结构派生，不替代后端分页游标与大数据库实测', 'rAF 回调含 JS 与 WebGL 命令提交耗时，不包含完整 GPU 管线或人工流畅度评价'],
  }
  const destination = join(root, 'note', 'report', 'perf')
  await mkdir(destination, { recursive: true })
  await writeFile(join(destination, 'webgl-network.json'), JSON.stringify(report, null, 2) + '\n')
  console.log(JSON.stringify(report, null, 2))
} catch (error) {
  console.error(error?.stack ?? error)
  process.exitCode = 1
} finally {
  socket?.close()
  for (const child of children.reverse()) stop(child)
  await sleep(250)
  await rm(temporary, { recursive: true, force: true })
}
