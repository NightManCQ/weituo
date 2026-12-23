//! 图形控制台：独立于中转进程的桌面窗口。
//!
//! 只做三件事：登录配置、同步微信联系人、管理中转进程启停。
//! 收发消息仍由 `微信自动回复.exe 中转 env.yml` 负责，窗口不碰收发循环。
//!
//! 耗时操作（登录、读联系人、同步）全部丢到后台线程，主线程只画界面和收结果，
//! 对应项目 KPI：任何情况下都不卡住用户操作。

#![allow(non_snake_case)]

use cpui::{App, AppControl, Options, Style, Ui, Waker};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, SetForegroundWindow, ShowWindow, SW_RESTORE,
};

/// 控制台全局唯一标识。命名互斥体由内核持有，进程退出自动释放，
/// 比「枚举同名进程再杀掉」更可靠，也不会误杀其它程序。
const 单实例互斥体名: &str = "Local\\WechatAutoReplyConsole_SingleInstance";

/// 抢单实例锁。抢不到说明已有控制台在跑：激活它的窗口并返回 false，
/// 调用方应当直接退出，避免开出第二个窗口。
/// 返回的 Mutex 句柄必须一直持有到进程结束，所以由 main 保管。
unsafe fn 抢单实例锁() -> Result<Option<windows::Win32::Foundation::HANDLE>, String> {
    let 名称: Vec<u16> = 单实例互斥体名
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let 句柄 = CreateMutexW(None, true, windows::core::PCWSTR(名称.as_ptr()))
        .map_err(|e| format!("创建单实例互斥体失败: {e}"))?;
    let 已存在 = windows::Win32::Foundation::GetLastError() == ERROR_ALREADY_EXISTS;
    if 已存在 {
        let _ = CloseHandle(句柄);
        激活已有控制台窗口();
        Ok(None)
    } else {
        Ok(Some(句柄))
    }
}

/// 把已经存在的控制台窗口切到前台，方便用户找到它。
fn 激活已有控制台窗口() {
    unsafe {
        let 标题: Vec<u16> = "微信自动回复控制台"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let 句柄 = FindWindowW(None, windows::core::PCWSTR(标题.as_ptr()));
        if let Ok(h) = 句柄 {
            if !h.is_invalid() {
                let _ = ShowWindow(h, SW_RESTORE);
                let _ = SetForegroundWindow(h);
            }
        }
    }
}

// ============================================================
// 配置：窗口可读写的 env.yml 结构
// ============================================================

/// 窗口专用的配置结构。中转用的 `配置::运行配置` 字段更多，这里只关心登录页四项，
/// 其余字段用 #[serde(flatten)] 之外的默认策略保留——写回时不丢字段。
#[derive(Debug, Clone, Deserialize, Serialize)]
struct 窗口配置 {
    账号: String,
    密码: String,
    接口地址: String,
    #[serde(default = "默认MQTT地址")]
    MQTT地址: String,
    /// 可选的开发自签 CA 证书路径；生产留空，分发包不带任何证书
    #[serde(default)]
    CA证书路径: Option<String>,
    /// 保留 env.yml 里的其余字段，写回时原样带回去
    #[serde(flatten)]
    其余: serde_yaml::Mapping,
}

impl 窗口配置 {
    /// 构造 HTTP 客户端，按需加载开发 CA；留空时走系统/内置根证书。
    fn 构建客户端(&self, 超时: std::time::Duration) -> Result<reqwest::blocking::Client, String> {
        let mut 构建器 = reqwest::blocking::Client::builder().timeout(超时);
        if let Some(路径) = self
            .CA证书路径
            .as_deref()
            .map(str::trim)
            .filter(|值| !值.is_empty())
        {
            let 实际路径 = if std::path::Path::new(路径).is_absolute() {
                std::path::PathBuf::from(路径)
            } else {
                let 程序目录 = std::env::current_exe()
                    .ok()
                    .and_then(|程序| 程序.parent().map(std::path::Path::to_path_buf));
                let 候选 = 程序目录.as_ref().map(|目录| 目录.join(路径));
                match 候选 {
                    Some(候选) if 候选.exists() => 候选,
                    _ => std::env::current_dir()
                        .map(|目录| 目录.join(路径))
                        .unwrap_or_else(|_| std::path::PathBuf::from(路径)),
                }
            };
            let 字节 = std::fs::read(&实际路径)
                .map_err(|e| format!("读取 CA 证书 {} 失败: {e}", 实际路径.display()))?;
            let 证书 = reqwest::Certificate::from_pem(&字节)
                .map_err(|e| format!("解析开发 CA 证书失败: {e}"))?;
            构建器 = 构建器.add_root_certificate(证书);
        }
        构建器
            .build()
            .map_err(|e| format!("创建 HTTP 客户端失败: {e}"))
    }
}

