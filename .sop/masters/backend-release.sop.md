---
sop_version: "0.3"
id: master-backend-release
kind: master
title: 后端构建与 Debian 服务器发布
summary: 后端改动经脱敏与验收门禁后，按 musl 静态构建流程发布到 Debian 服务器并完成 MQTT ACL 与接口冒烟验收；上线动作必须人工签字。
triggers:
  - 部署后端
  - 发布版本
  - 上线
  - 构建 musl
  - Debian 部署
  - 服务器发布
inputs:
  - release_scope
outputs:
  - deploy_receipt
gate: human_signoff
state_file: "runs/{run_id}/run.yaml"
units:
  - use: sop://shared/guard-no-secrets
    bind:
      change_scope: release_scope
  - use: sop://shared/backend-gate
    bind:
      change_scope: release_scope
  - use: ../units/deploy-debian.sop.md
last_verified: "2026-12-18"
---

# 后端构建与 Debian 服务器发布

## 1. 目标与边界
- **触发**：后端（或同时含前端）改动达到可发布状态，需要构建并部署到 Debian 服务器。
- **输入**：`release_scope`（本次发布包含的改动范围与版本说明）。
- **产出**：`deploy_receipt`（构建产物校验、部署步骤结果、验收与回滚信息）。
- 上线步骤不可逆：任何替换二进制、执行迁移、切换反向代理的动作 MUST 在人工签字之后进行。

## 2. 信息流
1. 脱敏检查：`sop://shared/guard-no-secrets`。
2. 后端验收：`sop://shared/backend-gate`（`cargo fmt` / `check` / `test` 与中文契约核对）。
3. 构建与部署：`../units/deploy-debian.sop.md`（`gate: human_signoff`，由该单元暂停等待人工批准）。

## 3. 单元耦合矩阵
| 阶段 | Sub-SOP | 必需 inputs | 产出 outputs | gate |
| :--- | :--- | :--- | :--- | :--- |
| 01_scope_guard | `sop://shared/guard-no-secrets` | `change_scope` | `secret_scan_report` | `checkpoint` |
| 02_backend_gate | `sop://shared/backend-gate` | `change_scope` | `backend_gate_report` | `checkpoint` |
| 03_deploy | `../units/deploy-debian.sop.md` | `backend_gate_report`, `secret_scan_report` | `deploy_receipt` | `human_signoff` |
