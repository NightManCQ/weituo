---
sop_version: "0.3"
id: master-fullstack-feature-dev
kind: master
title: 前后端协同功能开发（接口契约 → 前端实现 → 浏览器实测）
summary: 对一个跨前后端的功能做闭环开发：先核清后端接口契约，再按契约实现前端页面与类型，最后用真实账号在浏览器实测读写链路、权限刷新与控制台状态，产出功能报告。
triggers:
  - 前后端协同开发
  - 前后端联调
  - 功能闭环
  - 新功能开发
  - 接口联调
  - 群聊信息页
  - 用户信息页
  - 加好友
  - 页面接真实接口
inputs:
  - feature_scope
outputs:
  - feature_report
gate: checkpoint
state_file: "runs/{run_id}/run.yaml"
units:
  - use: sop://shared/guard-no-secrets
    bind:
      change_scope: feature_scope
  - use: ../units/fullstack-feature-dev.sop.md
last_verified: "2026-12-19"
---

# 前后端协同功能开发

## 1. 目标与边界
- **触发**：用户要求把某个页面或功能接到真实后端接口并跑通闭环（列表、详情、申请、邀请、退出等）。
- **输入**：`feature_scope`（页面或功能、涉及的接口、验收点）。
- **产出**：`feature_report`（接口清单、页面改动、实测结果、数据状态、未覆盖项）。
- 只改被点名的页面及其直接依赖；不改后端契约、不顺手重构其他模块。

## 2. 信息流
1. 脱敏门禁：`sop://shared/guard-no-secrets`（报告与日志里不写本机绝对路径与凭据）。
2. 契约核对、前端实现与浏览器实测：`../units/fullstack-feature-dev.sop.md`。

## 3. 单元耦合矩阵
| 阶段 | Sub-SOP | 必需 inputs | 产出 outputs | gate |
| :--- | :--- | :--- | :--- | :--- |
| 01_scope_guard | `sop://shared/guard-no-secrets` | `change_scope` | `secret_scan_report` | `checkpoint` |
| 02_feature_dev | `../units/fullstack-feature-dev.sop.md` | `feature_scope` | `feature_report` | `checkpoint` |
