#[path = "接口/任务.rs"]
mod 任务;
#[path = "接口/地图.rs"]
mod 地图;
#[path = "接口/好友.rs"]
mod 好友;
#[path = "接口/媒体.rs"]
mod 媒体;
#[path = "接口/微信.rs"]
mod 微信;
#[path = "接口/消息.rs"]
mod 消息;
#[path = "接口/积分.rs"]
pub(crate) mod 积分;
#[path = "接口/管理.rs"]
mod 管理;
#[path = "接口/群聊.rs"]
mod 群聊;
#[path = "接口/认证.rs"]
mod 认证;

use anyhow::{Context, Result};
use axum::{
    Json, Router,
    body::Body,
    extract::{ConnectInfo, OriginalUri, Path, Request, State},
    http::{HeaderMap, header},
    middleware,
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use serde::Serialize;
use serde_json::Value;
use tower_http::{cors::CorsLayer, trace::TraceLayer};
use tracing::info;

use crate::{共享::*, 配置::运行配置};

pub(crate) async fn 启动(状态: 应用状态, 配置: 运行配置) -> Result<()> {
    let 跨域来源: Vec<axum::http::HeaderValue> = 配置
        .跨域来源
        .split(',')
        .map(str::trim)
        .filter(|来源| !来源.is_empty())
        .map(str::parse)
        .collect::<Result<_, _>>()
        .context("CORS_ORIGIN 格式无效")?;
    anyhow::ensure!(!跨域来源.is_empty(), "CORS_ORIGIN 至少需要配置一个来源");
    let 应用 = Router::new()
        .route("/health", get(健康检查))
        .route("/_AMapService/{*path}", get(代理高德地图服务))
        .route("/api/v1/auth/register", post(认证::注册用户))
        .route("/api/v1/auth/login", post(认证::登录用户))
        .route("/api/v1/auth/mqtt-token", post(认证::刷新消息令牌))
        // 媒体：上传走统一 JSON 包装；读取故意放在 /api/v1 之外，
        // 免得音频二进制被统一响应中间件包成 JSON
        .route(
            "/api/v1/media",
            post(媒体::上传媒体).layer(axum::extract::DefaultBodyLimit::max(媒体::上传请求体上限)),
        )
        .route("/media/{media_id}", get(媒体::读取媒体))
        // 微信中转：上行由共生账号上报，下行由主账号回复；补建接口给存量老账号用
        .route("/api/v1/wechat/companion", post(微信::补建共生账号))
        .route("/api/v1/wechat/messages", post(微信::上报微信消息))
        .route(
            "/api/v1/wechat/conversations/{conversation_id}/messages",
            get(微信::查询微信会话消息),
        )
        .route(
            "/api/v1/wechat/conversations/{conversation_id}/replies",
            post(微信::提交微信回复),
        )
        .route(
            "/api/v1/wechat/contacts",
            post(微信::同步微信联系人).get(微信::查询微信联系人),
        )
        .route("/api/v1/wechat/pending-replies", get(微信::查询待发回复))
        .route(
            "/api/v1/wechat/replies/{reply_id}/result",
            post(微信::提交回复回执),
        )
        .route("/api/v1/map/reverse-geocode", get(地图::逆向地理编码))
        .route("/api/v1/map/nearby-addresses", get(地图::周边地址))
        .route("/api/v1/groups", post(群聊::创建群组))
        .route("/api/v1/my/groups", get(群聊::查询我的群组))
        .route("/api/v1/groups/{group_id}", get(群聊::查询群详情))
        .route(
            "/api/v1/groups/{group_id}/invitations",
            post(群聊::邀请群成员),
        )
        .route(
            "/api/v1/group-invitations/{invitation_id}/accept",
            post(群聊::接受群邀请),
        )
        .route(
            "/api/v1/group-invitations/{invitation_id}/reject",
            post(群聊::拒绝群邀请),
        )
        .route(
            "/api/v1/groups/{group_id}/members/{user_id}",
            delete(群聊::移除群成员),
        )
        .route("/api/v1/groups/{group_id}/leave", delete(群聊::退出群组))
        .route(
            "/api/v1/groups/{group_id}/messages",
            get(群聊::查询群消息).post(群聊::发送群消息),
        )
        .route(
            "/api/v1/tasks",
            get(任务::查询任务列表).post(任务::发布任务),
        )
        .route("/api/v1/my/tasks", get(任务::查询我的已接任务))
        .route("/api/v1/my/published-tasks", get(任务::查询我发布的委托))
        .route("/api/v1/my/claimed-tasks", get(任务::查询我接单的委托))
        .route(
            "/api/v1/tasks/{task_id}/group-chat",
            get(群聊::查询委托群组),
        )
        .route(
            "/api/v1/my/message-conversations",
            get(消息::查询我的消息会话),
        )
        .route(
            "/api/v1/my/message-conversations/{conversation_type}/{conversation_id}",
            delete(消息::隐藏消息会话),
        )
        .route(
            "/api/v1/my/message-conversations/{conversation_type}/{conversation_id}/restore",
            post(消息::恢复消息会话),
        )
        .route("/api/v1/my/friends", get(好友::查询我的好友))
        .route("/api/v1/my/contacts", get(好友::查询联系人列表))
        .route(
            "/api/v1/my/friend-conversations",
            get(好友::查询好友聊天会话),
        )
        .route("/api/v1/my/friends/search", get(好友::搜索用户))
        .route("/api/v1/users/{user_id}", get(好友::查询用户详细信息))
        .route("/api/v1/my/friends/{friend_id}", delete(好友::删除好友))
        .route(
            "/api/v1/my/friends/{friend_id}/messages",
            get(好友::查询私聊消息).post(好友::发送私聊消息),
        )
        .route("/api/v1/my/friend-requests", post(好友::创建好友申请))
        .route(
            "/api/v1/my/friend-requests/{request_id}/accept",
            post(好友::同意好友申请),
        )
        .route(
            "/api/v1/my/friend-requests/{request_id}/reject",
            post(好友::拒绝好友申请),
        )
        .route(
            "/api/v1/tasks/{id}",
            get(任务::查询委托).put(任务::修改任务),
        )
        .route("/api/v1/weituo/{id}", get(任务::查询委托))
        .route("/api/v1/tasks/{id}/claim", post(任务::接取任务))
        .route(
            "/api/v1/tasks/{task_id}/bids",
            get(任务::查询任务投标).post(任务::提交任务投标),
        )
        .route(
            "/api/v1/tasks/{task_id}/bids/{bid_id}/withdraw",
            post(任务::撤回任务投标),
        )
        .route(
            "/api/v1/tasks/{task_id}/bids/{bid_id}/select",
            post(任务::选择任务投标),
        )
        .route("/api/v1/tasks/{id}/start", post(任务::开始任务))
        .route("/api/v1/tasks/{id}/complete", post(任务::完成任务))
        .route(
            "/api/v1/tasks/{id}/accept-completion",
            post(任务::验收完成任务),
        )
        .route("/api/v1/tasks/{id}/cancel", post(任务::取消任务))
        .route("/api/v1/tasks/{id}/release", post(任务::释放任务))
        .route("/api/v1/my/points", get(积分::查询我的积分账户))
        .route("/api/v1/my/points/ledger", get(积分::查询我的积分流水))
        .route(
            "/api/v1/admin/users/{id}/points",
            post(积分::管理员发放积分),
        )
        .route("/api/v1/admin/users/{id}/disable", post(管理::禁用用户))
        .route("/api/v1/admin/users/{id}/enable", post(管理::启用用户))
        .layer(middleware::from_fn_with_state(
            状态.clone(),
            认证::验证可选身份,
        ))
        .layer(middleware::from_fn(统一_json响应))
        .layer(
            CorsLayer::new()
                .allow_origin(跨域来源)
                .allow_methods([
                    axum::http::Method::GET,
                    axum::http::Method::POST,
                    axum::http::Method::PUT,
                    axum::http::Method::DELETE,
                    axum::http::Method::OPTIONS,
                ])
                .allow_headers([
                    header::AUTHORIZATION,
                    header::CONTENT_TYPE,
                    header::RANGE,
                    header::HeaderName::from_static("idempotency-key"),
                ]),
        )
        .layer(TraceLayer::new_for_http())
        .with_state(状态);

    let 监听地址 = 配置.接口监听地址;
    let 监听器 = tokio::net::TcpListener::bind(监听地址)
        .await
        .with_context(|| {
            format!("监听地址 {监听地址} 失败；若端口已占用，请停止旧 API 进程或修改 API_BIND")
        })?;
    info!(%监听地址, "API 已启动");
    axum::serve(
        监听器,
        应用.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .await
    .context("API 服务异常退出")?;
    Ok(())
}

#[derive(Serialize)]
struct 健康响应 {
    状态: &'static str,
}

#[derive(Serialize)]
struct 统一响应 {
    状态码: u16,
    消息: String,
    数据: Value,
}

fn 统一响应内容(状态码: axum::http::StatusCode, 原始数据: Value) -> 统一响应 {
    let 成功 = 状态码.is_success();
    let 消息 = if 成功 {
        match 状态码 {
            axum::http::StatusCode::CREATED => "创建成功".to_owned(),
            axum::http::StatusCode::ACCEPTED => "请求已接受".to_owned(),
            axum::http::StatusCode::NO_CONTENT => "无内容".to_owned(),
            _ => String::new(),
        }
    } else {
        原始数据["消息"]
            .as_str()
            .map(str::to_owned)
            .or_else(|| 原始数据.as_str().map(str::to_owned))
            .or_else(|| 状态码.canonical_reason().map(str::to_owned))
            .unwrap_or_else(|| "请求失败".to_owned())
    };
    统一响应 {
        状态码: 状态码.as_u16(),
        消息,
        数据: if 成功 { 原始数据 } else { Value::Null },
    }
}

fn 构建统一响应(状态码: axum::http::StatusCode, 原始数据: Value) -> Response {
    let mut 响应 = Json(统一响应内容(状态码, 原始数据)).into_response();
    *响应.status_mut() = 状态码;
    响应
}

async fn 统一_json响应(请求: Request, 后续处理: middleware::Next) -> Response {
    let 路径 = 请求.uri().path();
    let 是否接口 = 路径 == "/health" || 路径.starts_with("/api/v1/");
    let 响应 = 后续处理.run(请求).await;
    if !是否接口 {
        return 响应;
    }

    let (mut 响应部分, 响应体) = 响应.into_parts();
    let 原始状态码 = 响应部分.status;
    let 原始字节 = match axum::body::to_bytes(响应体, 16 * 1024 * 1024).await {
        Ok(字节) => 字节,
        Err(错误) => {
            tracing::error!(错误 = %错误, "读取接口响应失败");
            return 构建统一响应(axum::http::StatusCode::INTERNAL_SERVER_ERROR, Value::Null);
        }
    };
    let 原始数据 = if 原始字节.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&原始字节)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&原始字节).into_owned()))
    };

    // A 204 response cannot contain the JSON envelope required by the API contract.
    if 原始状态码 == axum::http::StatusCode::NO_CONTENT {
        响应部分.status = axum::http::StatusCode::OK;
    }
    let 状态码 = 响应部分.status;
    构建统一响应(状态码, 原始数据)
}

