import type { QuestionSubject } from '../backend/practice'
import loreDocument from './character-lore.json' with { type: 'json' }

export type Realm = '蒙启境' | '精进境' | '通达境'
export type CharacterSkill = {
  name: string
  type: string
  knowledge: string
  kind: '对战' | '生活'
  effect: string
}
export type LineageRow = { knowledge: string; stages: [string, string, string] }
export type CharacterCard = {
  id: string
  name: string
  subject: string
  realm: Realm
  group: '理数组' | '文思组'
  animal: string
  origin: string
  role: string
  appearance: string
  personality: string
  weakness: string
  lineage: LineageRow[]
  skills: CharacterSkill[]
  ultimate?: string
  links: string[]
  content: string
  playableLine?: QuestionSubject
}
export type LoreChapter = { id: string; title: string; content: string }

export const realmOrder: Realm[] = ['蒙启境', '精进境', '通达境']
export const realmRules: { realm: Realm; stage: string; budget: string; description: string }[] = [
  { realm: '蒙启境', stage: '幼儿园 · 小学', budget: '5U', description: '幼年五宠启蒙；幼儿园为 Lv0–1 预备期，小学按课标板块成长。' },
  { realm: '精进境', stage: '初中', budget: '12U', description: '五只过渡形态承接分科内容，为高中专精与分化蓄力。' },
  { realm: '通达境', stage: '高中', budget: '28U', description: '九科加信息技术与艺术共十一宠；每宠一个终结技，通明阶解锁。' },
]

const characterIds: Record<string, string> = {
  青雀雏鸟: 'qingque-chick', 银狐幼崽: 'silverfox-cub', 云鹦鹉幼鸟: 'cloud-parrot-chick',
  星壳幼兽: 'starshell-cub', 心鹿幼崽: 'heartdeer-cub', 青翎雀: 'qingling-bird',
  演算银狐: 'calculating-fox', 双语云雀: 'bilingual-lark', 四相星兽: 'four-phase-beast',
  思辨心鹿: 'thinking-deer', '语文 · 青雀': 'chinese-qingque', '数学 · 银狐': 'math-silverfox',
  '信息技术 · 光鳞狐': 'it-lightfox', '英语 · 云鹦鹉': 'english-parrot', '物理 · 赤豹': 'physics-leopard',
  '化学 · 晶蝶': 'chemistry-butterfly', '生物 · 树獭': 'biology-sloth', '地理 · 苍鹰': 'geography-eagle',
  '政治 · 白玄鹿': 'politics-deer', '历史 · 墨龟': 'history-turtle', '艺术 · 彩羽孔雀': 'art-peacock',
}
const playableLines: Record<string, QuestionSubject> = {
  语文: 'chinese', 数学: 'math', 英语: 'english', 物理: 'physics', 化学: 'chemistry',
  生物: 'biology', 地理: 'geography', 政治: 'politics', 历史: 'history',
}

function required<T>(value: T | undefined, label: string): T {
  if (!value) throw new Error(`人物卡设定缺少${label}`)
  return value
}

function parseSkills(content: string): CharacterSkill[] {
  const heading = /^\*\*([^*\n]+?)【([^】]+)】([^*]+)\*\*$/gm
  const headings = [...content.matchAll(heading)]
  const skills = headings.map((match, index) => {
    const name = match[1].trim()
    const type = match[2].trim()
    const knowledge = match[3].split(' ｜ ')[0].replace(/^\s*·\s*/, '').trim()
    const body = content.slice((match.index ?? 0) + match[0].length, headings[index + 1]?.index)
    return {
      name, type, knowledge,
      kind: type.includes('·生活') ? '生活' : '对战',
      effect: /^> (效能当量：[^\n]+)$/m.exec(body)?.[1] ?? '',
    } satisfies CharacterSkill
  })
  const lifeSkills = [...content.matchAll(/^- ([^【\n]+)【([^】]+)】——([^\n]+)$/gm)]
    .filter(match => match[2].includes('·生活'))
    .map(match => ({
      name: match[1].trim(), type: match[2].trim(), knowledge: match[3].trim(),
      kind: '生活', effect: /（生活当量 L = ([^）]+)）/.exec(match[3])?.[1] ?? '',
    } satisfies CharacterSkill))
  return [...skills, ...lifeSkills]
}

