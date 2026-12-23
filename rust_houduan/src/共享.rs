use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use chrono::{DateTime, Utc};
use rumqttc::AsyncClient;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use std::{
    collections::{HashMap, VecDeque},
    net::IpAddr,
    sync::{Arc, Mutex},
    time::Instant,
};
use thiserror::Error;
use tokio::sync::oneshot;
use tracing::error;
use uuid::Uuid;

#[derive(Clone)]
pub(crate) struct 应用状态 {
    pub(crate) 数据库: PgPool,
    pub(crate) 令牌密钥: String,
    /// None = 签发无 exp 的长期令牌（兼容现状）；Some = 新令牌带 exp。
    pub(crate) 访问令牌有效期秒: Option<usize>,
    pub(crate) 消息代理: 消息发布器,
    pub(crate) 高德客户端: reqwest::Client,
    pub(crate) 高德安全密钥: Option<String>,
    /// 高德 Web 服务 Key，仅后端使用，不下发到前端
    pub(crate) 高德服务密钥: Option<String>,
    /// 高德代理 Referer 主机白名单；空 = 不校验（保持历史行为）。
    pub(crate) 高德代理来源白名单: Vec<String>,
    /// 高德代理每 IP 每分钟上限；None = 不限流（保持历史行为）。
    pub(crate) 高德代理每分钟上限: Option<usize>,
    pub(crate) 代理限流器: 代理限流器,
    /// 媒体文件（语音等）根目录，上传时按年月在里面建子目录。
    pub(crate) 媒体目录: std::path::PathBuf,
}

/// 固定窗口限流器：按 IP 统计一分钟内的请求数。仅在高德代理启用，
/// 不配置上限时不会被调用，故不引入额外开销。
#[derive(Clone, Default)]
pub(crate) struct 代理限流器 {
    窗口: Arc<Mutex<HashMap<IpAddr, (usize, Instant)>>>,
}

impl 代理限流器 {
    /// 返回 true 表示允许本次请求，false 表示超过上限。
    pub(crate) fn 允许(&self, ip: IpAddr, 上限: usize) -> bool {
        const 窗口时长: std::time::Duration = std::time::Duration::from_secs(60);
        let 现在 = Instant::now();
        let mut 表 = self.窗口.lock().unwrap_or_else(|e| e.into_inner());
        let 条目 = 表.entry(ip).or_insert((0, 现在));
        if 现在.duration_since(条目.1) >= 窗口时长 {
            *条目 = (0, 现在);
        }
        条目.0 += 1;
        条目.0 <= 上限
    }
}

#[derive(Debug, Serialize)]
pub(crate) struct 接口错误 {
    pub(crate) 消息: String,
}

