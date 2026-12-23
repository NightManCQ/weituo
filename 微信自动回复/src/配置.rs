//! 中转模式的运行配置，全部来自程序目录下的 env.yml。
//!
//! 相对路径一律相对程序所在目录解析。微信读取 MCP 的最小运行单元必须与本程序
//! 同目录放置（微信读取mcp），程序目录本身不再内置 Python 解释器。

// 字段名要跟 env.yml 的键名一致，里面带 MQTT / MCP / Python 这类缩写，
// 混排时会被 snake_case 检查拦下，这里按模块放行
#![allow(non_snake_case)]

use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Deserialize)]
pub struct 运行配置 {
    /// 共生账号登录名（主账号登录名加 `_im`）
    pub 账号: String,
    /// 共生账号密码，与主账号完全一致
    pub 密码: String,
    /// 后端接口根地址，例如 http://192.168.1.103:8080/api/v1
    pub 接口地址: String,
    /// MQTT broker 地址，例如 mqtts://192.168.1.105:8883
    #[serde(default = "默认MQTT地址")]
    pub MQTT地址: String,
    /// 可选的开发自签 CA 证书路径（相对程序目录解析）。
    /// 开发环境填本地反代的 开发根CA.pem，让 https / mqtts 走同一份信任根；
    /// 生产环境留空即可走系统/内置根证书，分发包不带任何证书。
    #[serde(default)]
    pub CA证书路径: Option<String>,
    /// 微信读取 MCP 最小运行单元的目录（必须与程序同目录）
    #[serde(default = "默认MCP目录")]
    pub MCP目录: String,
    /// MCP 的数据目录，缺省时用 MCP 目录下的 .mcp_data
    #[serde(default)]
    pub MCP数据目录: Option<String>,
    /// Python 解释器：纯命令名（如 python）走系统 PATH，写路径才按程序目录解析
    #[serde(default = "默认Python路径")]
    pub Python路径: String,
    /// 轮询微信新消息的间隔（秒）
    #[serde(default = "默认刷新间隔秒")]
    pub 刷新间隔秒: u64,
    /// 只监听这些微信会话标识；留空表示监听全部私聊会话
    #[serde(default)]
    pub 监听会话: Vec<String>,
    /// 模拟模式：不启动微信读取 MCP，按固定节奏伪造微信消息，用来联调整条链路。
    /// 回复也不会用 UI 自动化发到微信，直接回报成功。
    #[serde(default)]
    pub 模拟微信消息: bool,
    /// 启动时跳过历史消息：先静默读一遍每个会话，把当前最大 local_id 作为游标，
    /// 只上报此后新来的消息。默认 true；设 false 可恢复全量上报（首次接入或清库后重建用）。
    #[serde(default = "默认启动时跳过历史")]
    pub 启动时跳过历史: bool,
}

fn 默认MQTT地址() -> String {
    "mqtt://127.0.0.1:1883".to_owned()
}

fn 默认MCP目录() -> String {
    "微信读取mcp".to_owned()
}

fn 默认Python路径() -> String {
    "python".to_owned()
}

fn 默认刷新间隔秒() -> u64 {
    5
}

fn 默认启动时跳过历史() -> bool {
    true
}

/// 读取并校验 env.yml。
pub fn 读取配置(路径: &str) -> Result<运行配置, String> {
    let 实际路径 = 解析相对路径(路径);
    let 文本 = std::fs::read_to_string(&实际路径)
        .map_err(|错误| format!("读取配置文件 {} 失败: {错误}", 实际路径.display()))?;
    // Windows 记事本保存 UTF-8 会带 BOM，YAML 解析器不认，先去掉
    let 文本 = 文本.trim_start_matches('\u{feff}');

    let 配置: 运行配置 = serde_yaml::from_str(文本)
        .map_err(|错误| format!("解析配置文件 {} 失败: {错误}", 实际路径.display()))?;

    if 配置.账号.trim().is_empty() || 配置.密码.is_empty() || 配置.接口地址.trim().is_empty()
    {
        return Err("env.yml 缺少 账号 / 密码 / 接口地址".to_owned());
    }
    if 配置.刷新间隔秒 == 0 {
        return Err("env.yml 的 刷新间隔秒 必须大于 0".to_owned());
    }
    Ok(配置)
}

