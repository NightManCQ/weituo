---
sop_version: "0.3"
id: unit-deploy-debian
kind: sub
title: Debian 服务器构建、替换与验收
summary: 在前置报告通过后，按 musl 静态构建流程产出二进制与前端静态站点，经人工签字后原子替换服务、核对 MQTT ACL 并完成冒烟验收。
inputs:
  - backend_gate_report
  - secret_scan_report
outputs:
  - deploy_receipt
gate: human_signoff
status: active
last_verified: "2026-12-18"
---

# Debian 服务器构建、替换与验收

## 1. 数据契约
- **输入 `backend_gate_report` / `secret_scan_report`**：必须均为 `PASSED`。
- **输出 `deploy_receipt`**：构建产物校验结果、部署与验收结果、上一版回滚路径，写入 `run.yaml` 的 `artifacts`。

## 2. 不变量
- 任一前置报告不是 `PASSED` 时 MUST halt，并在 `blockers` 记录原因。
- 替换二进制、执行数据库迁移、切换反向代理前 MUST 获得人工签字，并把签字范围写入 `run.yaml`。
- 部署前 MUST 备份数据库；迁移不可逆时先单独复核。
- 新二进制 MUST 先安装到临时文件再原子替换，禁止直接覆盖运行中的文件。
- 不修改服务器上其他项目使用的 EMQX 实例与端口；项目专用 EMQX 使用独立端口与独立 ACL。
- 凭据只存在服务器上权限为 `0600` 的环境文件中，不得出现在命令行参数、脚本或本 SOP 内。

## 3. 步骤
1. 预检：确认两份前置报告为 `PASSED`。
2. 构建：按 `@houduan/部署Linux服务.md` 在 Linux 构建环境用 `build-linux-musl.sh` 产出 musl 静态二进制，确认 `file` 输出为 `statically linked`；前端产物为静态站点。
3. 暂停等待 `human_signoff`：向操作者列出目标主机、变更内容、备份位置与回滚方式，获批准后继续。
4. 部署：备份数据库；将新二进制装到临时路径后原子替换；确认 `@deploy/debian/` 的 `renwu-api.service` 与 `renwu-worker.service` 路径与实际安装位置一致；`/etc/renwu/renwu.env` 权限保持 `0600`。
5. 启动并确认迁移成功、API `/health` 正常、worker 正常运行。
6. 验收：核对 MQTT JWT/ACL（未匹配默认拒绝），按发布说明做接口冒烟（注册/登录、发布、接单、提交完成、验收结算、取消、释放中受影响的部分）。
7. 记录 `deploy_receipt`；失败时按已备份路径回滚到上一版并记录 blocker。

## Field Notes
- [verified: 2026-12] **101 不等于授权成功**：浏览器 WebSocket 显示 101 只说明握手成功，必须在客户端日志看到 `CONNACK` 与目标主题 `SUBACK`，否则先查 ACL 而不是先查代码。
- [verified: 2026-12] **首次接入 Broker 必须验收 ACL**：用测试账号验证 JWT 用户字段、ACL claim 与“未匹配默认拒绝”；不同版本 EMQX 配置界面字段可能变化，不能省略这一步。
- [verified: 2026-12] **旧版 worker 凭据遗留**：worker 的旧事件主题凭据仅用于投递升级前已入发件箱的任务事件；部署 Broker 时同步清理旧主题 ACL。
- [verified: 2026-12] **公网端口只留 443**：HTTPS/WSS 由反向代理终止，管理端口不可对公网开放；如需签发证书再临时开放 80。

## 4. 验证清单
- [ ] 构建产物为静态链接的 Linux 二进制；数据库备份已生成。
- [ ] `human_signoff` 已记录；健康检查、ACL 验收、受影响接口冒烟通过。
- [ ] `deploy_receipt` 写明上一版回滚路径。
