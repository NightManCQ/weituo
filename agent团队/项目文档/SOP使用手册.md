# SOP.md 使用手册（renwu_xitong 工作区）

本文件是本仓库 SOP.md 工作区的操作说明。协议本体见上游仓库 <https://github.com/hooosberg/SOP.md>，本文件只写"怎么在自己这里用"。

## 1. 它解决什么问题

SOP.md 是给 AI Agent 用的**纯文本流程合同**，补的是 `MCP`（怎么调工具）、`SKILL.md`（单个能力）、`AGENTS.md`（单仓库规范）三者之间的空白：**跨会话、跨项目、需要人工签字的流程**。

三层文件各管一件事：

| 文件 | 管什么 | 会变吗 |
| :--- | :--- | :--- |
| `*.sop.md` | 步骤顺序、门禁（`gate`）、不变量、数据契约 | 稳定，人审后改 |
| `runs/<run_id>/run.yaml` | 本次执行做到哪一步、产出物、卡在哪 | 每次执行都变 |
| `trails.log` | 外部目标（服务器、接口、账号）的成败经验，带时间衰减 | 只追加，不改旧行 |

关键设计：**流程文件保持静态**，临时状态写 `run.yaml`，一次性经验写 `trails.log`，不让运行期噪声污染流程本身。

## 2. 本工作区结构

```
sop-workspace.yaml      # 工作区索引（根目录唯一保留的 SOP 文件）：env 常量 / @mounts 挂载 / registry / masters 清单
.sop/                   # 其余全部收在这一个目录里
  masters/              # 完整流程（可跨项目串接单元）
    local-dev-up.sop.md       # 本地联调：PG/EMQX 可达 → cargo run → 前端 → CONNACK/SUBACK 验证
    backend-release.sop.md    # 后端发布：脱敏 → 后端验收 → Debian 构建部署（人工签字）
    wx-automation-run.sop.md  # 微信脚本：风控门禁（人工签字）→ 按批准范围执行 → 核对日志
    ui-design-align.sop.md    # 页面样式按设计稿 1:1 对齐（uvue）
    fullstack-feature-dev.sop.md  # 前后端协同功能开发：接口契约 → 前端实现 → 浏览器实测
  units/                # 单个流程内的步骤单元
    dev-up.sop.md / ui-design-align.sop.md / fullstack-feature-dev.sop.md / deploy-debian.sop.md / wx-run.sop.md
  shared/               # 多个 Master 复用的横切门禁
    guard-no-secrets.sop.md   # 凭据/个人路径脱敏
    backend-gate.sop.md       # cargo fmt / check / test + 中文契约
    wx-risk-gate.sop.md       # 微信发送风控前置
  runs/                 # 执行状态（当前为空；归档进 runs/archive/）
  trails.log            # 只追加路由日志（当前为空，等真实结果）
```

索引文件留在根目录是刻意的：`sop-md` 只在给定的目录及其**父目录**里找 `sop-workspace.yaml`，不会往子目录里找。把索引也塞进 `.sop/` 后，在根目录敲 `activate` 会直接报 "No `sop-workspace.yaml` found"，每条命令都得额外带 `.sop` 参数。保留这一个文件，换来的是所有命令在任意子目录下都能直接用。

`masters`、`registry`、`trails_file`、`runs_dir` 的相对路径都相对 **索引文件所在目录** 解析，所以它们统一写成 `.sop/...` 前缀；`mounts` 指向的是项目真实目录，仍写成 `./rust_houduan` 这类根目录相对路径。

`@houduan`、`@uniappx`、`@wx_reply`、`@wx_live`、`@wx_mcp`、`@deploy`、`@docs` 都是 `sop-workspace.yaml` 里的逻辑挂载，物理目录原地不动，SOP 里用别名引用即可。

## 3. 日常五个动作

环境：`sop-md` 0.3.14 已装在 `C:\Users\cq\AppData\Roaming\qianfan-desktop-app\lightsandbox\python-user\Python313\Scripts`，`sop-md` 与 `python -m sop_md` 两种写法均可。以下命令都在仓库根目录执行。

### ① 开工前问"该走哪个流程"

```bash
python -m sop_md activate --query "本地联调启动"
```

输出包含：命中的 Master、展开后的单元清单与 `bind` 槽位、`env` 常量、相关 `@mounts` 真实路径、所有 Field Notes、未完成的 run。等价于"按意图装载最小上下文"，不必把全部 SOP 读进上下文。

如果输出 `[MISS]`，说明这条流程还没写成 SOP——先写流程，别指望 Agent 自己记住。

### ② 跨会话任务开一个 run

```bash
python -m sop_md init-run . --master master-local-dev-up --name 联调-1218
```

生成 `.sop/runs/2026-12-18_联调-1218/run.yaml`，其中已列出该 Master 的全部单元（都是 `pending`）和产出物槽位（`dev_scope`、`dev_ready_report`）。次日换会话，`activate` 会在"Unfinished Runs"里把它带出来。

单会话一次性任务可以不用 run.yaml，直接照 SOP 步骤走即可。

### ③ 推进时更新状态

```bash
python -m sop_md update-run . 联调-1218 --stage 02_dev_up --unit unit-dev-up --unit-status running
python -m sop_md update-run . 联调-1218 --artifact "dev_ready_report=PASSED" --note "CONNACK/SUBACK 均通过"
python -m sop_md update-run . 联调-1218 --blocker "192.168.1.107:1884 不可达"
python -m sop_md update-run . 联调-1218 --completed-unit unit-dev-up --status completed --archive
```