#[derive(Debug, Error)]
pub(crate) enum 应用错误 {
    #[error("{0}")]
    请求错误(String),
    #[error("{0}")]
    未授权(String),
    #[error("{0}")]
    禁止访问(String),
    #[error("{0}")]
    未找到(String),
    #[error("{0}")]
    冲突(String),
    #[error("{0}")]
    限流(String),
    #[error("{0}")]
    服务不可用(String),
    #[error("服务内部错误")]
    内部错误(#[from] anyhow::Error),
    #[error("数据库操作失败")]
    数据库错误(#[from] sqlx::Error),
}

impl IntoResponse for 应用错误 {
    fn into_response(self) -> Response {
        let (状态, 消息) = match self {
            Self::请求错误(消息) => (StatusCode::BAD_REQUEST, 消息),
            Self::未授权(消息) => (StatusCode::UNAUTHORIZED, 消息),
            Self::禁止访问(消息) => (StatusCode::FORBIDDEN, 消息),
            Self::未找到(消息) => (StatusCode::NOT_FOUND, 消息),
            Self::冲突(消息) => (StatusCode::CONFLICT, 消息),
            Self::限流(消息) => (StatusCode::TOO_MANY_REQUESTS, 消息),
            Self::服务不可用(消息) => (StatusCode::SERVICE_UNAVAILABLE, 消息),
            Self::内部错误(错误) => {
                error!(错误 = %错误, "request failed");
                (StatusCode::INTERNAL_SERVER_ERROR, "服务内部错误".to_owned())
            }
            Self::数据库错误(错误) => {
                error!(错误 = %错误, "database operation failed");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "数据库暂不可用".to_owned(),
                )
            }
        };
        (状态, Json(接口错误 { 消息 })).into_response()
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct 令牌声明 {
    #[serde(rename = "sub")]
    pub(crate) 主体: Uuid,
    #[serde(rename = "exp", skip_serializing_if = "Option::is_none")]
    pub(crate) 过期时间: Option<usize>,
    #[serde(rename = "acl", default, skip_serializing_if = "Option::is_none")]
    pub(crate) 访问控制: Option<消息访问控制>,
}

#[derive(Clone, Debug)]
pub(crate) struct 当前用户 {
    pub(crate) 编号: Uuid,
    pub(crate) 角色列表: Vec<String>,
}

#[derive(Serialize)]
pub(crate) struct 认证响应 {
    pub(crate) 访问令牌: String,
    pub(crate) 令牌类型: &'static str,
    pub(crate) 用户: 用户视图,
}

#[derive(Serialize)]
pub(crate) struct 用户视图 {
    pub(crate) 用户编号: Uuid,
    pub(crate) 登录名: String,
    pub(crate) 昵称: String,
}

#[derive(Deserialize)]
pub(crate) struct 注册请求 {
    #[serde(rename = "login_name")]
    pub(crate) 登录名: String,
    #[serde(rename = "password")]
    pub(crate) 密码: String,
    #[serde(rename = "nickname")]
    pub(crate) 昵称: String,
}

#[derive(Deserialize)]
pub(crate) struct 登录请求 {
    #[serde(rename = "login_name")]
    pub(crate) 登录名: String,
    #[serde(rename = "password")]
    pub(crate) 密码: String,
}

#[derive(Deserialize)]
pub(crate) struct 任务内容请求 {
    #[serde(rename = "title")]
    pub(crate) 标题: String,
    #[serde(rename = "description")]
    pub(crate) 描述: String,
    #[serde(rename = "deadline")]
    pub(crate) 截止时间: Option<DateTime<Utc>>,
    #[serde(rename = "location")]
    pub(crate) 位置: Option<任务位置>,
    #[serde(rename = "reward_points", default)]
    pub(crate) 报酬积分: Option<i64>,
    #[serde(rename = "bidding_deadline", default)]
    pub(crate) 投标截止时间: Option<DateTime<Utc>>,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub(crate) struct 任务位置 {
    #[serde(rename = "经度", alias = "longitude", alias = "lng")]
    pub(crate) 经度: f64,
    #[serde(rename = "纬度", alias = "latitude", alias = "lat")]
    pub(crate) 纬度: f64,
    #[serde(rename = "国", alias = "country", default)]
    pub(crate) 国: Option<String>,
    #[serde(rename = "省", alias = "province", default)]
    pub(crate) 省: Option<String>,
    #[serde(rename = "市", alias = "city", default)]
    pub(crate) 市: Option<String>,
    #[serde(rename = "县", alias = "county", alias = "district", default)]
    pub(crate) 县: Option<String>,
    #[serde(rename = "镇", alias = "town", alias = "township", default)]
    pub(crate) 镇: Option<String>,
    #[serde(rename = "村", alias = "village", default)]
    pub(crate) 村: Option<String>,
    #[serde(rename = "地址", alias = "address", default)]
    pub(crate) 地址: Option<String>,
}

#[derive(Serialize, Deserialize, Clone)]
pub(crate) struct 任务视图 {
    pub(crate) 任务编号: Uuid,
    pub(crate) 发布者编号: Uuid,
    pub(crate) 接单者编号: Option<Uuid>,
    pub(crate) 标题: String,
    pub(crate) 描述: String,
    pub(crate) 任务状态: String,
    pub(crate) 截止时间: Option<DateTime<Utc>>,
    pub(crate) 创建时间: DateTime<Utc>,
    pub(crate) 版本号: i32,
    pub(crate) 位置: Option<任务位置>,
    pub(crate) 报酬积分: Option<i64>,
    pub(crate) 投标截止时间: Option<DateTime<Utc>>,
}

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct 任务投标请求 {
    #[serde(rename = "bid_points", default)]
    pub(crate) 报价积分: i64,
    #[serde(rename = "message", default)]
    pub(crate) 投标说明: String,
    #[serde(rename = "expected_completion_time", default)]
    pub(crate) 预计完成时间: Option<DateTime<Utc>>,
}

#[derive(Debug, Serialize)]
pub(crate) struct 任务投标视图 {
    pub(crate) 投标编号: Uuid,
    pub(crate) 任务编号: Uuid,
    pub(crate) 投标用户编号: Uuid,
    pub(crate) 投标状态: String,
    pub(crate) 报价积分: i64,
    pub(crate) 投标说明: String,
    pub(crate) 预计完成时间: Option<DateTime<Utc>>,
    pub(crate) 创建时间: DateTime<Utc>,
    pub(crate) 更新时间: DateTime<Utc>,
}

/// 委托广场列表的查询参数：状态由服务端固定为「投标中」，这里只保留可选的条数上限。
/// 旧客户端仍可能带 status 参数，serde 默认忽略未知字段，不会报错。
#[derive(Deserialize, Debug)]
pub(crate) struct 任务列表查询 {
    #[serde(rename = "limit")]
    pub(crate) 数量上限: Option<i64>,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct 消息令牌声明 {
    #[serde(rename = "exp", skip_serializing_if = "Option::is_none")]
    pub(crate) 过期时间: Option<usize>,
    #[serde(rename = "username")]
    pub(crate) 用户名: String,
    #[serde(rename = "acl")]
    pub(crate) 访问控制: 消息访问控制,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct 消息访问控制 {
    #[serde(rename = "pub")]
    pub(crate) 发布权限: Vec<String>,
    #[serde(rename = "sub")]
    pub(crate) 订阅权限: Vec<String>,
}

pub(crate) fn 构造用户通知主题(用户编号: Uuid) -> String {
    format!("u/{用户编号}")
}

/// 私聊消息主题：c/会话编号，数据源为 好友_会话.会话编号。
/// 收发双方订阅同一个主题，多端登录时各端都能收到，不依赖「按用户双发」。
pub(crate) fn 构造会话消息主题(会话编号: Uuid) -> String {
    format!("c/{会话编号}")
}

/// 微信中转主题：w/{用户编号}，语义与 u/{用户编号} 一致（都是「发给我」），
/// 但载荷域固定为微信中转事件。
///
/// 刻意只用一个主题、不按微信会话拆分：令牌里的 acl 是一份快照，按会话拆主题意味着
/// 每冒出一个新微信联系人，客户端都要换令牌并重连 MQTT 才能订阅，
/// 正好撞在「前端不允许卡顿」这条线上。多个微信会话靠载荷里的 会话编号 区分。
/// 只有微信链路两端的账号才会被签发这个主题，普通用户拿不到。
pub(crate) fn 构造微信中转主题(用户编号: Uuid) -> String {
    format!("w/{用户编号}")
}

pub(crate) fn 构造任务事件主题(
    关联群组编号: Option<Uuid>, 发布者编号: Uuid
) -> String {
    关联群组编号.map_or_else(
        || 构造用户通知主题(发布者编号),
        |群组编号| format!("q/{群组编号}"),
    )
}

#[cfg(test)]
mod mqtt_主题测试 {
    use super::{
        构造任务事件主题, 构造会话消息主题, 构造微信中转主题, 构造用户通知主题
    };
    use uuid::Uuid;

    #[test]
    fn 委托任务事件按群组或用户编号生成主题() {
        let 群组编号 = Uuid::new_v4();
        let 用户编号 = Uuid::new_v4();
        assert_eq!(
            构造任务事件主题(Some(群组编号), 用户编号),
            format!("q/{群组编号}")
        );
        assert_eq!(构造任务事件主题(None, 用户编号), format!("u/{用户编号}"));
    }

    #[test]
    fn 用户通知主题使用稳定的用户编号() {
        let 用户编号 = Uuid::new_v4();
        assert_eq!(构造用户通知主题(用户编号), format!("u/{用户编号}"));
    }

    #[test]
    fn 私聊消息主题使用好友会话编号() {
        let 会话编号 = Uuid::new_v4();
        assert_eq!(构造会话消息主题(会话编号), format!("c/{会话编号}"));
    }

    #[test]
    fn 微信中转主题按用户编号隔离且与通知主题不同前缀() {
        let 用户编号 = Uuid::new_v4();
        assert_eq!(构造微信中转主题(用户编号), format!("w/{用户编号}"));
        // 同一个用户编号下，通知与微信中转必须是两个不同主题，不能互相串
        assert_ne!(构造微信中转主题(用户编号), 构造用户通知主题(用户编号));
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct 发件箱任务 {
    #[serde(rename = "event_id")]
    pub(crate) 事件编号: Uuid,
}

#[derive(Clone)]
pub(crate) struct 工作者状态 {
    pub(crate) 数据库: PgPool,
    pub(crate) 消息代理: 消息发布器,
}

pub(crate) type 待确认发布 = (Uuid, oneshot::Sender<()>);
pub(crate) type 待发布队列 = Arc<Mutex<VecDeque<待确认发布>>>;
pub(crate) type 发布确认表 = Arc<Mutex<HashMap<u16, 待确认发布>>>;

#[derive(Clone)]
pub(crate) struct 消息发布器 {
    pub(crate) 客户端: AsyncClient,
    pub(crate) 待发送队列: 待发布队列,
    pub(crate) 发布锁: Arc<tokio::sync::Mutex<()>>,
    /// 发布侧也需要清理确认表（超时/失败/断线时），故与事件循环共享同一引用。
    pub(crate) 发布确认表: 发布确认表,
}

#[cfg(test)]
mod 响应字段测试 {
    use super::*;
    use serde_json::Value;

    fn 校验字段(数据: &Value, 预期字段: &[&str]) {
        let 对象 = 数据.as_object().expect("序列化结果应为对象");
        let mut 实际字段: Vec<_> = 对象.keys().map(String::as_str).collect();
        let mut 预期字段 = 预期字段.to_vec();
        实际字段.sort_unstable();
        预期字段.sort_unstable();
        assert_eq!(实际字段, 预期字段);
    }

    #[test]
    fn 所有接口响应均使用中文业务字段名() {
        let 时间 = DateTime::<Utc>::from_timestamp(0, 0).expect("有效时间戳");
        let 用户 = 用户视图 {
            用户编号: Uuid::nil(),
            登录名: "测试用户".into(),
            昵称: "测试昵称".into(),
        };
        let 认证数据 = serde_json::to_value(认证响应 {
            访问令牌: "token".into(),
            令牌类型: "Bearer",
            用户,
        })
        .expect("认证响应应可序列化");
        校验字段(&认证数据, &["访问令牌", "令牌类型", "用户"]);
        校验字段(&认证数据["用户"], &["用户编号", "登录名", "昵称"]);

        let 任务数据 = serde_json::to_value(任务视图 {
            任务编号: Uuid::nil(),
            发布者编号: Uuid::nil(),
            接单者编号: None,
            标题: "标题".into(),
            描述: "描述".into(),
            任务状态: "待接单".into(),
            截止时间: None,
            创建时间: 时间,
            版本号: 1,
            位置: None,
            报酬积分: Some(100),
            投标截止时间: None,
        })
        .expect("任务响应应可序列化");
        校验字段(
            &任务数据,
            &[
                "任务编号",
                "发布者编号",
                "接单者编号",
                "标题",
                "描述",
                "任务状态",
                "截止时间",
                "投标截止时间",
                "创建时间",
                "版本号",
                "位置",
                "报酬积分",
            ],
        );

        let 错误数据 = serde_json::to_value(接口错误 {
            消息: "错误".into(),
        })
        .expect("错误响应应可序列化");
        校验字段(&错误数据, &["消息"]);
    }

    #[test]
    fn 用户与消息代理令牌均不序列化过期时间() {
        let 用户令牌 = serde_json::to_value(令牌声明 {
            主体: Uuid::nil(),
            过期时间: None,
            访问控制: None,
        })
        .expect("用户令牌声明应可序列化");
        assert!(用户令牌.get("exp").is_none());

        let 消息令牌 = serde_json::to_value(消息令牌声明 {
            过期时间: None,
            用户名: Uuid::nil().to_string(),
            访问控制: 消息访问控制 {
                发布权限: Vec::new(),
                订阅权限: Vec::new(),
            },
        })
        .expect("消息令牌声明应可序列化");
        assert!(消息令牌.get("exp").is_none());
    }
}
