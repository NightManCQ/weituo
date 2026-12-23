//! 把微信语音导出成 WAV。
//!
//! 语音本体（SILK v3）存在微信的加密库里，只有 Python 侧的微信读取 MCP 能解。
//! 这里不改上游代码，而是调用本目录下的 `导出微信语音.py`：
//! 它 import 上游模块读出语音并解码成 16 kHz 单声道 WAV，结果写进 JSON 文件。
//! 只依赖 pysilk 与 numpy，不需要语音识别模型。

use std::path::PathBuf;
use std::time::Duration;

use serde_json::Value;
use tokio::process::Command;

use crate::配置;

/// 一条成功导出的语音
pub struct 导出语音 {
    pub 序号: i64,
    pub 路径: String,
    pub 时长秒: f64,
}

pub struct 语音导出器 {
    python路径: String,
    mcp目录: String,
    数据目录: String,
    输出目录: PathBuf,
    微信进程编号: Option<u32>,
}

impl 语音导出器 {
    pub fn 新建(
        python路径: &str,
        mcp目录: &str,
        数据目录: &str,
        微信进程编号: Option<u32>,
    ) -> Self {
        语音导出器 {
            python路径: python路径.to_owned(),
            mcp目录: mcp目录.to_owned(),
            数据目录: 数据目录.to_owned(),
            输出目录: std::env::temp_dir().join("微信自动回复语音"),
            微信进程编号,
        }
    }

    /// 导出指定会话里的若干条语音。
    /// 整体失败（密钥失效、缺 pysilk、超时）返回 Err；
    /// 单条失败（本机库里没这条语音）只打印，不让整批失败。
    pub async fn 导出(
        &self,
        会话标识: &str,
        序号列表: &[i64],
    ) -> Result<Vec<导出语音>, String> {
        if 序号列表.is_empty() {
            return Ok(Vec::new());
        }
        std::fs::create_dir_all(&self.输出目录)
            .map_err(|错误| format!("创建语音输出目录失败: {错误}"))?;

        let 脚本 = 配置::解析相对路径("导出微信语音.py");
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

        let 输出 = tokio::time::timeout(Duration::from_secs(90), 命令.output())
            .await
            .map_err(|_| "导出语音超时（90 秒）".to_owned())?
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
        for 条目 in 报文["errors"].as_array().cloned().unwrap_or_default() {
            eprintln!(
                "[语音] 会话 {会话标识} 序号 {} 导出失败: {}",
                条目["local_id"], 条目["error"]
            );
        }

        let mut 结果 = Vec::new();
        for 条目 in 报文["voices"].as_array().cloned().unwrap_or_default() {
            let 序号 = 条目["local_id"].as_i64().unwrap_or(0);
            let 路径 = 条目["path"].as_str().unwrap_or("").to_owned();
            let 时长秒 = 条目["duration"].as_f64().unwrap_or(0.0);
            if 序号 <= 0 || 路径.is_empty() {
                continue;
            }
            结果.push(导出语音 {
                序号, 路径, 时长秒
            });
        }
        let _ = std::fs::remove_file(&结果文件);
        Ok(结果)
    }
}