`--archive` 把 run 移到 `.sop/runs/archive/`，常规 `activate` 检查就不再扫它。

### ④ 记一次现场经验（回填到流程）

```bash
python -m sop_md backprop . sop://shared/backend-gate --title "状态机改动必须跑测试" --note "只 cargo check 不覆盖事务与行锁路径"
```

写入该单元 `## Field Notes`，格式固定为 `- [verified: YYYY-MM] **标题**: 内容`，上限 12 条。下次任何挂载它的 Master 都会被一起展示。回填后会打印影响半径（哪些 Master 会受影响），例如 backend-gate 影响 `master-backend-release`。

单元没登记在 `registry` 里时，`sop://units/<名字>` 会报 `Unit not found`，此时直接传文件路径（`.sop/units/<名字>.sop.md`）即可回填。

### ⑤ 记录外部目标结果（不要手写 trails.log）

```bash
python -m sop_md trail . + houduan:publish "发布后冒烟通过"
python -m sop_md trail . '~' houduan:publish "接口限流" --until 2026-12-25 --req quota_reset
python -m sop_md trail . - houduan:deploy "备份脚本报权限不足"
python -m sop_md trail . x wx:send "账号被限制（已人工签字）"
python -m sop_md smell            # 查看衰减后的路由状态
```

五个符号：`+` 已验证成功（半衰期 30 天）、`-` 轻微阻碍（45 天，累计 ≤ -0.15 时抑制）、`x` 硬否决（150 天，须人工签字并写明理由）、`~` 冷却/前置条件（到期或 `req:` 满足前出现 `[PRECONDITION GATE]`）、`!` 瞬时事件（零扣分，只做提示）。

`trail` 与 `backprop` 写入前会做反投毒校验：空白条目、提示注入载荷、密钥与本机路径、失败后的伪造 `+`、静默覆盖生效中的 `x`，都会被拒。

## 4. 交接与提交前的两道检查

```bash
python -m sop_md validate .         # 9 个合同文件的 frontmatter 与单元链接
python -m sop_md validate-graph .   # DAG 环、@mounts、extends、run.yaml、数据流契约
python -m sop_md sanitize .         # 提交前脱敏扫描
python -m sop_md graph .            # 输出 Mermaid 流程图，粘贴到文档看结构
python -m sop_md impact . sop://shared/backend-gate   # 改这个共享单元会波及谁
```

提示词约束是非确定性的，**把 `validate` / `validate-graph` / `sanitize` 放进 GitHub Actions 或 pre-commit 才算真门禁**。

## 5. 接入 AI 客户端

- **skill 型客户端**：把上游 `skills/sop-runner/SKILL.md` 放进客户端的 skills 目录，Agent 遇到多步任务会自己走 `activate → run → trail` 循环。
- **MCP 型客户端**：把 stdio server 注册进配置，命令为 `python -m sop_md mcp`（7 个工具：`sop_activate` / `sop_smell` / `sop_trail` / `sop_backprop` / `sop_init_run` / `sop_update_run` / `sop_validate_graph`）。Windows 下 `command` 建议直接写绝对路径 `C:\Users\cq\AppData\Roaming\qianfan-desktop-app\lightsandbox\python\python.exe`，`args` 为 `["-m", "sop_md", "mcp"]`。
- **没有 MCP 的会话**：直接跑上面的 CLI，效果等价，只是每次要 Agent 自己拼命令。

## 6. 三条硬约束

1. **密钥不进文本**：`.env`、口令、JWT 密钥只留在子项目 `.env`；SOP 里只写 `env.<key>` 符号引用。`sanitize` 连本机个人路径 `C:\Users\<用户名>\` 也算泄漏。
2. **`x` 否决必须人工签字**：否则外部不可信内容能把路由状态污染成永久绕行。
3. **Field Notes 只写可验证的**：`[verified: YYYY-MM]` 意味着"这个月实际踩过并确认过"，不写推测。

## 7. 当前状态

- `validate`：13 个文件通过，0 错误 1 警告（`units/ui-design-align` 的 Field Notes 13 条，超过 12 条软上限，建议合并旧条目）。
- `validate-graph`：5 个 Master、3 个注册单元、7 个挂载，通过。
- `activate`：五个 Master 均能命中（本地联调、后端发布、微信脚本、设计稿对齐、前后端协同功能开发）；Field Notes 共 39 条，分布在各单元内（deploy-debian 4、dev-up 4、wx-run 3、backend-gate 4、guard-no-secrets 2、wx-risk-gate 3、ui-design-align 13、fullstack-feature-dev 6）。
- `trails.log`：9 条真实执行记录（`.sop/trails.log`），全部由 `sop-md trail` 写入。
- `runs/`：4 个历史 run，另有 2 个已归档进 `.sop/runs/archive/`。
- 目录布局：`masters`/`units`/`shared`/`runs`/`trails.log` 已全部收进 `.sop/`，仓库根只保留 `sop-workspace.yaml` 这一个索引文件。
- `sanitize`：当前 **BLOCKED**，15 处命中全部在既有项目文档与脚本里（`rust_houduan/复测报告.md`、`rust_houduan/测试报告.md`、`rust_houduan/部署Linux服务.md`、`uniappx/verify_chinese_rename.py` 等），是历史遗留的本机绝对路径，与 SOP 文件无关。提交前要么把路径改成相对路径，要么在 CI 里排除这些历史文件。