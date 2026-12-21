# 微信自动回复

本机微信消息的自动收发中转程序。接收消息走上游开源 MCP 只读读取数据库，发送消息走纯用户态 UI 自动化（无 Hook、无注入、无内存读写）。

## 一句话链路

```
微信客户端
  ├─ 读：微信读取 MCP（只读解密本地数据库）→ 中转 → 后端 API → 前端
  └─ 写：前端 → 后端 → MQTT → 中转 → UI 自动化 → 微信输入框
```

`中转` 命令是整套系统的核心入口。它订阅 MQTT 上的回复事件，收到后由主线程串行执行 UI 自动化发送，保证任何时刻只有一个发送动作在跑。

## 目录结构

```
微信自动回复/
├── src/                    Rust 源码
│   ├── 主程序.rs           命令入口、UI 自动化发送、登录态检测
│   ├── 中转.rs             MQTT 订阅、消息采集、回复分发
│   ├── 微信读取.rs         上游 MCP 的 stdio JSON-RPC 客户端
│   ├── 配置.rs             env.yml 解析与路径解析
│   └── 实例.rs             单实例锁
├── 微信读取mcp/            上游开源项目（不从本仓库跟踪，客户自行维护）
│   └── server/mcp_server.py  MCP 入口
├── env.yml                 正式配置
├── env.模拟.yml            联调配置（不碰微信，假消息）
├── 微信风控分析与防护指南.md
└── readme.md
```

## 环境要求

| 项 | 要求 |
| --- | --- |
| 操作系统 | Windows 10 / 11 |
| 微信 | 4.x 桌面版，已登录 |
| Rust | 稳定版工具链（编译用） |
| Python | 3.10+，由客户机自行安装，不随本项目打包 |
| Python 依赖 | `pycryptodome`、`zstandard`（最小必需）；其余可选功能见 `微信读取mcp/requirements.txt` |
| 后端 | 接口地址、MQTT 地址见 `env.yml` |

安装 Python 最小依赖：

```bash
pip install pycryptodome zstandard
```

### Windows 上 `python` 命令的坑

PowerShell 里的 `python` 很可能指向 `C:\Users\cq\AppData\Local\Microsoft\WindowsApps\python.exe`——这是微软商店的**应用执行别名占位符**，不是真 Python。运行它会报 `Python was not found; run without arguments to install from the Microsoft Store`。

确认方法：

```powershell
Get-Command python -All | Select-Object Source
```

如果输出是 `WindowsApps\python.exe`，别用它。两种解法：

1. **配置里填完整路径**（本项目采用）：在 `env.yml` 的 `Python路径` 写真实 `python.exe` 的完整路径，绕开 PATH。
2. **关掉别名**：设置 → 应用 → 高级应用设置 → 应用执行别名，关掉 Python 的两个开关，再把真 Python 加进 PATH。

> bash 里能用 `python` 不代表 PowerShell 能用——WorkBuddy 的 bash 会注入自己的 Python 路径，PowerShell 不会。之前的验证盲区就在这里。

## 编译

```bash
cargo build
cargo check --all-targets
cargo fmt
```

中文 exe 名的链接器警告已在 `.cargo/config.toml` 里抑制，不影响功能。

### 产物目录为什么在别处

`.cargo/config.toml` 把 `target-dir` 设成了纯英文路径 `C:/Users/cq/cargo-target-wechat`。原因是项目路径带中文时，proc-macro2 的构建脚本清理 probe 目录会失败（`目录不是空的`）。换机器或换目录时改这一行，或者删掉该文件改用环境变量 `CARGO_TARGET_DIR`。

编译产物在 `C:/Users/cq/cargo-target-wechat/debug/` 下，主程序是 `微信自动回复.exe`。

## 开发运行

开发期直接用 `cargo run` 跑，不用先 build 再找 exe。

### 日常命令

