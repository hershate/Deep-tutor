# AGENTS.md — Deep-tutor 仓库工作指引

> 唯一交付物：Tauri 2 + `REF/frontend/app` 的 Windows NSIS 安装包。

## 开工前必读

1. [`README.md`](./README.md) — 产品、架构、目录、构建与验证入口。
2. [`note/产品与技术决策.md`](./note/产品与技术决策.md) — 当前有效决策。
3. [`note/14-Tauri原生后端覆盖清单.md`](./note/14-Tauri原生后端覆盖清单.md) — 功能与验收矩阵。
4. [`plan/README.md`](./plan/README.md) — 验证契约。
5. [`docs/architecture/index.md`](./docs/architecture/index.md) — 架构、运行原理与工作流。
6. [`NOTICE`](./NOTICE) — 来源、许可与修改披露。

## 当前边界

- 唯一 UI 是 `desktop/` 的 Tauri 2 应用。不得恢复浏览器 SPA、Electron、
  `frontend-next`、旧前端插件宿主、剪藏扩展或独立 HTTP 服务。
- 后端位于 `desktop/src-tauri/src/backend/`，前端客户端位于 `desktop/src/backend/`。
  commands 提供请求/响应，events 提供实时输出。
- SQLite、事件 outbox 和异步任务必须真实持久化；终态先落盘再发送，续接不重复执行或计费。
- API Key 只能进入系统密钥库，不得进入 WebView 长期存储、日志、导出或同步载荷。
- 模型只处理文字。媒体预览不代表已完成 OCR、字幕或内容识别；不可用能力返回类型化错误。
- `stage.md` 已删除。项目现状只通过 **git commit description** 记录，不新建进度日志。

## 架构与不变式

- 单进程：React WebView 只调用 Tauri commands/events；SQLite、文件、HTTP、系统密钥库和导出由 Rust 执行。
- 数据层：根库保存账户与分享索引，每用户工作区库保存业务表、事件和文件引用；大文件放应用数据目录。
- 数据库：SQLite WAL、`foreign_keys=ON`、`busy_timeout=10000`、`synchronous=NORMAL`；代码侧
  `SCHEMA_VERSION=20`。打开时以「完整 schema 指纹 + 记录版本」双条件判断迁移；指纹不同或版本低于代码版本
  都执行 16 个模块的幂等迁移；`max(PRAGMA user_version, meta.schema_version) > SCHEMA_VERSION` 返回
  `unsupported_schema`，拒绝降级修改。
- 事件：事务内写 `events` outbox，单调递增 id；唯一通道 `backend://event`。前端以「事件触发版本回执校准 +
  变化集合重读」续接，bootstrap、换代与冲突使用全量快照，游标取快照 `lastEventId`；终态先提交再发送。
  应用重置删除旧事件后写入新的 `application.reset`，`sqlite_sequence` 不回退。插件投递与业务事件同事务写入；
  白名单 23 个命名空间，`state`/`draft`/`application`/`taxonomy` 为内部命名空间，不向插件开放，通配订阅同样不命中。
- 长任务：持久化状态、`request_id`、`attempt` 与取消意图；恢复只翻转仍活跃的记录；已完成模型请求按
  标识复用，不重复请求上游；取消优先于迟到完成，已产生输出、Token 与成本保留。材料解析单工作线程；
  本地解析不产生模型费用，重启后可自动重跑。
- 身份：JWT HS256、7 天；PAT 使用系统随机数，数据库只存 SHA-256，明文只在创建时返回一次。同一时刻
  仅一个活动会话；登录签发即撤销旧会话；登出撤销该用户全部会话；仅 `auth_sessions` 全表为空时允许
  首次自动签发。Tauri async 命令运行在 Tokio worker，不继承 thread-local；命令须经
  `session_principal[_existing]` 派生身份，再用 `with_principal` 传入阻塞线程。无身份打开生产数据层
  返回 `store_unavailable`，不回退默认用户。
