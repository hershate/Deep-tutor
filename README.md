# 知舟 Deep Tutor

**版本 1.1.16 · 唯一交付形态：Tauri 2 桌面安装包**

知舟 Deep Tutor 是面向自学学习者的个人学习工作台。界面来自用户提供的
`REF/frontend/app`，由 React 18、TypeScript、Vite 与 Tauri 2（Rust）组成。前后端在应用进程内通过
commands/events 连接，不启动网页、HTTP 服务或 Electron。

## 产品与边界

产品围绕考试、技能或兴趣目标，连接目标、诊断、计划、资料、理解、练习、复习、项目与报告。核心能力：

- 学习方案：0–8 份可选资料、目标澄清、八步生成、确定性排期、局部重跑、五维校验、讲义与知识地图。
  无资料时依据目标与当前基础生成通用框架，不伪造原文引用。
- 练习与复习：选择/填空/简答/论述、原生判分、错题变式、模拟考试、间隔复习与保持率。
- Agent 与模型：通用问答无需绑定方案；绑定已采用方案后开放工作区与产物工具。支持工具循环、记忆、
  网络检索、任务路由、故障转移、Token 计量与预算。
- 笔记与资料：自由笔记、文件选择器与窗口拖放导入、ZIP 导入导出、KB/Wiki 引用问答、知识关联、网页
  抓取、媒体原件预览。
- 项目与报告：里程碑、阶段成果、模型量规、迭代笔记、专注记录、学习趋势与建议。
- 社区与插件：本机讨论、互评、小组、预约和声明式事件插件；不虚构在线成员，不执行任意脚本。
- 数据与安全：全量备份、只读分享、原生多格式导出、WebDAV/S3 同步、JWT/PAT、角色、配额和独立工作区。

约束：

- 模型只处理文字。扫描件 OCR、音视频内容识别与字幕不属于当前实现；媒体仅提供原件预览。
- API Key 只能经一次性表单进入系统密钥库；档案只暴露 `hasKey`，密钥不进入 WebView 长期存储、
  SQLite 明文列、日志、导出、同步载荷或测试夹具。
- 供应商、网页、同步和导出返回真实结果或明确错误；不可用能力不生成模拟成功结果。
- 方案资料为 0–8 份可选项；无资料方案与通用 Agent 问答均可用。首个启用的供应商档案自动成为默认项，
  后续新增与普通 JSON 追加导入不覆盖已有默认项。

## 技术栈与规模

| 项 | 当前值 |
|---|---|
| 版本 | 1.1.16（六处版本号一致：`desktop/package.json`、`desktop/package-lock.json`、`desktop/src-tauri/tauri.conf.json`、`desktop/src-tauri/Cargo.toml`、`Cargo.lock` 工作区包、根 `README.md`） |
| 技术栈 | React 18、TypeScript 5.6、Vite 6、Tauri 2、Rust、rusqlite |
| 原生命令 | 189 个注册命令、189 个前端直接调用，21 个业务域 |
| 前端 | 75 个 TypeScript/TSX 文件、16 个页面、18 个组件、27 个后端客户端文件 |
| 测试 | 373 个 Rust `#[test]`；前端 63 个、构建脚本 8 个 Node 回归测试 |
| 持久化 | SQLite WAL；根库管理账户，每用户独立工作区库；文件区保存材料原件、插件与 Agent 产物 |
| 安装包 | NSIS，输出到根目录 `dist/`，安装目录/开始菜单/包名使用 ASCII `DeepTutor` |

## 架构

```mermaid
graph TD
    UI["WebView<br/>React 16 页面 / 18 组件"] --> IPC["desktop/src/backend<br/>27 个客户端文件"]
    IPC -->|"invoke"| GUARD["security::guard_handler"]
    GUARD --> CMD["189 个 Tauri 命令"]
    CMD --> DOM["21 个业务域"]
    DOM --> DB["Store / SQLite WAL<br/>事件 outbox"]
    DOM --> FS["应用数据目录文件区"]
    DOM --> NET["providers / web / sync"]
    DB -->|"backend://event"| IPC
```

