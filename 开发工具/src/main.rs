//! 本机开发反向代理（等价生产 nginx 的 http{} + stream{}）。
//!
//! 监听两个端口，共用同一张开发服务器证书（由 生成证书.ps1 签发）：
//!   - 5175：HTTPS / WSS。按路径分发到后端、EMQX WebSocket、HBuilderX 前端；
//!            WebSocket Upgrade 之后就是全双工字节流，原样透传，不解析帧。
//!   - 8883：原生 MQTT over TLS。TLS 终止后直接把 MQTT 二进制字节流透传到 EMQX 1883。
//!
//! 这样 Web 端 wss、App 端原生 wss、Windows 程序 mqtts 都走同一个入口，
//! 与生产环境「宝塔 nginx 443 + stream 8883 反代」形态一致。

#![allow(non_snake_case)]

use std::path::PathBuf;
use std::sync::Arc;

use rustls::pki_types::PrivateKeyDer;
use rustls::ServerConfig;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsAcceptor;

const HTTP端口: u16 = 5175;
const 原生MQTT端口: u16 = 8883;
const 上游后端主机: &str = "192.168.1.105";
const 上游后端端口: u16 = 8080;
const 上游MQTT_WS主机: &str = "192.168.1.106";
const 上游MQTT_WS端口: u16 = 8083;
const 上游MQTT原生主机: &str = "192.168.1.106";
const 上游MQTT原生端口: u16 = 1883;
const 上游前端主机: &str = "127.0.0.1";
const 上游前端端口: u16 = 5174;

struct 路由 {
    名称: &'static str,
    前缀: &'static [&'static str],
    主机: &'static str,
    端口: u16,
}

const 路由表: &[路由] = &[
    路由 {
        名称: "后端",
        前缀: &["/api/", "/media/", "/health", "/_AMapService/"],
        主机: 上游后端主机,
        端口: 上游后端端口,
    },
    路由 {
        名称: "MQTT-WSS",
        前缀: &["/mqtt"],
        主机: 上游MQTT_WS主机,
        端口: 上游MQTT_WS端口,
    },
    路由 {
        名称: "前端开发服务器",
        前缀: &["/"],
        主机: 上游前端主机,
        端口: 上游前端端口,
    },
];

fn 选路(地址: &str) -> &'static 路由 {
    for 项 in 路由表 {
        for 前缀 in 项.前缀 {
            if 地址 == *前缀 || 地址.starts_with(前缀) {
                return 项;
            }
        }
    }
    路由表.last().unwrap()
}

fn 加载TLS配置() -> Result<Arc<ServerConfig>, String> {
    // rustls 0.23 默认加密后端是 aws-lc-rs
    let 提供者 = rustls::crypto::aws_lc_rs::default_provider();
    let _ = 提供者.clone().install_default();

    let 证书目录 = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("证书");
    let 证书路径 = 证书目录.join("服务器证书.pem");
    let 私钥路径 = 证书目录.join("服务器私钥.pem");

    let 证书文件 = std::fs::File::open(&证书路径)
        .map_err(|e| format!("无法打开服务器证书 {}: {e}", 证书路径.display()))?;
    let 证书链: Vec<_> = rustls_pemfile::certs(&mut std::io::BufReader::new(证书文件))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("解析服务器证书失败: {e}"))?;
    if 证书链.is_empty() {
        return Err("服务器证书.pem 中没有证书".to_owned());
    }

    let 私钥文件 = std::fs::File::open(&私钥路径)
        .map_err(|e| format!("无法打开服务器私钥 {}: {e}", 私钥路径.display()))?;
    let 私钥: PrivateKeyDer = rustls_pemfile::private_key(&mut std::io::BufReader::new(私钥文件))
        .map_err(|e| format!("解析服务器私钥失败: {e}"))?
        .ok_or_else(|| "服务器私钥.pem 中没有私钥".to_owned())?;

    let 配置 = ServerConfig::builder_with_provider(Arc::new(提供者))
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("设置 TLS 协议版本失败: {e}"))?
        .with_no_client_auth()
        .with_single_cert(证书链, 私钥)
        .map_err(|e| format!("构建 TLS 配置失败: {e}"))?;
    Ok(Arc::new(配置))
}

