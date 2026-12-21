//! UIA 探针：dump 微信窗口控件树，用于确定登录态/会话识别特征
//! 用法：cargo run --release --bin 控件探测

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use windows::Win32::Foundation::{BOOL, HWND, LPARAM};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, TreeScope_Children, TreeScope_Descendants,
    UIA_CONTROLTYPE_ID,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
    SetForegroundWindow, ShowWindow, SW_RESTORE, WNDENUMPROC,
};

fn 宽串转文本(原文: windows::core::BSTR) -> String {
    if 原文.is_empty() {
        String::new()
    } else {
        原文.to_string()
    }
}

fn 查找微信窗口句柄() -> Option<HWND> {
    unsafe extern "system" fn 回调(窗口句柄: HWND, 参数: LPARAM) -> BOOL {
        let 输出 = &mut *(参数.0 as *mut Option<HWND>);
        if !IsWindowVisible(窗口句柄).as_bool() {
            return BOOL(1);
        }
        let mut 进程号 = 0u32;
        GetWindowThreadProcessId(窗口句柄, Some(&mut 进程号));
        let mut 类名缓冲 = [0u16; 256];
        let 类名长度 = GetClassNameW(窗口句柄, &mut 类名缓冲);
        let mut 标题缓冲 = [0u16; 512];
        let 标题长度 = GetWindowTextW(窗口句柄, &mut 标题缓冲);
        if 类名长度 > 0 && 标题长度 > 0 {
            let 类名 = OsString::from_wide(&类名缓冲[..类名长度 as usize])
                .to_string_lossy()
                .into_owned();
            let 标题 = OsString::from_wide(&标题缓冲[..标题长度 as usize])
                .to_string_lossy()
                .into_owned();
            if 标题 == "微信" && 类名.starts_with("Qt") {
                *输出 = Some(窗口句柄);
                return BOOL(0);
            }
        }
        BOOL(1)
    }
    let mut 结果: Option<HWND> = None;
    let 回调指针: WNDENUMPROC = Some(回调);
    let _ = unsafe { EnumWindows(回调指针, LPARAM(&mut 结果 as *mut Option<HWND> as isize)) };
    结果
}

fn 控件类型名(控件类型: UIA_CONTROLTYPE_ID) -> &'static str {
    match 控件类型.0 {
        50000 => "Button",
        50001 => "Calendar",
        50002 => "CheckBox",
        50003 => "ComboBox",
        50004 => "Edit",
        50005 => "Document",
        50006 => "Hyperlink",
        50007 => "Image",
        50008 => "ListItem",
        50009 => "List",
        50010 => "Menu",
        50011 => "MenuBar",
        50012 => "MenuItem",
        50013 => "ProgressBar",
        50014 => "RadioButton",
        50015 => "ScrollBar",
        50017 => "Slider",
        50018 => "Spinner",
        50019 => "SplitButton",
        50020 => "Text",
        50021 => "ToolTip",
        50022 => "Tree",
        50023 => "TreeItem",
        50024 => "Tab",
        50025 => "TabItem",
        50029 => "DataItem",
        50030 => "Custom",
        50032 => "Window",
        50033 => "Pane",
        50034 => "Group",
        _ => "Other",
    }
}

fn 转储元素(
    元素: &IUIAutomationElement,
    深度: usize,
    最大深度: usize,
    计数: &mut usize,
    上限: usize,
) {
    if 深度 > 最大深度 || *计数 >= 上限 {
        return;
    }
    let 名称 = unsafe { 元素.CurrentName() }
        .map(宽串转文本)
        .unwrap_or_default();
    let 类名 = unsafe { 元素.CurrentClassName() }
        .map(宽串转文本)
        .unwrap_or_default();
    let 自动化标识 = unsafe { 元素.CurrentAutomationId() }
        .map(宽串转文本)
        .unwrap_or_default();
    let 类型名 = unsafe { 元素.CurrentControlType() }
        .map(控件类型名)
        .unwrap_or("?");
    if !名称.is_empty() || !类名.is_empty() || 自动化标识.contains("edit") || 类型名 == "Edit"
    {
        println!(
            "{:indent$}[{深度}] {} name='{}' class='{}' aid='{}'",
            "",
            类型名,
            名称,
            类名,
            自动化标识,
            indent = 深度 * 2
        );
        *计数 += 1;
    }
    if 深度 >= 最大深度 || *计数 >= 上限 {
        return;
    }
    let 条件 = unsafe { 取真条件() };
    let Ok(子元素) = (unsafe { 元素.FindAll(TreeScope_Children, &条件) }) else {
        return;
    };
    let 数量 = unsafe { 子元素.Length() }.unwrap_or(0).max(0) as usize;
    for 索引 in 0..数量 {
        if *计数 >= 上限 {
            break;
        }
        if let Ok(子元素项) = unsafe { 子元素.GetElement(索引 as i32) } {
            转储元素(&子元素项, 深度 + 1, 最大深度, 计数, 上限);
        }
    }
}

