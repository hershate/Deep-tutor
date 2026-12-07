// S7（计划 §9.3/§9.1）：资产登记表——资产与代码之间只认 ID，每一项都可缺省。
// 对接资产时只有两步：把文件放进 desktop/src/assets/，在对应槽位写上路径；
// 业务代码不改。缺资产时使用各领域手绘 SVG 伙伴形象，音频缺省静音（§9.1 原则 2/3）。
//
// 稳定 ID 来源（§9.2）：领域 = game/config ATTRIBUTE_LINES；装备 = eq-*；
// 门类 = CAREER_CATALOG id；技能 = SKILL_CATALOG id；层型 = normal/reward/
// punish/absolute；卡池 = standard/banner；奖励来源 = 账本 source_type；
// 运行状态 = active/completed/failed/abandoned。已有 ID 一律不改名。

export const assetManifest = {
  /** 宠物形象：按「领域:形态」登记（如 `chinese:pre`），Phase 7 接 Rive */
  pets: {} as Record<string, string>,
  /** 装备图标：按 eq-* 登记 */
  equipment: {} as Record<string, string>,
  /** 门类形象：按门类 id 登记 */
  careers: {} as Record<string, string>,
  /** 背景与层型：按页面/层型登记 */
  backgrounds: {} as Record<string, string>,
  /** 提示音：按 AudioCue 值登记（见 presentation.ts 的 AudioCue） */
  audio: {} as Record<string, string>,
  /** 背景音乐：按 MusicScene 值登记 */
  music: {} as Record<string, string>,
}

export type AssetManifest = typeof assetManifest
