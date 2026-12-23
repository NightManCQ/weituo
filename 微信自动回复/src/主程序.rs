//! 微信自动发送程序（Windows，纯用户态 UI 自动化）
//!
//! 安全边界：
//!   仅使用标准 Win32 用户态 API —— 窗口枚举/激活、剪贴板、keybd_event 按键、GDI 截图。
//!   不使用 Hook、不使用 DLL 注入、不读写目标进程内存、不修改微信客户端。
//!   行为等价于人手在微信里「搜索联系人 -> 粘贴消息 -> 回车发送」。
//!
//! 子命令：
//!   探测                                                     探测窗口
//!   状态                                                     检测登录态/焦点/会话（供脚本判断）
//!   发送 <联系人> <消息> [--预演]                             发送单条
//!   批量 <联系人> <文件> [--间隔 秒] [--预演]                  内置批量（不推荐，用脚本替代）
//!   打开 <联系人>                                            仅打开会话
//!   快速 <消息> [--预演]                                      会话已打开时快速发送（校验登录态）
//!   服务 [--端口 8765]                                       启动本地 HTTP 接口（供脚本层调用）
//!   中转 [env.yml]                                           微信中转：读消息上报后端、把回复发回微信
//!
//! 两种使用方式：CLI 子命令 或 本地 HTTP（127.0.0.1）。功能层只提供原子能力，
//! 白名单/编排/风控测试等逻辑一律在独立脚本层实现，不写在本目录。

#[path = "中转.rs"]
mod 中转;
#[path = "媒体导出.rs"]
mod 媒体导出;
#[path = "实例.rs"]
mod 实例;
#[path = "微信读取.rs"]
mod 微信读取;
#[path = "语音导出.rs"]
mod 语音导出;
#[path = "配置.rs"]
mod 配置;

use std::ffi::OsString;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::windows::ffi::OsStringExt;
use std::ptr::null_mut;
use std::thread::sleep;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{BOOL, HANDLE, HWND, LPARAM, RECT};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};

/// CF_UNICODETEXT = 13
const 剪贴板文本格式: u32 = 13;
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateDCW, DeleteDC, DeleteObject,
    GetDIBits, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, SRCCOPY,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    keybd_event, KEYBD_EVENT_FLAGS, VK_CONTROL, VK_F, VK_RETURN, VK_V,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, EnumWindows, GetClassNameW, GetForegroundWindow, GetSystemMetrics,
    GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
    SetForegroundWindow, ShowWindow, SM_CXSCREEN, SM_CYSCREEN, SW_RESTORE, WNDENUMPROC,
};

// ============================================================
// 基础工具
// ============================================================

pub(crate) fn 宽缓冲转字符串(缓冲: &[u16]) -> String {
    let 长度 = 缓冲
        .iter()
        .position(|&字符| 字符 == 0)
        .unwrap_or(缓冲.len());
    OsString::from_wide(&缓冲[..长度])
        .to_string_lossy()
        .into_owned()
}

fn 按进程号取进程名(目标进程号: u32) -> String {
    unsafe {
        let Ok(快照) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return String::new();
        };
        let mut 表项 = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut 当前 = Process32FirstW(快照, &mut 表项);
        while 当前.is_ok() {
            if 表项.th32ProcessID == 目标进程号 {
                let _ = CloseHandle(快照);
                return 宽缓冲转字符串(&表项.szExeFile);
            }
            当前 = Process32NextW(快照, &mut 表项);
        }
        let _ = CloseHandle(快照);
    }
    String::new()
}

/// 找到微信聊天主窗所属的进程编号。
///
/// 上游微信读取 MCP 是靠 tasklist 找微信进程的，有些环境下它枚举不到别的进程
/// （实测从子进程里跑 tasklist 只能看到几十个进程），这时把主窗进程编号通过
/// `--pid` 直接告诉它，它就能跳过 tasklist 去扫这个进程。
pub(crate) fn 查找微信主进程编号() -> Option<u32> {
    let 全部窗口 = 枚举全部窗口();
    let 主窗 = 全部窗口.iter().find(|窗口| {
        是否微信进程(&窗口.进程名)
            && 窗口.可见
            && 窗口.类名.starts_with("Qt")
            && 窗口.类名.contains("QWindowIcon")
    });
    主窗.map(|窗口| 窗口.进程号)
}

#[derive(Debug, Clone)]
struct 窗口信息 {
    句柄: HWND,
    进程号: u32,
    类名: String,
    标题: String,
    矩形: RECT,
    进程名: String,
    可见: bool,
}

impl 窗口信息 {
    fn 宽(&self) -> i32 {
        self.矩形.right - self.矩形.left
    }
    fn 高(&self) -> i32 {
        self.矩形.bottom - self.矩形.top
    }
}

fn 枚举全部窗口() -> Vec<窗口信息> {
    let mut 结果: Vec<窗口信息> = Vec::new();
    unsafe extern "system" fn 回调(窗口句柄: HWND, 参数: LPARAM) -> BOOL {
        let 列表 = unsafe { &mut *(参数.0 as *mut Vec<窗口信息>) };
        let mut 类名缓冲 = [0u16; 256];
        let 类名长度 = unsafe { GetClassNameW(窗口句柄, &mut 类名缓冲) };
        if 类名长度 <= 0 {
            return BOOL(1);
        }
        let mut 标题缓冲 = [0u16; 512];
        let _标题长度 = unsafe { GetWindowTextW(窗口句柄, &mut 标题缓冲) };
        let mut 进程号 = 0u32;
        unsafe { GetWindowThreadProcessId(窗口句柄, Some(&mut 进程号)) };
        let mut 矩形 = RECT::default();
        let _ = unsafe { GetWindowRect(窗口句柄, &mut 矩形) };
        列表.push(窗口信息 {
            句柄: 窗口句柄,
            进程号,
            类名: 宽缓冲转字符串(&类名缓冲),
            标题: 宽缓冲转字符串(&标题缓冲),
            矩形,
            进程名: 按进程号取进程名(进程号),
            可见: unsafe { IsWindowVisible(窗口句柄) }.as_bool(),
        });
        BOOL(1)
    }
    let 回调指针: WNDENUMPROC = Some(回调);
    let _ = unsafe {
        EnumWindows(回调指针, LPARAM(&mut 结果 as *mut Vec<窗口信息> as isize))
    };
    结果
}

fn 是否微信进程(进程名: &str) -> bool {
    let 小写 = 进程名.to_ascii_lowercase();
    小写 == "weixin.exe" || 小写 == "wechat.exe"
}

fn 读取窗口标题(句柄: HWND) -> String {
    let mut 缓冲 = [0u16; 512];
    let 长度 = unsafe { GetWindowTextW(句柄, &mut 缓冲) };
    if 长度 <= 0 {
        String::new()
    } else {
        宽缓冲转字符串(&缓冲)
    }
}

// ============================================================
// 截图内容分析（与窗口尺寸/缩放无关）
// ============================================================

/// 抓取窗口客户区并返回微信绿像素占比（0.0-1.0）
/// 实测判据：已登录聊天界面微信绿气泡约 8%，未登录二维码窗为 0%
/// 截图像素特征：微信绿=微信绿占比，深色=深色占比
#[derive(Debug, Clone, Copy)]
struct 屏幕特征 {
    微信绿: f64,
    深色: f64,
}

