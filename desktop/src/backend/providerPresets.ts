import type { ProviderKind, ProviderProtocol } from './client'

export type ProviderPreset = { name: string; preset: string; kind: ProviderKind; protocol: ProviderProtocol; baseUrl: string; models: string[]; defaultModel: string; docs?: string }

export const providerPresets: ProviderPreset[] = [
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
