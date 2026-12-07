# 游戏世界 surface brief

- Scope and mode: Tauri 桌面学习应用内的游戏世界，Operate。服务自学者完成学习、获得反馈、养成伙伴并回到复习的连续闭环。
- Audience and job: 用户需要快速知道伙伴状态、成长进度与下一步行动，而不是在游戏菜单中寻找入口。
- Product truth: 宠物、货币、技能、装备、秘境、祈愿和账本均读取真实后端；成就由当前存档推导，不虚构独立成就表或解锁时间。
- Constraints: 保留现有海洋品牌、全部学习功能和未提交工作；不影响判分；无充值、无社交比较；Phase 7 不伪造宠物 AI 或音视频能力。

## Direction contract

THESIS: 以“伙伴与学习证据共同成长”为中心，拒绝用同尺寸指标卡拼出游戏大厅。游戏行动必须能回到讲义、练习、复习或错题。

OWN-WORLD: 沿用深海蓝、冷纸色与泡沫色；手绘线条灵宠、细密边框和清晰表格构成组件语言。稀有度使用有限暖金，动效只表达状态。

STORY: 用户看见伙伴现状，完成学习获得货币，升级并搭配技能装备，进入秘境检验掌握，再把错题带回学习。

FIRST VIEWPORT: 页首是伙伴名称、等级、真实货币与唯一下一步行动；左侧九领域图鉴，右侧当前伙伴大形象与状态；下方依次展开技能、转职、收藏或历史，首屏不出现祈愿入口。

FORM: seed: none (pinned) — “完整详细的网页前端和游戏化，保留现有前端并自行补全”。采用 Operate 工作台，而非游戏落地页。

CHARACTER-SOURCE: `note/人物卡全集.md` 是人物卡唯一正文，构建期同步副本覆盖 21 张完整档案与九章规则。保留三档技能、同源支链、缺环、跨宠承接、寄宿环、生活辅助、双向联动和全部终结技；不虚构掌握度、解锁时间或新形象，大学融合设定继续冻结。

FINISH: unreviewed and undocumented is unfinished; this build ends with the finish review, the verdict, DESIGN.md, and every shipping raster carrying its provenance.

## Finish review

- Source verdict: 通过本轮源码审查。人物卡以唯一正文同步，21 张卡与九章均完整；不再用手工摘要替代技能三档、生活辅助、弱点、寄宿谱系、联动与终结技。
- Detector: `npx impeccable detect --json` 对 Collection、Nursery、Dungeon、GachaShop、ProviderHub、GameUI 返回 `[]`。长表格限定在自身滚动容器，窄窗使用单栏，辅助文字保持至少 12px。
- State review: 成就使用 SQLite 全量证据；分页与刷新去重；技能和题组写操作绑定发起时的领域；轮询不随详情更新重置；Strict Mode 的订阅与请求均清理。
- Verification: 75 项前端回归、10 项构建脚本回归、425 项 Rust 测试通过；完整历史成就覆盖超过展示分页的旧记录；dev server 冒烟通过。
- Delivery: `make build` 通过，仓库 `dist/知舟_1.2.1_x64-setup.exe` 为 7,437,368 字节，SHA-256 为 `9d111fadeb71e0678de0c2059e827ff86c71cbbea9fd3be8811a55c8660b13a6`；实际原生 `--verify-native` 通过，验证目录已清理。
- Assets: 伙伴与装饰均为代码内 SVG，没有新增位图或外部图片资产。人物卡的“谱系示意”不冒称独立实装形象。
- Boundary: 人物卡 v2 的境界、掌握度、联动和终结技仍是设定展示，现行九领域与 13 门类实现不变；未进行前台 UI 自动化、截图、真实供应商账号请求或交互安装验收。安装包与原生验证结果另记于 `note/release/1.2.1.md`。
