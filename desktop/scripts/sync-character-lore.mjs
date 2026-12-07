#!/usr/bin/env node
import { readFile, writeFile } from 'node:fs/promises'

const sourceUrl = new URL('../../note/人物卡全集.md', import.meta.url)
const outputUrl = new URL('../src/game/character-lore.json', import.meta.url)
const sourcePath = 'note/人物卡全集.md'
const markdown = await readFile(sourceUrl, 'utf8')
const next = `${JSON.stringify({ format: 1, source: sourcePath, markdown }, null, 2)}\n`

if (process.argv.includes('--check')) {
  const current = JSON.parse(await readFile(outputUrl, 'utf8'))
  if (current.format !== 1 || current.source !== sourcePath || current.markdown !== markdown) {
    throw new Error('人物卡前端数据与 note/人物卡全集.md 不同步，请运行 npm run sync:lore')
  }
  console.log('人物卡前端数据与唯一设定来源一致')
} else {
  await writeFile(outputUrl, next, 'utf8')
  console.log(`已同步 ${sourcePath} → desktop/src/game/character-lore.json`)
}
