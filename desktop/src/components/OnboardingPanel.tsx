import { useEffect, useState } from 'react'
import { ArrowRight, CircleAlert, LoaderCircle, ShieldCheck, Sparkles } from './icons'
import { Badge, Button, SectionHeader } from './UI'
import { backend, backendErrorMessage } from '../backend/client'
import type { AgentRun, AgentSession, LearningPlanInput } from '../backend/client'
import type { PageId } from '../data'
import { onboardingPrompt, parseOnboardingFields, redactSecrets, resolveOnboardingProvider } from '../backend/onboarding'

type AgentBridge = {
  activeSession: AgentSession | null
  activeRun: AgentRun | null
  send: (content: string) => Promise<AgentRun | null>
}

type Phase = 'input' | 'provider' | 'infer' | 'confirm' | 'starting'

export default function OnboardingPanel({ providerReady, agent, onNavigate, onStarted, onProactiveGenerationChange }: {
  providerReady: boolean
  agent: AgentBridge
  onNavigate: (page: PageId) => void
  onStarted: (planId: string) => void
  onProactiveGenerationChange: (enabled: boolean) => Promise<unknown>
}) {
  const [input, setInput] = useState('')
  const [phase, setPhase] = useState<Phase>('input')
  const [error, setError] = useState('')
  const [fields, setFields] = useState<LearningPlanInput | null>(null)
  const [inference, setInference] = useState<{ runId: number; baseline: number; sessionId: number | null } | null>(null)

  useEffect(() => {
    if (!inference || agent.activeRun?.id !== inference.runId) return
    if (agent.activeRun.status === 'done') {
      const baseline = agent.activeSession?.id === inference.sessionId ? inference.baseline : 0
      const answer = agent.activeSession?.messages.slice(baseline).filter(message => message.role === 'assistant').at(-1)
      try {
        if (!answer) throw new Error('missing_onboarding_answer')
        setFields(parseOnboardingFields(answer.content))
        setPhase('confirm')
      } catch {
        setError('模型没有返回可验证的目标结构，请补充目标、基础、每日分钟和完成日期后重试。')
        setPhase('input')
      }
      setInference(null)
    } else if (['failed', 'cancelled', 'interrupted'].includes(agent.activeRun.status)) {
      setError(agent.activeRun.error?.message ?? '目标推断失败，请重试。')
      setInference(null)
      setPhase('input')
    }
  }, [inference, agent.activeRun, agent.activeSession])

  const infer = async (cleanText: string) => {
    setPhase('infer')
    const baseline = agent.activeSession?.messages.length ?? 0
    const sessionId = agent.activeSession?.id ?? null
    const run = await agent.send(onboardingPrompt(cleanText))
    if (!run) {
      setError('目标推断未能启动，请检查模型档案后重试。')
      setPhase('input')
      return
    }
    setInference({ runId: run.id, baseline, sessionId })
  }

  const submit = async () => {
    if (phase !== 'input' || !input.trim()) return
    const raw = input
    const { cleanText } = redactSecrets(raw)
    setInput('')
    setError('')
    if (!cleanText.replaceAll('[已移除密钥]', '').trim()) {
      setError('请同时描述想学会的内容，不能只提供密钥。')
      return
    }
    if (!providerReady) {
      const resolved = resolveOnboardingProvider(raw)
      if (!resolved || (resolved.profile.kind !== '本地模型' && !resolved.apiKey) || resolved.profile.defaultModel.includes('YOUR-')) {
        setInput(cleanText)
        setError('无法确定服务商或缺少密钥。请补充服务名称、Base URL 和密钥，或改用方舟智核表单。')
        return
      }
      setPhase('provider')
      let profileId = ''
      try {
        const saved = await backend.upsertProviderProfile({ ...resolved.profile, apiKey: resolved.apiKey })
        profileId = saved.id
        await backend.testProvider(profileId, true)
      } catch (cause) {
        if (profileId) await backend.deleteProviderProfile(profileId).catch(() => {})
        setInput(resolved.cleanText)
        setError(`模型检测未通过：${backendErrorMessage(cause)}`)
        setPhase('input')
        return
      }
    }
    await infer(cleanText)
  }

  const start = async (proactive: boolean) => {
    if (!fields || phase === 'starting') return
    setPhase('starting')
    setError('')
    try {
      await onProactiveGenerationChange(proactive)
      const next = await backend.startLearningPlan(fields)
      onStarted(next.id)
    } catch (cause) {
      setError(backendErrorMessage(cause))
      setPhase('confirm')
    }
  }

  return <div className="page onboarding-page">
    <div className="page-heading"><div><h1>从一句话开始学习</h1><p>描述服务、密钥与目标；密钥片段只进入系统密钥库，剔除后的文本才进入目标推断。</p></div><Badge tone="green"><ShieldCheck size={15} />密钥隔离</Badge></div>
    <section className="surface clarify-form">
      <SectionHeader title={phase === 'confirm' ? '确认推断结果' : '首次配置'} description={providerReady ? '已有可用模型档案，只需描述学习目标。' : '示例：DeepSeek，sk-…，我想在 30 天内掌握贝叶斯定理，每天 45 分钟。'} />
      {phase === 'input' && <div className="form-stack">
        <textarea autoFocus rows={6} value={input} maxLength={32000} onChange={event => setInput(event.target.value)} onKeyDown={event => { if (event.key === 'Enter' && !event.shiftKey && !event.nativeEvent.isComposing) { event.preventDefault(); void submit() } }} placeholder={providerReady ? '想学会什么、当前基础、每天可投入多少时间、希望何时完成…' : '服务商与 Base URL、API Key、学习目标、当前基础、每日分钟与完成日期…'} aria-label="首次配置模型与学习目标" />
        <div className="generator-actions"><Button onClick={() => void submit()} disabled={!input.trim()}><Sparkles size={17} />{providerReady ? '推断学习方案' : '保存密钥并推断方案'}<ArrowRight size={16} /></Button></div>
      </div>}
      {(phase === 'provider' || phase === 'infer' || phase === 'starting') && <div className="page-loading" role="status"><LoaderCircle size={23} className="spin" />{phase === 'provider' ? '正在保存密钥并真实检测模型…' : phase === 'infer' ? '正在由模型推断目标结构…' : '正在保存选择并创建真实学习方案…'}</div>}
      {phase === 'confirm' && fields && <div className="form-stack">
        <div className="clarify-summary"><Sparkles size={19} /><div><strong>{fields.goal}</strong><p>{fields.level} · 每日 {fields.dailyMinutes} 分钟 · {fields.deadline} 前完成</p></div></div>
        <p className="form-help">选择后自动生成并采用方案。提前生成会在后台准备后续讲义与练习，消耗自己的模型额度；也可稍后在设置中修改。</p>
        <div className="generator-actions"><Button variant="secondary" onClick={() => void start(false)}>暂不提前生成，继续<ArrowRight size={16} /></Button><Button onClick={() => void start(true)}>开启提前生成，继续<ArrowRight size={16} /></Button></div>
      </div>}
      {error && <div className="form-error" role="alert"><CircleAlert size={16} /><span>{error}</span><Button variant="ghost" size="sm" onClick={() => onNavigate('providers')}>改用方舟智核表单</Button></div>}
    </section>
  </div>
}
