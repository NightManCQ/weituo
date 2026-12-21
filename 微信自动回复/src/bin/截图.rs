//! GDI 截图工具：抓取微信主窗口客户区保存为 BMP
//! 用法：截图.exe <输出路径.bmp>

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;

use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateDCW, DeleteDC, DeleteObject,
    GetDIBits, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, SRCCOPY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId,
    IsWindowVisible, SetForegroundWindow, ShowWindow, SW_RESTORE, WNDENUMPROC,
};

fn 查找微信窗口() -> Option<(HWND, RECT)> {
    unsafe extern "system" fn 回调(窗口句柄: HWND, 参数: LPARAM) -> BOOL {
        let 输出 = &mut *(参数.0 as *mut Option<(HWND, RECT)>);
        if !IsWindowVisible(窗口句柄).as_bool() {
            return BOOL(1);
        }
        let mut 进程号 = 0u32;
        GetWindowThreadProcessId(窗口句柄, Some(&mut 进程号));
        let mut 类名 = [0u16; 256];
        let 类名长度 = GetClassNameW(窗口句柄, &mut 类名);
        let mut 标题 = [0u16; 512];
        let 标题长度 = GetWindowTextW(窗口句柄, &mut 标题);
        if 类名长度 > 0 && 标题长度 > 0 {
            let 类名文本 = OsString::from_wide(&类名[..类名长度 as usize])
                .to_string_lossy()
                .into_owned();
            let 标题文本 = OsString::from_wide(&标题[..标题长度 as usize])
                .to_string_lossy()
                .into_owned();
            if 标题文本 == "微信" && 类名文本.starts_with("Qt") {
                let mut 矩形 = RECT::default();
                let _ = GetWindowRect(窗口句柄, &mut 矩形);
                *输出 = Some((窗口句柄, 矩形));
                return BOOL(0);
            }
        }
        BOOL(1)
    }
    let mut 结果: Option<(HWND, RECT)> = None;
    let 回调指针: WNDENUMPROC = Some(回调);
    let _ = unsafe {
        EnumWindows(
            回调指针,
            LPARAM(&mut 结果 as *mut Option<(HWND, RECT)> as isize),
        )
    };
    结果
}

fn main() {
    let 输出路径 = std::env::args().nth(1).unwrap_or_else(|| "截图.bmp".into());
    let Some((句柄, 矩形)) = 查找微信窗口() else {
        eprintln!("未找到微信主窗口");
        std::process::exit(1);
    };
    unsafe {
        let _ = ShowWindow(句柄, SW_RESTORE);
        let _ = SetForegroundWindow(句柄);
    }
    std::thread::sleep(std::time::Duration::from_millis(600));

    let 宽 = (矩形.right - 矩形.left) as i32;
    let 高 = (矩形.bottom - 矩形.top) as i32;
    println!("窗口尺寸: {宽}x{高} at ({},{})", 矩形.left, 矩形.top);

    unsafe {
        let 屏幕设备 = CreateDCW(windows::core::w!("DISPLAY"), None, None, None);
        if 屏幕设备.0.is_null() {
            eprintln!("CreateDCW failed");
            std::process::exit(1);
        }

        let 内存设备 = CreateCompatibleDC(屏幕设备);
        if 内存设备.0.is_null() {
            eprintln!("CreateCompatibleDC failed");
            std::process::exit(1);
        }
        let 位图 = CreateCompatibleBitmap(屏幕设备, 宽, 高);
        if 位图.0.is_null() {
            eprintln!("CreateCompatibleBitmap failed");
            std::process::exit(1);
        }
        let 原对象 = SelectObject(内存设备, 位图);

        if let Err(错误) = BitBlt(
            内存设备,
            0,
            0,
            宽,
            高,
            屏幕设备,
            矩形.left,
            矩形.top,
            SRCCOPY,
        ) {
            eprintln!("BitBlt failed: {错误:?}");
            std::process::exit(1);
        }

        // BITMAPINFOHEADER: 32bpp, bottom-up
        let mut 位图信息 = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: 宽,
                biHeight: -高, // 顶行优先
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
        let 图像字节数 = (行跨度 * 高) as usize;
        let mut 像素 = vec![0u8; 图像字节数];
        let 读取行数 = GetDIBits(
            内存设备,
            位图,
            0,
            高 as u32,
            Some(像素.as_mut_ptr() as *mut core::ffi::c_void),
            &mut 位图信息,
            DIB_RGB_COLORS,
        );
        if 读取行数 == 0 {
            eprintln!("GetDIBits failed");
            std::process::exit(1);
        }

        // 写 BMP 文件
        use std::io::Write;
        let mut 文件 = std::fs::File::create(&输出路径).expect("create file failed");
        let 文件头长度 = 14u32;
        let 信息头长度 = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        let 总长度 = 文件头长度 + 信息头长度 + 图像字节数 as u32;
        // BITMAPFILEHEADER: 'BM', size, reserved x2, offset
        let mut 文件头 = [0u8; 14];
        文件头[0] = b'B';
        文件头[1] = b'M';
        文件头[2..6].copy_from_slice(&总长度.to_le_bytes());
        文件头[10..14].copy_from_slice(&(文件头长度 + 信息头长度).to_le_bytes());
        文件.write_all(&文件头).unwrap();

        // info header 原始字节
        let 信息头字节 = std::slice::from_raw_parts(
            &位图信息.bmiHeader as *const BITMAPINFOHEADER as *const u8,
            信息头长度 as usize,
        );
        文件.write_all(信息头字节).unwrap();
        文件.write_all(&像素).unwrap();
        println!("已保存: {输出路径}");

        let _ = SelectObject(内存设备, 原对象);
        let _ = DeleteObject(位图);
        let _ = DeleteDC(内存设备);
        let _ = DeleteDC(屏幕设备);
    }
}