/// 把配置里的相对路径解析成绝对路径。
///
/// 先按程序所在目录解析（MCP 最小单元就放在程序同目录）；
/// 找不到再按当前工作目录解析，这样开发期用 `cargo run` 也能直接跑。
/// 绝对路径原样返回。
pub fn 解析相对路径(原始: &str) -> PathBuf {
    let 路径 = Path::new(原始);
    if 路径.is_absolute() {
        return 路径.to_path_buf();
    }

    let 程序目录 = std::env::current_exe()
        .ok()
        .and_then(|程序| 程序.parent().map(Path::to_path_buf));
    if let Some(目录) = &程序目录 {
        let 候选 = 目录.join(路径);
        if 候选.exists() {
            return 候选;
        }
    }

    let 当前目录候选 = std::env::current_dir()
        .map(|目录| 目录.join(路径))
        .unwrap_or_else(|_| 路径.to_path_buf());
    if 当前目录候选.exists() {
        return 当前目录候选;
    }

    // 都不存在时仍返回程序目录下的路径，报错信息里能看出期望的位置
    程序目录
        .map(|目录| 目录.join(路径))
        .unwrap_or_else(|| 路径.to_path_buf())
}

/// 读取可选的开发自签 CA 证书内容；未配置时返回 None，表示走默认信任根。
pub fn 读取开发CA(路径: Option<&str>) -> Result<Option<Vec<u8>>, String> {
    let Some(原始) = 路径.map(str::trim).filter(|值| !值.is_empty()) else {
        return Ok(None);
    };
    let 实际路径 = 解析相对路径(原始);
    let 字节 = std::fs::read(&实际路径)
        .map_err(|错误| format!("读取 CA 证书 {} 失败: {错误}", 实际路径.display()))?;
    if 字节.is_empty() {
        return Err(format!("CA 证书 {} 是空文件", 实际路径.display()));
    }
    Ok(Some(字节))
}

/// 构造异步 HTTP 客户端，按需要加载开发 CA。
pub fn 构建异步客户端(
    开发CA: Option<&[u8]>,
    超时: std::time::Duration,
) -> Result<reqwest::Client, String> {
    let mut 构建器 = reqwest::Client::builder().timeout(超时);
    if let Some(字节) = 开发CA {
        let 证书 = reqwest::Certificate::from_pem(字节)
            .map_err(|错误| format!("解析开发 CA 证书失败: {错误}"))?;
        构建器 = 构建器.add_root_certificate(证书);
    }
    构建器
        .build()
        .map_err(|错误| format!("创建 HTTP 客户端失败: {错误}"))
}

/// 构造 rustls 客户端配置：开发加载指定 CA，生产使用系统/内置根证书。
pub fn 构建TLS客户端配置(开发CA: Option<&[u8]>) -> Result<rustls::ClientConfig, String> {
    let 提供者 = std::sync::Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut 根库 = rustls::RootCertStore::empty();
    match 开发CA {
        Some(字节) => {
            let 证书列表: Vec<_> = rustls_pemfile::certs(&mut std::io::BufReader::new(字节))
                .collect::<Result<Vec<_>, _>>()
                .map_err(|错误| format!("解析开发 CA 证书失败: {错误}"))?;
            if 证书列表.is_empty() {
                return Err("开发 CA 证书里没有 PEM 证书".to_owned());
            }
            for 证书 in 证书列表 {
                根库
                    .add(证书)
                    .map_err(|错误| format!("加入开发 CA 信任根失败: {错误}"))?;
            }
        }
        None => {
            let 系统根 = rustls_native_certs::load_native_certs();
            根库.add_parsable_certificates(系统根.certs);
        }
    }
    Ok(rustls::ClientConfig::builder_with_provider(提供者)
        .with_safe_default_protocol_versions()
        .map_err(|错误| format!("设置 TLS 协议版本失败: {错误}"))?
        .with_root_certificates(根库)
        .with_no_client_auth())
}
