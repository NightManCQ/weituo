---
sop_version: "0.3"
id: unit-dev-up
kind: sub
title: 启动本地后端与前端并联调实时链路
summary: 检查 .env 与内网 PostgreSQL/EMQX 可达性、排查端口占用、启动 cargo run 与 uniappx 前端，并验证 MQTT CONNACK/SUBACK 授权。
inputs:
  - change_scope
outputs:
  - dev_ready_report
gate: checkpoint
status: active
last_verified: "2026-12-18"
---

# 启动本地后端与前端并联调实时链路

## 1. 数据契约
- **输入 `change_scope`**：本次要跑的部分（后端 / 前端 / 全链路）。
- **输出 `dev_ready_report`**：各组件状态与验证结论，写入 `run.yaml` 的 `artifacts`。

## 2. 不变量
- `.env` 缺失时 MUST 从 `.env.example` 复制并由操作者本人填真实值，绝不把密钥写进任何 SOP 或日志。
- 端口被占时只有确认 PID 是自己启动的旧服务才可停止；不认识的进程一律不动。
- 实时聊天 MUST 保持 API、worker、前端、MQTT Broker 四者同时在线。
- 浏览器不得发布 MQTT 消息，也不得订阅通配符或其他用户主题。

## 3. 步骤
1. 确认 `@houduan/.env` 存在；核对 PostgreSQL 与项目专用 EMQX 所在主机 `env.pg_emqx_host` 可达（MQTT TCP 端口 `env.mqtt_tcp_port`、WebSocket 端口 `env.mqtt_ws_port`）。
2. 检查端口：API 默认监听 `env.api_addr`；若报地址已被使用，用 `Get-NetTCPConnection -LocalPort <端口> -State Listen` 找 PID，确认归属后再决定停止旧进程或改 `API_BIND`。
3. 在 `@houduan` 运行 `cargo run`（同进程启动 API 与 worker；需分开时用 `cargo run -- api` / `cargo run -- worker`），以 `GET /health` 确认存活。
4. 在 `@uniappx` 用 HBuilderX 运行到浏览器（该目录是 uni-app x 工程，没有 package.json，不要套用 README 里的 `npm run dev`）；确认其 MQTT 地址与后端一致。
5. 实时链路验证：WebSocket 返回 101 只代表握手成功，MUST 在 MQTT 客户端日志中确认 `CONNACK` 成功、目标主题 `SUBACK` 被授权，并看到 worker 发布了对应事件。
6. 将各组件状态与未解决项写入 `dev_ready_report`。

## Field Notes
- [verified: 2026-12] **端口冲突不是数据库故障**：报“套接字地址只允许使用一次”通常只是同机已有 API 进程占用同一地址，先查端口再查连接。
- [verified: 2026-12] **MQTT 凭据 60 秒有效**：前端每 30 秒刷新凭据并重连；接单、验收后也会主动刷新以应用成员和归档变更，调试权限问题先看刷新时序。
- [verified: 2026-12] **未匹配主题默认拒绝**：Broker 开启 JWT ACL 后，用户令牌只能订阅当前有效成员所在群聊主题与个人通知主题；订阅失败先对照成员关系与群状态。
- [verified: 2026-12] **仓库内文档与目录有偏差**：README 仍写 `vue_qianduan`，实际前端是 `uniappx`；以目录与 `@houduan/部署Linux服务.md` 为准。

## 4. 验证清单
- [ ] `GET /health` 正常；前端页面可加载。
- [ ] MQTT 日志出现 `CONNACK` 成功与目标主题 `SUBACK`，且收到过至少一条事件。