fn 默认MQTT地址() -> String {
    "mqtt://127.0.0.1:1883".to_owned()
}

impl 窗口配置 {
    fn 读取(路径: &Path) -> Result<Self, String> {
        let 文本 = std::fs::read_to_string(路径).map_err(|e| format!("读取 env.yml 失败: {e}"))?;
        let 文本 = 文本.trim_start_matches('\u{feff}');
        serde_yaml::from_str(文本).map_err(|e| format!("解析 env.yml 失败: {e}"))
    }

    /// 原子写：先写临时文件再 rename，避免中转进程读到半截配置。
    fn 保存(&self, 路径: &Path) -> Result<(), String> {
        let 文本 = serde_yaml::to_string(self).map_err(|e| format!("序列化配置失败: {e}"))?;
        let 临时 = 路径.with_extension("yml.tmp");
        std::fs::write(&临时, 文本).map_err(|e| format!("写临时配置失败: {e}"))?;
        std::fs::rename(&临时, 路径).map_err(|e| format!("替换 env.yml 失败: {e}"))?;
        Ok(())
    }
}

// ============================================================
// 联系人：从 MCP 明文缓存库读取
// ============================================================

#[derive(Debug, Clone)]
struct 联系人 {
    微信标识: String,
    微信账号: String,
    昵称: String,
    备注: String,
    显示名: String,
    头像地址: String,
    类型: String,
    /// 后端是否已同步（对比式同步标记）
    已同步: bool,
}

impl 联系人 {
    fn 展示名(&self) -> &str {
        if !self.备注.is_empty() {
            &self.备注
        } else if !self.昵称.is_empty() {
            &self.昵称
        } else {
            &self.微信标识
        }
    }
}

/// 从缓存库读全量联系人。缓存库是解密后的明文 SQLite，只读打开。
fn 读本地联系人(程序目录: &Path) -> Result<Vec<联系人>, String> {
    let 缓存目录 = 程序目录
        .join("微信读取mcp")
        .join(".mcp_data")
        .join("db_cache");
    let 库路径 = std::fs::read_dir(&缓存目录)
        .map_err(|e| format!("打开缓存目录失败: {e}"))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.starts_with("contact") && n.ends_with(".db"))
                .unwrap_or(false)
        })
        .max_by_key(|p| p.metadata().and_then(|m| m.modified()).ok());

    let 库路径 = 库路径.ok_or_else(|| format!("找不到联系人缓存库: {}", 缓存目录.display()))?;
    let 连接 = Connection::open_with_flags(&库路径, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| format!("打开联系人缓存库失败: {e}"))?;

    let mut 语句 = 连接
        // local_type=1 且 verify_flag=0 才是微信「朋友」；local_type=3 是群聊成员，
        // 数量能到 4000+，早期只按 delete_flag 过滤会把它们全当个人显示出来。
        .prepare(
            "SELECT username, nick_name, remark, alias, big_head_url, small_head_url \
                  FROM contact WHERE delete_flag = 0 AND local_type = 1 AND verify_flag = 0 \
                  AND username NOT LIKE '%@chatroom' AND username NOT LIKE 'gh_%'",
        )
        .map_err(|e| format!("查询联系人失败: {e}"))?;
    let 行集 = 语句
        .query_map([], |行| {
            Ok((
                行.get::<_, String>(0)?,
                行.get::<_, Option<String>>(1)?.unwrap_or_default(),
                行.get::<_, Option<String>>(2)?.unwrap_or_default(),
                行.get::<_, Option<String>>(3)?.unwrap_or_default(),
                行.get::<_, Option<String>>(4)?.unwrap_or_default(),
                行.get::<_, Option<String>>(5)?.unwrap_or_default(),
            ))
        })
        .map_err(|e| format!("读取联系人失败: {e}"))?;

    let mut 结果 = Vec::new();
    for 行 in 行集 {
        let (用户名, 昵称, 备注, 微信号, 大图, 小图) =
            行.map_err(|e| format!("解析联系人失败: {e}"))?;
        // 微信内置系统号（文件传输助手、漂流瓶、QQ 邮箱提醒等）不是真人好友，
        // 它们的 local_type 也是 1，但不会出现在微信「朋友」列表里。
        if 是系统号(&用户名) {
            continue;
        }
        let 类型 = 判断类型(&用户名);
        let 显示名 = if !备注.is_empty() {
            备注.clone()
        } else if !昵称.is_empty() {
            昵称.clone()
        } else {
            用户名.clone()
        };
        结果.push(联系人 {
            微信标识: 用户名,
            微信账号: 微信号,
            昵称,
            备注,
            显示名,
            头像地址: if 大图.is_empty() { 小图 } else { 大图 },
            类型,
            已同步: false,
        });
    }

    // 个人在前、有备注的在前，方便用户优先选真人
    结果.sort_by(|a, b| {
        let a个人 = if a.类型 == "个人" { 0 } else { 1 };
        let b个人 = if b.类型 == "个人" { 0 } else { 1 };
        a个人
            .cmp(&b个人)
            .then_with(|| a.备注.is_empty().cmp(&b.备注.is_empty()))
            .then_with(|| a.展示名().cmp(b.展示名()))
    });
    Ok(结果)
}