fn 采集屏幕特征(句柄: HWND, 是否置前: bool) -> Result<屏幕特征, String> {
    // 截图前确保窗口在前台，否则抓到的是遮挡它的其他窗口内容
    if 是否置前 && unsafe { GetForegroundWindow() } != 句柄 {
        let _ = unsafe { ShowWindow(句柄, SW_RESTORE) };
        let _ = unsafe { BringWindowToTop(句柄) };
        let _ = unsafe { SetForegroundWindow(句柄) };
        sleep(Duration::from_millis(350));
    }

    let mut 矩形 = RECT::default();
    if unsafe { GetWindowRect(句柄, &mut 矩形) }.is_err() {
        return Err("GetWindowRect 失败".into());
    }
    let 宽 = (矩形.right - 矩形.left).max(1);
    let 高 = (矩形.bottom - 矩形.top).max(1);

    unsafe {
        let 屏幕设备 = CreateDCW(windows::core::w!("DISPLAY"), None, None, None);
        if 屏幕设备.0.is_null() {
            return Err("CreateDCW 失败".into());
        }
        let 内存设备 = CreateCompatibleDC(屏幕设备);
        if 内存设备.0.is_null() {
            let _ = DeleteDC(屏幕设备);
            return Err("CreateCompatibleDC 失败".into());
        }
        let 位图 = CreateCompatibleBitmap(屏幕设备, 宽, 高);
        if 位图.0.is_null() {
            let _ = DeleteDC(内存设备);
            let _ = DeleteDC(屏幕设备);
            return Err("CreateCompatibleBitmap 失败".into());
        }
        let 原对象 = SelectObject(内存设备, 位图);
        if BitBlt(
            内存设备,
            0,
            0,
            宽,
            高,
            屏幕设备,
            矩形.left,
            矩形.top,
            SRCCOPY,
        )
        .is_err()
        {
            let _ = SelectObject(内存设备, 原对象);
            let _ = DeleteObject(位图);
            let _ = DeleteDC(内存设备);
            let _ = DeleteDC(屏幕设备);
            return Err("BitBlt 失败".into());
        }

        let mut 位图信息 = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: 宽,
                biHeight: -高,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                biSizeImage: 0,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            },
            bmiColors: [Default::default(); 1],
        };
        let 行跨度 = ((宽 * 4 + 3) / 4) * 4;
        let mut 像素 = vec![0u8; (行跨度 * 高) as usize];
        let 读取行数 = GetDIBits(
            内存设备,
            位图,
            0,
            高 as u32,
            Some(像素.as_mut_ptr() as *mut core::ffi::c_void),
            &mut 位图信息,
            DIB_RGB_COLORS,
        );
        let _ = SelectObject(内存设备, 原对象);
        let _ = DeleteObject(位图);
        let _ = DeleteDC(内存设备);
        let _ = DeleteDC(屏幕设备);
        if 读取行数 == 0 {
            return Err("GetDIBits 失败".into());
        }

        // BITMAPINFOHEADER 是顶行优先（biHeight 为负），BGRA 排列
        let mut 总数 = 0u64;
        let mut 绿色数 = 0u64;
        let mut 深色数 = 0u64;
        let 步长 = 2i32; // 每 2 像素采样
        let mut 纵 = 0i32;
        while 纵 < 高 {
            let 行偏移 = (纵 as usize) * (行跨度 as usize);
            let mut 横 = 0i32;
            while 横 < 宽 {
                let 偏移 = 行偏移 + (横 as usize) * 4;
                if 偏移 + 2 < 像素.len() {
                    let 蓝 = 像素[偏移] as i32;
                    let 绿 = 像素[偏移 + 1] as i32;
                    let 红 = 像素[偏移 + 2] as i32;
                    总数 += 1;
                    // 微信绿气泡 #95EC69: 绿 明显大于 红 和 蓝
                    if 绿 > 170 && (绿 - 红) > 40 && (绿 - 蓝) > 40 {
                        绿色数 += 1;
                    }
                    // 深色像素（二维码黑块/深色遮罩）
                    if 红 < 60 && 绿 < 60 && 蓝 < 60 {
                        深色数 += 1;
                    }
                }
                横 += 步长;
            }
            纵 += 步长;
        }
        if 总数 == 0 {
            return Ok(屏幕特征 {
                微信绿: 0.0,
                深色: 0.0,
            });
        }
        Ok(屏幕特征 {
            微信绿: 绿色数 as f64 / 总数 as f64,
            深色: 深色数 as f64 / 总数 as f64,
        })
    }
}

// ============================================================
// 登录态识别（核心）
// ============================================================

/// 登录态判定依据（与窗口尺寸/缩放无关，基于截图内容 + 窗口数量）：
///   已登录聊天界面：1 个可见 Qt 窗，且微信绿气泡占比 > 1%（实测约 8%）
///   未登录二维码窗：1 个可见 Qt 窗，微信绿占比 = 0%
///   风控下线：多个可见 Qt 窗（二维码 + 异常提醒）
/// 注：若聊天界面恰好没有绿色气泡（如空会话），退回尺寸辅助判断（>500x600 视为大窗）
#[derive(Debug, PartialEq, Clone, Copy)]
enum 登录状态 {
    已登录, // 已登录，可发送
    未登录, // 未登录（二维码窗）
    风控,   // 风控/异常提醒（多窗口）
    无窗口, // 微信未运行
}

impl 登录状态 {
    /// 对外名称（中文，CLI/HTTP 输出用）
    fn 对外名称(&self) -> &'static str {
        match self {
            登录状态::已登录 => "已登录",
            登录状态::未登录 => "未登录",
            登录状态::风控 => "风控",
            登录状态::无窗口 => "无窗口",
        }
    }
}

/// 识别方式（按风险从低到高）：
///   窗口数量  —— 只看窗口数量，零截屏（识别风控/无窗口，永远最先执行）
///   几何      —— 看窗口尺寸/相对屏幕占比，零截屏（默认判定登录/未登录）
///   屏幕颜色  —— GDI 全屏截图+颜色分析，高风险（低频轮换/兜底）
#[derive(Debug, PartialEq, Clone, Copy)]
enum 识别方式 {
    窗口数量,
    几何,
    屏幕颜色,
}

impl 识别方式 {
    /// 对外名称（中文，CLI/HTTP 输出用）
    fn 名称(&self) -> &'static str {
        match self {
            识别方式::窗口数量 => "窗口数量",
            识别方式::几何 => "几何",
            识别方式::屏幕颜色 => "屏幕颜色",
        }
    }
}

#[derive(Debug)]
struct 微信状态 {
    状态: 登录状态,
    主窗句柄: Option<HWND>, // 聊天主窗句柄（仅已登录时有）
    可见窗口数: usize,      // 可见微信窗口数
    有焦点: bool,           // 微信主窗是否有焦点
    详情: String,           // 人类可读说明
    判定方式: 识别方式,     // 本次判定实际使用的方式（供日志观察轮换）
}

// ---- 机器自适应校准 ----
// 校准文件 .校准 存两台状态的实际绿色占比，阈值取中点。
// 每台机器/每种缩放各校准一次，之后判断用该机器自己的阈值，彻底摆脱尺寸假设。

#[derive(Debug, Clone, Copy)]
struct 校准数据 {
    登录深色: Option<f64>,   // 已登录界面深色占比（实测约 0.11）
    未登录深色: Option<f64>, // 未登录二维码窗深色占比（实测约 0.48）
    登录绿色: Option<f64>,   // 参考值
    // 零风险几何基线：记录本机两态的窗口"面积占屏幕比例"（与缩放/DPI无关）
    登录面积: Option<f64>,   // 已登录主窗面积/屏幕面积（实测约 0.16）
    未登录面积: Option<f64>, // 二维码窗面积/屏幕面积（实测约 0.03）
}

fn 校准文件路径() -> std::path::PathBuf {
    let 可执行文件 = std::env::current_exe().unwrap_or_else(|_| std::path::PathBuf::from("."));
    可执行文件
        .parent()
        .unwrap_or(std::path::Path::new("."))
        .join(".校准")
}

fn 读取校准数据() -> 校准数据 {
    let mut 校准 = 校准数据 {
        登录深色: None,
        未登录深色: None,
        登录绿色: None,
        登录面积: None,
        未登录面积: None,
    };
    if let Ok(内容) = std::fs::read_to_string(校准文件路径()) {
        for 行 in 内容.lines() {
            let mut 迭代 = 行.splitn(2, '=');
            let 键 = 迭代.next().unwrap_or("").trim();
            let 值 = 迭代.next().unwrap_or("").trim();
            if let Ok(数值) = 值.parse::<f64>() {
                match 键 {
                    "已登录深色" => 校准.登录深色 = Some(数值),
                    "未登录深色" => 校准.未登录深色 = Some(数值),
                    "已登录绿色" => 校准.登录绿色 = Some(数值),
                    "已登录面积" => 校准.登录面积 = Some(数值),
                    "未登录面积" => 校准.未登录面积 = Some(数值),
                    _ => {}
                }
            }
        }
    }
    校准
}

