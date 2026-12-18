---
sop_version: "0.3"
id: shared-backend-gate
kind: sub
title: Rust 后端改动验收门禁（格式 / 编译 / 测试 / 中文契约）
summary: 对 rust_houduan 的改动执行 cargo fmt、cargo check、cargo test，并核对中文字段契约与迁移文件规则后再放行。
inputs:
  - change_scope
outputs:
  - backend_gate_report
gate: checkpoint
status: active
last_verified: "2026-12-18"
---

# Rust 后端改动验收门禁

## 1. 数据契约
- **输入 `change_scope`**：本次改动涉及的模块或子项目。
- **输出 `backend_gate_report`**：`PASSED`，或 `FAILED: <命令与首个错误>`；写入 `run.yaml` 的 `artifacts`。

## 2. 不变量
- 改动 `@houduan` 后 MUST 运行 `cargo fmt` 与 `cargo check`；涉及任务状态机、积分账务、事务发件箱等核心规则时 MUST 运行 `cargo test`。
- 不得为了编译通过破坏现有分层：`领域/任务状态.rs` 是纯领域规则，不依赖 Axum 或数据库。
- HTTP JSON 响应字段与数据库表/字段保持中文；请求体与查询参数保留英文键名以兼容客户端。
- 数据库结构变化 MUST 新增迁移文件，不改写已执行过的迁移。
- 改动影响前后端共享字段时，MUST 同步 `@uniappx/common/类型.ts` 与请求调用点。

## 3. 步骤
1. 在 `@houduan` 目录运行 `cargo fmt --check`（不通过则先 `cargo fmt`）。
2. 运行 `cargo check`，再运行 `cargo test`，记录用例数与失败项。
3. 逐项核对第 2 节的中文契约、迁移文件规则与前端类型同步。
4. 把结论写入 `backend_gate_report`，失败时 halt 并把命令与首个错误放进 `blockers`。

## Field Notes
- [verified: 2026-12] **8080 端口冲突先查归属**：报“套接字地址只允许使用一次”多半是端口被占而非数据库连不上；先用 `Get-NetTCPConnection -LocalPort 8080 -State Listen` 确认 PID 是自己启动的旧服务再处理，不认识就改 `API_BIND`。
- [verified: 2026-12] **API 与 worker 都需要连接**：`cargo run` 默认同进程启动两者；拆开跑时 API 要连 PostgreSQL，worker 还要连项目专用 EMQX，否则实时消息不会送达。
- [verified: 2026-12] **cargo check 通过不等于可用**：状态流转与积分结算依赖行锁和同一事务，涉及这些路径时只编译不测等于没验。
- [verified: 2026-12] **README 有滞后**：文档里仍写 `vue_qianduan`，实际前端目录是 `@uniappx`（uni-app x，无 package.json）。

## 4. 验证清单
- [ ] `cargo fmt --check` / `cargo check` / 必要的 `cargo test` 均通过。
- [ ] 中文响应契约、迁移新增规则与前端类型同步已核对。