async fn 健康检查(
    State(状态): State<应用状态>
) -> Result<Json<健康响应>, 应用错误> {
    sqlx::query("SELECT 1").execute(&状态.数据库).await?;
    Ok(Json(健康响应 { 状态: "ok" }))
}

#[cfg(test)]
mod 统一响应测试 {
    use super::*;

    #[test]
    fn 成功响应保留业务数据并附带统一字段() {
        let 响应 = 统一响应内容(
            axum::http::StatusCode::CREATED,
            serde_json::json!({"任务编号": "task-1"}),
        );
        let 序列化结果 = serde_json::to_value(响应).expect("统一响应应可序列化");

        assert_eq!(序列化结果["状态码"], 201);
        assert_eq!(序列化结果["消息"], "创建成功");
        assert_eq!(序列化结果["数据"]["任务编号"], "task-1");
    }

    #[test]
    fn http状态码与统一响应中的状态码一致() {
        let 响应 = 构建统一响应(
            axum::http::StatusCode::CREATED,
            serde_json::json!({"任务编号": "task-1"}),
        );
        assert_eq!(响应.status(), axum::http::StatusCode::CREATED);
    }

    #[test]
    fn 错误响应统一放入消息并将数据置空() {
        let 响应 = 统一响应内容(
            axum::http::StatusCode::BAD_REQUEST,
            serde_json::json!({"消息": "参数无效"}),
        );
        let 序列化结果 = serde_json::to_value(响应).expect("统一响应应可序列化");

        assert_eq!(序列化结果["状态码"], 400);
        assert_eq!(序列化结果["消息"], "参数无效");
        assert!(序列化结果["数据"].is_null());
    }
}

