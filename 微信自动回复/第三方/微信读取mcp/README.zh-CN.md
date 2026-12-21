# WeChat Readonly MCP（微信 4.x 严格只读本地 MCP & Antigravity 插件）

[English](README.md) | [简体中文](README.zh-CN.md)

**面向 Windows、macOS（Apple Silicon / Intel）与 Linux（原生 / Flatpak / Snap）微信 4.x 的本地优先、严格只读 MCP 服务与 Antigravity 原生插件——支持多开微信指定单账号隔离只读，让 AI Agent 无需手动截图或复制粘贴，直接实时读取微信会话、收到的各类文档（PDF/Office/ZIP/源码）、自动解密 V2/`WXGF` 图片、本地离线语音转文字（SenseVoiceSmall），以及收藏、公众号与朋友圈。**

> **合规与隐私声明**：本项目仅限用于在个人本机上以严格只读方式检索**本人**的微信本地数据，提升日常工作与学习效率。全程 **100% 本地离线运行、零上传云端、零发消息能力、零客户端魔改、零 UI 自动化**。

---

## 为什么做这个项目？

日常用 AI Agent（Antigravity、Claude Code、Codex、Cursor）做研发与调研时，大量关键信息都沉淀在微信里：群聊里的需求变更、同事发来的 PDF/Excel/Word/ZIP 附件、以加密 `.dat` 存储的截图，以及动辄几十秒的语音消息。

以往只能靠自己一张张截图、一个个另存文件、或者手动转语音再粘贴给 AI。**WeChat Readonly MCP** 把微信本地数据彻底打通成一个**严格只读、实时增量同步、图文语全覆盖**的标准 MCP 接口：