// 用线程局部持有一个 true condition 的副本，避免每次 unsafe 裸调用
thread_local! {
    static 真条件实例: std::cell::RefCell<Option<windows::Win32::UI::Accessibility::IUIAutomationCondition>> =
        std::cell::RefCell::new(None);
}

unsafe fn 取真条件() -> windows::Win32::UI::Accessibility::IUIAutomationCondition {
    真条件实例.with(|缓存| {
        let mut 借用 = 缓存.borrow_mut();
        if 借用.is_none() {
            if let Ok(条件) = unsafe { 取自动化实例() }.CreateTrueCondition() {
                *借用 = Some(条件);
            }
        }
        借用.clone().unwrap()
    })
}

thread_local! {
    static 自动化实例: std::cell::RefCell<Option<IUIAutomation>> = std::cell::RefCell::new(None);
}

unsafe fn 取自动化实例() -> IUIAutomation {
    自动化实例.with(|缓存| {
        let mut 借用 = 缓存.borrow_mut();
        if 借用.is_none() {
            let 实例: IUIAutomation = unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_ALL) }
                .expect("CoCreateInstance IUIAutomation failed");
            *借用 = Some(实例);
        }
        借用.clone().unwrap()
    })
}

fn main() {
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let Some(句柄) = 查找微信窗口句柄() else {
        eprintln!("未找到微信窗口");
        return;
    };
    unsafe {
        let _ = ShowWindow(句柄, SW_RESTORE);
        let _ = SetForegroundWindow(句柄);
    }
    std::thread::sleep(std::time::Duration::from_millis(500));

    let 自动化 = unsafe { 取自动化实例() };
    let 根元素 = match unsafe { 自动化.ElementFromHandle(句柄) } {
        Ok(元素) => 元素,
        Err(错误) => {
            eprintln!("ElementFromHandle 失败: {错误:?}");
            return;
        }
    };
    println!(
        "=== 微信窗口 UIA 控件树（标题: {}）===",
        std::env::args().nth(1).unwrap_or_default()
    );

    let mut 计数 = 0usize;
    转储元素(&根元素, 0, 3, &mut 计数, 200);
    println!("\n--- 共 dump {计数} 个非空元素 ---");

    // 额外统计：整个子树里 Edit / Button 的数量与名字（浅层 descendants 限制）
    let 条件 = unsafe { 取真条件() };
    if let Ok(全部) = unsafe { 根元素.FindAll(TreeScope_Descendants, &条件) } {
        let 总数 = unsafe { 全部.Length() }.unwrap_or(0).max(0);
        println!("\n=== Descendants 总数: {总数} ===");
        let mut 编辑框数 = 0;
        let mut 按钮数 = 0;
        for 索引 in 0..总数.min(500) {
            if let Ok(元素) = unsafe { 全部.GetElement(索引) } {
                let 类型值 = unsafe { 元素.CurrentControlType() }
                    .map(|值| 值.0)
                    .unwrap_or(0);
                if 类型值 == 50004 {
                    编辑框数 += 1;
                }
                if 类型值 == 50000 {
                    按钮数 += 1;
                }
            }
        }
        println!("Edit 控件数: {编辑框数}, Button 控件数: {按钮数}");
    }
    unsafe {
        CoUninitialize();
    }
}
