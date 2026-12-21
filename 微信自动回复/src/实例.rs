//! 保证同一台机器上只跑一个本程序实例。
//!
//! 两个实例会用同一个 MQTT 客户端编号连 broker，broker 只保留后连上的那个，
//! 表现就是「Connection closed by peer abruptly」反复重连、回复事件时有时无。
//! 所以中转启动时先结束已经在跑的同名进程；结束不掉就拒绝启动，
//! 免得两个实例互相顶号、谁也收不到消息。
//!
//! 判定只看可执行文件名，所以任何子命令（服务、中转）都算同类。

use std::time::Duration;

use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};

/// 本程序自己的文件名，例如 微信自动回复.exe
fn 本程序文件名() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|路径| 路径.file_name().map(|名| 名.to_string_lossy().to_string()))
        .unwrap_or_default()
}

/// 列出正在运行的同名进程编号，不含自己。
fn 列出同名进程编号(程序名: &str) -> Vec<u32> {
    let mut 结果 = Vec::new();
    let 自身编号 = std::process::id();
    unsafe {
        let Ok(快照) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return 结果;
        };
        let mut 表项 = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut 当前 = Process32FirstW(快照, &mut 表项);
        while 当前.is_ok() {
            if 表项.th32ProcessID != 自身编号 {
                let 进程名 = crate::宽缓冲转字符串(&表项.szExeFile);
                if 进程名.eq_ignore_ascii_case(程序名) {
                    结果.push(表项.th32ProcessID);
                }
            }
            当前 = Process32NextW(快照, &mut 表项);
        }
        let _ = CloseHandle(快照);
    }
    结果
}

/// 结束指定进程，返回是否成功发起结束。
fn 结束进程(进程编号: u32) -> bool {
    unsafe {
        let Ok(句柄) = OpenProcess(PROCESS_TERMINATE, false, 进程编号) else {
            return false;
        };
        let 成功 = TerminateProcess(句柄, 1).is_ok();
        let _ = CloseHandle(句柄);
        成功
    }
}

/// 结束其它同名实例并确认它们真的退出了；退不掉就返回错误，由调用方拒绝启动。
pub fn 确保唯一实例() -> Result<(), String> {
    let 程序名 = 本程序文件名();
    if 程序名.is_empty() {
        // 拿不到自己的文件名就没法判断同类，宁可放行也不要误杀别的进程
        return Ok(());
    }

    let 其他实例 = 列出同名进程编号(&程序名);
    if 其他实例.is_empty() {
        return Ok(());
    }
    println!(
        "[实例] 发现 {} 个已在运行的实例，准备结束: {其他实例:?}",
        其他实例.len()
    );
    for 进程编号 in &其他实例 {
        if !结束进程(*进程编号) {
            eprintln!("[实例] 结束进程 {进程编号} 失败");
        }
    }

    // 结束是异步的，等它真正退出；最多等 3 秒
    for _ in 0..10 {
        std::thread::sleep(Duration::from_millis(300));
        if 列出同名进程编号(&程序名).is_empty() {
            println!("[实例] 已确保本机只有一个实例");
            return Ok(());
        }
    }

    let 残留 = 列出同名进程编号(&程序名);
    Err(format!(
        "已有同名实例在运行且无法结束（进程编号 {残留:?}），请先手动关闭它"
    ))
}