fn 判断类型(用户名: &str) -> String {
    if 用户名.ends_with("@chatroom") {
        "群聊".to_owned()
    } else if 用户名.starts_with("gh_") {
        "公众号".to_owned()
    } else if 用户名.starts_with('@') || 是系统号(用户名) {
        "系统号".to_owned()
    } else {
        "个人".to_owned()
    }
}

/// 微信内置系统号的 wxid。这些账号 local_type=1、verify_flag=0，
/// 会和真人好友混在 contact 表里，但微信「朋友」列表里看不到。
fn 是系统号(用户名: &str) -> bool {
    matches!(
        用户名,
        "filehelper"
            | "medianote"
            | "floatbottle"
            | "qqmail"
            | "qmessage"
            | "notifymessage"
            | "weixin"
            | "tmessage"
            | "messageapp"
            | "wxid_backup"
            | "fmessage"
    )
}

// ============================================================
// HTTP：登录、查已同步联系人、同步
// ============================================================

#[derive(Debug, Deserialize)]
struct 登录响应 {
    #[serde(rename = "数据")]
    数据: 登录数据,
}
#[derive(Debug, Deserialize)]
struct 登录数据 {
    #[serde(rename = "访问令牌")]
    访问令牌: String,
}

#[derive(Debug, Serialize)]
struct 联系人上传 {
    #[serde(rename = "微信标识")]
    微信标识: String,
    #[serde(rename = "微信账号")]
    微信账号: String,
    #[serde(rename = "昵称")]
    昵称: String,
    #[serde(rename = "备注")]
    备注: String,
    #[serde(rename = "显示名")]
    显示名: String,
    #[serde(rename = "头像地址")]
    头像地址: String,
    #[serde(rename = "类型")]
    类型: String,
}

#[derive(Debug, Deserialize)]
struct 已同步响应 {
    #[serde(rename = "数据")]
    数据: Vec<已同步条目>,
}
#[derive(Debug, Deserialize)]
struct 已同步条目 {
    #[serde(rename = "微信标识")]
    微信标识: String,
}

fn 登录(配置: &窗口配置, 账号: &str, 密码: &str) -> Result<String, String> {
    let 接口地址 = 配置.接口地址.trim_end_matches('/');
    let 客户端 = 配置.构建客户端(std::time::Duration::from_secs(10))?;
    let 响应 = 客户端
        .post(format!("{接口地址}/auth/login"))
        .json(&serde_json::json!({"login_name": 账号, "password": 密码}))
        .send()
        .map_err(|e| format!("登录请求失败: {e}"))?;
    let 文本 = 响应.text().map_err(|e| format!("读取登录响应失败: {e}"))?;
    let 结果: 登录响应 =
        serde_json::from_str(&文本).map_err(|e| format!("解析登录响应失败: {e}（{文本}）"))?;
    if 结果.数据.访问令牌.is_empty() {
        return Err("登录未拿到令牌".to_owned());
    }
    Ok(结果.数据.访问令牌)
}

fn 查已同步(
    配置: &窗口配置, 令牌: &str
) -> Result<std::collections::HashSet<String>, String> {
    let 接口地址 = 配置.接口地址.trim_end_matches('/');
    let 客户端 = 配置.构建客户端(std::time::Duration::from_secs(15))?;
    let 文本 = 客户端
        .get(format!("{接口地址}/wechat/contacts"))
        .bearer_auth(令牌)
        .send()
        .map_err(|e| format!("查询联系人失败: {e}"))?
        .text()
        .map_err(|e| format!("读取联系人响应失败: {e}"))?;
    let 结果: 已同步响应 =
        serde_json::from_str(&文本).map_err(|e| format!("解析联系人响应失败: {e}"))?;
    Ok(结果.数据.into_iter().map(|x| x.微信标识).collect())
}

