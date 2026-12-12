import { invoke } from '@tauri-apps/api/core'
import type { PracticeDetail } from './practice'

export type BankSource = { id: number; name: string; url: string | null; license: string; licenseUrl: string | null; allowedUse: 'personal' | 'noncommercial' | 'commercial'; retrievedAt: string; sha256: string | null; notes: string }
export type BankItem = { id: number; planId: string; subject: string; stage: string; kind: string; prompt: string; difficultyStar: number; difficultyP: number | null; difficultySource: string; sourceType: string; sourceRef: string | null; sourceLicense: string | null; reviewStatus: string; duplicateOf: number | null; dedupScore: number | null; validUntil: string | null; difficultyCi: number | null; difficultyChange?: { reason: string; reasonCode: string; changedAt: string; sourceRef: string | null } | null; dedupAdvice?: { duplicate: boolean; reason: string; reviewerModel: string } | null }
export type BankPage = { items: BankItem[]; nextCursor: number | null; total: number; pendingDedup: number; expiringSoon: number }

export type MasteryOverview = { planId: string; modelVersion: string; threshold: number; nodes: { nodeKey: string; parentKey: string; title: string; mastery: number | null; rawMastery: number | null; evidenceCount: number; status: 'untested' | 'learning' | 'mastered'; pending: boolean }[]; sections: { nodeKey: string; title: string; masteryPercent: number | null; measuredCount: number; totalCount: number; pendingCount: number }[] }
export type QuestionNetworkNode = { id: string; planId: string; nodeKey: string; level: number; title: string; summary?: string; mastery?: number | null; rawMastery?: number | null; evidenceCount?: number; status: string; archived?: boolean; path?: string[]; aliases?: string[] }
export type QuestionNetworkEdge = { from: string; to: string; kind: 'contains' | 'assesses' | 'related' | 'prerequisite' | 'focus'; weight: number; weightBasis?: string; role?: string; provisional?: boolean; relationSource?: string; confidence?: number | null; verified?: boolean }
export type QuestionNetwork = { center: { id: string; questionId?: number; bankItemId?: number; prompt: string; kind: string; difficultyStar?: number; difficultySource?: string; sourceRef?: string | null; sourceLicense?: string | null; reviewStatus?: string; snapshot: boolean }; nodes: QuestionNetworkNode[]; edges: QuestionNetworkEdge[]; totalRelations: number; nextCursor: number | null; truncated: boolean }
export const practiceBankBackend = {
  list: (filters: { subject?: string; stage?: string; difficulty?: number; targetPlanId?: string; nodeKey?: string; cursor?: number; limit?: number }) => invoke<BankPage>('list_bank_items', filters),
  registerSource: (input: { name: string; url?: string; license: string; licenseUrl?: string; allowedUse: string; notes?: string }) => invoke<{ id: number }>('register_bank_source', { input }),
  sources: () => invoke<{ sources: BankSource[]; dedupRetentionDays: number }>('list_bank_sources'),
  importFile: (path: string, sourceId: number) => invoke<{ count: number; outcomes: unknown[] }>('import_bank_file', { path, sourceId }),
  promoteSet: (setId: number) => invoke<{ count: number; outcomes: unknown[] }>('promote_questions_to_bank', { setId }),
  createSet: (planId: string, itemIds: number[], feedbackMode?: string) => invoke<PracticeDetail>('create_bank_practice_set', { planId, itemIds, feedbackMode }),
  resolveDedup: (keep: boolean) => invoke<{ count: number; keep: boolean }>('resolve_bank_dedup', { keep }),
  resolveDedupItem: (itemId: number, keep: boolean) => invoke<{ count: number; keep: boolean; itemId: number }>('resolve_bank_dedup_item', { itemId, keep }),
  cleanupDedup: () => invoke<{ deleted: number; freedBytes: number; remaining: boolean }>('cleanup_bank_dedup'),
  setDifficulty: (itemId: number, star: number, p: number | null, reason: string) => invoke<unknown>('set_bank_item_difficulty', { itemId, star, p, reason }),
  setRetention: (days: number) => invoke<{ days: number }>('set_bank_dedup_retention', { days }),
  review: (itemId: number, reviewerProvider: string) => invoke<unknown>('review_bank_item', { itemId, reviewerProvider }),
  reviewDedupItem: (itemId: number, reviewerProvider: string) => invoke<{ duplicate: boolean; reason: string; reviewerModel: string; status: string }>('review_bank_dedup_item', { itemId, reviewerProvider }),
  judgeDifficulty: (itemId: number) => invoke<unknown>('judge_bank_item_difficulty', { itemId }),
  remapDifficulty: (sourceId: number, mapping: Record<string, { star: number; p?: number }>, reason: string) => invoke<{ changed: number }>('remap_bank_difficulty', { sourceId, mapping, reason }),
  retireSource: (sourceId: number) => invoke<{ rejected: number }>('retire_bank_source', { sourceId }),
  setRelationVerification: (itemId: number, targetPlanId: string, nodeKey: string, verified: boolean) => invoke<{ changed: number }>('set_bank_relation_verification', { itemId, targetPlanId, nodeKey, verified }),
  mastery: (planId: string) => invoke<MasteryOverview>('get_learning_mastery', { planId }),
  questionNetwork: (target: { questionId?: number; bankItemId?: number; focusPlanId?: string; focusNodeKey?: string; cursor?: number; limit?: number }) => invoke<QuestionNetwork>('get_question_knowledge_network', target),
}