pub(super) fn 提取幂等键(请求头: &HeaderMap) -> Result<String, 应用错误> {
    let 值 = 请求头
        .get("idempotency-key")
        .ok_or_else(|| 应用错误::请求错误("必须提供 Idempotency-Key 请求头".into()))?
        .to_str()
        .map_err(|_| 应用错误::请求错误("Idempotency-Key 格式无效".into()))?
        .trim();
    if 值.is_empty() || 值.len() > 100 {
        return Err(应用错误::请求错误(
            "Idempotency-Key 长度需为 1-100 字节".into(),
        ));
    }
    Ok(值.to_owned())
}

async fn 代理高德地图服务(
    State(状态): State<应用状态>,
    Path(路径): Path<String>,
    请求头: HeaderMap,
    OriginalUri(请求地址): OriginalUri,
    ConnectInfo(连接信息): ConnectInfo<std::net::SocketAddr>,
) -> Result<Response, 应用错误> {
    if !有效的高德服务路径(&路径) {
        return Err(应用错误::请求错误("高德地图服务路径无效".into()));
    }
    // 可选防护：配置了来源白名单时校验 Referer 主机；留空则保持历史行为不校验。
    if !状态.高德代理来源白名单.is_empty() {
        let 来源主机 = 请求头
            .get(header::REFERER)
            .and_then(|值| 值.to_str().ok())
            .and_then(提取主机)
            .ok_or_else(|| 应用错误::禁止访问("地图服务请求来源无效".into()))?;
        if !状态
            .高德代理来源白名单
            .iter()
            .any(|允许| 允许.eq_ignore_ascii_case(&来源主机))
        {
            return Err(应用错误::禁止访问(
                "地图服务请求来源不被允许".into(),
            ));
        }
    }
    // 可选防护：配置了上限时按 IP 做每分钟限流。
    if let Some(上限) = 状态.高德代理每分钟上限 {
        if !状态.代理限流器.允许(连接信息.ip(), 上限) {
            return Err(应用错误::限流(
                "地图服务请求过于频繁，请稍后再试".into(),
            ));
        }
    }
    let 安全密钥 = 状态
        .高德安全密钥
        .as_deref()
        .ok_or_else(|| 应用错误::服务不可用("地图服务尚未配置".into()))?;
    let 主机 = if 路径 == "v4/map/styles" || 路径.starts_with("v4/map/styles/") {
        "webapi.amap.com"
    } else {
        "restapi.amap.com"
    };
    let mut 上游地址 = reqwest::Url::parse(&format!("https://{主机}/{路径}"))
        .map_err(|_| 应用错误::内部错误(anyhow::anyhow!("高德地图代理地址无效")))?;
    if let Some(查询) = 请求地址.query() {
        上游地址.set_query(Some(查询));
    }
    let 查询参数: Vec<_> = 上游地址
        .query_pairs()
        .filter(|(名称, _)| 名称 != "jscode")
        .map(|(名称, 值)| (名称.into_owned(), 值.into_owned()))
        .collect();
    上游地址.set_query(None);
    {
        let mut 参数 = 上游地址.query_pairs_mut();
        for (名称, 值) in 查询参数 {
            参数.append_pair(&名称, &值);
        }
        参数.append_pair("jscode", 安全密钥);
    }

    let mut 上游请求 = 状态.高德客户端.get(上游地址);
    if let Some(来源页) = 请求头.get(header::REFERER) {
        上游请求 = 上游请求.header(header::REFERER, 来源页);
    }
    let 上游响应 = 上游请求
        .send()
        .await
        .map_err(|_| 应用错误::内部错误(anyhow::anyhow!("高德地图上游请求失败")))?;
    let 状态码 = axum::http::StatusCode::from_u16(上游响应.status().as_u16())
        .map_err(|_| 应用错误::内部错误(anyhow::anyhow!("高德地图响应状态无效")))?;
    let 内容类型 = 上游响应.headers().get(header::CONTENT_TYPE).cloned();
    let 内容 = 上游响应
        .bytes()
        .await
        .map_err(|_| 应用错误::内部错误(anyhow::anyhow!("读取高德地图响应失败")))?;
    let mut 响应 = Response::builder().status(状态码);
    if let Some(内容类型) = 内容类型 {
        响应 = 响应.header(header::CONTENT_TYPE, 内容类型);
    }
    响应
        .body(Body::from(内容))
        .map_err(|_| 应用错误::内部错误(anyhow::anyhow!("构造高德地图响应失败")))
}