function parseLineage(content: string): LineageRow[] {
  const lines = content.split('\n')
  const start = lines.findIndex(line => line.startsWith('| 知识板块方向'))
  if (start < 0) return []
  const rows: LineageRow[] = []
  for (const line of lines.slice(start + 2)) {
    if (!line.startsWith('|')) break
    const cells = line.split('|').slice(1, -1).map(cell => cell.trim())
    if (cells.length !== 4) throw new Error(`人物卡谱系列数不正确：${line}`)
    rows.push({ knowledge: cells[0], stages: [cells[1], cells[2], cells[3]] })
  }
  return rows
}

export function parseCharacterLore(source: string) {
  source = source.replace(/\r\n/g, '\n')
  const headings = [...source.matchAll(/^# (第[^\n]+章[^\n]*)$/gm)]
  const cards: CharacterCard[] = []
  const chapters: LoreChapter[] = []
  const ultimateStart = source.indexOf('# 第七章')
  const ultimateEnd = source.indexOf('# 第八章')
  const ultimates = new Map([...source.slice(ultimateStart, ultimateEnd).matchAll(/^\| ([^|]+?) \| ([^|]+?) \| ([^|]+?) \|$/gm)]
    .filter(match => match[1].trim() !== '灵宠')
    .map(match => [match[1].trim(), `${match[2].trim()}：${match[3].trim()}`]))

  headings.forEach((heading, chapterIndex) => {
    const chapterStart = (heading.index ?? 0) + heading[0].length
    const chapterEnd = headings[chapterIndex + 1]?.index ?? source.length
    const chapterSource = source.slice(chapterStart, chapterEnd)
    const cardHeadings = [...chapterSource.matchAll(/^### [^\n]+$/gm)]
    const introEnd = cardHeadings[0]?.index ?? chapterSource.length
    chapters.push({ id: `chapter-${chapterIndex + 1}`, title: heading[1], content: chapterSource.slice(0, introEnd).trim() })
    cardHeadings.forEach((cardHeading, index) => {
      const title = cardHeading[0].replace(/^### [一二三四五六七八九十]+、/, '').replace(/（(?:银狐分支|交叉新生)）$/, '')
      const name = title.split('（')[0]
      const start = (cardHeading.index ?? 0) + cardHeading[0].length
      const end = cardHeadings[index + 1]?.index ?? chapterSource.length
      const section = chapterSource.slice(start, end).trim()
      const fields = Object.fromEntries([...section.matchAll(/^\| ([^|]+?) \| ([^|]+?) \|$/gm)].map(match => [match[1].trim(), match[2].trim()]))
      const origin = required(fields['境界定位'], `${title}的境界定位`)
      const realm = required(realmOrder.find(item => origin.startsWith(item)), `${title}的境界`)
      const group = required(['理数组', '文思组'].find(item => origin.includes(item)), `${title}的阵营`) as CharacterCard['group']
      const subject = title.includes(' · ') ? title.split(' · ')[0] : required(/（([^·）]+)/.exec(title)?.[1], `${title}的学科`).trim()
      const content = section.slice(section.indexOf('\n\n')).trim()
      const terminal = /\*\*([^*]+（终结技）)\*\*——([^\n]+)/.exec(content)
      const linksSection = content.slice(content.indexOf('**联动'))
      cards.push({
        id: characterIds[name] ?? `lore-${cards.length + 1}`,
        name, subject, realm, group, origin,
        animal: required(fields['动物类型'], `${title}的动物类型`),
        appearance: required(fields['外貌'], `${title}的外貌`),
        personality: required(fields['性格特点'], `${title}的性格`),
        role: required(fields['对战定位'], `${title}的对战定位`),
        weakness: required(/^弱点：([^\n]+)$/m.exec(content)?.[1], `${title}的弱点`),
        lineage: parseLineage(content), skills: parseSkills(content), content,
        ultimate: terminal ? `${terminal[1]}——${terminal[2]}` : ultimates.get(title),
        links: [...linksSection.matchAll(/^- ([^\n]+)$/gm)].map(match => match[1].trim()),
        playableLine: realm === '通达境' ? playableLines[subject] : undefined,
      })
    })
  })
  return { cards, chapters }
}

const parsed = parseCharacterLore(loreDocument.markdown)
export const characterCatalog = parsed.cards
export const loreChapters = parsed.chapters
export const characterLoreSource = loreDocument.markdown

export function characterSkillCounts(character: CharacterCard) {
  return {
    battle: character.skills.filter(skill => skill.kind === '对战').length,
    life: character.skills.filter(skill => skill.kind === '生活').length,
  }
}