- 表现层：`desktop/src/pages/`、`desktop/src/components/`。
- IPC 客户端：`desktop/src/backend/`，封装命令、事件、运行时形状守卫与状态恢复。
- 业务层：`desktop/src-tauri/src/backend/`，每个域按命令入口、领域实现和测试组织。
- 数据层：`store.rs` 管理通用表、快照与事件；领域模块管理各自表与文件。
- 横切层：`error.rs`、`security/`、`plugins/`、`random.rs`、`reveal.rs`、路径遏制与导出落盘。

### 数据层

- 根库 `deep-tutor.db`：`local_users`、`security_quotas`、`auth_sessions`、`access_tokens`、`share_index`。
- 用户工作区库 `users/{user_id}/deep-tutor.db`：业务表、事件、材料与执行记录。
- 通用表：`kv`、`meta`、`revisions`、`events`；事件表带 `events_kind_request` 表达式索引。
- 打开参数：WAL、`foreign_keys=ON`、`busy_timeout=10000`、`synchronous=NORMAL`。
- `SCHEMA_VERSION=5`；指纹不同或记录版本低于代码版本都执行 15 个模块的幂等迁移；版本高于当前应用
  返回 `unsupported_schema`。

### 事件与续接

- 领域代码在事务内调用 `Store::event`，同一事务写入 `events` 与命中的 `plugin_deliveries`。
- 事务提交后经唯一通道 `backend://event` 发送 `{id,kind,payload,createdAt}`；终态先落盘再发送。
- 前端以「事件触发即全量快照校准」续接，游标取快照 `lastEventId`；事件密集期 120ms 去抖。
- 插件白名单 22 个命名空间；`state`/`draft`/`application` 为内部命名空间，不向插件开放。

### 安全边界

- 身份：本地用户与角色；JWT HS256、7 天；PAT 只存 SHA-256 摘要；同一时刻仅一个活动会话。
- 异步身份：Tauri async 命令在 Tokio worker 运行，须经 `session_principal[_existing]` 派生身份并用
  `with_principal` 传入阻塞线程；无身份打开生产数据层返回 `store_unavailable`。
- 网络：HTTPS 与公网地址校验、DNS 钉扎、禁代理、禁自动重定向；网页抓取最多 3 次重定向，响应限
  1 MiB，工具文字限 256 KiB。
- 文件：材料导入检查扩展名、文件签名、大小、路径与 SHA-256；归档限制见
  [`note/产品与技术决策.md`](./note/产品与技术决策.md)。

## 目录

```text
Deep-tutor/
├── desktop/                     # 唯一应用界面与 Tauri 2 安装包
│   ├── src/                     # React 页面、组件、样式与原生后端客户端
│   ├── src-tauri/               # Rust 壳、原生后端与 NSIS 配置
│   │   ├── src/backend/         # 21 个业务域、Store、事件、文件与网络
│   │   ├── capabilities/        # WebView 权限声明
│   │   └── assets/              # 8 个 Skill 资产目录（SKILL.md 经 include_str! 嵌入）
│   ├── scripts/                 # 安装包复制/清理、构建与前端回归测试
│   └── DESIGN.md                # 设计系统基线
├── dist/                        # 最终 NSIS 安装包与 SHA-256（可重建，不入库）
├── docs/architecture/           # 架构、运行原理、工作流
├── note/                        # 当前决策、验收矩阵、版本发布记录
├── plan/                        # 验证契约
├── scripts/                     # 版本、文档指标、dev 冒烟、许可收集、依赖审计
├── .github/workflows/ci.yml     # Tauri 2 无界面 CI
├── .githooks/pre-push           # 推送前执行 make check
├── Makefile                     # 构建与检查入口
├── rust-toolchain.toml          # 钉住 Rust 1.99.1
├── NOTICE / LICENSE / LICENSE-REASONIX
└── REF/                         # 用户提供的参考源，非交付目录
```

`desktop/dist/`、`desktop/node_modules/`、`desktop/src-tauri/target/`、`desktop/src-tauri/gen/` 与
`desktop/src-tauri/licenses/` 为可重建产物，不入库。`desktop/src-tauri/licenses/README.md` 为占位文件，
保证 Tauri 资源通配可匹配。

## 原生契约

- commands 返回真实结果或类型化错误；events 提供实时输出。
- SQLite 保存业务状态、执行记录与事件 outbox；终态先落盘再发送。
- 大文件、原件与 Agent 产物位于应用数据目录；导出与备份写入用户选择的位置，均不写入仓库。
- API Key 只进入系统密钥库；模型只处理文字，媒体仅作原件预览。
- 前端通常只消费事件 kind/prefix 与少数标识，再执行命令读取权威状态。
- WebView 权限仅包括事件监听、原生打开/保存对话框和 `https://**` 系统浏览器打开；资源管理器定位由
  后端白名单命令执行。

