---
sop_version: "0.3"
id: shared-guard-no-secrets
kind: sub
title: 凭据与个人路径脱敏门禁
summary: 在任何提交、部署或日志写入前扫描改动范围，确认没有把 .env、令牌、服务器口令或本机个人路径带进仓库文本。
inputs:
  - change_scope
outputs:
  - secret_scan_report
gate: checkpoint
status: active
last_verified: "2026-12-18"
---

# 凭据与个人路径脱敏门禁

## 1. 数据契约
- **输入 `change_scope`**：本次改动涉及的文件清单或子项目目录。
- **输出 `secret_scan_report`**：`PASSED`，或 `BLOCKED: <文件与行号>`；写入 `run.yaml` 的 `artifacts`。

## 2. 不变量
- 任何流程 MUST NOT 把服务器口令、数据库密码、JWT 密钥、Bearer 令牌写进 `.sop.md`、`trails.log`、提交信息或聊天记录。
- 命中即停：在 `run.yaml` 的 `blockers` 只记录文件与行号，严禁抄录命中的密钥原值。
- `sanitize` 只是轻量提交前扫描，不替代 `gitleaks` / `trufflehog`。

## 3. 步骤
1. 对 `change_scope` 运行 `python -m sop_md sanitize <路径> --json`。
2. 查看 `git status`：确认 `.env` 仍被忽略、未被 `git add`，`.env.example` 中只保留 `replace_me` 占位符。
3. 确认新增的 `.sop.md` / `trails.log` / `run.yaml` 中只有 `env.<key>` 符号引用，没有真实主机口令或密钥。
4. 把结论写入 `secret_scan_report`。

## Field Notes
- [verified: 2026-12] **本机路径也是泄漏面**：`sop-md sanitize` 默认拦截 `C:\Users\<用户名>\` 形式的个人路径，文档里改用相对路径或 `@mount` 引用。
- [verified: 2026-12] **不要手写 trails.log / Field Notes**：`sop-md trail` 与 `sop-md backprop` 自带凭据、提示注入与矛盾写入拦截，手写会绕过这些检查。

## 4. 验证清单
- [ ] `secret_scan_report` 为 `PASSED`，或在命中时已停下并记录 blocker。