- 网络：远程供应商必须 HTTPS，DNS 结果必须为公网地址；连接固定到已校验地址，禁用代理与自动重定向；
  网页抓取每次重定向重新校验，最多 3 次；响应的类型、大小与编码在 Rust 校验。外部能力不可用时返回
  类型化错误，不生成模拟成功结果。
- 文件：材料、归档、备份、分享和 Agent 产物检查路径、类型签名、大小、数量、压缩比与哈希；写入使用
  临时文件与原子替换。导出目的地拒绝应用数据目录及其旧默认目录。
- 方案：资料 0–8 份可选；有资料时逐字引用校验，无资料时引用必须为空；八步流水线、确定性排期、五维
  校验、局部重跑与版本保留在 `learning/`。
- Agent：通用会话 `planId` 为 `null`，开放网络、记忆与历史工具；绑定已采用方案后才开放 workspace 与
  artifact 工具。工具结果落盘与事件载荷上限 64 KiB，发送模型上限 16 KiB；单轮 25 步，单步最多 8 个
  工具调用；`memory.save`、`memory.delete`、`artifact.promote` 需要审批。
- 错误：调用方按 `BackendError.code` 分支，不匹配错误文案。声明文档最多 8 行，包文档最多 8 行，其他
  注释最多 5 行；新 Rust 注释只解释非显然约束，默认省略。
- 系统提示词与工具 schema 前缀保持字节稳定；动态状态放在回合尾部，不进入可缓存前缀。
- 同步终态提交先于活动登记释放与终态事件发送；路由取消优先于迟到完成。
- 安全判定使用结构：类型化输入、URL 解析、schema、路径与哈希；展示层白名单不是操作系统沙箱。

## 敏感路径

以下改动需要代码审查与安全审查。敏感性由路径显式声明，不按文件名推断。

- `desktop/src-tauri/src/backend/security/**`
- `desktop/src-tauri/src/backend/providers/**`
- `desktop/src-tauri/src/backend/web/**`
- `desktop/src-tauri/src/backend/materials/**`
- `desktop/src-tauri/src/backend/agent/**`
- `desktop/src-tauri/src/backend/backup/**`
- `desktop/src-tauri/src/backend/sharing/**`
- `desktop/src-tauri/src/backend/sync/**`
- `desktop/src-tauri/src/backend/plugins/**`
- `desktop/src-tauri/src/backend/export/**`
- `desktop/src-tauri/src/backend/game/**`
- `desktop/src-tauri/src/backend/store.rs`
- `desktop/src-tauri/src/backend/*/commands.rs`
- `desktop/src-tauri/src/backend/commands.rs`
- `desktop/src-tauri/src/startup.rs`
- `desktop/src-tauri/src/main.rs`

审查口径：路径遏制、归档与解压限制、URL 解析与重定向校验、密钥库处理、用户/工作区隔离、审批边界、
事件顺序、外键与 ID 映射，以及密钥不得进入日志、导出或测试夹具。展示层白名单不等于操作系统沙箱；
只读行为不证明机密性或权限边界；没有执行层实现的声明不得写成安全属性。

## 工作方式

- 分支：`main`。改造分支 `refactor/reasonix` 已停止使用。细粒度中文 commit，禁止 co-author，
  不主动 push；推送与发布由用户决定。
- 小步实现并逐片验证。commit 说明实际行为、验证结果和未完成边界，不把部分实现写成全部完成。
- 修改前评估调用方、共享状态、重放/重载/重启路径、错误路径与协议镜像；修复所属层，不并存第二套实现。
- 项目已覆盖的区域先写测试；测试必须在没有改动时失败。
- 只保留当前有效文档；历史通过 git 追溯。改变本文记录的规则时同步更新本文件。
- 默认不新增依赖或安装环境，先检查项目与 D 盘现有工具和缓存。
- 工作区外删除只使用 `C:\Users\Z\.minimax\bin\mavis-trash.cmd -- <绝对路径>`，小批量执行。
- 不读取图片等多模态内容；不读取或传输 `.env`、密钥、私钥等敏感文件。
- 禁止前台 UI 自动化、打开原生窗口或对话框、模拟键鼠及读取屏幕。使用 MockRuntime、真实 SQLite、
  无界面 IPC、临时文件和本机回环服务。
