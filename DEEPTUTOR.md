# Deep-tutor engineering rules

## Current delivery

- The only deliverable is the Tauri 2 desktop installer built from `desktop/`; its UI
  originates from the user-supplied `REF/frontend/app`.
- Generated installation, Start Menu and installer names use the Chinese brand `知舟`; the NSIS
  installer uses Simplified Chinese. Keep the `com.deeptutor.workspace` identifier unchanged so existing data stays put.
- Browser SPA, Electron, `frontend-next`, Python/Go backends, web startup scripts
  and `stage.md` are retired and removed from the working tree.
- Backend code lives in `desktop/src-tauri/src/backend/`; frontend clients live in
  `desktop/src/backend/`. Do not reintroduce a standalone HTTP service.
- Create the default application data directory automatically. Keep the main window visible and
  put startup recovery and directory management inside it. A custom absolute local directory is
  persisted independently, validated before saving and retained on the next launch; retry uses
  the updated in-memory root immediately. Never move or delete the old workspace implicitly. `--verify-native` is non-interactive and uses only its
  separate absolute verification directory and configuration.
- Project status is recorded in git commit descriptions, never in a progress log.

## Architecture and invariants

- Tauri commands provide request/response; Tauri events provide real-time output.
- SQLite stores business state, execution records and the event outbox. Large originals
  and generated files live in the app data directory, not in the repository.
- Run the full schema migration when its fingerprint changes or the recorded version is below
  the current schema version; repair detected drift instead of skipping it. Reuse the account
  connection, but release its guard before another operation or command needs the same account
  store.
- Use one material parse worker. Keep pending jobs in SQLite, support cancellation while queued,
  do not start another job after stopping, and register the next job before retiring the old one.
