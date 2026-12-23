use std::{env, net::SocketAddr, path::PathBuf};

use anyhow::{Context, Result};

#[derive(Clone)]
pub(crate) struct 运行配置 {
    pub(crate) 数据库地址: String,
    pub(crate) 令牌密钥: String,
    pub(crate) 接口监听地址: SocketAddr,
    pub(crate) 跨域来源: String,
    pub(crate) 运行模式: String,
    pub(crate) 日志过滤器: String,
    pub(crate) 高德安全密钥: Option<String>,
    /// 高德 Web 服务 Key，用于后端代理逆地理编码（与 JS API Key 不能混用）
    pub(crate) 高德服务密钥: Option<String>,
    /// 访问令牌有效期（秒）。不配置时签发无 exp 的长期令牌，与历史行为完全一致；
    /// 配置后新签发的令牌带 exp，验证侧仍兼容无 exp 的旧令牌，可平滑过渡。
    pub(crate) 访问令牌有效期秒: Option<usize>,
    /// 高德代理允许的 Referer 来源主机（逗号分隔）。留空=不校验，保持历史行为。
    pub(crate) 高德代理来源白名单: Vec<String>,
    /// 高德代理每 IP 每分钟请求上限。不配置=不限流，保持历史行为。
    pub(crate) 高德代理每分钟上限: Option<usize>,
    /// 媒体文件（语音等）根目录。相对路径按进程工作目录解析，默认落在后端项目目录下。
    pub(crate) 媒体目录: PathBuf,
}

impl 运行配置 {
    pub(crate) fn 读取() -> Result<Self> {
        dotenvy::dotenv().ok();

        let 令牌密钥 = env::var("JWT_SECRET").context("必须配置 JWT_SECRET")?;
        anyhow::ensure!(令牌密钥.len() >= 32, "JWT_SECRET 至少需要 32 字节");

        let 接口监听地址 = env::var("API_BIND")
            .unwrap_or_else(|_| "127.0.0.1:8080".to_owned())
            .parse()
            .context("API_BIND 格式无效")?;

        let 运行模式 = env::args().nth(1).unwrap_or_else(|| "all".to_owned());
        anyhow::ensure!(
            matches!(运行模式.as_str(), "all" | "api" | "worker"),
            "运行模式无效: {运行模式}；用法: renwu-houduan [all|api|worker]"
        );

        Ok(Self {
            数据库地址: env::var("DATABASE_URL").context("必须配置 DATABASE_URL")?,
            令牌密钥,
            接口监听地址,
            跨域来源: env::var("CORS_ORIGIN")
                .unwrap_or_else(|_| "http://localhost:5173".to_owned()),
            运行模式,
            日志过滤器: env::var("RUST_LOG")
                .unwrap_or_else(|_| "renwu_houduan=info,tower_http=info".to_owned()),
            高德安全密钥: env::var("AMAP_SECURITY_CODE")
                .ok()
                .filter(|值| !值.trim().is_empty()),
            高德服务密钥: env::var("AMAP_WEB_KEY")
                .ok()
                .filter(|值| !值.trim().is_empty()),
            访问令牌有效期秒: env::var("ACCESS_TOKEN_TTL_SECONDS")
                .ok()
                .filter(|值| !值.trim().is_empty())
                .map(|值| {
                    值.parse::<usize>()
                        .context("ACCESS_TOKEN_TTL_SECONDS 必须为正整数秒")
                })
                .transpose()?
                .filter(|秒| *秒 > 0),
            高德代理来源白名单: env::var("AMAP_PROXY_ALLOWED_REFERERS")
                .unwrap_or_default()
                .split(',')
                .map(str::trim)
                .filter(|来源| !来源.is_empty())
                .map(str::to_owned)
                .collect(),
            高德代理每分钟上限: env::var("AMAP_PROXY_RATE_LIMIT_PER_MIN")
                .ok()
                .filter(|值| !值.trim().is_empty())
                .map(|值| {
                    值.parse::<usize>()
                        .context("AMAP_PROXY_RATE_LIMIT_PER_MIN 必须为正整数")
                })
                .transpose()?
                .filter(|上限| *上限 > 0),
            媒体目录: env::var("MEDIA_DIR")
                .ok()
                .filter(|值| !值.trim().is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("媒体")),
        })
    }
}
