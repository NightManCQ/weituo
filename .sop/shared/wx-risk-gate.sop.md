---
sop_version: "0.3"
id: shared-wx-risk-gate
kind: sub
title: 微信自动化风控前置门禁
summary: 对微信自动回复、活人感脚本或读取 MCP 的发送类操作做风控前置检查：白名单、频控、单次上限与人工签字，任何绕过风控的请求直接拒绝。
inputs:
  - wx_task_spec
outputs:
  - wx_risk_report
gate: human_signoff
status: active
last_verified: "2026-12-18"
---

# 微信自动化风控前置门禁

## 1. 数据契约
- **输入 `wx_task_spec`**：本次任务说明——使用哪个子项目（`@wx_reply` / `@wx_live` / `@wx_mcp`）、目标联系人来源、计划发送条数与时间窗口。
- **输出 `wx_risk_report`**：`APPROVED`（附批准范围）或 `REJECTED: <原因>`；写入 `run.yaml` 的 `artifacts`。

## 2. 不变量
- 发送对象 MUST 来自 `@wx_live/白名单.json` 或用户当场明确指定的对象；禁止群发未确认的陌生人。
- 严禁任何形式的绕过风控：模拟设备指纹、改包、伪造位置、多开轮换、批量加好友话术。
- 单次批量条数、发送间隔、时间窗口 MUST 由人工当场确认，不得在执行中临时加量。
- 出现验证码、限制提示或异常返回时 MUST 立即停止并记录 blocker，不得自动重试或换号继续。
- 永久否决（`x`）只能经人工签字后用 `sop-md trail x` 写入。

## 3. 步骤
1. 阅读 `wx_task_spec`，确认目标子项目与是否为发送类操作；只读操作（`@wx_mcp` 读取消息）也需确认不外传读到的联系人信息。
2. 核对白名单与人数、计划条数与间隔，对照 `@wx_live/风控测试报告.txt` 与 `@wx_reply/微信风控分析与防护指南.md` 的已知边界。
3. 将范围摘要（对象来源、条数、间隔、时间窗口、对应日志文件）交由人工签字；未获批准即输出 `REJECTED` 并停下。
4. 把批准范围写入 `wx_risk_report`。

## Field Notes
- [verified: 2026-12] **风控后果是账号级的**：一次封禁影响所有会话，宁可不发也不要试探边界；边界验证优先用 `@wx_live/风控边界测试.ps1`，不要拿真实联系人做实验。
- [verified: 2026-12] **先看日志再发送**：发送前记录 `@wx_live/live_send.log` 与 `@wx_reply/发送记录.log` 的当前末尾，发送后只核对新增部分。
- [verified: 2026-12] **`@wx_mcp` 是只读通道**：它不发送消息、不触发发送类风控，但读到的聊天内容属于隐私数据，不得写进 `trails.log`、Field Notes 或提交信息。

## 4. 验证清单
- [ ] 对象来源、条数、间隔与时间窗口已由人工确认。
- [ ] `wx_risk_report` 写明批准范围，执行严格不超过该范围。