fn 上传联系人(
    配置: &窗口配置, 令牌: &str, 列表: &[联系人上传]
) -> Result<usize, String> {
    let 接口地址 = 配置.接口地址.trim_end_matches('/');
    let 客户端 = 配置.构建客户端(std::time::Duration::from_secs(60))?;
    let 文本 = 客户端
        .post(format!("{接口地址}/wechat/contacts"))
        .bearer_auth(令牌)
        .json(&serde_json::json!({"联系人列表": 列表}))
        .send()
        .map_err(|e| format!("同步请求失败: {e}"))?
        .text()
        .map_err(|e| format!("读取同步响应失败: {e}"))?;
    let 结果: serde_json::Value =
        serde_json::from_str(&文本).map_err(|e| format!("解析同步响应失败: {e}"))?;
    let 条数 = 结果
        .get("数据")
        .and_then(|d| d.get("同步条数"))
        .and_then(|n| n.as_u64())
        .unwrap_or(0) as usize;
    Ok(条数)
}

// ============================================================
// 中转进程管理
// ============================================================

struct 中转管理 {
    进程: Option<Child>,
    程序路径: PathBuf,
    工作目录: PathBuf,
}

impl 中转管理 {
    fn 新建(程序目录: &Path) -> Self {
        // 开发期 target 在纯英文路径，发布后 exe 与控制台同目录
        let 同目录exe = 程序目录.join("微信自动回复.exe");
        let 开发exe = PathBuf::from("C:/Users/cq/cargo-target-wechat/debug/微信自动回复.exe");
        let 程序路径 = if 同目录exe.exists() {
            同目录exe
        } else {
            开发exe
        };
        Self {
            进程: None,
            程序路径,
            工作目录: 程序目录.to_path_buf(),
        }
    }

    fn 存活(&mut self) -> bool {
        match self.进程.as_mut() {
            Some(p) => matches!(p.try_wait(), Ok(None)),
            None => false,
        }
    }

    fn 启动(&mut self) -> Result<u32, String> {
        if self.存活() {
            return Err("中转已在运行".to_owned());
        }
        let 子进程 = Command::new(&self.程序路径)
            .args(["中转", "env.yml"])
            .current_dir(&self.工作目录)
            .stdin(Stdio::null())
            .spawn()
            .map_err(|e| format!("启动中转失败: {e}"))?;
        let 编号 = 子进程.id();
        self.进程 = Some(子进程);
        Ok(编号)
    }

    fn 停止(&mut self) -> Result<(), String> {
        if let Some(mut p) = self.进程.take() {
            p.kill().map_err(|e| format!("停止中转失败: {e}"))?;
        }
        Ok(())
    }
}

// ============================================================
// 后台任务消息
// ============================================================

enum 后台消息 {
    登录完成(Result<String, String>),
    联系人加载完成(Result<Vec<联系人>, String>),
    同步完成(Result<usize, String>),
}

// ============================================================
// 应用状态机
// ============================================================

#[derive(Clone, Copy, PartialEq)]
enum 页面 {
    登录,
    主页,
}

struct 控制台 {
    页面: 页面,
    配置: 窗口配置,
    程序目录: PathBuf,
    配置文件路径: PathBuf,

    // 登录页输入
    输入账号: String,
    输入密码: String,
    输入接口: String,
    输入MQTT: String,
    提示: String,

    // 同步结果弹窗：后台完成后置文本，下一帧开一次弹窗
    同步结果: String,
    待弹出同步结果: bool,

    // 会话
    令牌: Option<String>,

    // 联系人
    联系人列表: Vec<联系人>,
    勾选: Vec<bool>,
    搜索词: String,
    加载中: bool,

    // 后台通道
    发送器: Sender<后台消息>,
    接收器: Receiver<后台消息>,
    唤醒器: Option<Waker>,

    // 中转管理
    中转: 中转管理,
}