/// 处理 5175 上的一条 HTTPS / WSS 连接。
/// 读完请求头后按路径选上游，把原始请求字节原样转发出去，随后双向拷贝。
/// HTTP 请求/响应与 WebSocket Upgrade 之后的全双工流都用同一套字节透传逻辑。
async fn 处理HTTP连接(stream: TcpStream, 接受器: TlsAcceptor) {
    let 对端 = stream.peer_addr().ok().map(|a| a.to_string()).unwrap_or_default();
    let tls = match 接受器.accept(stream).await {
        Ok(流) => 流,
        Err(错误) => {
            // CertificateUnknown 是客户端主动拒签（未信任开发 CA），不是服务端故障；
            // 客户端重试会瞬间刷屏，默认静默。需要定位来源时设 DEVPROXY_DIAG_TLS=1。
            let 诊断 = std::env::var_os("DEVPROXY_DIAG_TLS").is_some();
            if 诊断 || !错误.to_string().contains("CertificateUnknown") {
                eprintln!("[TLS] 握手失败 {对端}: {错误}");
            }
            return;
        }
    };

    let mut 读端 = BufReader::new(tls);
    let mut 请求行 = String::new();
    if let Err(错误) = 读端.read_line(&mut 请求行).await {
        if 错误.kind() != std::io::ErrorKind::UnexpectedEof {
            eprintln!("[HTTP] 读取请求行失败: {错误}");
        }
        return;
    }
    if 请求行.is_empty() {
        return;
    }

    let mut 头行列表: Vec<Vec<u8>> = Vec::new();
    let mut 头总长 = 请求行.len();
    loop {
        let mut 行 = Vec::new();
        match 读端.read_until(b'\n', &mut 行).await {
            Ok(0) => return,
            Ok(_) => {}
            Err(错误) => {
                eprintln!("[HTTP] 读取请求头失败: {错误}");
                return;
            }
        }
        头总长 += 行.len();
        if 头总长 > 65536 {
            eprintln!("[HTTP] 请求头过大，已断开");
            return;
        }
        let 结束 = 行 == b"\r\n" || 行 == b"\n";
        if !结束 {
            头行列表.push(行);
        }
        if 结束 {
            break;
        }
    }

    // 浏览器默认 HTTP/1.1 keep-alive，会复用同一条 TLS 连接发多个请求。
    // 本代理按连接选一次路，若允许复用，后续 /api/ 请求会被继续打给上一条请求的
    // 上游（例如先请求 / 选到 5174，再请求 /api/... 就拿到 Vite 的 SPA 首页 HTML）。
    // 普通 HTTP 强制 Connection: close，让每个请求独占连接、各自重新选路；
    // WebSocket Upgrade 是长连接隧道，必须保留原请求头并持续双向透传。
    let 是升级 = 头行列表.iter().any(|行| {
        String::from_utf8_lossy(行).to_ascii_lowercase().starts_with("upgrade:")
    });
    let mut 原始头 = Vec::from(请求行.as_bytes());
    if 是升级 {
        for 行 in &头行列表 {
            原始头.extend_from_slice(行);
        }
    } else {
        for 行 in &头行列表 {
            let 小写 = String::from_utf8_lossy(行).to_ascii_lowercase();
            if 小写.starts_with("connection:") || 小写.starts_with("keep-alive:") {
                continue;
            }
            原始头.extend_from_slice(行);
        }
        原始头.extend_from_slice(b"Connection: close\r\n");
    }
    原始头.extend_from_slice(b"\r\n");

    let 路径 = 请求行.split_whitespace().nth(1).unwrap_or("/");
    let 目标 = 选路(路径);
    let 上游地址 = (目标.主机, 目标.端口);

    let mut 上游 = match TcpStream::connect(上游地址).await {
        Ok(流) => 流,
        Err(错误) => {
            eprintln!("[{}] 转发失败 {} {}：{错误}", 目标.名称, 请求行.split_whitespace().next().unwrap_or(""), 路径);
            let 正文 = format!("代理转发失败：{错误}");
            let 响应 = format!(
                "HTTP/1.1 502 Bad Gateway\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{正文}",
                正文.len()
            );
            let _ = 读端.get_mut().write_all(响应.as_bytes()).await;
            return;
        }
    };

    if let Err(错误) = 上游.write_all(&原始头).await {
        eprintln!("[{}] 写入上游失败: {错误}", 目标.名称);
        return;
    }
    // BufReader 里可能还有已读入的请求体字节，copy_bidirectional 会一并送出去
    let _ = tokio::io::copy_bidirectional(&mut 读端, &mut 上游).await;
}

