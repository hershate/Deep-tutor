# AGENTS.md — Deep-tutor 仓库工作指引

> 唯一交付物：Tauri 2 + `REF/frontend/app` 的桌面安装包。

## 开工前必读

1. [`note/产品与技术决策.md`](./note/产品与技术决策.md) — 当前有效决策。
2. [`note/14-Tauri原生后端覆盖清单.md`](./note/14-Tauri原生后端覆盖清单.md) — 功能与验收矩阵。
3. [`DEEPTUTOR.md`](./DEEPTUTOR.md) — 工程规约、敏感路径与安全边界。
4. [`desktop/README.md`](./desktop/README.md) 与 [`desktop/PRODUCT.md`](./desktop/PRODUCT.md) — 应用结构与产品边界。
5. [`NOTICE`](./NOTICE) — 来源、许可与修改披露。

## 当前边界

- 唯一 UI 是 `desktop/` 的 Tauri 2 应用。不得恢复浏览器 SPA、Electron、
  `frontend-next`、旧前端插件宿主、剪藏扩展或独立 HTTP 服务。
- 后端位于 `desktop/src-tauri/src/backend/`，前端客户端位于 `desktop/src/backend/`。
  commands 提供请求/响应，events 提供实时输出。
- 当前版本（1.2.3）：SCHEMA_VERSION 14、215 注册命令 = 215 前端调用点、
  425 Rust 测试、98 TS/TSX 文件（22 页面 / 21 组件）；游戏命令全部 async。
  权威计数以 scripts/check-doc-metrics.mjs 实算为准。
- SQLite、事件 outbox 和异步任务必须真实持久化；终态先落盘再发送，续接不重复执行或计费。
- API Key 只能进入系统密钥库，不得进入 WebView 长期存储、日志、导出或同步载荷。
- 模型只处理文字。媒体预览不代表已完成 OCR、字幕或内容识别；不可用能力返回类型化错误。
- `stage.md` 已删除。项目现状只通过 **git commit description** 记录，不新建进度日志。

## 工作方式

- 分支：`main`。改造分支 `refactor/reasonix` 已停止使用。细粒度中文 commit，
  禁止 co-author，不主动 push；推送与发布由用户决定。
- 小步实现并逐片验证。commit 说明实际行为、验证结果和未完成边界，不把部分实现写成全部完成。
- 只保留当前有效文档；历史通过 git 追溯。改变本文记录的规则时同步更新本文件。
- 默认不新增依赖或安装环境，先检查项目与 `D:\DevCache` 现有工具和缓存。
- 工作区外删除只使用 `C:\Users\Z\.minimax\bin\mavis-trash.cmd -- <绝对路径>`，小批量执行。
- 不读取图片等多模态内容；不读取或传输 `.env`、密钥、私钥等敏感文件。

## 构建与验证