impl 控制台 {
    fn 新建() -> Result<Self, String> {
        // 开发期 exe 在纯英文的 target 目录，配置却在源码目录，所以先找 exe 同目录，
        // 找不到再找当前工作目录（cargo run 会在项目目录启动）。发布后两者相同。
        let exe目录 = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| PathBuf::from("."));
        let 当前目录 = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let 候选 = [exe目录.join("env.yml"), 当前目录.join("env.yml")];
        let 配置文件路径 = 候选
            .iter()
            .find(|p| p.exists())
            .cloned()
            .ok_or_else(|| "找不到 env.yml（已查 exe 同目录与当前工作目录）".to_owned())?;
        let 程序目录 = 配置文件路径
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or(当前目录);
        let 配置 = 窗口配置::读取(&配置文件路径)?;
        let (发送器, 接收器) = mpsc::channel();

        let 输入账号 = 配置.账号.clone();
        let 输入密码 = 配置.密码.clone();
        let 输入接口 = 配置.接口地址.clone();
        let 输入MQTT = 配置.MQTT地址.clone();

        Ok(Self {
            页面: 页面::登录,
            配置,
            程序目录: 程序目录.clone(),
            配置文件路径,
            输入账号,
            输入密码,
            输入接口,
            输入MQTT,
            提示: String::new(),
            同步结果: String::new(),
            待弹出同步结果: false,
            令牌: None,
            联系人列表: Vec::new(),
            勾选: Vec::new(),
            搜索词: String::new(),
            加载中: false,
            发送器,
            接收器,
            唤醒器: None,
            中转: 中转管理::新建(&程序目录),
        })
    }

    /// 后台线程统一入口：干完活把结果发回主线程并唤醒界面。
    fn 派发后台<F>(&self, 任务: F)
    where
        F: FnOnce() -> 后台消息 + Send + 'static,
    {
        let 发送器 = self.发送器.clone();
        let 唤醒器 = self.唤醒器.clone();
        std::thread::spawn(move || {
            let 消息 = 任务();
            let _ = 发送器.send(消息);
            if let Some(w) = 唤醒器 {
                w.wake();
            }
        });
    }

    /// 处理这一帧收到的所有后台结果。
    fn 收后台结果(&mut self) {
        while let Ok(消息) = self.接收器.try_recv() {
            match 消息 {
                后台消息::登录完成(Ok(令牌)) => {
                    self.令牌 = Some(令牌);
                    self.提示 = "登录成功".to_owned();
                    self.页面 = 页面::主页;
                }
                后台消息::登录完成(Err(错误)) => {
                    self.提示 = format!("登录失败: {错误}");
                }
                后台消息::联系人加载完成(Ok(列表)) => {
                    self.勾选 = vec![false; 列表.len()];
                    self.联系人列表 = 列表;
                    self.加载中 = false;
                    self.提示 = format!("已加载 {} 个联系人", self.联系人列表.len());
                }
                后台消息::联系人加载完成(Err(错误)) => {
                    self.加载中 = false;
                    self.提示 = format!("加载联系人失败: {错误}");
                }
                后台消息::同步完成(Ok(条数)) => {
                    self.提示 = format!("同步成功 {条数} 条");
                    self.同步结果 = format!("同步成功，已上传 {条数} 条联系人。");
                    self.待弹出同步结果 = true;
                    self.加载中 = false;
                    // 同步后把勾中的标记为已同步
                    for (i, 选中) in self.勾选.iter().enumerate() {
                        if *选中 {
                            self.联系人列表[i].已同步 = true;
                        }
                    }
                }
                后台消息::同步完成(Err(错误)) => {
                    self.提示 = format!("同步失败: {错误}");
                    self.同步结果 = format!("同步失败：{错误}");
                    self.待弹出同步结果 = true;
                    self.加载中 = false;
                }
            }
        }
    }

    fn 保存配置(&mut self) {
        self.配置.账号 = self.输入账号.trim().to_owned();
        self.配置.密码 = self.输入密码.clone();
        self.配置.接口地址 = self.输入接口.trim().to_owned();
        self.配置.MQTT地址 = self.输入MQTT.trim().to_owned();
        match self.配置.保存(&self.配置文件路径) {
            Ok(()) => self.提示 = "配置已保存到 env.yml".to_owned(),
            Err(错误) => self.提示 = format!("保存配置失败: {错误}"),
        }
    }

    fn 触发登录(&mut self) {
        self.保存配置();
        let 账号 = self.输入账号.trim().to_owned();
        let 密码 = self.输入密码.clone();
        self.提示 = "正在登录…".to_owned();
        let 配置 = self.配置.clone();
        self.派发后台(move || 后台消息::登录完成(登录(&配置, &账号, &密码)));
    }

    fn 加载联系人(&mut self) {
        let Some(令牌) = self.令牌.clone() else {
            self.提示 = "请先登录".to_owned();
            return;
        };
        let 配置 = self.配置.clone();
        let 程序目录 = self.程序目录.clone();
        self.加载中 = true;
        self.提示 = "正在读取本地联系人…".to_owned();
        self.派发后台(move || {
            // 第一步：读本机缓存库
            let mut 列表 = match 读本地联系人(&程序目录) {
                Ok(列表) => 列表,
                Err(错误) => return 后台消息::联系人加载完成(Err(错误)),
            };
            // 第二步：查后端已同步的 wxid，做对比标记
            let 已同步 = match 查已同步(&配置, &令牌) {
                Ok(集合) => 集合,
                Err(错误) => return 后台消息::联系人加载完成(Err(错误)),
            };
            for 人 in &mut 列表 {
                人.已同步 = 已同步.contains(&人.微信标识);
            }
            后台消息::联系人加载完成(Ok(列表))
        });
    }

    fn 触发同步(&mut self) {
        let Some(令牌) = self.令牌.clone() else {
            self.同步结果 = "请先登录后再同步".to_owned();
            self.待弹出同步结果 = true;
            return;
        };
        let 配置 = self.配置.clone();
        let 待同步: Vec<联系人上传> = self
            .联系人列表
            .iter()
            .enumerate()
            .filter(|(i, _)| self.勾选.get(*i).copied().unwrap_or(false))
            .map(|(_, 人)| 联系人上传 {
                微信标识: 人.微信标识.clone(),
                微信账号: 人.微信账号.clone(),
                昵称: 人.昵称.clone(),
                备注: 人.备注.clone(),
                显示名: 人.显示名.clone(),
                头像地址: 人.头像地址.clone(),
                类型: 人.类型.clone(),
            })
            .collect();
        if 待同步.is_empty() {
            self.同步结果 = "请先勾选要同步的联系人".to_owned();
            self.待弹出同步结果 = true;
            return;
        }
        self.加载中 = true;
        self.提示 = format!("正在同步 {} 条…", 待同步.len());
        self.派发后台(move || 后台消息::同步完成(上传联系人(&配置, &令牌, &待同步)));
    }
}