- Events have monotonically increasing ids on a single `backend://event` channel. The
  frontend reconnects via event-triggered full-state snapshot reconciliation (cursor is the
  snapshot's `lastEventId`; no per-page incremental fetch). Persist a
  terminal result before emitting it. Reconnecting must not repeat execution or billing.
- Cancellation and failure paths retain all tokens and costs already consumed.
- Application reset deletes prior outbox rows, including model text in delta payloads, then writes a new `application.reset`; SQLite's event sequence remains monotonic.
- Recovery and late failure paths update only rows still in an active state; skip child updates and terminal events when the guarded main row did not change. Sync progress cannot revive a cancelled job.
- Sync terminal commits precede active-registration release and terminal event emission. Route cancellation wins over a late completion; existing output and usage remain recorded.
- Plan materials are optional (0–8). Empty-source plans, lectures and practice use empty citations and never invent sources; material-backed output keeps strict quote validation.
- Agent sessions may be plan-independent. Workspace and artifact tools are registered only for sessions bound to an adopted plan. The first enabled provider becomes active; later additions do not replace an existing selection.
- API keys enter the OS keyring through one-time forms. They never enter WebView storage,
  plaintext database columns, logs, exports, sync payloads or test fixtures.
- External capabilities return their actual result or a typed error. Simulated success is
  not an implementation. Models are text-only; media preview is not content recognition.
- Keep system prompt and tool schema prefixes byte-stable. Dynamic state belongs at the
  turn tail, not in a cache-stable prefix.
- Errors callers distinguish carry typed codes, not sentences to match.
- Security decisions use structure: typed inputs, URL resolution, schemas, paths and hashes.
- New Rust comments follow the repository's Chinese convention (issue number + constraint),
  explain only non-obvious constraints and are omitted by default.
- Declaration docs are at most 8 lines, package docs at most 8 and other comments at most 5.

## Change discipline

- Assess callers, shared state, replay/reload/restart paths, error cases and wire mirrors
  before editing. Fix the owning layer instead of adding a second implementation.
- Write tests first when the project already covers the area. They must fail without the change.
- Frontend work must exercise the real command and durable result, not only a notification.
  Real-time work must also verify event replay and terminal ordering.
- Use MockRuntime, real SQLite, bounded local loopback services and temporary files for tests.
  Never drive foreground windows or dialogs, synthesize keyboard/mouse input or capture the screen.
- Do not install test software or packages without need. Reuse existing project and F-drive caches.
- Run affected build and tests before committing. Do not claim completion with red tests,
  missing implementation or unverified native behavior.
- Work happens on `main`; the `refactor/reasonix` branch is retired. Commits are
  fine-grained, Chinese, and carry no co-author. Do not push proactively; the user
  decides pushes and releases.
  Describe behavior, verification and remaining limits in the commit description.

## Sensitive host checks

Changes to the following native paths require review and security review. Sensitivity is
explicitly declared, not inferred from a file name.

- sensitive: desktop/src-tauri/src/backend/security/**
- sensitive: desktop/src-tauri/src/backend/providers/**
- sensitive: desktop/src-tauri/src/backend/web/**
- sensitive: desktop/src-tauri/src/backend/materials/**
- sensitive: desktop/src-tauri/src/backend/agent/**
- sensitive: desktop/src-tauri/src/backend/backup/**
- sensitive: desktop/src-tauri/src/backend/sharing/**
- sensitive: desktop/src-tauri/src/backend/sync/**
- sensitive: desktop/src-tauri/src/backend/plugins/**
- sensitive: desktop/src-tauri/src/backend/export/**   # PDF/Anki/文件写磁盘，与 backup/sharing 同属文件输出域
- sensitive: desktop/src-tauri/src/backend/store.rs
- sensitive: desktop/src-tauri/src/backend/*/commands.rs   # 域级 IPC 入口：参数映射与路径遏制
- sensitive: desktop/src-tauri/src/backend/commands.rs     # 根级 IPC 入口（bootstrap/replace_collection/reset_application 等 9 个生产命令；events_since 仅随 cfg(test) 编译，文件内命令函数共 10 个）
- sensitive: desktop/src-tauri/src/startup.rs              # 启动与数据目录 IPC 入口（set/reset_storage_location、restart_application 等 5 命令）
- sensitive: desktop/src-tauri/src/main.rs

Review path containment, archive and decompression limits, URL resolution and redirect
checks, keyring handling, user/workspace isolation, approval boundaries, event ordering,
foreign-key/id mapping, and exclusion of secrets from logs, exports and test fixtures.
A displayed allow-list is not an OS sandbox. Read-only behavior does not prove confidentiality
or authority. Do not claim a security property without an enforcing implementation.

## Repository rules and verification

- Current decisions: `note/产品与技术决策.md`.
- Feature and acceptance matrix: `note/14-Tauri原生后端覆盖清单.md`.
- Validation contract: `plan/README.md`.
- `make lint` checks Rust formatting, cross-file version consistency (`scripts/check-versions.mjs`),
  architecture-document command metrics against source (`scripts/check-doc-metrics.mjs`; 152/153),
  the frontend production build and `npm audit` (runtime scope, strict zero vulnerabilities)
  plus the dev-scope audit through the exception-aware script (`scripts/audit-exceptions.mjs`;
  110#1, 110#10 — one documented advisory exception, see AGENTS.md).
- `make test` runs `cargo test --release --locked -- --test-threads=1` in `desktop/src-tauri`.
- The Rust toolchain is pinned to 1.99.1 via `rust-toolchain.toml` (CI pins the same
  version); do not bump it casually — local stable and pinned rustfmt rules may diverge.
- `make check` runs lint, tests and a dev-server smoke (`scripts/dev-smoke.sh`:
  port preflight fails fast if 43198 is taken, starts vite on 43198 with --strictPort,
  asserts the served index contains the app mount marker, then tree-kills its own
  process tree and sweeps leftover listeners on the port). `make build` collects third-party
  licenses (`scripts/collect-licenses.mjs`) and produces the Tauri 2 NSIS installer.
- Real provider accounts, media-codec playback and interactive installation require separate
  acceptance; local protocol fixtures and compilation do not prove those environments.
- Preserve `NOTICE` and `LICENSE-REASONIX`. Historical sources and deleted product routes
  are traceable through git, not through retired documentation copies.
