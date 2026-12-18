---
sop_version: "0.3"
id: master-local-dev-up
kind: master
title: 本地开发环境联调启动（后端 API + worker + MQTT + 前端）
summary: 在本机确认 PostgreSQL/EMQX 可达、端口无冲突后拉起 Rust 后端与 uniappx 前端，并验证 MQTT 订阅授权，产出联调就绪报告。
triggers:
  - 本地启动
  - 本地联调
  - 启动开发环境
  - 端口冲突
  - 本地开发
inputs:
  - dev_scope
outputs:
  - dev_ready_report
gate: checkpoint
state_file: "runs/{run_id}/run.yaml"
units:
  - use: sop://shared/guard-no-secrets
    bind:
      change_scope: dev_scope
  - use: ../units/dev-up.sop.md
    bind:
      change_scope: dev_scope
last_verified: "2026-12-18"
---

# 本地开发环境联调启动

## 1. 目标与边界
- **触发**：需要在本机把后端、worker、MQTT Broker 和前端同时跑起来做联调。
- **输入**：`dev_scope`（本次涉及的部分：后端、前端或全链路）。
- **产出**：`dev_ready_report`（各组件启动结果、端口与 Broker 配置状态、遗留阻塞）。
- 只操作本机开发进程与本地配置；不连生产服务器、不改动他人启动的进程。

## 2. 信息流
1. 凭据与脱敏红线检查：`sop://shared/guard-no-secrets`。
2. 启动并自检后端、Broker 与前端：`../units/dev-up.sop.md`。

## 3. 单元耦合矩阵
| 阶段 | Sub-SOP | 必需 inputs | 产出 outputs | gate |
| :--- | :--- | :--- | :--- | :--- |
| 01_scope_guard | `sop://shared/guard-no-secrets` | `change_scope` | `secret_scan_report` | `checkpoint` |
| 02_dev_up | `../units/dev-up.sop.md` | `change_scope` | `dev_ready_report` | `checkpoint` |