```bash
# 进入项目目录
cd C:\Users\cq\Documents\gong_zuo\jiaz_kz\renwu_xitong\微信自动回复

# 看帮助和命令清单
cargo run

# 检查微信登录态（最常用，先跑这个确认环境）
cargo run -- 状态

# 预演发送，不真发到微信
cargo run -- 快速 "测试消息" --预演

# 联调中转：模拟模式，不启动 MCP、不碰微信窗口
cargo run -- 中转 env.模拟.yml

# 正式中转：真读微信、真发消息
cargo run -- 中转 env.yml
```

`cargo run --` 后面的参数原样传给程序，和直接跑 exe 等价。第一个参数必须是命令名。

### 三种运行模式

| 模式 | 命令 | 用途 |
| --- | --- | --- |
| 单元测试式 | `cargo run -- 状态` / `探测` / `时序` | 验证登录态、窗口控件、发送节奏，不产生真实副作用 |
| 模拟联调 | `cargo run -- 中转 env.模拟.yml` | 验证后端 + MQTT + 前端链路，假消息假回复，全程不碰微信 |
| 真实联调 | `cargo run -- 中转 env.yml` | 端到端验证，真读微信消息、真发回复 |

调试顺序建议：先 `状态` 确认微信已登录，再 `模拟联调` 确认链路通，最后 `真实联调`。跳过前两步直接跑真实模式，出问题很难定位是哪一环。

### 辅助调试程序

`src/bin/` 下有独立的可执行文件，用 `--bin` 指定：

```bash
cargo run --bin 控件探测
cargo run --bin 窗口探测
cargo run --bin 截图
```

分别是 UI 控件树探测、窗口枚举、截图采样，用来调 UI 自动化和登录态识别。不参与中转主流程。

### 开发期验证清单

改完代码后按顺序跑：

```bash
cargo fmt                        # 格式化
cargo check --all-targets        # 零警告检查（含辅助 bin）
cargo run -- 状态                # 确认登录态判定没被改坏
cargo run -- 中转 env.模拟.yml    # 确认链路没断
```

`--all-targets` 不能省，它检查主程序和所有辅助 bin。`cargo run -- 中转 env.yml` 在改 UI 自动化逻辑后再跑，因为会真发消息。

### 改 MCP 相关代码时

`微信读取.rs` 调用的是上游 MCP 的 stdio JSON-RPC。改了调用逻辑后，别直接跑中转，先用脚本单独验证 MCP 能不能返回数据——把 `wechat_status`、`wechat_list_sessions`、`wechat_get_messages` 三个工具各调一次，确认返回结构里带 `data` 信封。上游返回结构变了但客户端没解包，是会静默读成空、不报错的，最阴。

### 单实例限制

中转模式有单实例锁。开发时如果上一个 `cargo run -- 中转` 没停干净就再起一个，新进程会直接退出并报实例冲突。停掉旧进程再起，别以为是代码坏了。

## 命令用法

```bash
微信自动回复.exe 探测
微信自动回复.exe 状态 [--识别方式 自动|几何|屏幕|窗口数量]
微信自动回复.exe 发送 <联系人> <消息> [--预演]
微信自动回复.exe 打开 <联系人>
微信自动回复.exe 快速 <消息> [--预演]
微信自动回复.exe 批量 <联系人> <文件> [--间隔 秒] [--最大 N] [--预演]
微信自动回复.exe 时序 <文件> [N]
微信自动回复.exe 校准 已登录|未登录 [--截图]
微信自动回复.exe 服务 [--端口 8765]
微信自动回复.exe 中转 [env.yml]
```

开发期用 `cargo run -- 中转 env.yml` 等价。

### 常用命令说明

- **状态**：输出登录态、焦点、识别方式，退出码表示状态，给脚本用。
- **预演**：`发送` / `快速` / `批量` 加 `--预演` 只打印不真发，先确认目标对不对。
- **时序**：采样真人化延时，不发送，用来调发送节奏。
- **校准**：采集登录/未登录界面的基线，默认只做几何零截图，加 `--截图` 才截图。
- **中转**：生产入口，前面所有命令都是它的调试辅助。