- 前端功能须实际调用后端命令，实时功能须验证事件持久化、续接与终态顺序。

## 构建与验证

- 前端：`cd desktop && npm run build`。
- Rust 按 `rust-toolchain.toml` 钉住 1.99.1（本机解析为 `1.99.1-x86_64-pc-windows-gnu`；CI 的
  `windows-latest` 默认解析 msvc，本地与 CI 是不同 host ABI 的双轨，GNU/MSVC 专属问题不能互相替代）。
  不要随意升级工具链；本地 stable 与 pinned rustfmt 规则可能分叉。
- 跑 cargo 一律带：`export PATH="/d/DevCache/cargo/bin:/d/msys64/ucrt64/bin:$PATH"`
  （gnu 工具链链接需要 gcc/dlltool）与 `CARGO_HOME=D:/DevCache/cargo`、`RUSTUP_HOME=D:/DevCache/rustup`
  （Git Bash 里用正斜杠）。中文仓库路径触发 windres 时同步到 `D:\DevCache\deeptutor-build` ASCII 镜像；
  GNU rustfmt 不可用时仅用同钉住版本的 MSVC rustfmt 格式化，不混用 ABI 验证；可用
  `CARGO="bash D:/DevCache/deeptutor-build/scripts/cargo-dual.sh"` 让 make 命令自动按子命令选择 host。
- 后端：`cd desktop/src-tauri && cargo test --release --locked -- --test-threads=1`。
- 门禁：`make check`（lint + 480 个后端测试 + 前端/构建脚本回归 + dev server 冒烟）；安装包：
  `make build`。`make lint` 覆盖 fmt、版本、文档指标、前端构建与双口径审计；`make test` 覆盖 Node
  回归与 Rust 全量。不要并行启动多个重型测试套件。
- 依赖审计：runtime 口径为裸 `npm audit --omit=dev`，严格零漏洞。dev 口径由
  `scripts/audit-exceptions.mjs` 判定，只放行白名单中的确切通告 ID；当前例外为 picomatch 的
  GHSA-fc5q-39xc-vjpf / CVE-2026-112366（ReDoS，受影响区间 ≤4.0.7，上游无修复版；vite ≥6.3
  全部依赖 picomatch，回退 vite 不是解）。退出条件：picomatch 发布含上游修复的 ≥4.0.8 且 vite
  依赖链取用后，删除白名单条目并恢复裸 `npm audit`。
- `desktop/package.json` 的 katex override 退出条件：rehype-katex 发布声明支持 katex ^0.19 的版本后移除。
- `tauri-plugin-dialog` 2.8.4 传递编译 `tauri-plugin-fs` 2.7.1（未注册、零权限，仅体积名义条目）。
- 生产 CSP 的 `style-src` 为 `'self'`。KaTeX 走 CSSOM：`katex.renderToString` 产出 HTML 字符串，
  hast-util-to-jsx-runtime 转 React style prop，react-dom 的 `setValueForStyles` 走
  `style.setProperty`/`style[name]`，不经 `setAttribute('style', …)` 内联属性路径。`devCsp` 保留
  `'unsafe-inline'` 供 Vite HMR 样式注入。若引入运行时注入样式的通道，须改走 CSSOM 或重新评估该收紧。
  公式渲染失败有中文提示（`desktop/src/markdown/rehypeKatexError.ts`），不静默失效。
- 临时测试环境使用仓库 `TEMP/` 子目录，不使用 C 盘 TEMP；完成后清理本次残留。工作区外删除仍遵守
  上述回收站规则。
- 真实供应商、媒体编码播放和交互安装需要单独验收；协议夹具与构建成功不能替代这些验收。

## 提交前检查

- 相关构建、单测和真实调用必须通过，不能只验证 import/compile。
- 密钥、导出、日志和测试夹具不得包含真实凭据。
- 检查 `git status`，删除测试产生的非必要文件；可复用缓存保留在 D 盘。
- commit description 写清完成内容、验证证据及仍未完成的部分。
