//! 微信读取 MCP 的长驻子进程客户端。
//!
//! 上游项目是只读的 Python MCP 服务，这里只负责把它的 stdio JSON-RPC 变成 Rust 调用，
//! 不改动上游任何代码，也不 fork。
//!
//! 刻意保持长驻而不是每次调用重启进程：上游的增量解密缓存只在进程存活期间有效，
//! 每次调用都重启等于每一轮都重新解密微信数据库，成本高得离谱。

use serde_json::{json, Value};
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

pub struct 微信读取 {
    子进程: Child,
    输入: ChildStdin,
    输出: BufReader<ChildStdout>,
    /// JSON-RPC 请求编号，逐次递增，用它把响应和请求对上
    序号: u64,
}

impl 微信读取 {
    /// 启动子进程并完成握手。
    ///
    /// `微信进程编号` 传给上游的 `--pid`：上游默认用 tasklist 找微信进程，
    /// 找不到时（本程序已确认 tasklist 在某些环境看不到微信）由调用方直接指定。
    pub async fn 启动(
        python路径: &str,
        mcp目录: &str,
        数据目录: Option<&str>,
        微信进程编号: Option<u32>,
    ) -> Result<Self, String> {
        let 目录 = std::path::Path::new(mcp目录);
        let 服务脚本 = 目录.join("server").join("mcp_server.py");
        if !服务脚本.exists() {
            return Err(format!(
                "找不到微信读取 MCP 服务脚本: {}。请把 微信读取mcp 目录放在本程序同目录，\
                 且其中必须有 server/mcp_server.py",
                服务脚本.display()
            ));
        }

        let mut 命令 = Command::new(python路径);
        // -u 让子进程不缓冲输出，否则读不到响应行
        命令.arg("-u").arg(&服务脚本);
        if let Some(数据目录) = 数据目录 {
            命令.arg("--data-dir").arg(数据目录);
        }
        if let Some(进程编号) = 微信进程编号 {
            命令.arg("--pid").arg(进程编号.to_string());
        }
        // 上游会用 tasklist 之类的系统命令找微信进程，这些命令在中文系统上输出的是
        // 本地代码页（GBK）。Python 开着 UTF-8 模式时会把它们当 UTF-8 解码而报错，
        // 所以这里关掉 UTF-8 模式；同时用 PYTHONIOENCODING 把标准输入输出固定成 UTF-8，
        // 保证 JSON-RPC 报文里的中文能被本程序正确读取。
        命令.env("PYTHONUTF8", "0");
        命令.env("PYTHONIOENCODING", "utf-8");
        命令
            .current_dir(目录)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            // 错误输出直接透到控制台，方便排查上游报错
            .stderr(Stdio::inherit());

        let mut 子进程 = 命令
            .spawn()
            .map_err(|错误| format!("启动微信读取 MCP 失败（{python路径}）: {错误}"))?;
        let 输入 = 子进程
            .stdin
            .take()
            .ok_or_else(|| "微信读取 MCP 没有可用的标准输入".to_owned())?;
        let 输出 = 子进程
            .stdout
            .take()
            .ok_or_else(|| "微信读取 MCP 没有可用的标准输出".to_owned())?;
        let mut 客户端 = 微信读取 {
            子进程,
            输入,
            输出: BufReader::new(输出),
            序号: 0,
        };
        客户端.握手().await?;
        Ok(客户端)
    }

    /// 写一行 JSON-RPC 报文（上游用换行分帧）。
    async fn 写入一行(&mut self, 报文: &Value) -> Result<(), String> {
        let 一行 = format!("{报文}\n");
        self.输入
            .write_all(一行.as_bytes())
            .await
            .map_err(|错误| format!("写入 MCP 请求失败: {错误}"))?;
        self.输入
            .flush()
            .await
            .map_err(|错误| format!("刷新 MCP 请求失败: {错误}"))
    }

    /// 发一个带编号的请求，并等到编号相同的响应。
    /// 上游可能先发通知或别的响应，这些一律跳过。
    async fn 发送请求(&mut self, 方法: &str, 参数: Value) -> Result<Value, String> {
        self.序号 += 1;
        let 本次编号 = self.序号;
        let 请求 = json!({
            "jsonrpc": "2.0",
            "id": 本次编号,
            "method": 方法,
            "params": 参数
        });
        self.写入一行(&请求).await?;

        loop {
            let mut 行 = String::new();
            let 读取字节数 = self
                .输出
                .read_line(&mut 行)
                .await
                .map_err(|错误| format!("读取 MCP 响应失败: {错误}"))?;
            if 读取字节数 == 0 {
                return Err("进程已退出".to_owned());
            }
            let 行 = 行.trim();
            if 行.is_empty() {
                continue;
            }
            let 响应: Value = serde_json::from_str(行)
                .map_err(|错误| format!("解析 MCP 响应失败: {错误}；原始内容: {行}"))?;
            if 响应.get("id").and_then(Value::as_u64) != Some(本次编号) {
                continue;
            }
            if let Some(错误) = 响应.get("error") {
                return Err(format!("MCP 调用 {方法} 失败: {错误}"));
            }
            return Ok(响应.get("result").cloned().unwrap_or(Value::Null));
        }
    }

    async fn 握手(&mut self) -> Result<(), String> {
        self.发送请求(
            "initialize",
            json!({
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": {"name": "微信自动回复", "version": "1.0"}
            }),
        )
        .await?;
        // 这条是通知，没有编号，不需要等响应
        self.写入一行(&json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        }))
        .await
    }

    /// 调用一个 MCP 工具，返回它 content[0].text 里解析出来的 JSON。
    pub async fn 调用工具(&mut self, 名称: &str, 参数: Value) -> Result<Value, String> {
        let 结果 = self
            .发送请求("tools/call", json!({"name": 名称, "arguments": 参数}))
            .await?;
        if 结果.get("isError").and_then(Value::as_bool) == Some(true) {
            let 错误文本 = 结果["content"][0]["text"].as_str().unwrap_or("未知错误");
            return Err(format!("MCP 工具 {名称} 报错: {错误文本}"));
        }
        let 文本 = 结果["content"][0]["text"]
            .as_str()
            .ok_or_else(|| format!("MCP 工具 {名称} 没有返回文本内容"))?;
        // 上游把结果序列化成 JSON 字符串塞在 text 里，这里再解析一次
        let 结果 = serde_json::from_str(文本).unwrap_or_else(|_| Value::String(文本.to_owned()));
        // 上游所有工具都把业务数据包在 {"_notice":..., "data": {...}} 里。
        // 调用方只关心 data；没有 data 的返回原样交回，避免误伤未来新增的工具。
        if let Some(数据) = 结果.get("data") {
            return Ok(数据.clone());
        }
        Ok(结果)
    }

    /// 结束子进程。
    pub async fn 关闭(mut self) {
        let _ = self.子进程.kill().await;
    }
}
