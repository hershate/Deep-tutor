import { invoke } from '@tauri-apps/api/core'
import type { BackendError } from './client'

export type PracticeSet = {
  id: number
  mode: 'targeted' | 'exam' | 'random'
  status: 'generating' | 'cancelling' | 'ready' | 'completed' | 'failed' | 'cancelled' | 'interrupted'
  planId: string
  stageId: string | null
  nodeId: string | null
  providerId: string
  difficulty: string
  feedbackMode: 'immediate' | 'deferred' | 'hints'
  kinds: string[]
  variantOf: number | null
  examTimeLimitMinutes: number | null
  examStartedAt: string | null
  examDeadline: string | null
  passScorePercent: number | null
  totalQuestions: number
  answeredQuestions: number
  /** hints 模式由后端遮蔽（03#2）：不公布总分与正确率 */
  score: number | null
  maxScore: number | null
  attempt: number
  requestId: string | null
  error: BackendError | null
  createdAt: string
  updatedAt: string
  completedAt: string | null
}
export type QuestionKind = 'choice' | 'fill' | 'short' | 'essay'
export type RubricCriterion = { id: string; description: string; points: number }
export function rubricName(rubric: RubricCriterion[]) {
  if (rubric.some(criterion => criterion.id === 'composition_content')) return '作文分析量规'
  if (rubric.some(criterion => criterion.id === 'process_analysis')) return '理科过程量规'
  return '评分要点'
}
export type PracticeQuestion = {
  id: number
  position: number
  kind: QuestionKind
  prompt: string
  options: string[]
  hint: string
  difficulty: number
  nodeIds: string[]
  citations: { materialId: number; quote: string }[]
  rubric: RubricCriterion[]
  variantOf: number | null
  bookmarked: boolean
}
export type PracticeAnswer = {
  id: number
  questionId: number
  score: number | null
  maxScore: number | null
  correct: boolean | null
  status: 'done' | 'grading' | 'cancelling' | 'failed' | 'cancelled' | 'interrupted'
  error: BackendError | null
  requestId: string | null
  response: number | string | null
  /** P-005：反馈载荷可能为 null（后端解析失败时降级为 null）——读取其属性
   * 必须做空值防护，否则渲染期抛 TypeError 整页落进错误页 */
  feedback: {
    answer?: number | string
    explanation?: string
    hint?: string
    status?: string
    unanswered?: boolean
    overallFeedback?: string
    criteria?: { id: string; description: string; score: number; maxScore: number; evidence: string; feedback: string }[]
    citations?: { materialId: number; quote: string }[]
  } | null
}
export type PracticeGenerationMetrics = {
  setId: number
  startedAt: string
  firstQuestionAt: string | null
  readyAt: string | null
  firstPassQuestions: number
  retryCount: number
  modelCalls: number
}
export type PracticeDetail = {
  set: PracticeSet
  metrics: PracticeGenerationMetrics | null
  questions: PracticeQuestion[]
  answers: PracticeAnswer[]
  answeredQuestionIds: number[]
  examExpired: boolean
  examRemainingSeconds: number | null
}
export type QuestionSubject =
  | 'chinese' | 'math' | 'english' | 'physics' | 'chemistry'
  | 'biology' | 'politics' | 'history' | 'geography'
export type PracticeInput = {
  // v7：随机/秘境模式无方案锚定，planId 可省略
  planId?: string
  stageId: string | null
  nodeId?: string | null
  count: number
  difficulty: 'adaptive' | 'basic' | 'advanced' | 'comprehensive'
  feedbackMode: 'immediate' | 'deferred' | 'hints'
  kinds: QuestionKind[]
  variantOf?: number
  mode?: 'targeted' | 'exam' | 'random'
  timeLimitMinutes?: number
  passScorePercent?: number
  // 随机模式：9 大学习领域与学段标签
  subjectLine?: QuestionSubject
  subjectStage?: 'junior' | 'senior'
}
export type PracticeMistake = {
  questionId: number
  setId: number
  planId: string
  stageId: string | null
  kind: QuestionKind
  prompt: string
  nodeIds: string[]
  reason: string
  wrongCount: number
  lastWrongAt: string
  mastered: boolean
  masteredQuestionId: number | null
  /** 98#7：choice 选项；fill/short/essay 为空数组 */
  options: string[]
  /** 98#7：参考答案（choice 为下标、fill/short/essay 为文本） */
  answer: unknown
  /** 98#7：资料引用（materialId + quote） */
  citations: unknown
  errorType: 'careless' | 'not_mastered' | 'concept_confusion' | 'calculation' | 'misread' | 'unknown'
  attributionPlanId: number | null
  attributionNodeKey: string | null
  attributionConfidence: number | null
  errorEvidence: { candidates?: { planId: string; nodeKey: string; score: number; mastery: number; evidenceCount: number }[]; note?: string }
}

export type PracticeTarget = { planId: string; stageId: string; nodeId: string; nonce: number; setId?: number | null; questionId?: number | null; questionKind?: QuestionKind | null; autoStart?: boolean }

export const practiceBackend = {
  generate: (input: PracticeInput) => invoke<PracticeDetail>('generate_practice', { input }),
  detail: (id: number) => invoke<PracticeDetail>('get_practice_set', { id }),
  // P-009：考试计时从首次打开试卷起算——读取详情不再起算，只有试卷真正
  // 呈现时才调用本命令
  startExamTimer: (id: number) => invoke<PracticeDetail>('start_practice_exam_timer', { id }),
  history: () => invoke<PracticeSet[]>('list_practice_history'),
  cancel: (id: number) => invoke<PracticeDetail>('cancel_practice_generation', { id }),
  resume: (id: number) => invoke<PracticeDetail>('resume_practice_generation', { id }),
  submit: (setId: number, questionId: number, answer: number | string) => invoke<{ answer: PracticeAnswer; set: PracticeSet }>('submit_practice_answer', { setId, questionId, answer }),
  mistakes: () => invoke<PracticeMistake[]>('list_practice_mistakes'),
  // 37#5：错题 JSON 经原生保存对话框落盘（替代 WebView Blob 下载）；
  // 61 号：旧 export_practice_mistakes 内存版命令已删，仅保留 _file 版
  //（页面组件内的同名本地函数走 exportMistakesFile，与本封装无关）
  exportMistakesFile: (destination: string) => invoke<{ bytes: number; sha256: string }>('export_practice_mistakes_file', { destination }),
  bookmark: (questionId: number, bookmarked: boolean) => invoke<void>('set_practice_bookmark', { questionId, bookmarked }),
  masterMistake: (questionId: number, mastered: boolean) => invoke<void>('set_practice_mistake_mastered', { questionId, mastered }),
  cancelAnswer: (answerId: number) => invoke<PracticeDetail>('cancel_practice_answer', { answerId }),
  resumeAnswer: (answerId: number) => invoke<PracticeDetail>('resume_practice_answer', { answerId }),
  // 123#7：主观评分永久失败的终局出口——显式放弃该题按 0 分收尾
  abandonAnswer: (answerId: number) => invoke<PracticeDetail>('abandon_practice_answer', { answerId }),
  submitExam: (id: number) => invoke<PracticeDetail>('submit_exam', { id }),
  // B-s10（S2）：主观题草稿三命令——写侧 800ms 防抖在前端
  getAnswerDraft: (questionId: number) => invoke<string>('get_practice_answer_draft', { questionId }),
  setAnswerDraft: (questionId: number, text: string) =>
    invoke<void>('set_practice_answer_draft', { questionId, text }),
  clearAnswerDraft: (questionId: number) => invoke<void>('clear_practice_answer_draft', { questionId }),
}
