//! 把微信里的图片与视频导出成本地文件。
//!
//! 图片只存在微信的加密 .dat 里，视频虽然已经落盘但文件名是哈希，
//! 这两件事都只有 Python 侧的微信读取 MCP 能算清楚。
//! 这里不改上游代码，而是调用本目录下的 `导出微信媒体.py`：
//! 它 import 上游模块定位并解密，把 jpg / mp4 写到输出目录，结果写进 JSON 文件。

use std::path::PathBuf;
use std::time::Duration;

use serde_json::Value;
use tokio::process::Command;

use crate::配置;

/// 一条成功导出的图片或视频
pub struct 导出媒体 {
    pub 序号: i64,
    /// "图片" 或 "视频"
    pub 类型: String,
    pub 路径: String,
    pub 时长秒: f64,
}

/// 单条导出失败。permanent=true 表示本机确实没有这份媒体，重试无意义。
pub struct 导出失败 {
    pub 序号: i64,
    pub 原因: String,
    pub 永久: bool,
}

/// 一次批量导出的结果：成功文件与逐条失败
pub struct 媒体导出结果 {
    pub 成功: Vec<导出媒体>,
    pub 失败: Vec<导出失败>,
}

pub struct 媒体导出器 {
    python路径: String,
    mcp目录: String,
    数据目录: String,
    输出目录: PathBuf,
    微信进程编号: Option<u32>,
}

impl 媒体导出器 {
    pub fn 新建(
        python路径: &str,
        mcp目录: &str,
        数据目录: &str,
        微信进程编号: Option<u32>,
    ) -> Self {
        媒体导出器 {
            python路径: python路径.to_owned(),
            mcp目录: mcp目录.to_owned(),
            数据目录: 数据目录.to_owned(),
            输出目录: std::env::temp_dir().join("微信自动回复媒体"),
            微信进程编号,
        }
    }

    /// 导出指定会话里的若干条图片或视频。
    /// 整体失败（密钥失效、缺依赖、超时）返回 Err；
    /// 单条失败（本机没下载这条消息的文件）逐条返回，不让整批失败。
    pub async fn 导出(
        &self,
        会话标识: &str,
        序号列表: &[i64],
    ) -> Result<媒体导出结果, String> {
        if 序号列表.is_empty() {
            return Ok(媒体导出结果 {
                成功: Vec::new(),
                失败: Vec::new(),
            });
        }
        std::fs::create_dir_all(&self.输出目录)
            .map_err(|错误| format!("创建媒体输出目录失败: {错误}"))?;

        let 脚本 = 配置::解析相对路径("导出微信媒体.py");
        let 安全标识 = 会话标识.replace(['/', '\\', ':'], "_");
        let 结果文件 = self
            .输出目录
            .join(format!("结果_{}_{}.json", 安全标识, std::process::id()));
        let _ = std::fs::remove_file(&结果文件);

        let mut 命令 = Command::new(&self.python路径);
        命令
            .arg("-u")
            .arg(&脚本)
            .arg("--mcp-dir")
            .arg(&self.mcp目录)
            .arg("--data-dir")
            .arg(&self.数据目录)
            .arg("--out-dir")
            .arg(&self.输出目录)
            .arg("--out-json")
            .arg(&结果文件)
            .arg("--chat")
            .arg(会话标识)
            .arg("--local-ids")
            .arg(
                序号列表
                    .iter()
                    .map(i64::to_string)
                    .collect::<Vec<_>>()
                    .join(","),
            );
        if let Some(进程编号) = self.微信进程编号 {
            命令.arg("--pid").arg(进程编号.to_string());
        }
        // 与微信读取 MCP 子进程保持一致：上游会调 tasklist 这类输出本地代码页的命令
        命令.env("PYTHONUTF8", "0").env("PYTHONIOENCODING", "utf-8");

        let 输出 = tokio::time::timeout(Duration::from_secs(120), 命令.output())
            .await
            .map_err(|_| "导出媒体超时（120 秒）".to_owned())?
            .map_err(|错误| format!("启动导出脚本失败（{}）: {错误}", self.python路径))?;

        let 文本 = std::fs::read_to_string(&结果文件).map_err(|错误| {
            format!(
                "读取导出结果失败（退出码 {:?}）: {错误}；标准错误: {}",
                输出.status.code(),
                String::from_utf8_lossy(&输出.stderr).trim()
            )
        })?;
        let 报文: Value =
            serde_json::from_str(&文本).map_err(|错误| format!("解析导出结果失败: {错误}"))?;

        let 致命错误 = 报文["fatal"].as_str().unwrap_or("");
        if !致命错误.is_empty() {
            return Err(致命错误.to_owned());
        }
        let mut 失败 = Vec::new();
        for 条目 in 报文["errors"].as_array().cloned().unwrap_or_default() {
            失败.push(导出失败 {
                序号: 条目["local_id"].as_i64().unwrap_or(0),
                原因: 条目["error"].as_str().unwrap_or("未知原因").to_owned(),
                永久: 条目["permanent"].as_bool().unwrap_or(false),
            });
        }

        let mut 成功 = Vec::new();
        for 条目 in 报文["media"].as_array().cloned().unwrap_or_default() {
            let 序号 = 条目["local_id"].as_i64().unwrap_or(0);
            let 路径 = 条目["path"].as_str().unwrap_or("").to_owned();
            // 脚本给的是英文类别，统一成消息类型用的中文
            let 类型 = match 条目["kind"].as_str().unwrap_or("") {
                "image" => "图片",
                "video" => "视频",
                _ => continue,
            };
            let 时长秒 = 条目["duration"].as_f64().unwrap_or(0.0);
            if 序号 <= 0 || 路径.is_empty() {
                continue;
            }
            成功.push(导出媒体 {
                序号,
                类型: 类型.to_owned(),
                路径,
                时长秒,
            });
        }
        let _ = std::fs::remove_file(&结果文件);
        Ok(媒体导出结果 { 成功, 失败 })
    }
}