impl App for 控制台 {
    fn update(&mut self, app: &mut AppControl<'_>) {
        if self.唤醒器.is_none() {
            self.唤醒器 = Some(app.waker());
        }
        self.收后台结果();
    }

    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.container(Style::column().p(24).gap(12))
            .children(|ui| match self.页面 {
                页面::登录 => self.画登录页(ui),
                页面::主页 => self.画主页(ui),
            });

        // 结果到达那一帧开一次弹窗；之后弹窗自己保持，直到用户确认/Esc。
        // 不能每帧都 open_dialog——那样会把用户刚关掉的弹窗又顶回来。
        if self.待弹出同步结果 {
            ui.open_dialog("同步结果");
            self.待弹出同步结果 = false;
        }
        ui.alert_dialog("同步结果", "同步结果")
            .description(self.同步结果.clone())
            .confirm("知道了");
    }
}

impl 控制台 {
    fn 画登录页(&mut self, ui: &mut Ui<'_>) {
        ui.heading("微信自动回复 · 控制台");
        ui.text("登录后可以同步微信联系人、管理中转服务");
        ui.container(Style::column().gap(8)).children(|ui| {
            ui.field("账号").children(|ui| {
                ui.text_input(&mut self.输入账号).placeholder("登录名");
            });
            ui.field("密码").children(|ui| {
                ui.text_input(&mut self.输入密码).placeholder("密码");
            });
            ui.field("API 接口地址").children(|ui| {
                ui.text_input(&mut self.输入接口)
                    .placeholder("http://127.0.0.1:8080/api/v1");
            });
            ui.field("MQTT 地址").children(|ui| {
                ui.text_input(&mut self.输入MQTT)
                    .placeholder("mqtt://127.0.0.1:1883");
            });
        });
        if ui.button("保存并登录").clicked() {
            self.触发登录();
        }
        if !self.提示.is_empty() {
            ui.text(&self.提示);
        }
    }