/// 从 Referer 提取主机（不含端口）。只做字符串解析，不引入额外依赖。
fn 提取主机(referer: &str) -> Option<String> {
    // 合法 Referer 必须带协议；无协议的裸串不视为有效来源。
    let 去掉协议 = referer.split_once("://")?.1;
    let 主机与端口 = 去掉协议.split('/').next()?;
    if 主机与端口.is_empty() {
        return None;
    }
    // 去掉端口（含 IPv6 方括号场景的兼容处理）
    let 主机 = if let Some((左, _)) = 主机与端口.rsplit_once(':') {
        if 主机与端口.starts_with('[') {
            左.trim_end_matches(']')
        } else if 左.chars().all(|c| c.is_ascii_digit()) {
            主机与端口
        } else {
            左
        }
    } else {
        主机与端口
    };
    (!主机.is_empty()).then(|| 主机.to_owned())
}

fn 有效的高德服务路径(路径: &str) -> bool {
    let 格式有效 = !路径.is_empty()
        && 路径
            .bytes()
            .all(|字节| 字节.is_ascii_alphanumeric() || matches!(字节, b'/' | b'.' | b'_' | b'-'))
        && 路径.split('/').all(|片段| 片段 != "." && 片段 != "..");
    格式有效
        && (路径 == "v3/geocode/geo"
            || 路径 == "v3/geocode/regeo"
            || 路径 == "v3/log/init"
            || 路径 == "v4/map/styles"
            || 路径.starts_with("v4/map/styles/"))
}

#[cfg(test)]
mod 高德代理路径测试 {
    use super::{提取主机, 有效的高德服务路径};

    #[test]
    fn referer主机提取支持带端口与不带端口() {
        assert_eq!(
            提取主机("http://localhost:5173/app"),
            Some("localhost".into())
        );
        assert_eq!(
            提取主机("https://example.com/a/b"),
            Some("example.com".into())
        );
        assert_eq!(
            提取主机("http://192.168.1.102:5173/"),
            Some("192.168.1.102".into())
        );
        assert_eq!(提取主机(""), None);
        assert_eq!(提取主机("not a url"), None);
    }

    #[test]
    fn 代理只接受固定主机可处理的安全路径片段() {
        assert!(有效的高德服务路径("v3/geocode/regeo"));
        assert!(有效的高德服务路径("v3/geocode/geo"));
        assert!(有效的高德服务路径("v3/log/init"));
        assert!(有效的高德服务路径("v4/map/styles/abc"));
        assert!(!有效的高德服务路径("../internal"));
        assert!(!有效的高德服务路径("v3/%2e%2e/internal"));
        assert!(!有效的高德服务路径("v3/anything"));
        assert!(!有效的高德服务路径("https://example.com"));
    }
}
