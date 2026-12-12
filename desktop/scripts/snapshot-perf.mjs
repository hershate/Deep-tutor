#!/usr/bin/env node
import { execFile } from 'node:child_process'
import { mkdir, readFile, rm, writeFile } from 'node:fs/promises'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'
import { promisify } from 'node:util'

const root = resolve(dirname(fileURLToPath(import.meta.url)), '../..')
const baseline = process.argv[2]
const revision = process.argv[3]
if (!baseline || !revision) throw new Error('用法：node scripts/snapshot-perf.mjs <基线源码目录> <基线提交>')
const exec = promisify(execFile)
const temporary = join(root, 'TEMP', 'snapshot-perf')
const destination = join(root, 'note', 'report', 'perf')
const environment = { ...process.env, DEEPTUTOR_PERF_PROBE: '1', TEMP: temporary, TMP: temporary }
async function measure(cwd, filter, file) {
  const { stdout } = await exec('cargo', ['test', '--release', '--locked', filter, '--', '--ignored', '--nocapture'], {
    cwd, env: environment, maxBuffer: 32 * 1024 * 1024,
  })
  const line = stdout.split(/\r?\n/).find(value => value.startsWith('SNAPSHOT_PERF='))
  if (!line) throw new Error(`没有读到 ${filter} 的性能结果`)
  const result = JSON.parse(line.slice('SNAPSHOT_PERF='.length))
  await writeFile(join(destination, file), JSON.stringify(result, null, 2) + '\n')
  return result
}
function ratio(current, before) {
  return before === 0 ? null : Number((current / before).toFixed(6))
}
try {
  await mkdir(destination, { recursive: true })
  await mkdir(temporary, { recursive: true })
  const before = process.env.DEEPTUTOR_BASELINE_RESULT
    ? JSON.parse(await readFile(process.env.DEEPTUTOR_BASELINE_RESULT, 'utf8'))
    : await measure(join(baseline, 'desktop', 'src-tauri'), 'snapshot_perf_legacy_full', 'snapshot-before.json')
  const currentDirectory = process.env.DEEPTUTOR_CARGO_DIR ?? join(root, 'desktop', 'src-tauri')
  const current = process.env.DEEPTUTOR_CURRENT_RESULT
    ? JSON.parse(await readFile(process.env.DEEPTUTOR_CURRENT_RESULT, 'utf8'))
    : await measure(currentDirectory, 'snapshot_perf_incremental', 'snapshot-after.json')
  const result = {
    fixture: '200 个任务、100 篇笔记、20 个项目，60 次刷新中 6 次修改（任务与笔记各 3 次）',
    baselineRevision: revision,
    currentRevision: '当前工作树',
    medianTimeRatio: ratio(current.medianUs, before.medianUs),
    p95TimeRatio: ratio(current.p95Us, before.p95Us),
    medianPayloadRatio: ratio(current.medianPayloadBytes, before.medianPayloadBytes),
    totalPayloadRatio: ratio(current.totalPayloadBytes, before.totalPayloadBytes),
    medianTimeReductionPercent: Number((100 * (1 - current.medianUs / before.medianUs)).toFixed(4)),
    totalPayloadReductionPercent: Number((100 * (1 - current.totalPayloadBytes / before.totalPayloadBytes)).toFixed(4)),
    boundaries: [
      '测量同一 Rust/SQLite 数据层与 JSON 序列化，不包含真实 WebView IPC、React commit 或用户点击耗时',
      '性能结果受本机调度与数据布局影响；保留原始 before/after JSON，不用单次比值证明所有场景',
      '真实三维搜索聚焦与 RAF 生命周期见 webgl-network.json，人工视觉与交互安装另行验收',
    ],
  }
  await writeFile(join(destination, 'snapshot-comparison.json'), JSON.stringify(result, null, 2) + '\n')
  console.log(JSON.stringify({ before, current, comparison: result }, null, 2))
} catch (error) {
  console.error(error?.stack ?? error)
  process.exitCode = 1
} finally {
  await rm(temporary, { recursive: true, force: true })
}