    fn 画主页(&mut self, ui: &mut Ui<'_>) {
        ui.heading("微信自动回复 · 控制台");
        ui.text("当前账号已在本地登录");

        // 中转进程管理
        ui.container(Style::row().gap(8)).children(|ui| {
            let 存活 = self.中转.存活();
            ui.text(format!(
                "中转服务：{}",
                if 存活 { "运行中" } else { "已停止" }
            ));
            if ui.button("启动中转").clicked() {
                match self.中转.启动() {
                    Ok(编号) => self.提示 = format!("中转已启动，进程 {编号}"),
                    Err(错误) => self.提示 = 错误,
                }
            }
            if ui.button("重启中转").clicked() {
                let _ = self.中转.停止();
                match self.中转.启动() {
                    Ok(编号) => self.提示 = format!("中转已重启，进程 {编号}"),
                    Err(错误) => self.提示 = 错误,
                }
            }
            if ui.button("关闭中转").clicked() {
                match self.中转.停止() {
                    Ok(()) => self.提示 = "中转已关闭".to_owned(),
                    Err(错误) => self.提示 = 错误,
                }
            }
        });

        // 联系人同步入口
        ui.container(Style::row().gap(8)).children(|ui| {
            if ui.button("同步微信联系人").clicked() {
                self.加载联系人();
            }
            ui.button("同步 QQ 联系人（暂未开放）").disabled(true);
        });

        // 联系人列表：虚拟列表 + 勾选
        if !self.联系人列表.is_empty() {
            ui.text(format!(
                "联系人（{}）：勾选后点「确认同步」，只增不删",
                self.联系人列表.len()
            ));
            ui.container(Style::row().gap(8)).children(|ui| {
                ui.text_input(&mut self.搜索词)
                    .w(180)
                    .placeholder("搜索备注/昵称/wxid");
                if ui.button("确认同步选中").clicked() {
                    self.触发同步();
                }
            });
        }

        // 虚拟列表的「行数」必须等于真正要显示的行数。搜索不能靠 if 跳过绘制——
        // 那样行高、滚动位置仍按全部 535 行算，匹配项落在可视区外时就一行都看不到，
        // 表现成「搜索失效」。正确做法：先过滤出命中项的原始下标，用命中数当列表行数。
        let 词 = self.搜索词.trim();
        let 命中下标: Vec<usize> = self
            .联系人列表
            .iter()
            .enumerate()
            .filter(|(_, 人)| {
                词.is_empty()
                    || 人.展示名().contains(词)
                    || 人.微信标识.contains(词)
                    || 人.昵称.contains(词)
                    || 人.备注.contains(词)
            })
            .map(|(序, _)| 序)
            .collect();
        let 总数 = 命中下标.len();
        if 总数 > 0 {
            // 虚拟列表必须有自己的高度约束，否则每行算出来是 0 高，
            // 标题和按钮都画出来了但一行都不显示（勾选自然点不到）。
            // 父容器是自适应高度，用 .fill()/.percent() 都会拿到 0，只能写固定值。
            // 窗口 960x640，列表占一半约 320；上方还有标题/中转/按钮，取 300 稳。
            ui.list(总数).row_height(28).h(300).show(|ui, 行| {
                let 原序 = 命中下标[行];
                let 人 = &self.联系人列表[原序];
                let 状态 = if 人.已同步 {
                    "已同步"
                } else {
                    "未同步"
                };
                ui.checkbox(
                    &mut self.勾选[原序],
                    format_args!("{}  [{}]  {}", 人.展示名(), 状态, 人.类型),
                );
            });
        } else if !self.联系人列表.is_empty() {
            ui.text("没有匹配的联系人");
        }

        if !self.提示.is_empty() {
            ui.text(&self.提示);
        }
    }
}

fn main() -> Result<(), cpui::Error> {
    // 自检模式：不启动 GUI，只验证 env.yml 读取与联系人缓存库读取，供联调排查
    if std::env::args().any(|参数| 参数 == "--检查") {
        return 自检();
    }
    // 联调模式：跑一遍登录→查已同步→上传，验证同步链路（只传第一条，便于清理）
    if std::env::args().any(|参数| 参数 == "--联调") {
        return 联调自检();
    }

    // 单实例：已有控制台在跑就激活它并退出自己，绝不开第二个窗口。
    // 句柄保存在 _锁 里直到 main 结束，中途不能 drop，否则锁会提前释放。
    let _锁 = match unsafe { 抢单实例锁() } {
        Ok(Some(句柄)) => 句柄,
        Ok(None) => {
            println!("控制台已在运行，已激活已有窗口。");
            return Ok(());
        }
        Err(错误) => {
            eprintln!("单实例检查失败: {错误}");
            return Ok(());
        }
    };

    let 控制台 = match 控制台::新建() {
        Ok(控制台) => 控制台,
        Err(错误) => {
            eprintln!("控制台启动失败: {错误}");
            std::process::exit(1);
        }
    };
    cpui::run(Options::new("微信自动回复控制台").size(960, 640), 控制台)
}

