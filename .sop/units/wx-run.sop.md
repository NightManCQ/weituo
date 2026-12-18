---
sop_version: "0.3"
id: unit-wx-run
kind: sub
title: 按批准范围执行微信脚本并核对日志
summary: 在风控报告批准后，确认范围不变并运行对应脚本，通过发送日志核对实际条数，遇风控提示立即停止并记录。
inputs:
  - wx_risk_report
outputs:
  - wx_run_receipt
gate: human_signoff
status: active
last_verified: "2026-12-18"
---

# 按批准范围执行微信脚本并核对日志

## 1. 数据契约
- **输入 `wx_risk_report`**：必须为 `APPROVED`，且写明批准的对象来源、条数、间隔与时间窗口。
- **输出 `wx_run_receipt`**：批准范围、实际执行条数、日志新增核对结果、异常记录；写入 `run.yaml` 的 `artifacts`。

## 2. 不变量
- `wx_risk_report` 不是 `APPROVED` 时 MUST halt，不得执行。
- 实际发送对象、条数、间隔 MUST NOT 超出批准范围；执行中不得临时加量。
- 出现验证码、限制提示或异常返回时 MUST 立即停止，严禁自动重试、换号或改参数继续。
- 读到的聊天内容属于隐私数据，不得写入 `trails.log`、Field Notes 或提交信息。

## 3. 步骤
1. 核对 `wx_risk_report` 的批准范围，再次向操作者确认后才开始。
2. 记录发送日志当前末尾：`@wx_live/live_send.log` 与 `@wx_reply/发送记录.log`。
3. 按批准的路径执行：只读核验用 `@wx_mcp`；需要发送时运行既有脚本（`@wx_live/活人感发送.ps1` 或 `@wx_reply` 构建出的二进制），参数不超过批准范围。
4. 执行后只核对日志的新增部分，统计实际条数与目标；若有异常返回或风控提示，立即停止并写入 `blockers`。
5. 输出 `wx_run_receipt`；如出现账号级限制，经人工签字后再用 `sop-md trail x` 记录该目标。

## Field Notes
- [verified: 2026-12] **先记录日志末尾再跑**：两个日志都是追加式的，只核对新增行才能准确判断本次实际发送量。
- [verified: 2026-12] **自动回复用 Rust 工程构建**：`@wx_reply` 是 Cargo 工程（产物名即目录名），不是脚本；`@wx_live` 才是 PowerShell 脚本。
- [verified: 2026-12] **边界测试不碰真实联系人**：验证发送边界用 `@wx_live/风控边界测试.ps1` 与既有报告结论，不用真实对话试探。

## 4. 验证清单
- [ ] 实际条数与对象未超出 `wx_risk_report` 的批准范围。
- [ ] 日志新增已核对，异常已记入 `blockers` 或回执。