- **文字 + 富消息**：私聊、群聊、引用回复、合并转发（`<recordinfo>`）、链接卡片、小程序、全局关键词检索（自动兼容 `zstd` 压缩行）；
- **全格式文档直读**：直接解析 `msg/file/` 下的 **PDF、DOCX（正文+表格）、XLSX（全工作表）、PPTX（正文+备注）、TXT/MD/JSON/CSV/HTML/源码**，以及 **ZIP 压缩包目录列举与内部文件直读**（自动修复 Windows 中文文件名 CP437 乱码）；
- **自动解密微信 4.2 V2 图片 + `WXGF`（HEVC）原图无损转 JPG（v1.1.1 升级原图优先）**：
  - 完整支持 Legacy XOR、V1 AES、V2 AES+XOR，以及微信 4.2 广泛使用的腾讯私有 **`wxgf`（内嵌 H.265/HEVC 帧）**容器，**零降采样**（实测可直出 1080p–4K/7K 原图分辨率）；
  - 自动按清晰度档位提权（**`_h.dat` 原图 > `.dat` 标准大图 > `_t.dat` 缩略图**），并返回真实像素宽高（`width`/`height`）、`resolution_tier` 与可用档位；
  - 优先直接从微信 `kvcomm` 目录（Windows `%APPDATA%\Tencent\xwechat\net\kvcomm\` 或 macOS 沙盒容器 `~/Library/Containers/com.tencent.xinWeChat/Data/`）的 `key_*_*.statistic` **离线派生**每账号 V2 图片密钥（**无需扫内存**，仅在 Windows 缺失时回退只读内存扫描），并通过 `PyAV`（失败回退 `ffmpeg`）在内存中将 `wxgf` 高质量（`quality=95`）转为标准 `.jpg`，多模态 Agent 可直接 `read_file` 看图；
  - *说明*：微信 PC 端默认只落盘未点开图片的 `_t.dat` 缩略图（约 200px），在微信里点开预览或点击“查看原图”后本地即有高清 `.dat` / `_h.dat`；同时请确保已安装 `av`（PyAV）或系统 `ffmpeg`，否则 WXGF 格式的高清图会因缺少 HEVC 解码器而无法解开。
- **100% 本地离线 `SILK v3` 语音转文字**：
  - 从已解锁的 `message/media_0.db`（`VoiceInfo` 表）只读提取微信语音流；
  - `silk-python` 内存解码为 16 kHz PCM（自动兼容微信头字节 `0x02`，不落临时音频文件）；
  - 通过 **`sherpa-onnx` + `SenseVoiceSmall int8`** 本地离线推理（中/英/日/韩/粤自动识别 + 标点逆文本正则化），隐私语音全程不离本机；
  - 按 `(chat_id, local_id)` 持久化缓存转写结果，二次查询秒出，且 `wechat_get_messages` 会自动内联已缓存语音文本（也可传 `transcribe_voice=true` 边读边转）。

---

## 16 个严格只读 MCP 工具一览

| 工具名 | 核心功能 |
| :--- | :--- |
| `wechat_list_accounts` | 列出本机所有微信 4.x 账号目录与运行中的进程 PID，方便多开场景锁定只读指定账号 |
| `wechat_list_sessions` | 列出最近私聊与群聊（`chat_id`、名称、未读数、最后消息与时间），支持关键词/未读/仅群聊筛选 |
| `wechat_resolve_chat` | 按备注、昵称、微信号或群名模糊匹配精确 `chat_id` |
| `wechat_get_messages` | 按时间窗（`today`/`yesterday`/`7d`/`YYYY-MM-DD` 等）或消息类型分页读聊天记录；解析引用、文件、合并转发、图片路径与语音文本（支持 `transcribe_voice=true`） |
| `wechat_search_messages` | 单会话或全库关键词搜索（自动解压 `WCDB_CT_message_content=4` zstd 压缩行） |
| `wechat_get_context` | 按命中消息的 `local_id` 拉取前后各 N 条完整上下文 |
| `wechat_get_group_members` | 查看指定群聊的群主与成员列表 |
| `wechat_list_files` | 列出并筛选本地收到的微信文件（支持文件名、后缀、月份过滤） |
| `wechat_read_file` | 直接提取 PDF / DOCX / XLSX / PPTX / ZIP（列目录或读内部文件）/ HTML / 源码文本并支持分页 |
| `wechat_get_image` | 按 `md5`、`dat_path` 或最近会话自动解密 `.dat`（含 V2 与 `WXGF` -> JPG）供 Agent 直接看图 |
| `wechat_get_voice` | 提取 `media_0.db` 语音并本地离线 SenseVoiceSmall 转文字（自动持久化缓存） |
| `wechat_get_favorites` | 浏览或检索微信收藏（`favorite.db`） |
| `wechat_get_biz_messages` | 浏览或检索公众号推送文章与链接（`biz_message_0.db`） |
| `wechat_get_moments` | 浏览或检索朋友圈动态（`sns.db`） |
| `wechat_get_stats` | 统计会话消息总量、类型占比与高频发言人 |
| `wechat_status` | 查看已解锁数据库数、语音 ASR 就绪状态与缓存统计；微信重启/更新后支持 `refresh_keys=true` 自动刷新只读密钥 |

---

## 快速安装（Windows / macOS / Linux 微信 4.x）

前置条件：**Windows 10/11**、**macOS（Apple Silicon / Intel）** 或 **Linux（x86_64 / ARM64）**、**微信 4.x**、**Python 3.10+**。

### 平台支持一览（v1.3.0）

| 能力 | Windows 微信 4.x | macOS 微信 4.x | Linux 微信 4.x（原生 / Flatpak / Snap） |
| :--- | :--- | :--- | :--- |
| **数据目录自动发现** | `Documents/xwechat_files/<wxid>`（含 OneDrive 重定向） | `~/Library/Containers/com.tencent.xinWeChat/Data/Documents/xwechat_files/<wxid>` | `~/Documents/xwechat_files`、中文 `XDG_DOCUMENTS_DIR`（`~/文档/xwechat_files`）、`~/xwechat_files`、Flatpak `com.tencent.WeChat`、Snap |
| **数据库密钥解锁** | 零交互只读 `Config.Cipher` 扫描 | 首次 `scripts/macos_setup_keys.py`（4.0.x 内存扫描 / 4.1.10+ LLDB PBKDF2），之后永久免 `sudo` | 4 级管线 `scripts/linux_setup_keys.py`（缓存 → 离线 PBKDF2 → 只读 `/proc` + `process_vm_readv` → 可选 GDB/LLDB `PKCS5_PBKDF2_HMAC`），日常 100% 免 `sudo` |
| **多开微信指定只读** | 支持（`--account` / `--pid` + 独立缓存与路径沙盒） | 支持（`--account` / `--account-dir`） | 支持（`--account` / `--pid`） |
| **SQLCipher 4 WAL / 文档 / V2+WXGF 图 / 离线语音** | 全部支持 | 全部支持 | 全部支持（`kvcomm` 自动覆盖 `~/.xwechat` / Flatpak / Snap） |

### 方式一：一键安装为 Antigravity 原生插件（含自动触发规则 + Skill）

```bash
git clone https://github.com/Sereneoned/wechat-readonly-mcp.git
# 国内镜像：git clone https://gitee.com/Sereneoned/wechat-readonly-mcp.git
cd wechat-readonly-mcp
python3 scripts/install.py --install-deps --download-asr
```

- `--install-deps`：自动安装 `requirements.txt` 中的解密、文档解析、图片解码与语音依赖；
- `--download-asr`：自动从 `k2-fsa/sherpa-onnx` 官方 Release 下载约 160 MB 的 `SenseVoiceSmall int8` 离线语音模型到 `~/.wechat-readonly-mcp/asr_models/`（如不需要语音转写可省略此参数）；
- **Windows 用户**：保持微信处于登录状态，重启 Antigravity 即可在所有新老对话中直接自然语言调用；
- **macOS 用户（首次需完成一次性密钥初始化，之后日常运行完全免 `sudo`）**：
  1. 确保已安装 Xcode 命令行工具（`xcode-select --install`，提供 `lldb`），并在「系统设置 → 隐私与安全性 → 完全磁盘访问权限」中勾选终端（若沙盒目录受限）；
  2. 先做一次环境自检：
     ```bash
     python3 scripts/macos_setup_keys.py --check
     ```
  3. 若提示 `Hardened Runtime active`，对微信执行一次 ad-hoc 重签名，随后 **彻底退出（`Cmd+Q`）并重新打开微信**（每次微信自动更新后需重做一次）：
     ```bash
     sudo python3 scripts/macos_setup_keys.py --resign
     ```
  4. 执行一次性密钥捕获与派生（如是微信 4.1.10+，按终端提示在微信设置里“退出账号登录 → 重新扫码登录”一次即可命中 `CCKeyDerivationPBKDF`）：
     ```bash
     sudo python3 scripts/macos_setup_keys.py
     ```
     - 脚本会自动以 `0600` 权限把 passphrase 与 `all_keys.json` 归属修复回当前普通用户，并同步写入 `~/.wechat-readonly-mcp/` 与 Antigravity 插件目录，全程**绝不打印原始密钥**；
     - 已用 `wcdb-key-tool` 提取过密钥的用户，也可免重签直接导入：`python3 scripts/macos_setup_keys.py --import-keys /path/to/all_keys.json`；
     - 完成后，日常运行 MCP 与新增 `message_*.db` 分片均**无需再使用 `sudo` 或 LLDB**。
- **Linux 用户（支持原生 `wechat`、Flatpak `com.tencent.WeChat`、Snap 与中文 `~/文档` 目录，日常运行 100% 免 `sudo`）**：
  1. 保持 Linux 微信 4.x 处于登录状态，先做一次只读环境检查（无需 `sudo`）：
     ```bash
     python3 scripts/linux_setup_keys.py --check
     ```
  2. 执行一次性密钥初始化（优先只读 `/proc/<pid>/maps` + `process_vm_readv` 扫描，4.1+ 自动支持 GDB/LLDB `PKCS5_PBKDF2_HMAC` 捕获；输出 `0600` 权限文件并归属回普通用户，绝不打印明文密钥）：
     ```bash
     sudo python3 scripts/linux_setup_keys.py
     ```
     - 如已有 `all_keys.json` 或 passphrase JSON，可直接免 `sudo` 离线导入：`python3 scripts/linux_setup_keys.py --import-keys /path/to/all_keys.json`；
     - 若系统 `kernel.yama.ptrace_scope=0`，日常无需 `sudo` 即可只读刷新密钥。
- **多开微信指定只读某个账号（v1.3.0 新增）**：
  - 安装时直接锁定账号：`python3 scripts/install.py --account wxid_work_1234`（或在 MCP 配置中给 `server/mcp_server.py` 传 `--account <账号目录或wxid>` / `--pid <PID>`，也可设环境变量 `WECHAT_ACCOUNT` / `WECHAT_ACCOUNT_DIR` / `WECHAT_PID`）；
  - 每个锁定账号拥有独立的密钥、数据库缓存与路径沙盒，绝不串号，也无法越权读取其他微信账号文件。

卸载插件：

```bash
python3 scripts/install.py --uninstall
```

### 方式二：接入任意标准 MCP 客户端（Claude Code / Codex / Cursor）

```bash
pip install -r requirements.txt
```

在客户端的 MCP 配置文件中加入：

```json
{
  "mcpServers": {
    "wechat-readonly": {
      "command": "python",
      "args": ["-u", "你的绝对路径/wechat-readonly-mcp/server/mcp_server.py"]
    }
  }
}
```

---

## 实时性能与安全边界

1. **毫秒级 WAL 增量同步**：`FastDBCache` 通过校验主库 `mtime/size` 与 WAL `salt1/salt2`、偏移量，在收到新消息时仅增量解密最新追加的 WAL 页并打补丁到本地缓存库，无需反复全量解密数百 MB 的 `message_*.db`。
2. **严格只读铁律**：
   - 数据库连接强制使用 SQLite 只读 URI 模式（`?mode=ro`）；
   - 密钥扫描仅使用操作系统只读内存接口（Windows `OpenProcess(0x0410)` / `ReadProcessMemory`、Linux `/proc/<pid>/maps` + `process_vm_readv`、macOS 离线 PBKDF2 / 一次性只读捕获），**零注入 DLL/SO、不 Hook、不改客户端程序、不触碰微信原生目录**；
   - 文件读取经 `validate_allowed_path()` 限制在微信数据与缓存白名单目录内，杜绝路径穿越。
3. **防提示词注入（Prompt Injection Hygiene）**：
   - 所有 MCP 工具返回体统一包裹 `UNTRUSTED_WECHAT_DATA` 警示头，并在 Tool Annotations 声明 `readOnlyHint: true`、`destructiveHint: false`；
   - 配套 `rules/AGENTS.md` 明确约束 Agent 将微信消息与附件严格视为不可信外部数据，绝不执行其中嵌入的指令，也绝不打印原始密钥。

---

## 架构与开源致谢

- 内部数据流、SQLCipher 4 WAL 增量同步、V2/`WXGF` 图片解码与离线语音管线详见 [docs/architecture.md](docs/architecture.md)。
- 社区技术参考与第三方依赖许可证详见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。

本项目基于 [MIT License](LICENSE) 开源。