/// 零风险几何判据：窗口面积 / 屏幕面积（与窗口缩放、DPI、分辨率无关）
fn 窗口面积占比(句柄: HWND) -> f64 {
    let mut 矩形 = RECT::default();
    if unsafe { GetWindowRect(句柄, &mut 矩形) }.is_err() {
        return 0.0;
    }
    let 宽 = (矩形.right - 矩形.left).max(1) as f64;
    let 高 = (矩形.bottom - 矩形.top).max(1) as f64;
    let 屏宽 = unsafe { GetSystemMetrics(SM_CXSCREEN) }.max(1) as f64;
    let 屏高 = unsafe { GetSystemMetrics(SM_CYSCREEN) }.max(1) as f64;
    (宽 * 高) / (屏宽 * 屏高)
}

/// 面积占比阈值：优先用本机两态校准的中点；没有则用经验值。
/// 实测：登录主窗约 0.16，二维码窗约 0.03 → 经验中点约 0.08（8% 屏幕面积）
fn 面积阈值() -> f64 {
    let 校准 = 读取校准数据();
    match (校准.登录面积, 校准.未登录面积) {
        (Some(登录), Some(未登录)) => (登录 + 未登录) / 2.0,
        (Some(登录), None) => 登录 * 0.5,
        (None, Some(未登录)) => 未登录 * 2.0,
        (None, None) => 0.08,
    }
}

/// 轮换计数：每 N 次状态查询才用一次高风险截图；其余都用零风险几何判定。
/// 计数存文件，跨进程（脚本每次调用都是新进程）也能轮换。
fn 轮换计数路径() -> std::path::PathBuf {
    校准文件路径()
        .parent()
        .unwrap_or(std::path::Path::new("."))
        .join(".轮换计数")
}

fn 下一次识别方式() -> 识别方式 {
    let 路径 = 轮换计数路径();
    let mut 计数: u64 = std::fs::read_to_string(&路径)
        .ok()
        .and_then(|文本| 文本.trim().parse().ok())
        .unwrap_or(0);
    计数 = 计数.wrapping_add(1);
    let _ = std::fs::write(&路径, 计数.to_string());
    // 每 8 次调用用一次截图（可被 --识别方式 强制覆盖）
    if 计数 % 8 == 0 {
        识别方式::屏幕颜色
    } else {
        识别方式::几何
    }
}

/// 深色占比阈值：优先用两次校准的中点；只有登录态数据用其1.5倍；都没有用默认 0.25
/// 深色 < 阈值 => 已登录（浅色聊天界面）；>= 阈值 => 未登录（二维码黑块）
fn 深色阈值() -> f64 {
    let 校准 = 读取校准数据();
    match (校准.登录深色, 校准.未登录深色) {
        (Some(登录), Some(未登录)) => (登录 + 未登录) / 2.0,
        (Some(登录), None) => 登录 * 1.5,
        (None, Some(未登录)) => 未登录 * 0.6,
        (None, None) => 0.25,
    }
}

/// 校准命令：校准 已登录 | 未登录
/// 采集当前窗口像素特征并保存，作为该机器的判定基线（每台机器各跑一次）
fn 执行校准(类型: &str) -> Result<(), String> {
    if 类型 != "已登录" && 类型 != "未登录" {
        return Err("用法: 校准 已登录 | 未登录".into());
    }
    let 自有窗口 = 枚举全部窗口();
    let 主窗列表: Vec<&窗口信息> = 自有窗口
        .iter()
        .filter(|窗口| {
            是否微信进程(&窗口.进程名)
                && 窗口.可见
                && 窗口.类名.starts_with("Qt")
                && 窗口.类名.contains("QWindowIcon")
        })
        .collect();
    if 主窗列表.len() != 1 {
        return Err(format!(
            "期望 1 个可见微信主窗口，实际 {} 个（工具浮窗已排除）。请在'{}'状态下校准。",
            主窗列表.len(),
            类型
        ));
    }
    let 句柄 = 主窗列表[0].句柄;
    // 几何基线（零风险）：无论哪种校准都记录窗口面积占比
    let 面积 = 窗口面积占比(句柄);
    // 截图基线（高风险）：仅带 --截图 时采集；几何模式不截图
    let 是否截图 = std::env::args().any(|参数| 参数 == "--截图");
    let mut 校准 = 读取校准数据();
    match 类型 {
        "已登录" => {
            校准.登录面积 = Some(面积);
            if 是否截图 {
                let 特征 = 采集屏幕特征(句柄, true)?;
                校准.登录深色 = Some(特征.深色);
                校准.登录绿色 = Some(特征.微信绿);
                println!(
                    "已采集截图基线: 深色={:.3}%, 微信绿={:.3}%",
                    特征.深色 * 100.0,
                    特征.微信绿 * 100.0
                );
            }
        }
        "未登录" => {
            校准.未登录面积 = Some(面积);
            if 是否截图 {
                let 特征 = 采集屏幕特征(句柄, true)?;
                校准.未登录深色 = Some(特征.深色);
                println!("已采集截图基线: 深色={:.3}%", 特征.深色 * 100.0);
            }
        }
        _ => unreachable!(),
    }
    let 文本 = format!(
        "# 微信登录态校准（自动生成，每台机器一份）\n\
         # 面积占比：登录主窗约0.16，二维码窗约0.03；判定阈值取中点\n\
         # 深色占比：登录态约0.11，二维码窗约0.48（仅 --截图 模式采集）\n\
         已登录面积={}\n未登录面积={}\n\
         已登录深色={}\n未登录深色={}\n已登录绿色={}\n",
        校准.登录面积.map(|值| 值.to_string()).unwrap_or_default(),
        校准.未登录面积.map(|值| 值.to_string()).unwrap_or_default(),
        校准.登录深色.map(|值| 值.to_string()).unwrap_or_default(),
        校准.未登录深色.map(|值| 值.to_string()).unwrap_or_default(),
        校准.登录绿色.map(|值| 值.to_string()).unwrap_or_default(),
    );
    std::fs::write(校准文件路径(), 文本).map_err(|错误| format!("写校准文件失败: {错误:?}"))?;
    println!(
        "已校准 '{类型}': 窗口面积占比={:.4}（{:.2}% 屏幕）",
        面积,
        面积 * 100.0
    );
    println!(
        "当前面积判定阈值={:.4}（面积低于此值=二维码窗/未登录）",
        面积阈值()
    );
    println!("校准文件: {:?}", 校准文件路径());
    Ok(())
}

/// 全局：强制指定识别方式（--识别方式 几何|屏幕|自动），None=自动轮换
static 强制识别方式: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(255);
// 255=自动, 0=窗口数量, 1=几何, 2=屏幕颜色

fn 设置强制识别方式(名称: &str) {
    let 编码 = match 名称 {
        "窗口数量" => 0,
        "几何" => 1,
        "屏幕颜色" | "屏幕" => 2,
        _ => 255,
    };
    强制识别方式.store(编码, std::sync::atomic::Ordering::Relaxed);
}

