---
sop_version: "0.3"
id: master-wx-automation-run
kind: master
title: 微信自动化脚本（自动回复 / 活人感）风控安全运行
summary: 对微信发送类脚本先做风控门禁与人工签字，再按批准范围运行脚本并核对发送日志；读取类 MCP 仅做只读核验。
triggers:
  - 微信自动回复
  - 微信活人感
  - 微信发送
  - 微信脚本
  - 微信批量发送
inputs:
  - wx_task_spec
outputs:
  - wx_run_receipt
gate: human_signoff
state_file: "runs/{run_id}/run.yaml"
units:
  - use: sop://shared/wx-risk-gate
  - use: ../units/wx-run.sop.md
last_verified: "2026-12-18"
---

# 微信自动化脚本风控安全运行

## 1. 目标与边界
- **触发**：需要运行 `@wx_reply`（微信自动回复）、`@wx_live`（活人感脚本）或 `@wx_mcp`（微信读取 MCP）。
- **输入**：`wx_task_spec`（目标子项目、联系人来源、计划发送条数与时间窗口）。
- **产出**：`wx_run_receipt`（批准范围、实际发送条数、日志核对结果、异常记录）。
- 账号风控后果不可逆：未获人工签字，不执行任何发送动作；不做任何绕过风控的尝试。

## 2. 信息流
1. 风控前置门禁与人工签字：`sop://shared/wx-risk-gate`（`gate: human_signoff`）。
2. 按批准范围执行并核对日志：`../units/wx-run.sop.md`（`gate: human_signoff`）。

## 3. 单元耦合矩阵
| 阶段 | Sub-SOP | 必需 inputs | 产出 outputs | gate |
| :--- | :--- | :--- | :--- | :--- |
| 01_risk_gate | `sop://shared/wx-risk-gate` | `wx_task_spec` | `wx_risk_report` | `human_signoff` |
| 02_execute | `../units/wx-run.sop.md` | `wx_risk_report` | `wx_run_receipt` | `human_signoff` |
