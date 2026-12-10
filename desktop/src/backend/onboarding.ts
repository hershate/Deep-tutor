import type { LearningPlanInput, ProviderProfileInput } from './client'
import { providerPresets, type ProviderPreset } from './providerPresets.ts'

const aliases: Record<string, string[]> = {
  deepseek: ['deepseek', '深度求索'], moonshot: ['moonshot', 'kimi', '月之暗面'], anthropic: ['anthropic', 'claude', '克劳德'],
  openai: ['openai', 'gpt'], gemini: ['gemini', 'google', '谷歌'], qwen: ['qwen', '通义', '千问', 'dashscope'],
  zhipu: ['zhipu', '智谱', 'glm'], openrouter: ['openrouter'], siliconflow: ['siliconflow', '硅基流动', '硅基'],
  mistral: ['mistral'], xai: ['xai', 'grok'], groq: ['groq'], azure: ['azure'],
  ollama: ['ollama'], lmstudio: ['lm studio', 'lmstudio'], vllm: ['vllm', '私有部署'],
}

function secretCandidates(text: string): string[] {
  const values: string[] = []
  for (const match of text.matchAll(/(?:api[_ -]?key|apikey|token|secret|密钥|令牌)\s*[:=：]\s*([^\s，。；]+)/gi)) {
    if (match[1].length >= 8) values.push(match[1])
  }
  for (const match of text.matchAll(/\b(?:sk|pk)-[a-z0-9_-]{16,}\b/gi)) values.push(match[0])
  for (const match of text.matchAll(/\bAIza[0-9a-z_-]{20,}\b/g)) values.push(match[0])
  return values
}

export function containsSecret(text: string): boolean {
  return secretCandidates(text).length > 0
}

export function redactSecrets(text: string): { cleanText: string; secrets: string[] } {
  const secrets = secretCandidates(text)
  const cleanText = text
    .replace(/(?:api[_ -]?key|apikey|token|secret|密钥|令牌)\s*[:=：]\s*[^\s，。；]+/gi, '[已移除密钥]')
    .replace(/\b(?:sk|pk)-[a-z0-9_-]{16,}\b/gi, '[已移除密钥]')
    .replace(/\bAIza[0-9a-z_-]{20,}\b/g, '[已移除密钥]')
  return { cleanText: cleanText.trim(), secrets }
}

export function detectProviderPreset(text: string): ProviderPreset | null {
  const lower = text.toLowerCase()
  for (const preset of providerPresets) {
    if (preset.baseUrl.includes('example.com') || preset.baseUrl.includes('YOUR-RESOURCE')) continue
    if (lower.includes(preset.baseUrl.toLowerCase())) return preset
  }
  for (const preset of providerPresets) {
    if ((aliases[preset.preset] ?? []).some(alias => lower.includes(alias.toLowerCase()))) return preset
  }
  return null
}

function explicitUrl(text: string): string | null {
  return text.match(/https?:\/\/[^\s，。；]+/i)?.[0].replace(/[)，。；]+$/, '') ?? null
}

export function resolveOnboardingProvider(text: string): { profile: ProviderProfileInput; apiKey?: string; cleanText: string } | null {
  const { cleanText, secrets } = redactSecrets(text)
  const named = detectProviderPreset(text)
  const url = explicitUrl(text)
  const preset = named ?? (url ? providerPresets.find(item => item.preset === 'compatible')! : null)
  if (!preset) return null
  const customEndpoint = url && !preset.baseUrl.toLowerCase().includes(url.toLowerCase())
  const compatible = customEndpoint && !['deepseek', 'moonshot', 'anthropic', 'openai', 'gemini', 'qwen', 'zhipu', 'openrouter', 'siliconflow', 'mistral', 'xai', 'groq', 'azure', 'ollama', 'lmstudio', 'vllm'].includes(preset.preset)
  const profile: ProviderProfileInput = {
    name: compatible ? '首次配置 · 兼容服务' : `首次配置 · ${preset.name}`,
    preset: compatible ? 'compatible' : preset.preset,
    kind: compatible ? '兼容服务' : preset.kind,
    protocol: compatible ? 'OpenAI Chat' : preset.protocol,
    baseUrl: customEndpoint ? url : preset.baseUrl,
    models: [...preset.models],
    defaultModel: preset.defaultModel,
    enabled: true,
    note: null,
  }
  return { profile, apiKey: secrets[0], cleanText }
}

function localDeadline(): string {
  const date = new Date()
  date.setDate(date.getDate() + 30)
  return `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, '0')}-${String(date.getDate()).padStart(2, '0')}`
}

export function parseOnboardingFields(text: string): LearningPlanInput {
  const start = text.indexOf('{')
  const end = text.lastIndexOf('}')
  if (start < 0 || end <= start) throw new Error('invalid_onboarding_output')
  const value = JSON.parse(text.slice(start, end + 1)) as Record<string, unknown>
  const goal = typeof value.goal === 'string' ? value.goal.trim() : ''
  if (!goal || goal.length > 1000) throw new Error('invalid_onboarding_goal')
  const level = typeof value.level === 'string' && value.level.trim() ? value.level.trim() : '零基础（未提供当前基础）'
  if (level.length > 1000) throw new Error('invalid_onboarding_level')
  const dailyMinutes = value.dailyMinutes === undefined ? 45 : Number(value.dailyMinutes)
  if (!Number.isInteger(dailyMinutes) || dailyMinutes < 10 || dailyMinutes > 600) throw new Error('invalid_daily_minutes')
  const deadline = typeof value.deadline === 'string' && /^\d{4}-\d{2}-\d{2}$/.test(value.deadline) ? value.deadline : localDeadline()
  const parsed = new Date(`${deadline}T00:00:00`)
  const [year, month, day] = deadline.split('-').map(Number)
  const today = new Date()
  today.setHours(0, 0, 0, 0)
  if (Number.isNaN(parsed.getTime()) || parsed.getFullYear() !== year || parsed.getMonth() + 1 !== month || parsed.getDate() !== day || parsed < today) throw new Error('invalid_deadline')
  return { goal, level, dailyMinutes, deadline, materialIds: [], milestone: null, milestoneDate: null }
}

export function onboardingPrompt(text: string): string {
  return `请从用户首次配置文本中提取学习方案字段。只返回一个 JSON 对象，不要使用 Markdown，不要调用工具，不要输出解释。结构为 {"goal":"想学会什么","level":"当前基础","dailyMinutes":每日分钟数,"deadline":"YYYY-MM-DD"}。缺少当前基础时使用“零基础（未提供当前基础）”，缺少每日分钟时使用 45，缺少截止日期时从今天起 30 天后。goal 与 level 各不超过 1000 字，dailyMinutes 必须为 10 到 600 的整数，不得编造资料引用。用户文本：\n${text}`
}