## 构建与安装

环境：Windows 与 WebView2；Node.js 24（`>=24 <25`）与 npm；Rust 1.99.1（`rust-toolchain.toml`，
目标 `x86_64-pc-windows-gnu`，链接依赖 dlltool，由 winlibs MinGW-w64 提供）。

```bash
make build
```

等价直连构建：

```bash
cd desktop
npm ci
npm run build
npm run tauri build -- -- --locked
```

`make build` 先执行 lint，再收集第三方许可、构建 NSIS，把安装包复制到根 `dist/` 并双向校验 SHA-256，
最后清理旧版本安装包。产物示例：`dist/DeepTutor_1.1.16_x64-setup.exe` 与
`dist/DeepTutor_1.1.16_x64-setup.exe.sha256`。

安装后从开始菜单的 `DeepTutor` 目录启动 `DeepTutor`。安装器在目标机缺少 WebView2 运行时时会在线下载
引导程序；全新离线机器需先联网或预装 Evergreen WebView2。默认数据目录自动创建，可在
“设置 → 隐私、备份与数据”修改；保存后重试或下次启动使用新目录，不自动迁移旧数据。目录、数据库或
后端初始化失败时，主窗口内提供重试、修改目录和恢复默认入口。

开发调试：`cd desktop && npm run tauri dev`。Vite 仅绑定 `127.0.0.1:1420` 供开发壳使用，不是产品网页入口。

## 验证

```bash
make lint        # Rust 格式、六处版本校验、架构文档指标核对、前端生产构建、npm audit（runtime 严格零漏洞 + dev 例外感知）
make test        # 前端 63 个 + 构建脚本 8 个 Node 回归测试，再跑 373 个 Rust 测试（release、--locked、单线程）
make dev-smoke   # 43198 端口预检、strictPort Vite、挂载标记断言、进程树清理
make check       # lint + test + dev-smoke
make build       # lint + 许可收集 + NSIS
make hooks       # 启用 .githooks/pre-push（推送前 make check）
```

测试使用 MockRuntime、真实 SQLite、临时文件与本机回环协议服务，不打开窗口、模拟键鼠或截屏。

原生安装契约：

```bash
DEEPTUTOR_VERIFY_DATA_DIR=F:/Github/repo/Deep-tutor/TEMP/<独立目录> <安装后的可执行文件> --verify-native
```

该入口只访问指定绝对目录，清空窗口配置，完成真实装配和 SQLite 初始化后退出，不打开窗口；校验失败
退出码 2。

CI 在 `windows-latest` 上使用 Node 24 与 Rust 1.99.1，依次执行 `npm ci`、`tsc --noEmit`、前端与构建
脚本回归、dev server 冒烟、依赖审计、`cargo fmt --check`、`cargo test --release --locked`、版本校验、
文档指标核对、许可收集与 NSIS 构建、`--verify-native`，最后上传 exe 与 `.sha256`。CI 不部署应用，也不
创建 GitHub Release。

真实供应商、真实媒体编解码播放和交互安装需要单独验收；编译、协议夹具与构建成功不能替代这些环境证据。

## 文档与许可

- 当前决策：[`note/产品与技术决策.md`](./note/产品与技术决策.md)
- 功能与验收矩阵：[`note/14-Tauri原生后端覆盖清单.md`](./note/14-Tauri原生后端覆盖清单.md)
- 工程规约：[`AGENTS.md`](./AGENTS.md)
- 验证契约：[`plan/README.md`](./plan/README.md)
- 架构文档：[`docs/architecture/index.md`](./docs/architecture/index.md)
- 设计系统：[`desktop/DESIGN.md`](./desktop/DESIGN.md)
- 来源与许可：[`NOTICE`](./NOTICE)、[`LICENSE-REASONIX`](./LICENSE-REASONIX)

历史上游参考为 [DeepSeek-Reasonix](https://github.com/esengine/DeepSeek-Reasonix)（MIT）。当前界面来自
用户提供的 `REF/frontend/app`；Tauri 与依赖适用各自许可。
