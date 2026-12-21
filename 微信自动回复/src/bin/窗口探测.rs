//! 全量窗口探针：列出微信进程下所有顶层窗口（含隐藏/无标题），用于登录态识别
//! 用法：窗口探测.exe [标注]

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;

use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId,
    IsWindowVisible, WNDENUMPROC,
};

fn 转字符串(缓冲: &[u16], 长度: i32) -> String {
    if 长度 <= 0 {
        String::new()
    } else {
        OsString::from_wide(&缓冲[..长度 as usize])
            .to_string_lossy()
            .into_owned()
    }
}

fn 是微信进程号(目标进程号: u32) -> bool {
    // 检查该进程号对应的进程名是否 Weixin.exe / WeChat.exe
    unsafe {
        let Ok(快照) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return false;
        };
        let mut 表项 = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut 当前 = Process32FirstW(快照, &mut 表项);
        let mut 已找到 = false;
        while 当前.is_ok() {
            if 表项.th32ProcessID == 目标进程号 {
                let 进程名 = 转字符串(
                    &表项.szExeFile,
                    表项
                        .szExeFile
                        .iter()
                        .position(|&字符| 字符 == 0)
                        .unwrap_or(260) as i32,
                );
                let 小写 = 进程名.to_ascii_lowercase();
                已找到 = 小写 == "weixin.exe" || 小写 == "wechat.exe";
                break;
            }
            当前 = Process32NextW(快照, &mut 表项);
        }
        let _ = CloseHandle(快照);
        已找到
    }
}

struct 窗口信息 {
    句柄: HWND,
    进程号: u32,
    类名: String,
    标题: String,
    可见: bool,
    矩形: RECT,
}

fn main() {
    let 标注 = std::env::args().nth(1).unwrap_or_default();
    println!("=== 微信进程全量窗口 [{标注}] ===");
    let 列表: std::cell::RefCell<Vec<窗口信息>> = std::cell::RefCell::new(Vec::new());
    unsafe extern "system" fn 回调(窗口句柄: HWND, 参数: LPARAM) -> BOOL {
        let 列表 = &*(参数.0 as *const std::cell::RefCell<Vec<窗口信息>>);
        let mut 进程号 = 0u32;
        GetWindowThreadProcessId(窗口句柄, Some(&mut 进程号));
        if 进程号 == 0 || !是微信进程号(进程号) {
            return BOOL(1);
        }
        let mut 类名 = [0u16; 256];
        let 类名长度 = GetClassNameW(窗口句柄, &mut 类名);
        let mut 标题 = [0u16; 512];
        let 标题长度 = GetWindowTextW(窗口句柄, &mut 标题);
        let mut 矩形 = RECT::default();
        let _ = GetWindowRect(窗口句柄, &mut 矩形);
        列表.borrow_mut().push(窗口信息 {
            句柄: 窗口句柄,
            进程号,
            类名: 转字符串(&类名, 类名长度),
            标题: 转字符串(&标题, 标题长度),
            可见: IsWindowVisible(窗口句柄).as_bool(),
            矩形,
        });
        BOOL(1)
    }
    let 回调指针: WNDENUMPROC = Some(回调);
    let _ = unsafe { EnumWindows(回调指针, LPARAM(&列表 as *const _ as isize)) };

    let 条目 = 列表.borrow();
    if 条目.is_empty() {
        println!("未发现任何微信进程窗口");
        return;
    }
    for (序号, 窗口) in 条目.iter().enumerate() {
        println!(
            "[{}] HWND={:?} pid={} vis={} cls='{}' title='{}' rect=({},{},{},{}) {}x{}",
            序号,
            窗口.句柄,
            窗口.进程号,
            窗口.可见,
            窗口.类名,
            窗口.标题,
            窗口.矩形.left,
            窗口.矩形.top,
            窗口.矩形.right,
            窗口.矩形.bottom,
            窗口.矩形.right - 窗口.矩形.left,
            窗口.矩形.bottom - 窗口.矩形.top
        );
    }
    println!("\n窗口总数: {}", 条目.len());
    println!(
        "可见窗口数: {}",
        条目.iter().filter(|窗口| 窗口.可见).count()
    );
}