/// 处理 8883 上的原生 MQTT over TLS 连接：TLS 终止后纯字节透传到 EMQX 1883。
async fn 处理原生MQTT连接(stream: TcpStream, 接受器: TlsAcceptor) {
    let 对端 = stream.peer_addr().ok().map(|a| a.to_string()).unwrap_or_default();
    let mut tls = match 接受器.accept(stream).await {
        Ok(流) => 流,
        Err(错误) => {
            let 诊断 = std::env::var_os("DEVPROXY_DIAG_TLS").is_some();
            if 诊断 || !错误.to_string().contains("CertificateUnknown") {
                eprintln!("[mqtts] TLS 握手失败 {对端}: {错误}");
            }
            return;
        }
    };
    let 上游地址 = (上游MQTT原生主机, 上游MQTT原生端口);
    let mut 上游 = match TcpStream::connect(上游地址).await {
        Ok(流) => 流,
        Err(错误) => {
            eprintln!("[mqtts] 连接 EMQX {}:{} 失败: {错误}", 上游地址.0, 上游地址.1);
            return;
        }
    };
    let _ = tokio::io::copy_bidirectional(&mut tls, &mut 上游).await;
}

#[tokio::main]
async fn main() -> Result<(), String> {
    let 配置 = 加载TLS配置()?;
    let 接受器 = TlsAcceptor::from(配置);

    let http监听 = TcpListener::bind(("0.0.0.0", HTTP端口))
        .await
        .map_err(|e| format!("监听 {HTTP端口} 失败: {e}"))?;
    let mqtt监听 = TcpListener::bind(("0.0.0.0", 原生MQTT端口))
        .await
        .map_err(|e| format!("监听 {原生MQTT端口} 失败: {e}"))?;

    println!("开发反代已启动（HTTP/WSS + 原生 mqtts）");
    println!("  页面   https://192.168.1.105:{HTTP端口}/");
    println!("  接口   https://192.168.1.105:{HTTP端口}/api/v1");
    println!("  WSS    wss://192.168.1.105:{HTTP端口}/mqtt   -> {上游MQTT_WS主机}:{上游MQTT_WS端口}");
    println!("  MQTTS  mqtts://192.168.1.105:{原生MQTT端口}       -> {上游MQTT原生主机}:{上游MQTT原生端口}");
    println!("  按 Ctrl+C 停止");

    let http接受器 = 接受器.clone();
    let 任务HTTP = tokio::spawn(async move {
        loop {
            match http监听.accept().await {
                Ok((流, _)) => {
                    let 接受器 = http接受器.clone();
                    tokio::spawn(async move { 处理HTTP连接(流, 接受器).await });
                }
                Err(错误) => eprintln!("[HTTPS] accept 失败: {错误}"),
            }
        }
    });

    let 任务MQTT = tokio::spawn(async move {
        loop {
            match mqtt监听.accept().await {
                Ok((流, _)) => {
                    let 接受器 = 接受器.clone();
                    tokio::spawn(async move { 处理原生MQTT连接(流, 接受器).await });
                }
                Err(错误) => eprintln!("[mqtts] accept 失败: {错误}"),
            }
        }
    });

    let _ = tokio::try_join!(任务HTTP, 任务MQTT);
    Ok(())
}