- 前端：`cd desktop && npm run build`。
- Rust 按 `rust-toolchain.toml` 钉住 1.99.1（本机解析为 `1.99.1-x86_64-pc-windows-gnu`；
  110#5：CI windows-latest 默认解析 msvc——本地与 CI 是不同 host ABI 的双轨，
  GNU 专属问题 CI 测不到，反之亦然；`npm audit`（runtime 口径严格零漏洞）＋
  dev 口径例外感知审计（`scripts/audit-exceptions.mjs`，见 110#10）已入 make
  check 与 CI）。本机 GNU 缺少可用 rustfmt 时，复用已安装的 MSVC 宿主
  rustfmt（仅格式化，不决定产物 ABI）：`make build CARGO="rustup run
  1.99.1-x86_64-pc-windows-msvc cargo"`；打包前会把 CARGO 归一为可执行入口。
  `desktop/scripts/tauri.mjs` 按 `RUSTUP_TOOLCHAIN`／`CARGO_BUILD_TARGET`
  补齐 Windows GNU target，显式 `--target` 优先；安装包目录同时使用该参数与
  `CARGO_TARGET_DIR`，不把共享缓存的产物误查到默认 target。
  110#7：`desktop/package.json` 的 katex override（59#8 有意决策）退出条件——
  rehype-katex 发布声明支持 katex ^0.19 的版本后移除。110#9：dialog 2.8.4
  传递编译 tauri-plugin-fs 2.7.1（未注册、零权限，仅体积名义条目）。
  110#10：dev 口径依赖审计的单条通告例外——`npm audit`（dev 全量）在
  picomatch 上报 GHSA-fc5q-39xc-vjpf / CVE-2026-112366（ReDoS，受影响区间
  ≤4.0.7）。上游无修复版（npm registry 最新即 4.0.7 仍受影响，修复 PR
  micromatch/picomatch#194 未合并）；vite ≥6.3 全部依赖 picomatch，
  vite ≤6.4.3 自身带 12 条通告（含 Windows `server.fs.deny` 反斜杠绕过族，
  即 `desktop/vite.config.ts` 注明由 vite 6.4.6 修复的那一族），回退 vite
  不是解。故 dev 口径由 `scripts/audit-exceptions.mjs` 判定：只放行白名单中
  的确切通告 ID，其余任何通告（含以后新增）一律非零退出码失败；runtime
  口径仍是裸 `npm audit --omit=dev` 严格零漏洞、不带例外。可达性：触发需
  模式本身含单分支重复 extglob（`+(*)`、`+(*a)`），而 vite 的 picomatch
  模式来源为开发者配置与源码 import 说明符，请求可控值只作被匹配字符串，
  vite 默认 `server.fs.deny` 模式不含该结构。退出条件：picomatch 发布含
  上游修复的 ≥4.0.8 且 vite 依赖链取用后，删除脚本内白名单条目并把 dev
  口径恢复为裸 `npm audit`。
  146#20：生产 CSP 的 `style-src`——收紧前须安装包实测 KaTeX/mark 是否走
  `setAttribute('style', …)` 内联属性路径（该路径会被去掉 unsafe-inline 的
  CSP 拦截，CSSOM 设置不受限）；实测前不动，避免公式渲染失效且没有错误提示。
  P-155：该项实测已完成（2026-11-17）——KaTeX 走 CSSOM：rehype-katex 以
  `katex.renderToString` 产出 HTML 字符串，hast-util-to-jsx-runtime 把 style
  字符串转成 React style prop，react-dom 的 setValueForStyles 走
  `style.setProperty`/`style[name]`，全程不经 setAttribute 内联属性路径；
  `desktop/src` 全量无 `<style>`、setAttribute、dangerouslySetInnerHTML 与
  `style="…"` 通道，运行时依赖也无样式注入。据此生产 CSP 的 style-src 已
  收紧为 `'self'`（devCsp 仍保留 `'unsafe-inline'`——Vite dev 的 HMR 样式以
  `<style>` 标签注入）。此后若引入运行时注入样式的通道，须改走 CSSOM 或
  重新评估该收紧。公式渲染失败另有中文提示（P-043，
  `desktop/src/markdown/rehypeKatexError.ts`），不再静默失效。
- 人物卡唯一正文是 `note/人物卡全集.md`；修改后在 `desktop/` 执行
  `npm run sync:lore`，构建校验前端 JSON 与原文一致。展示设定不得写成已开放养成。
- 后端：`cd desktop/src-tauri && cargo test --release --locked -- --test-threads=1`。
- 门禁：`make check`（含 dev server 冒烟 `scripts/dev-smoke.sh`，改 vite 配置/依赖后无需手动验证 dev 工作流）；安装包：`make build`。不要并行启动多个重型测试套件。
- 临时测试环境使用仓库 `TEMP/` 子目录，不使用 C 盘 TEMP；完成后清理本次残留。工作区外删除仍遵守上述回收站规则。
- 禁止前台 UI 自动化、打开原生窗口或对话框、模拟键鼠及读取屏幕。
  使用 MockRuntime、真实 SQLite、无界面 IPC、临时文件和本机回环服务。
- 前端功能须实际调用后端命令，实时功能须验证事件持久化、续接与终态顺序。
- 真实供应商、媒体编码播放和交互安装需要单独验收；协议夹具与构建成功不能替代这些验收。

## 提交前检查

- 相关构建、单测和真实调用必须通过，不能只验证 import/compile。
- 密钥、导出、日志和测试夹具不得包含真实凭据。
- 检查 `git status`，删除测试产生的非必要文件；可复用缓存保留在 `D:\DevCache`。
- commit description 写清完成内容、验证证据及仍未完成的部分。
