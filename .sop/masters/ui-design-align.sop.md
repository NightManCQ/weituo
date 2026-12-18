---
sop_version: "0.3"
id: master-ui-design-align
kind: master
title: 页面样式按设计稿 1:1 对齐（uvue）
summary: 对 uniappx 页面的一段结构做设计稿还原：先走脱敏门禁，再按「三方静态差分 + 同视口 computed 实测 + 图标资产核对」收敛差异，产出可复验的差异表。
triggers:
  - 样式对齐
  - 设计稿还原
  - 1:1 校准
  - 像素还原
  - UI 差异
  - 颜色不一致
inputs:
  - align_scope
outputs:
  - align_report
gate: checkpoint
state_file: "runs/{run_id}/run.yaml"
units:
  - use: sop://shared/guard-no-secrets
    bind:
      change_scope: align_scope
  - use: ../units/ui-design-align.sop.md
last_verified: "2026-12-18"
---

# 页面样式按设计稿 1:1 对齐（uvue）

## 1. 目标与边界
- **触发**：用户指出某段 uvue 结构与设计稿仍有细节差异（颜色、间距、圆角、字号、图标）。
- **输入**：`align_scope`（设计稿路径、目标 uvue 路径、待核 class）。
- **产出**：`align_report`（差异表 + 未覆盖项 + 复测数值）。
- 只改被点名的结构及其直接依赖，不顺手重构页面其他部分。

## 2. 信息流
1. 脱敏门禁：`sop://shared/guard-no-secrets`（差异表里不写本机绝对路径与凭据）。
2. 对齐与复测：`../units/ui-design-align.sop.md`。

## 3. 单元耦合矩阵
| 阶段 | Sub-SOP | 必需 inputs | 产出 outputs | gate |
| :--- | :--- | :--- | :--- | :--- |
| 01_scope_guard | `sop://shared/guard-no-secrets` | `change_scope` | `secret_scan_report` | `checkpoint` |
| 02_align | `../units/ui-design-align.sop.md` | `align_scope` | `align_report` | `checkpoint` |