/// 自检：打印配置与本地联系人数量，验证窗口依赖的两条数据链都通。
fn 自检() -> Result<(), cpui::Error> {
    let exe目录 = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."));
    let 当前目录 = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let 配置路径 = [exe目录.join("env.yml"), 当前目录.join("env.yml")]
        .into_iter()
        .find(|p| p.exists())
        .expect("找不到 env.yml");
    let 程序目录 = 配置路径.parent().unwrap().to_path_buf();

    let 配置 = 窗口配置::读取(&配置路径).expect("读取 env.yml 失败");
    println!(
        "账号={} 接口={} MQTT={}",
        配置.账号, 配置.接口地址, 配置.MQTT地址
    );

    // 验证写回不丢字段：序列化再反序列化，确认其余字段（Python路径/MCP目录等）都在
    let 往返文本 = serde_yaml::to_string(&配置).expect("序列化配置失败");
    let 往返配置: 窗口配置 = serde_yaml::from_str(&往返文本).expect("反序列化配置失败");
    let 关键字段 = [
        "MCP目录",
        "MCP数据目录",
        "Python路径",
        "刷新间隔秒",
        "监听会话",
        "模拟微信消息",
    ];
    let 缺失: Vec<&str> = 关键字段
        .iter()
        .filter(|键| {
            !往返配置
                .其余
                .contains_key(serde_yaml::Value::String(键.to_string()))
        })
        .copied()
        .collect();
    if 缺失.is_empty() {
        println!("配置往返校验：其余 {} 个字段全部保留", 关键字段.len());
    } else {
        println!("配置往返校验失败，丢失字段: {缺失:?}");
    }

    match 读本地联系人(&程序目录) {
        Ok(列表) => {
            let 个人 = 列表.iter().filter(|人| 人.类型 == "个人").count();
            println!("本地联系人={} 其中个人={}", 列表.len(), 个人);
            for 人 in 列表.iter().take(3) {
                println!(
                    "  展示名={} wxid={} 微信号={}",
                    人.展示名(),
                    人.微信标识,
                    人.微信账号
                );
            }
        }
        Err(错误) => println!("读联系人失败: {错误}"),
    }
    Ok(())
}

/// 联调自检：复用 GUI 按钮调用的同一批函数，跑通登录→查已同步→上传一条。
/// 只传第一条个人联系人，验证后由外部清理，不污染数据。
fn 联调自检() -> Result<(), cpui::Error> {
    let 当前目录 = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let 配置路径 = [当前目录.join("env.yml")]
        .into_iter()
        .find(|p| p.exists())
        .expect("请在项目目录运行，找不到 env.yml");
    let 程序目录 = 配置路径.parent().unwrap().to_path_buf();
    let 配置 = 窗口配置::读取(&配置路径).expect("读取配置失败");

    let 令牌 = 登录(&配置, &配置.账号, &配置.密码).expect("登录失败");
    println!("登录成功，令牌长度 {}", 令牌.len());

    let 列表 = 读本地联系人(&程序目录).expect("读联系人失败");
    let 已同步 = 查已同步(&配置, &令牌).expect("查已同步失败");
    println!("本地联系人 {}，后端已同步 {}", 列表.len(), 已同步.len());

    let 目标 = 列表
        .iter()
        .find(|人| 人.类型 == "个人" && !已同步.contains(&人.微信标识))
        .expect("没有可同步的联系人");
    println!("试同步：{} / {}", 目标.展示名(), 目标.微信标识);

    let 上传 = [联系人上传 {
        微信标识: 目标.微信标识.clone(),
        微信账号: 目标.微信账号.clone(),
        昵称: 目标.昵称.clone(),
        备注: 目标.备注.clone(),
        显示名: 目标.显示名.clone(),
        头像地址: 目标.头像地址.clone(),
        类型: 目标.类型.clone(),
    }];
    let 条数 = 上传联系人(&配置, &令牌, &上传).expect("上传失败");
    println!("同步成功 {条数} 条");

    let 复核 = 查已同步(&配置, &令牌).expect("复核失败");
    println!(
        "复核：{} 已在后端 = {}",
        目标.微信标识,
        复核.contains(&目标.微信标识)
    );
    println!("请手动删除测试联系人：{}", 目标.微信标识);
    Ok(())
}
