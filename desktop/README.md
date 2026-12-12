# 知舟 · Tauri 2 桌面应用

本目录是唯一用户界面和应用后端。界面来自 `REF/frontend/app`，由 React 18、TypeScript、Vite 与 Tauri 2（Rust）组成，不包含 Electron、独立网页服务或旧桌面宿主。

一级导航依次为方舟老师、今日、学习、成长，知海论坛独立其后。方舟老师统一承载问学对话、共学笔记、资料与 Wiki、方舟智核和方舟工坊；学习计划显示为共育航线，养成所显示为方舟培育舱，学习社区显示为同舟会。内部 PageId 与协议标识保持兼容。

语文青雀与数学银狐先显示随包静态封面，培育舱选中的伙伴在下方左侧启用 Three.js／WebGL 三维预览，不显示 LOD 工具栏。加载中与失败时保留封面，首帧绘制后才撤下封面。模型资源页支持两科宠物 LOD、42 个技能的独立加载与变换。`modelLoader` 在解析前把字符串型 `extras.pivot` 转存为 `pivot_name`，避免被加载器当作坐标数组；原始 GLB 不变。资源为静态模型，不伪造骨骼、动画或碰撞体，卡片不批量创建 WebGL 上下文。

## 目录

| 路径 | 作用 |
|---|---|
| `src/`、`public/` | 应用页面、组件、样式与静态资产；`src/assets/qingque/`、`src/assets/yinhu/` 分别保存青雀、银狐 GLB 与接入清单 |
| `src/backend/` | Tauri commands/events 客户端与状态恢复 |
| `index.html`、`vite.config.ts`、`tsconfig.json` | Vite/TypeScript 入口与配置 |
| `package.json`、`package-lock.json` | 界面依赖与 Tauri CLI |
| `src-tauri/src/backend/` | Rust 原生业务、SQLite、事件、文件与网络能力 |
| `src-tauri/tauri.conf.json` | 应用与 NSIS 打包配置 |
| `src-tauri/capabilities/` | WebView 权限声明（opener/dialog 等 scope 强制层） |
| `src-tauri/assets/` | 8 个 Skill 资产目录（各 `SKILL.md` 经 `include_str!` 嵌入二进制；各 README.md 及 ppt-slide-builder 的 templates/references 仅仓库存档，见 NOTICE） |
| `scripts/` | 构建辅助（`tauri.mjs` 复制安装包、双向 SHA-256 校验并清理旧版本安装包；`artifacts.mjs` 为发布与清理逻辑，`sync-character-lore.mjs` 同步人物卡唯一正文，`build-test.mjs`/`frontend-test.mjs` 为 Node 回归测试） |

`dist/`、`node_modules/`、`src-tauri/target/`、`src-tauri/gen/` 是可重建产物，不入库；`src-tauri/licenses/` 为构建时收集的第三方许可（根 .gitignore 覆盖），同样不入库。

## 原生契约

- commands 返回真实结果或类型化错误，events 提供实时输出。
- SQLite 保存业务状态、执行记录与事件 outbox；终态先落盘再发送。
- 事件具有单调递增 id，经单通道 `backend://event` 推送；前端先读版本回执再重读变化集合，bootstrap、换代与冲突使用全量快照，游标取快照 `lastEventId`，不重复执行或计费。
- 大文件、原件与 Agent 产物位于应用数据目录；导出与备份文件写入用户选择的数据目录外位置，均不写入仓库。
- API Key 只进入系统密钥库，不进入 WebView 长期存储、日志、导出或同步载荷。
- 文本模型不识别媒体内容；音视频和图片只提供真实原件预览。
- 方案资料为 0–8 份可选项；无资料方案与通用 Agent 问答均可用，引用策略不伪造来源。
- 首个启用模型档案自动成为默认项；新增与普通 JSON 追加导入不覆盖已有默认项，WebDAV/S3 恢复采用远端配置中的有效默认项。

详细工程与安全规则见 [`DEEPTUTOR.md`](../DEEPTUTOR.md)，功能验收矩阵见 [`note/14-Tauri原生后端覆盖清单.md`](../note/14-Tauri原生后端覆盖清单.md)。

## 构建与测试

```bash
cd desktop
npm ci
# 修改 note/人物卡全集.md 后同步前端副本；build 会拒绝过期副本
npm run sync:lore
npm run build
# 与 Makefile/CI 同口径：-- -- 透传 --locked 给 cargo，锁文件不一致时失败，禁止自动更新锁文件
npm run tauri build -- -- --locked

cd src-tauri
cargo test --release --locked -- --test-threads=1
```

安装包统一输出到仓库根目录的 `dist/`，例如 `dist/知舟_<版本号>_x64-setup.exe`；复制后校验 SHA-256。第三方许可收集挂在 `beforeBuildCommand`（`npm run build:bundle`），任何构建路径打出的安装包都随包分发许可全文。安装后从开始菜单的 `知舟` 目录运行，安装器使用简体中文，不需要脚本、虚拟环境或服务。安装器在目标机缺少 WebView2 运行时时会在线下载引导程序（绝大多数 Windows 10/11 已预装；全新离线机器需先联网或预装 Evergreen WebView2）。默认数据目录自动创建，可在设置中修改；保存后重试或下次启动使用新目录，不自动迁移旧数据。初始化失败在主窗口内提供重试与目录管理入口。

开发调试可运行 `npm run tauri dev`；Vite 仅绑定 `127.0.0.1:1420` 供开发壳使用，不是产品网页入口。

真实供应商、媒体编码播放和交互安装需要单独验收，不能以本机协议夹具或编译结果代替。

界面设计规范（间距、色彩与组件尺寸基线）见 [`DESIGN.md`](./DESIGN.md)。