## 中转模式配置

`env.yml` 关键字段：

| 字段 | 说明 |
| --- | --- |
| `账号` / `密码` | 共生账号，登录名是主账号加 `_im`，密码一致 |
| `接口地址` | 后端 API 根地址 |
| `MQTT地址` | 与后端同一个 broker |
| `MCP目录` | 微信读取 MCP 目录，必须为本程序同目录，默认 `微信读取mcp` |
| `MCP数据目录` | 相对 MCP 目录解析，默认 `.mcp_data` |
| `Python路径` | 本机解释器的路径。PowerShell 的 `python` 常是商店占位符，填完整路径最稳 |
| `刷新间隔秒` | 轮询微信新消息的间隔 |
| `监听会话` | 留空监听全部私聊；可填 wxid 列表做调试 |
| `模拟微信消息` | `true` 时不启动 MCP、不碰微信窗口，只造假消息 |

正式使用必须 `模拟微信消息: false`。联调用 `cargo run -- 中转 env.模拟.yml`。

### 首次启动

1. 确认微信已登录。
2. 确认 `微信读取mcp/` 与 exe 同目录存在。
3. 确认 Python 和最小依赖已装。
4. 运行 `cargo run -- 中转 env.yml`。

正常日志应出现：

```
[MCP] 微信读取已启动，目录=...\微信读取mcp
[MCP] 上游看到的微信进程数=5 已解锁数据库数=20
[MCP] 数据库已解锁，无需重新派生密钥
[MQTT] 已订阅 w/...
```

`已解锁数据库数=20` 是关键。若为 0，检查微信是否登录、Python 依赖是否齐全。

## 微信读取 MCP 的维护

`微信读取mcp/` 是上游开源项目 [wechat-readonly-mcp](https://github.com/Sereneoned/wechat-readonly-mcp) 的原样副本，当前版本 v1.3.0（提交 `cebb358`）。

- **不由本仓库跟踪**：已加入 `.gitignore`，远程不保存。客户机自行克隆、更新。
- **更新方式**：进入该目录执行 `git pull`，或重新克隆覆盖。上游代码不要改，本程序只调用它的标准 MCP 工具。
- **运行时缓存**：`.mcp_data/` 存的是本机微信的密钥和解密缓存，跟机器走、不跟代码走。升级 MCP 时不要删，否则要重新扫密钥，失败率高。
- **依赖边界**：文本消息收发只需 `pycryptodome` + `zstandard`。若要用 `wechat_read_file`、`wechat_get_image`、`wechat_get_voice` 等工具，再按 `微信读取mcp/requirements.txt` 补装对应依赖。

## 已知问题与处理

| 现象 | 原因 | 处理 |
| --- | --- | --- |
| 发送报「微信处于未登录状态」 | 微信主窗最小化到屏幕外，几何判定误判 | 已修：检测前先恢复最小化窗口 |
| 发送报「无法把微信窗口切换到前台」 | Windows 前台锁阻止后台进程抢焦点 | 已修：激活前模拟 Alt 键触发系统解锁 |
| 日志反复出现占位会话不可读 | 上游列出公众号占位会话但不接受读取 | 已容错：记一次后跳过，不影响真实私聊 |
| 首次启动上报大量历史消息 | 游标为空时的设计行为 | 不想要历史就先清空后端对应会话数据 |
| 前端登录失败 | 默认 API 地址是 `192.168.1.101` | 本机联调改成 `127.0.0.1:8080/api/v1` |
| 发送失败但日志无原因 | 多为窗口焦点或微信界面被干扰 | 调用期间不要手动操作微信窗口 |

## 设计边界

- 读取端严格只读，MCP 不提供任何发送能力。
- 发送端是 UI 自动化，调用期间不要手动操作微信窗口，否则会打断流程。
- 中转进程有单实例锁，两个实例会互相把对方从 broker 踢下来。
- 异步运行时独立线程，主线程只做串行发送，保证 UI 自动化永远单线程。