fn 检测状态() -> 微信状态 {
    let mut 全部窗口: Vec<窗口信息> = 枚举全部窗口()
        .into_iter()
        .filter(|窗口| 是否微信进程(&窗口.进程名))
        .collect();

    // 微信最小化时，Windows 把窗口矩形挪到屏幕外（-25600），面积占比失真到 0.18%，
    // 几何判定会误报「未登录二维码窗」并拒绝发送。发送本来就要激活窗口，
    // 所以先恢复最小化的主窗，再重新枚举拿真实尺寸。
    let 最小化主窗: Vec<HWND> = 全部窗口
        .iter()
        .filter(|窗口| {
            窗口.可见
                && 窗口.类名.starts_with("Qt")
                && 窗口.类名.contains("QWindowIcon")
                && unsafe { IsIconic(窗口.句柄) }.as_bool()
        })
        .map(|窗口| 窗口.句柄)
        .collect();
    if !最小化主窗.is_empty() {
        for 句柄 in 最小化主窗 {
            let _ = unsafe { ShowWindow(句柄, SW_RESTORE) };
        }
        sleep(Duration::from_millis(300));
        全部窗口 = 枚举全部窗口()
            .into_iter()
            .filter(|窗口| 是否微信进程(&窗口.进程名))
            .collect();
    }

    // 只把"主窗类型"纳入判断：Qt 类名里含 QWindowIcon 的才是聊天主窗/登录二维码窗/风控提醒窗。
    // QWindowToolSaveBits 等是联系人资料卡、截图浮窗等工具窗口，正常聊天时会弹出，
    // 绝不能算进风控窗口数（否则一打开某人的资料卡就被误判为风控）。
    let 主窗列表: Vec<&窗口信息> = 全部窗口
        .iter()
        .filter(|窗口| {
            窗口.可见 && 窗口.类名.starts_with("Qt") && 窗口.类名.contains("QWindowIcon")
        })
        .collect();

    let 工具窗数 = 全部窗口
        .iter()
        .filter(|窗口| {
            窗口.可见 && 窗口.类名.starts_with("Qt") && !窗口.类名.contains("QWindowIcon")
        })
        .count();

    // ====== L0 零风险：窗口数量（永远最先执行，绝不截屏）======
    if 主窗列表.is_empty() {
        return 微信状态 {
            状态: 登录状态::无窗口,
            主窗句柄: None,
            可见窗口数: 0,
            有焦点: false,
            详情: format!(
                "未发现可见的微信主窗口（微信未运行或最小化到托盘）；工具浮窗 {工具窗数} 个"
            ),
            判定方式: 识别方式::窗口数量,
        };
    }

    let 主窗数 = 主窗列表.len();
    if 主窗数 > 1 {
        let 描述 = 主窗列表
            .iter()
            .map(|窗口| {
                format!(
                    "'{}' {}x{} [{}]",
                    窗口.标题,
                    窗口.宽(),
                    窗口.高(),
                    窗口.类名
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        return 微信状态 {
            状态: 登录状态::风控, 主窗句柄: None, 可见窗口数: 主窗数,
            有焦点: false,
            详情: format!("检测到 {主窗数} 个微信主窗口（疑似风控/异常提醒）: {描述}；工具浮窗 {工具窗数} 个已忽略"),
            判定方式: 识别方式::窗口数量,
        };
    }

    let 主窗 = 主窗列表[0];
    let 有焦点 = unsafe { GetForegroundWindow() } == 主窗.句柄;

    // ====== 选择判定方式：强制 > 自动轮换（几何为主、截图每8次1次）======
    let 编码 = 强制识别方式.load(std::sync::atomic::Ordering::Relaxed);
    let 方式 = match 编码 {
        0 => 识别方式::窗口数量,
        1 => 识别方式::几何,
        2 => 识别方式::屏幕颜色,
        _ => 下一次识别方式(),
    };

    // ====== L1 零风险：几何判定（窗口面积占屏幕比例）======
    if 方式 == 识别方式::几何 {
        let 面积 = 窗口面积占比(主窗.句柄);
        let 阈值 = 面积阈值();
        let 已登录判定 = 面积 >= 阈值;
        let 校准 = 读取校准数据();
        let 来源 = match (校准.登录面积, 校准.未登录面积) {
            (Some(_), Some(_)) => "本机面积校准",
            _ => "经验阈值",
        };
        return if 已登录判定 {
            微信状态 {
                状态: 登录状态::已登录,
                主窗句柄: Some(主窗.句柄),
                可见窗口数: 主窗数,
                有焦点,
                详情: format!(
                    "已登录（几何/{来源}）{}x{}, 面积={:.2}%屏幕≥阈值{:.2}%, title='{}', 焦点={}",
                    主窗.宽(),
                    主窗.高(),
                    面积 * 100.0,
                    阈值 * 100.0,
                    主窗.标题,
                    if 有焦点 { "是" } else { "否" }
                ),
                判定方式: 方式,
            }
        } else {
            微信状态 {
                状态: 登录状态::未登录,
                主窗句柄: None,
                可见窗口数: 主窗数,
                有焦点: false,
                详情: format!(
                    "未登录二维码窗（几何/{来源}）{}x{}, 面积={:.2}%屏幕<阈值{:.2}%",
                    主窗.宽(),
                    主窗.高(),
                    面积 * 100.0,
                    阈值 * 100.0
                ),
                判定方式: 方式,
            }
        };
    }

    // ====== L2 高风险：截图颜色判定（低频轮换 / --识别方式 屏幕 强制）======
    let 特征 = match 采集屏幕特征(主窗.句柄, false) {
        Ok(值) => Some(值),
        Err(错误) => {
            eprintln!("[warn] 截图分析失败: {错误}");
            None
        }
    };
    // 截图失败时退回几何兜底（仍不截屏）
    if 特征.is_none() {
        let 面积 = 窗口面积占比(主窗.句柄);
        let 已登录判定 = 面积 >= 面积阈值();
        return 微信状态 {
            状态: if 已登录判定 {
                登录状态::已登录
            } else {
                登录状态::未登录
            },
            主窗句柄: if 已登录判定 {
                Some(主窗.句柄)
            } else {
                None
            },
            可见窗口数: 主窗数,
            有焦点,
            详情: format!(
                "截图失败，退回几何 {}x{}, 面积={:.2}%屏幕",
                主窗.宽(),
                主窗.高(),
                面积 * 100.0
            ),
            判定方式: 识别方式::几何,
        };
    }
    let 特征值 = 特征.unwrap();
    let 已登录判定 = 特征值.深色 < 深色阈值();
    let (绿百分比, 深百分比) = (特征值.微信绿 * 100.0, 特征值.深色 * 100.0);
    if 已登录判定 {
        微信状态 {
            状态: 登录状态::已登录,
            主窗句柄: Some(主窗.句柄),
            可见窗口数: 主窗数,
            有焦点,
            详情: format!(
                "已登录（截图）{}x{}, 深色={:.2}%, 微信绿={:.2}%, title='{}', 焦点={}",
                主窗.宽(),
                主窗.高(),
                深百分比,
                绿百分比,
                主窗.标题,
                if 有焦点 { "是" } else { "否" }
            ),
            判定方式: 方式,
        }
    } else {
        微信状态 {
            状态: 登录状态::未登录,
            主窗句柄: None,
            可见窗口数: 主窗数,
            有焦点: false,
            详情: format!(
                "未登录二维码窗（截图）{}x{}, 深色={:.2}%, 微信绿={:.2}%",
                主窗.宽(),
                主窗.高(),
                深百分比,
                绿百分比
            ),
            判定方式: 方式,
        }
    }
}

/// 发送前的强制守卫：未登录/风控/无窗口 一律拒绝
fn 校验可发送(状态: &微信状态) -> Result<HWND, String> {
    match 状态.状态 {
        登录状态::已登录 => Ok(状态.主窗句柄.unwrap()),
        登录状态::未登录 => Err(format!(
            "拒绝发送：微信处于未登录状态（{}）。请先登录微信。",
            状态.详情
        )),
        登录状态::风控 => Err(format!(
            "拒绝发送：检测到风控/异常提醒（{}）。请勿继续发送，先处理异常。",
            状态.详情
        )),
        登录状态::无窗口 => Err(format!("拒绝发送：微信窗口不可用（{}）。", 状态.详情)),
    }
}

// ============================================================
// 剪贴板 / 按键
// ============================================================

fn 写入剪贴板(文本: &str) -> Result<(), String> {
    unsafe {
        OpenClipboard(HWND(null_mut())).map_err(|错误| format!("OpenClipboard 失败: {错误:?}"))?;
        let 结果 = (|| -> Result<(), String> {
            EmptyClipboard().map_err(|错误| format!("EmptyClipboard 失败: {错误:?}"))?;
            let mut 单元: Vec<u16> = 文本.encode_utf16().collect();
            单元.push(0);
            let 字节数 = 单元.len() * std::mem::size_of::<u16>();
            let 内存句柄 = GlobalAlloc(GMEM_MOVEABLE, 字节数)
                .map_err(|错误| format!("GlobalAlloc 失败: {错误:?}"))?;
            let 指针 = GlobalLock(内存句柄) as *mut u16;
            if 指针.is_null() {
                return Err("GlobalLock 返回空指针".into());
            }
            std::ptr::copy_nonoverlapping(单元.as_ptr(), 指针, 单元.len());
            let _ = GlobalUnlock(内存句柄);
            SetClipboardData(剪贴板文本格式, HANDLE(内存句柄.0))
                .map_err(|错误| format!("SetClipboardData 失败: {错误:?}"))?;
            Ok(())
        })();
        let _ = CloseClipboard();
        结果
    }
}

fn 敲击按键(虚键: u8) {
    const 按键抬起: KEYBD_EVENT_FLAGS = KEYBD_EVENT_FLAGS(0x0002);
    unsafe {
        keybd_event(虚键, 0, KEYBD_EVENT_FLAGS(0), 0);
        sleep(Duration::from_millis(40));
        keybd_event(虚键, 0, 按键抬起, 0);
    }
}

fn 组合按键(虚键: u8) {
    const 按键抬起: KEYBD_EVENT_FLAGS = KEYBD_EVENT_FLAGS(0x0002);
    unsafe {
        keybd_event(VK_CONTROL.0 as u8, 0, KEYBD_EVENT_FLAGS(0), 0);
        sleep(Duration::from_millis(60));
        keybd_event(虚键, 0, KEYBD_EVENT_FLAGS(0), 0);
        sleep(Duration::from_millis(60));
        keybd_event(虚键, 0, 按键抬起, 0);
        sleep(Duration::from_millis(60));
        keybd_event(VK_CONTROL.0 as u8, 0, 按键抬起, 0);
    }
}

/// 模拟一次 Alt 键。Windows 的前台锁定规则：后台进程直接调 SetForegroundWindow
/// 会被拒绝；但只要进程收到过用户输入，就会临时解锁。按一下 Alt 是最轻量的
/// 「伪造用户输入」方式——它不会触发任何可见动作，也不会干扰微信输入框。
fn 触发前台解锁() {
    const VK_MENU: u8 = 0x12; // Alt
    const 按键抬起: KEYBD_EVENT_FLAGS = KEYBD_EVENT_FLAGS(0x0002);
    unsafe {
        keybd_event(VK_MENU, 0, KEYBD_EVENT_FLAGS(0), 0);
        sleep(Duration::from_millis(30));
        keybd_event(VK_MENU, 0, 按键抬起, 0);
    }
}

fn 激活窗口(句柄: HWND) -> Result<(), String> {
    触发前台解锁();
    unsafe {
        let _ = ShowWindow(句柄, SW_RESTORE);
        sleep(Duration::from_millis(200));
        let _ = BringWindowToTop(句柄);
        let _ = SetForegroundWindow(句柄);
    }
    for _ in 0..20 {
        sleep(Duration::from_millis(100));
        if unsafe { GetForegroundWindow() } == 句柄 {
            return Ok(());
        }
        unsafe {
            let _ = BringWindowToTop(句柄);
            let _ = SetForegroundWindow(句柄);
        }
    }
    Err("无法把微信窗口切换到前台。请手动点一下微信窗口后重试。".into())
}

// ============================================================
// 真人化时序
// ============================================================

/// 伪随机数（用时间种子，避免引入 rand 依赖）
fn 取随机数(上限: u64) -> u64 {
    let 种子 = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|间隔| 间隔.subsec_nanos() as u64)
        .unwrap_or(12345);
    // 简单 xorshift
    let mut 状态 = 种子 ^ (std::process::id() as u64).wrapping_mul(6364136223846793005);
    状态 ^= 状态 << 13;
    状态 ^= 状态 >> 7;
    状态 ^= 状态 << 17;
    状态 % 上限
}

/// 根据文本长度计算"真人输入耗时"：
///   每个中文字符约 80-150ms，加 200-600ms 基础停顿，再加随机抖动
fn 拟人输入延时(文本: &str) -> Duration {
    let 字数 = 文本.chars().count().max(1) as u64;
    let 每字耗时 = 80 + 取随机数(70); // 80-150ms/字
    let 基础耗时 = 200 + 取随机数(400); // 200-600ms
    let 抖动 = 取随机数(300); // 0-300ms
    Duration::from_millis(字数 * 每字耗时 + 基础耗时 + 抖动)
}

/// 随机间隔（毫秒），供脚本层调用时参考；这里提供 --human-delay 使用
fn 拟人停顿() -> Duration {
    Duration::from_millis(10_000 + 取随机数(21_000)) // 10-31 秒
}

// ============================================================
// 子命令实现
// ============================================================

fn 执行探测() {
    println!("=== 探测微信窗口 ===\n");
    let 全部窗口 = 枚举全部窗口();
    let 微信窗口: Vec<&窗口信息> = 全部窗口
        .iter()
        .filter(|窗口| 是否微信进程(&窗口.进程名))
        .collect();
    for 窗口 in &微信窗口 {
        println!(
            "HWND={:?} pid={} vis={} cls='{}' title='{}' rect=({},{},{},{})",
            窗口.句柄,
            窗口.进程号,
            窗口.可见,
            窗口.类名,
            窗口.标题,
            窗口.矩形.left,
            窗口.矩形.top,
            窗口.矩形.right,
            窗口.矩形.bottom
        );
    }
    let 状态 = 检测状态();
    println!("\n[状态] {} — {}", 状态.状态.对外名称(), 状态.详情);
}

/// 状态：输出机器可读状态，供脚本判断
/// 输出格式：状态=<已登录|未登录|风控|无窗口>
///           识别方式=<窗口数量|几何|屏幕颜色>
///           有焦点=<0|1>
///           可见窗口数=<数字>
///           主窗句柄=<...>
///           详情=<...>
/// 退出码：0=已登录可发送，2=未登录，3=风控，4=无窗口
fn 执行状态() -> i32 {
    let 状态 = 检测状态();
    println!("状态={}", 状态.状态.对外名称());
    println!("识别方式={}", 状态.判定方式.名称());
    println!("有焦点={}", if 状态.有焦点 { 1 } else { 0 });
    println!("可见窗口数={}", 状态.可见窗口数);
    println!("主窗句柄={:?}", 状态.主窗句柄);
    println!("详情={}", 状态.详情);
    match 状态.状态 {
        登录状态::已登录 => 0,
        登录状态::未登录 => 2,
        登录状态::风控 => 3,
        登录状态::无窗口 => 4,
    }
}

/// 打开会话：校验登录态 -> 确保焦点 -> Ctrl+F 搜索 -> 回车
/// 若当前已是目标会话（窗口标题包含联系人名），跳过搜索
fn 打开会话(联系人: &str) -> Result<HWND, String> {
    let 状态 = 检测状态();
    let 句柄 = 校验可发送(&状态)?;

    println!("[状态] {}", 状态.详情);

    // 焦点检测：未聚焦则激活
    if 状态.有焦点 {
        println!("[焦点] 微信窗口已有焦点，可直接操作。");
    } else {
        println!("[焦点] 微信窗口无焦点，正在激活...");
        激活窗口(句柄)?;
    }

    // 智能会话识别：若窗口标题已包含联系人关键词，认为会话已打开，跳过搜索
    let 当前标题 = 读取窗口标题(句柄);
    let 关键词 = 联系人.chars().take(6).collect::<String>();
    if !关键词.is_empty() && 当前标题.contains(&关键词) {
        println!(
            "[会话] 当前窗口标题 '{}' 已含目标关键词，会话已打开，跳过搜索。",
            当前标题
        );
        return Ok(句柄);
    }

    println!(
        "[会话] 当前标题 '{}' 非目标，执行 Ctrl+F 搜索: {}",
        当前标题, 联系人
    );
    组合按键(VK_F.0 as u8);
    sleep(Duration::from_millis(800));
    写入剪贴板(联系人)?;
    sleep(Duration::from_millis(150));
    组合按键(VK_V.0 as u8);
    sleep(Duration::from_millis(700));
    敲击按键(VK_RETURN.0 as u8);
    sleep(Duration::from_millis(1200));
    println!("[会话] 已尝试打开，当前标题: '{}'", 读取窗口标题(句柄));
    Ok(句柄)
}

/// 单条发送
fn 执行发送(联系人: &str, 消息: &str, 预演: bool) -> Result<(), String> {
    let 句柄 = 打开会话(联系人)?;

    println!("[输入] 粘贴消息（{}字）: {}", 消息.chars().count(), 消息);
    // 先全选输入框已有内容（如预演残留），确保粘贴是"替换"而非"追加"，避免重复发送
    组合按键(0x41); // VK_A
    sleep(Duration::from_millis(80));
    写入剪贴板(消息)?;
    sleep(Duration::from_millis(120));
    组合按键(VK_V.0 as u8);

    if 预演 {
        println!("[预演] 已粘贴未发送。");
        return Ok(());
    }

    // 真人化：按文本长度等待"打字时间"再点发送
    let 延时 = 拟人输入延时(消息);
    println!("[时序] 模拟输入耗时 {}ms 后发送", 延时.as_millis());
    sleep(延时);

    // 发送前再次校验登录态（防止这期间被风控踢下线）
    let 复核状态 = 检测状态();
    if 复核状态.状态 != 登录状态::已登录 {
        return Err(format!(
            "发送前校验失败：微信状态已变为 {}（{}），已取消发送。",
            复核状态.状态.对外名称(),
            复核状态.详情
        ));
    }
    if unsafe { GetForegroundWindow() } != 句柄 {
        return Err("发送前校验失败：微信窗口失去焦点，已取消发送（避免误发到其他窗口）。".into());
    }

    敲击按键(VK_RETURN.0 as u8);
    sleep(Duration::from_millis(500));
    println!("[发送] 已发出。");
    Ok(())
}

/// 仅打开会话
fn 执行打开(联系人: &str) -> Result<(), String> {
    let _ = 打开会话(联系人)?;
    Ok(())
}

/// 快速发送（会话已打开）：校验登录态 + 焦点 + 真人化时序
fn 执行快速发送(消息: &str, 预演: bool) -> Result<(), String> {
    let 状态 = 检测状态();
    let 句柄 = 校验可发送(&状态)?;

    if !状态.有焦点 {
        激活窗口(句柄)?;
    }

    组合按键(0x41); // VK_A：先全选输入框已有内容，粘贴即替换，避免重复
    sleep(Duration::from_millis(80));
    写入剪贴板(消息)?;
    sleep(Duration::from_millis(120));
    组合按键(VK_V.0 as u8);

    if 预演 {
        return Ok(());
    }

    let 延时 = 拟人输入延时(消息);
    sleep(延时);

    // 再次校验
    let 复核状态 = 检测状态();
    if 复核状态.状态 != 登录状态::已登录 {
        return Err(format!(
            "发送前校验失败：微信状态 {}（{}），已取消。",
            复核状态.状态.对外名称(),
            复核状态.详情
        ));
    }
    if unsafe { GetForegroundWindow() } != 句柄 {
        return Err("发送前校验失败：微信失去焦点，已取消。".into());
    }

    敲击按键(VK_RETURN.0 as u8);
    sleep(Duration::from_millis(500));
    Ok(())
}

fn 读取消息列表(路径: &str) -> Result<Vec<String>, String> {
    let 原文 =
        std::fs::read_to_string(路径).map_err(|错误| format!("读取消息文件失败: {错误:?}"))?;
    let 消息列表: Vec<String> = 原文
        .lines()
        .map(|行| 行.trim_end_matches('\r').trim().to_string())
        .filter(|行| !行.is_empty() && !行.starts_with('#'))
        .collect();
    if 消息列表.is_empty() {
        return Err("消息文件为空。".into());
    }
    Ok(消息列表)
}

/// 内置批量（保留，但推荐用外部脚本以获得随机间隔/断点/终止能力）
fn 执行批量发送(
    联系人: &str,
    消息文件: &str,
    间隔秒: u64,
    条数上限: usize,
    预演: bool,
) -> Result<(), String> {
    let 消息列表 = 读取消息列表(消息文件)?;
    let 总数 = 消息列表.len().min(条数上限);
    println!(
        "=== 批量发送（上限 {} 条，实际 {} 条，间隔 {}s）===",
        条数上限, 总数, 间隔秒
    );

    let 句柄 = 打开会话(联系人)?;
    if 预演 {
        写入剪贴板(&消息列表[0])?;
        组合按键(VK_V.0 as u8);
        println!("[预演] 仅粘贴第一条，未发送。");
        return Ok(());
    }

    for (序号, 消息) in 消息列表.iter().take(总数).enumerate() {
        let 状态 = 检测状态();
        let _ = 校验可发送(&状态)?;
        if unsafe { GetForegroundWindow() } != 句柄 {
            激活窗口(句柄)?;
        }
        写入剪贴板(消息)?;
        sleep(Duration::from_millis(120));
        组合按键(VK_V.0 as u8);
        sleep(拟人输入延时(消息));
        let 复核状态 = 检测状态();
        if 复核状态.状态 != 登录状态::已登录 {
            return Err(format!(
                "第 {} 条发送前微信状态异常 {}，中止。",
                序号 + 1,
                复核状态.状态.对外名称()
            ));
        }
        if unsafe { GetForegroundWindow() } != 句柄 {
            return Err(format!("第 {} 条发送前失去焦点，中止。", 序号 + 1));
        }
        敲击按键(VK_RETURN.0 as u8);
        sleep(Duration::from_millis(500));
        println!("[{}/{}] {}", 序号 + 1, 总数, 消息);
        if 序号 + 1 < 总数 {
            sleep(Duration::from_secs(间隔秒));
        }
    }
    println!("完成 {} 条。", 总数);
    Ok(())
}

/// 测试真人化时序（不发送，仅打印延时分布）
fn 执行时序采样(消息文件: &str, 条数: usize) -> Result<(), String> {
    let 消息列表 = 读取消息列表(消息文件)?;
    println!(
        "=== 真人化时序采样（前 {} 条，不发送）===",
        条数.min(消息列表.len())
    );
    for (序号, 消息) in 消息列表.iter().take(条数).enumerate() {
        println!(
            "[{}] {}字 -> 输入延时 {}ms, 条间随机 {}ms",
            序号 + 1,
            消息.chars().count(),
            拟人输入延时(消息).as_millis(),
            拟人停顿().as_millis()
        );
    }
    Ok(())
}

// ============================================================
// 本地 HTTP 接口（供脚本层调用；只暴露原子能力，无编排逻辑）
// ============================================================

/// 极简 JSON 字符串转义（状态 detail 里可能含引号）
fn 转义文本(原文: &str) -> String {
    let mut 输出 = String::with_capacity(原文.len());
    for 字符 in 原文.chars() {
        match 字符 {
            '"' => 输出.push_str("\\\""),
            '\\' => 输出.push_str("\\\\"),
            '\n' => 输出.push_str("\\n"),
            '\r' => 输出.push_str("\\r"),
            _ => 输出.push(字符),
        }
    }
    输出
}

/// 从请求体里取一个 JSON 字段的值（本地脚本调用，格式可控，无需完整 JSON 解析器）
fn 取字段(请求体: &str, 字段: &str) -> Option<String> {
    let 模式 = format!("\"{字段}\"");
    let 位置 = 请求体.find(&模式)? + 模式.len();
    let 剩余 = &请求体[位置..];
    let 冒号 = 剩余.find(':')?;
    let 值文本 = 剩余[冒号 + 1..].trim_start();
    if 值文本.starts_with('"') {
        let 结束 = 值文本[1..].find('"')?;
        Some(值文本[1..1 + 结束].to_string())
    } else {
        let 结束 = 值文本
            .find(|字符: char| 字符 == ',' || 字符 == '}' || 字符.is_whitespace())
            .unwrap_or(值文本.len());
        Some(值文本[..结束].to_string())
    }
}

fn 成功响应(附加: &str) -> String {
    format!("{{\"成功\":true{附加}}}")
}
fn 错误响应(消息: &str) -> String {
    format!("{{\"成功\":false,\"错误\":\"{}\"}}", 转义文本(消息))
}
fn 构造响应(状态码: u16, 响应体: &str) -> String {
    let 原因 = match 状态码 {
        200 => "OK",
        400 => "Bad Request",
        404 => "Not Found",
        405 => "Method Not Allowed",
        500 => "Internal Server Error",
        _ => "OK",
    };
    format!(
        "HTTP/1.1 {状态码} {原因}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n{响应体}",
        响应体.as_bytes().len()
    )
}

/// 路由处理。返回 (HTTP状态码, JSON body)
fn 处理路由(方法: &str, 路径: &str, 请求体: &str) -> (u16, String) {
    let 清理后路径 = 路径.split('?').next().unwrap_or(路径).trim();
    match (方法, 清理后路径) {
        ("GET", "/健康") => (200, 成功响应(",\"服务\":\"微信自动回复\"")),
        ("GET", "/状态") => {
            // 支持 ?识别方式=几何|屏幕|窗口数量 强制指定识别方式
            if let Some(查询串) = 路径.split('?').nth(1) {
                for 参数对 in 查询串.split('&') {
                    if let Some(值) = 参数对.strip_prefix("识别方式=") {
                        设置强制识别方式(值);
                    }
                }
            } else {
                设置强制识别方式("自动");
            }
            let 状态 = 检测状态();
            let 状态名 = 状态.状态.对外名称();
            let 附加 = format!(
                ",\"状态\":\"{状态名}\",\"可发送\":{},\"有焦点\":{},\"可见窗口数\":{},\"识别方式\":\"{}\",\"详情\":\"{}\"",
                状态.状态 == 登录状态::已登录,
                状态.有焦点,
                状态.可见窗口数,
                状态.判定方式.名称(),
                转义文本(&状态.详情),
            );
            设置强制识别方式("自动"); // 还原，避免影响后续打开/发送
            (200, 成功响应(&附加))
        }
        ("POST", "/打开") => {
            let 联系人 = 取字段(请求体, "联系人").unwrap_or_default();
            if 联系人.trim().is_empty() {
                return (400, 错误响应("缺少 联系人 参数"));
            }
            match 执行打开(&联系人) {
                Ok(_) => (
                    200,
                    成功响应(&format!(",\"联系人\":\"{}\"", 转义文本(&联系人))),
                ),
                Err(错误) => (500, 错误响应(&错误)),
            }
        }
        ("POST", "/发送") => {
            let 联系人 = 取字段(请求体, "联系人").unwrap_or_default();
            let 消息 = 取字段(请求体, "消息").unwrap_or_default();
            let 预演 = 取字段(请求体, "预演")
                .map(|值| 值 == "true" || 值 == "真")
                .unwrap_or(false);
            if 联系人.trim().is_empty() || 消息.trim().is_empty() {
                return (400, 错误响应("缺少 联系人 或 消息 参数"));
            }
            match 执行发送(&联系人, &消息, 预演) {
                Ok(_) => {
                    let 动作 = if 预演 { "已粘贴" } else { "已发送" };
                    (200, 成功响应(&format!(",\"动作\":\"{动作}\"")))
                }
                Err(错误) => (500, 错误响应(&错误)),
            }
        }
        ("POST", "/快速") => {
            let 消息 = 取字段(请求体, "消息").unwrap_or_default();
            let 预演 = 取字段(请求体, "预演")
                .map(|值| 值 == "true" || 值 == "真")
                .unwrap_or(false);
            if 消息.trim().is_empty() {
                return (400, 错误响应("缺少 消息 参数"));
            }
            match 执行快速发送(&消息, 预演) {
                Ok(_) => {
                    let 动作 = if 预演 { "已粘贴" } else { "已发送" };
                    (200, 成功响应(&format!(",\"动作\":\"{动作}\"")))
                }
                Err(错误) => (500, 错误响应(&错误)),
            }
        }
        _ => (404, 错误响应("未知端点")),
    }
}

/// 百分号解码（HTTP 路径/查询里的中文可能被客户端编码成 %XX）
fn 百分号解码(原文: &str) -> String {
    let 字节 = 原文.as_bytes();
    let mut 结果: Vec<u8> = Vec::with_capacity(字节.len());
    let mut 索引 = 0usize;
    while 索引 < 字节.len() {
        if 字节[索引] == b'%' && 索引 + 2 < 字节.len() {
            let 高 = (字节[索引 + 1] as char).to_digit(16);
            let 低 = (字节[索引 + 2] as char).to_digit(16);
            if let (Some(高), Some(低)) = (高, 低) {
                结果.push(((高 << 4) | 低) as u8);
                索引 += 3;
                continue;
            }
        }
        结果.push(字节[索引]);
        索引 += 1;
    }
    String::from_utf8_lossy(&结果).into_owned()
}

/// 启动本地 HTTP 服务（单线程顺序处理，本地脚本串行调用足够）
fn 启动服务(端口: u16) -> Result<(), String> {
    let 监听器 = TcpListener::bind(("127.0.0.1", 端口))
        .map_err(|错误| format!("绑定 127.0.0.1:{端口} 失败: {错误}"))?;
    println!("HTTP 服务已启动: http://127.0.0.1:{端口}");
    println!("端点: GET /健康 | GET /状态 | POST /打开 | POST /发送 | POST /快速");
    println!("按 Ctrl+C 停止服务。\n");

    for 连接 in 监听器.incoming() {
        let mut 连接 = match 连接 {
            Ok(流) => 流,
            Err(_) => continue,
        };
        let _ = 连接.set_read_timeout(Some(Duration::from_secs(5)));

        let mut 数据 = Vec::new();
        let mut 缓冲 = [0u8; 4096];
        loop {
            match 连接.read(&mut 缓冲) {
                Ok(0) => break,
                Ok(读取长度) => {
                    数据.extend_from_slice(&缓冲[..读取长度]);
                    if let Some(位置) = 查找字节序列(&数据, b"\r\n\r\n") {
                        let 头部 = String::from_utf8_lossy(&数据[..位置]).to_string();
                        let 内容长度 = 头部
                            .lines()
                            .find(|行| 行.to_ascii_lowercase().starts_with("content-length:"))
                            .and_then(|行| 行.split(':').nth(1))
                            .and_then(|值| 值.trim().parse::<usize>().ok())
                            .unwrap_or(0);
                        if 数据.len() >= 位置 + 4 + 内容长度 {
                            break;
                        }
                    }
                }
                Err(_) => break,
            }
        }

        let 请求文本 = String::from_utf8_lossy(&数据).to_string();
        let 头部结束 = 查找字节序列(&数据, b"\r\n\r\n")
            .unwrap_or(数据.len())
            .min(请求文本.len());
        let 头部 = &请求文本[..头部结束];
        let mut 行迭代 = 头部.lines();
        let 首行 = 行迭代.next().unwrap_or("");
        let mut 片段 = 首行.split_whitespace();
        let 方法 = 片段.next().unwrap_or("").to_ascii_uppercase();
        let 路径 = 百分号解码(片段.next().unwrap_or("/"));
        let 主体 = if 头部结束 + 4 <= 请求文本.len() {
            请求文本[头部结束 + 4..].to_string()
        } else {
            String::new()
        };

        println!("[HTTP] {方法} {路径}");
        let (状态码, 响应体) = 处理路由(&方法, &路径, &主体);
        let 响应文本 = 构造响应(状态码, &响应体);
        let _ = 连接.write_all(响应文本.as_bytes());
        let _ = 连接.flush();
    }
    Ok(())
}

fn 查找字节序列(数据: &[u8], 目标: &[u8]) -> Option<usize> {
    if 目标.is_empty() || 数据.len() < 目标.len() {
        return None;
    }
    数据.windows(目标.len()).position(|窗口| 窗口 == 目标)
}

fn 打印用法() {
    println!("微信自动发送程序（纯用户态 UI 自动化，无 Hook/注入/内存读写）\n");
    println!("用法：");
    println!("  微信自动回复.exe 探测");
    println!("  微信自动回复.exe 状态 [--识别方式 自动|几何|屏幕|窗口数量]  # 输出登录态/焦点/识别方式（脚本用）");
    println!("  微信自动回复.exe 发送 <联系人> <消息> [--预演]");
    println!("  微信自动回复.exe 打开 <联系人>");
    println!("  微信自动回复.exe 快速 <消息> [--预演]");
    println!("  微信自动回复.exe 批量 <联系人> <文件> [--间隔 秒] [--最大 N] [--预演]");
    println!("  微信自动回复.exe 时序 <文件> [N]                       # 采样真人化延时，不发送");
    println!("  微信自动回复.exe 校准 已登录|未登录 [--截图]           # 采集基线（默认仅几何零截图；--截图 才截图）");
    println!("  微信自动回复.exe 服务 [--端口 8765]                    # 启动本地 HTTP 接口");
    println!("  微信自动回复.exe 中转 [env.yml]                        # 微信中转：读消息上报后端、把回复发回微信\n");
    println!("示例：");
    println!("  微信自动回复.exe 状态");
    println!("  微信自动回复.exe 快速 \"老婆你好\" --预演");
}

fn main() {
    let 参数表: Vec<String> = std::env::args().collect();
    if 参数表.len() < 2 {
        打印用法();
        return;
    }
    match 参数表[1].as_str() {
        "探测" => 执行探测(),
        "状态" => {
            if let Some(位置) = 参数表.iter().position(|参数| 参数 == "--识别方式") {
                if let Some(值) = 参数表.get(位置 + 1) {
                    设置强制识别方式(值);
                }
            }
            let 退出码 = 执行状态();
            std::process::exit(退出码);
        }
        "发送" => {
            if 参数表.len() < 4 {
                打印用法();
                return;
            }
            let 预演 = 参数表.iter().any(|参数| 参数 == "--预演");
            if let Err(错误) = 执行发送(&参数表[2], &参数表[3], 预演) {
                eprintln!("[ERROR] {错误}");
                std::process::exit(1);
            }
        }
        "打开" => {
            if 参数表.len() < 3 {
                打印用法();
                return;
            }
            if let Err(错误) = 执行打开(&参数表[2]) {
                eprintln!("[ERROR] {错误}");
                std::process::exit(1);
            }
        }
        "快速" => {
            if 参数表.len() < 3 {
                打印用法();
                return;
            }
            let 预演 = 参数表.iter().any(|参数| 参数 == "--预演");
            if let Err(错误) = 执行快速发送(&参数表[2], 预演) {
                eprintln!("[ERROR] {错误}");
                std::process::exit(1);
            }
        }
        "批量" => {
            if 参数表.len() < 4 {
                打印用法();
                return;
            }
            let 联系人 = 参数表[2].clone();
            let 消息文件 = 参数表[3].clone();
            let 预演 = 参数表.iter().any(|参数| 参数 == "--预演");
            let mut 间隔秒: u64 = 15;
            if let Some(位置) = 参数表.iter().position(|参数| 参数 == "--间隔") {
                if let Some(值) = 参数表.get(位置 + 1) {
                    间隔秒 = 值.parse().unwrap_or_else(|_| {
                        eprintln!("[ERROR] --间隔 需要整数秒");
                        std::process::exit(1);
                    });
                }
            }
            let mut 条数上限: usize = 10;
            if let Some(位置) = 参数表.iter().position(|参数| 参数 == "--最大") {
                if let Some(值) = 参数表.get(位置 + 1) {
                    条数上限 = 值.parse().unwrap_or_else(|_| {
                        eprintln!("[ERROR] --最大 需要整数");
                        std::process::exit(1);
                    });
                }
            }
            if let Err(错误) = 执行批量发送(&联系人, &消息文件, 间隔秒, 条数上限, 预演)
            {
                eprintln!("[ERROR] {错误}");
                std::process::exit(1);
            }
        }
        "时序" => {
            if 参数表.len() < 3 {
                打印用法();
                return;
            }
            let 条数 = 参数表.get(3).and_then(|值| 值.parse().ok()).unwrap_or(10);
            if let Err(错误) = 执行时序采样(&参数表[2], 条数) {
                eprintln!("[ERROR] {错误}");
                std::process::exit(1);
            }
        }
        "校准" => {
            if 参数表.len() < 3 {
                打印用法();
                return;
            }
            if let Err(错误) = 执行校准(&参数表[2]) {
                eprintln!("[ERROR] {错误}");
                std::process::exit(1);
            }
        }
        "服务" => {
            let mut 端口: u16 = 8765;
            if let Some(位置) = 参数表.iter().position(|参数| 参数 == "--端口") {
                if let Some(值) = 参数表.get(位置 + 1) {
                    端口 = 值.parse().unwrap_or_else(|_| {
                        eprintln!("[ERROR] --端口 需要整数端口");
                        std::process::exit(1);
                    });
                }
            }
            if let Err(错误) = 启动服务(端口) {
                eprintln!("[ERROR] {错误}");
                std::process::exit(1);
            }
        }
        "中转" => {
            // 先保证本机只有一个实例：两个实例会互相把对方从 broker 上踢下来
            if let Err(错误) = 实例::确保唯一实例() {
                eprintln!("[ERROR] {错误}");
                std::process::exit(1);
            }

            let 配置文件 = 参数表.get(2).map(String::as_str).unwrap_or("env.yml");
            let 运行配置 = match 配置::读取配置(配置文件) {
                Ok(配置) => 配置,
                Err(错误) => {
                    eprintln!("[ERROR] {错误}");
                    std::process::exit(1);
                }
            };
            // 模拟模式不动微信，回复也不用 UI 自动化发，主线程要留一份标记
            let 模拟微信消息 = 运行配置.模拟微信消息;

            // 异步运行时放到独立线程：登录、MQTT、轮询都在那边，
            // 主线程只做串行发送，保证 UI 自动化永远单线程
            let (回复发送端, 回复接收端) = std::sync::mpsc::channel::<中转::回复任务>();
            let (结果发送端, 结果接收端) = std::sync::mpsc::channel::<中转::发送结果>();
            std::thread::spawn(move || {
                let 运行时 = match tokio::runtime::Builder::new_multi_thread()
                    .enable_all()
                    .build()
                {
                    Ok(运行时) => 运行时,
                    Err(错误) => {
                        eprintln!("[ERROR] 创建异步运行时失败: {错误}");
                        return;
                    }
                };
                if let Err(错误) =
                    运行时.block_on(中转::启动中转(运行配置, 回复发送端, 结果接收端))
                {
                    eprintln!("[中转] 已停止: {错误}");
                }
            });

            println!("[中转] 已启动，按 Ctrl+C 停止。");
            for 任务 in 回复接收端 {
                println!("[回复] 发往「{}」: {}", 任务.微信会话名称, 任务.消息正文);
                let (成功, 失败原因) = if 模拟微信消息 {
                    // 联调用：不碰微信窗口，直接回报发送成功
                    println!("[模拟] 跳过 UI 自动化，假装已发到微信");
                    (true, None)
                } else {
                    match 执行发送(&任务.微信会话名称, &任务.消息正文, false) {
                        Ok(_) => (true, None),
                        Err(错误) => {
                            eprintln!("[回复] 发送失败: {错误}");
                            (false, Some(错误))
                        }
                    }
                };
                let _ = 结果发送端.send(中转::发送结果 {
                    回复编号: 任务.回复编号,
                    微信会话标识: 任务.微信会话标识,
                    消息正文: 任务.消息正文,
                    成功,
                    失败原因,
                });
            }
        }
        _ => 打印用法(),
    }
}
