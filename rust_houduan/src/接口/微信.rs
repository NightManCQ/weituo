use argon2::{
    Argon2,
    password_hash::{PasswordHash, PasswordVerifier},
};
use axum::{
    Json,
    extract::{Extension, Path, Query, State},
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::共享::*;
use crate::接口::媒体::{
    媒体时长, 构造媒体正文, 构造消息媒体地址, 绑定媒体归属
};

// ============================================================
// 请求与响应结构
// ============================================================

/// 共生账号批量上报微信消息。一次请求可以带多个会话、每个会话多条消息，
/// 这样一轮轮询只需要一次 HTTP 调用。
#[derive(Deserialize)]
pub(super) struct 上报微信消息请求 {
    #[serde(rename = "会话列表", alias = "conversations")]
    pub(super) 会话列表: Vec<上报会话>,
}

#[derive(Deserialize)]
pub(super) struct 上报会话 {
    /// 微信侧会话标识：私聊是 wxid_xxx，群聊是 xxx@chatroom
    #[serde(rename = "微信会话标识", alias = "chat_id")]
    pub(super) 微信会话标识: String,
    /// 微信侧显示名，回复时靠它搜索切会话
    #[serde(rename = "微信会话名称", alias = "chat_name")]
    pub(super) 微信会话名称: String,
    #[serde(rename = "是否群聊", alias = "is_group", default)]
    pub(super) 是否群聊: bool,
    #[serde(rename = "消息列表", alias = "messages")]
    pub(super) 消息列表: Vec<上报消息>,
}

#[derive(Deserialize)]
pub(super) struct 上报消息 {
    /// 微信 local_id，单调递增，用作幂等键
    #[serde(rename = "微信消息序号", alias = "local_id")]
    pub(super) 微信消息序号: i64,
    #[serde(rename = "发送者", alias = "sender", default)]
    pub(super) 发送者: String,
    #[serde(rename = "消息类型", alias = "type", default = "默认消息类型")]
    pub(super) 消息类型: String,
    #[serde(rename = "消息正文", alias = "text")]
    pub(super) 消息正文: String,
    /// 语音、图片、视频消息对应的媒体编号：客户端先上传文件，再随消息一起上报
    #[serde(rename = "媒体编号", alias = "media_id", default)]
    pub(super) 媒体编号: Option<Uuid>,
    /// 微信消息原始时间戳（秒）。缺省时用服务端接收时间。
    #[serde(rename = "消息时间戳", alias = "timestamp", default)]
    pub(super) 消息时间戳: Option<i64>,
}

fn 默认消息类型() -> String {
    "text".to_owned()
}

/// 微信链路的消息类型是英文（text / voice / image / video），媒体那套判断用的是中文。
/// 这里统一成中文好复用媒体逻辑；库里仍按上报的英文原样存，前端也按英文认类型。
fn 统一消息类型(微信类型: &str) -> &str {
    match 微信类型 {
        "voice" => "语音",
        "image" => "图片",
        "video" => "视频",
        _ => "文本",
    }
}

#[derive(Serialize)]
pub(super) struct 会话游标视图 {
    pub(super) 微信会话标识: String,
    /// 后端已落库的最大 local_id，客户端据此推进本地游标
    pub(super) 已接收最大序号: i64,
}

#[derive(Serialize)]
pub(super) struct 上报结果视图 {
    pub(super) 新增条数: usize,
    pub(super) 会话游标: Vec<会话游标视图>,
}

#[derive(Serialize)]
pub(super) struct 微信消息视图 {
    pub(super) 消息编号: Uuid,
    pub(super) 会话编号: Uuid,
    pub(super) 同步序号: i64,
    pub(super) 方向: String,
    pub(super) 微信消息序号: Option<i64>,
    /// 发送者身份标识：微信来信是 wxid，主人回复是主账号昵称
    pub(super) 发送者: String,
    /// 展示用昵称：微信来信从联系人表 join 出来，查不到时为空，前端回退到发送者
    pub(super) 发送者显示名: String,
    pub(super) 消息类型: String,
    pub(super) 消息正文: String,
    /// 语音消息的播放地址（相对路径，前端拼主机与令牌）；没有音频时为空
    pub(super) 音频地址: Option<String>,
    pub(super) 语音时长秒: Option<f64>,
    /// 图片与视频消息的媒体地址（相对路径，前端拼主机与令牌）；其它类型为空
    pub(super) 媒体地址: Option<String>,
    pub(super) 视频时长秒: Option<f64>,
    pub(super) 投递状态: String,
    /// 投递失败原因；成功时为空。前端据此判断能否原编号重发
    pub(super) 失败原因: Option<String>,
    /// 最近一次投递失败时间；原编号重发窗口从此时间计算
    pub(super) 失败时间: Option<DateTime<Utc>>,
    /// 客户端幂等编号；前端重发分流（原编号 vs 新编号）要用
    pub(super) 客户端消息编号: Option<String>,
    pub(super) 创建时间: DateTime<Utc>,
}

/// 共生账号待发送的回复。微信自动回复重连后靠它补发 MQTT 期间漏掉的事件。
#[derive(Serialize)]
pub(super) struct 待发回复视图 {
    pub(super) 回复编号: Uuid,
    pub(super) 会话编号: Uuid,
    pub(super) 微信会话标识: String,
    pub(super) 微信会话名称: String,
    pub(super) 消息正文: String,
    pub(super) 创建时间: DateTime<Utc>,
}

#[derive(Deserialize)]
pub(super) struct 微信消息查询条件 {
    #[serde(rename = "limit")]
    pub(super) 数量上限: Option<i64>,
    after_sequence: Option<i64>,
}

#[cfg(test)]
mod 微信消息查询条件测试 {
    use super::微信消息查询条件;

    #[test]
    fn 查询条件可解析增量游标() {
        let 条件: 微信消息查询条件 =
            serde_json::from_str(r#"{"after_sequence":142,"limit":100}"#).unwrap();
        assert_eq!(条件.after_sequence, Some(142));
        assert_eq!(条件.数量上限, Some(100));
    }
}

#[derive(Deserialize)]
pub(super) struct 微信回复请求 {
    #[serde(rename = "客户端消息编号", alias = "client_message_id")]
    pub(super) 客户端消息编号: String,
    #[serde(rename = "消息正文", alias = "content")]
    pub(super) 消息正文: String,
}

#[derive(Deserialize)]
pub(super) struct 回复回执请求 {
    #[serde(rename = "成功", alias = "success")]
    pub(super) 成功: bool,
    #[serde(rename = "失败原因", alias = "error", default)]
    pub(super) 失败原因: Option<String>,
}

/// 同步联系人：一条微信联系人的最小字段集。
/// 窗口从本机 MCP 缓存库读出来后整批 POST 上来。
#[derive(Deserialize)]
pub(super) struct 联系人条目 {
    /// 微信标识 = contact.db 的 username（wxid），对比与 upsert 的唯一键
    #[serde(rename = "微信标识", alias = "wxid")]
    pub(super) 微信标识: String,
    #[serde(rename = "微信账号", alias = "wechat_id", default)]
    pub(super) 微信账号: String,
    #[serde(rename = "昵称", alias = "nickname", default)]
    pub(super) 昵称: String,
    #[serde(rename = "备注", alias = "remark", default)]
    pub(super) 备注: String,
    #[serde(rename = "显示名", alias = "display_name", default)]
    pub(super) 显示名: String,
    #[serde(rename = "头像地址", alias = "avatar", default)]
    pub(super) 头像地址: String,
    #[serde(rename = "类型", alias = "type", default)]
    pub(super) 类型: String,
}

#[derive(Deserialize)]
pub(super) struct 同步联系人请求 {
    #[serde(rename = "联系人列表", alias = "contacts")]
    pub(super) 联系人列表: Vec<联系人条目>,
}

#[derive(Serialize)]
pub(super) struct 同步联系人响应 {
    pub(super) 同步条数: usize,
}

/// 查询联系人：给窗口做对比式同步，返回该链路下已同步的全部联系人。
#[derive(Serialize)]
pub(super) struct 联系人视图 {
    pub(super) 微信标识: String,
    pub(super) 微信账号: String,
    pub(super) 昵称: String,
    pub(super) 备注: String,
    pub(super) 显示名: String,
    pub(super) 头像地址: String,
    pub(super) 类型: String,
    pub(super) 同步时间: DateTime<Utc>,
}

#[derive(Deserialize)]
pub(super) struct 补建共生账号请求 {
    /// 主账号密码。共生账号密码必须与主账号一致，所以补建时要用主账号密码来生成摘要。
    #[serde(rename = "密码", alias = "password")]
    pub(super) 密码: String,
}

#[derive(Serialize)]
pub(super) struct 补建共生账号响应 {
    pub(super) 共生账号编号: Uuid,
    pub(super) 共生登录名: String,
}

// ============================================================
// 公共查询
// ============================================================

fn 当前用户编号(用户: Option<Extension<当前用户>>) -> Result<Uuid, 应用错误> {
    用户
        .map(|Extension(用户)| 用户.编号)
        .ok_or_else(|| 应用错误::未授权("请先登录".into()))
}

/// 按共生账号查链路，返回 (链路编号, 主账号编号)。
/// 只有链路里的共生账号才有资格上报微信消息。
async fn 查询共生链路(
    数据库: &PgPool, 共生编号: Uuid
) -> Result<(Uuid, Uuid), 应用错误> {
    let 记录 = sqlx::query(
        r#"SELECT "链路编号", "主账号编号" FROM "微信_链路"
           WHERE "共生账号编号" = $1 AND "链路状态" = '正常'"#,
    )
    .bind(共生编号)
    .fetch_optional(数据库)
    .await?
    .ok_or_else(|| 应用错误::禁止访问("当前账号没有绑定微信链路".into()))?;
    Ok((记录.get("链路编号"), 记录.get("主账号编号")))
}

/// 按主账号查链路，返回 (链路编号, 共生账号编号)。
async fn 查询主账号链路(
    数据库: &PgPool,
    主账号编号: Uuid,
) -> Result<(Uuid, Uuid), 应用错误> {
    let 记录 = sqlx::query(
        r#"SELECT "链路编号", "共生账号编号" FROM "微信_链路"
           WHERE "主账号编号" = $1 AND "链路状态" = '正常'"#,
    )
    .bind(主账号编号)
    .fetch_optional(数据库)
    .await?
    .ok_or_else(|| 应用错误::禁止访问("当前账号没有绑定微信链路".into()))?;
    Ok((记录.get("链路编号"), 记录.get("共生账号编号")))
}

/// 校验会话属于指定链路，返回该会话的微信侧标识与名称。
async fn 查询链路内会话(
    数据库: &PgPool,
    链路编号: Uuid,
    会话编号: Uuid,
) -> Result<(String, String), 应用错误> {
    let 记录 = sqlx::query(
        r#"SELECT "微信会话标识", "微信会话名称" FROM "微信_会话"
           WHERE "会话编号" = $1 AND "链路编号" = $2"#,
    )
    .bind(会话编号)
    .bind(链路编号)
    .fetch_optional(数据库)
    .await?
    .ok_or_else(|| 应用错误::未找到("微信会话不存在".into()))?;
    Ok((记录.get("微信会话标识"), 记录.get("微信会话名称")))
}

/// 把一条记录转成前端要的消息视图。
fn 组装消息视图(记录: &sqlx::postgres::PgRow) -> 微信消息视图 {
    // 查询消息时 join 出显示名；提交回复的 INSERT RETURNING 没有这一列，回退空串
    let 发送者显示名: String = 记录.try_get("发送者显示名").unwrap_or_default();
    // 这几列在部分查询里不存在（如提交回复的 RETURNING），用 try_get 容错
    let 失败原因: Option<String> = 记录.try_get("失败原因").unwrap_or(None);
    let 失败时间: Option<DateTime<Utc>> = 记录.try_get("失败时间").unwrap_or(None);
    let 客户端消息编号: Option<String> = 记录.try_get("客户端消息编号").unwrap_or(None);
    let 媒体编号: Option<Uuid> = 记录.try_get("媒体编号").unwrap_or(None);
    let 语音时长秒: Option<f64> = 记录.try_get("语音时长秒").unwrap_or(None);
    let 视频时长秒: Option<f64> = 记录.try_get("视频时长秒").unwrap_or(None);
    let 消息类型: String = 记录.get("消息类型");
    // 语音走音频地址，图片与视频走媒体地址；库里存的是英文类型，分配地址前统一成中文
    let 地址 = 构造消息媒体地址(统一消息类型(&消息类型), 媒体编号);
    微信消息视图 {
        消息编号: 记录.get("消息编号"),
        会话编号: 记录.get("会话编号"),
        同步序号: 记录.get("同步序号"),
        方向: 记录.get("方向"),
        微信消息序号: 记录.get("微信消息序号"),
        发送者: 记录.get("发送者"),
        发送者显示名,
        消息类型,
        消息正文: 记录.get("消息正文"),
        音频地址: 地址.音频地址,
        语音时长秒,
        媒体地址: 地址.媒体地址,
        视频时长秒,
        投递状态: 记录.get("投递状态"),
        失败原因,
        失败时间,
        客户端消息编号,
        创建时间: 记录.get("创建时间"),
    }
}

/// 事务提交后立刻投递一次，worker 只负责兜底重试。
/// 与好友私聊、群聊保持同一套做法，避免消息要等下一个扫描节拍才到。
fn 立即投递事件(状态: &应用状态, 事件编号列表: Vec<Uuid>) {
    for 事件编号 in 事件编号列表 {
        let 数据库 = 状态.数据库.clone();
        let 消息代理 = 状态.消息代理.clone();
        tokio::spawn(async move {
            if let Err(错误) =
                crate::工作者::发布单个发件箱事件(&数据库, &消息代理, 事件编号).await
            {
                tracing::error!(%事件编号, error = %错误, "微信中转事件立即投递失败");
            }
        });
    }
}

// ============================================================
// 上行：共生账号上报微信消息
// ============================================================

pub(super) async fn 上报微信消息(
    State(状态): State<应用状态>,
    用户: Option<Extension<当前用户>>,
    Json(内容): Json<上报微信消息请求>,
) -> Result<Json<上报结果视图>, 应用错误> {
    let 共生编号 = 当前用户编号(用户)?;
    let (链路编号, 主账号编号) = 查询共生链路(&状态.数据库, 共生编号).await?;

    let mut 事务 = 状态.数据库.begin().await?;
    let mut 新增条数 = 0usize;
    let mut 会话游标 = Vec::new();
    let mut 待投递事件 = Vec::new();

    for 会话 in &内容.会话列表 {
        let 标识 = 会话.微信会话标识.trim();
        let 名称 = 会话.微信会话名称.trim();
        if 标识.is_empty() || 名称.is_empty() {
            continue;
        }

        // 会话按 (链路, 微信会话标识) 唯一：微信侧改了备注名时这里顺手更新名称，
        // 回复时才能搜到正确的会话。
        let 会话编号: Uuid = sqlx::query(
            r#"INSERT INTO "微信_会话"
               ("会话编号", "链路编号", "微信会话标识", "微信会话名称", "是否群聊")
               VALUES ($1, $2, $3, $4, $5)
               ON CONFLICT ("链路编号", "微信会话标识")
               DO UPDATE SET "微信会话名称" = EXCLUDED."微信会话名称",
                             "是否群聊" = EXCLUDED."是否群聊"
               RETURNING "会话编号""#,
        )
        .bind(Uuid::new_v4())
        .bind(链路编号)
        .bind(标识)
        .bind(名称)
        .bind(会话.是否群聊)
        .fetch_one(&mut *事务)
        .await?
        .get("会话编号");

        let 有效消息列表: Vec<_> = 会话
            .消息列表
            .iter()
            .filter(|消息| {
                let 正文 = 消息.消息正文.trim();
                let 系统类型 = 统一消息类型(消息.消息类型.trim());
                正文.chars().count() <= 4000 && (!正文.is_empty() || 系统类型 != "文本")
            })
            .collect();
        let 新消息数量 = i64::try_from(有效消息列表.len()).map_err(|_| {
            应用错误::内部错误(anyhow::anyhow!("微信消息批次超出同步序号范围"))
        })?;
        let mut 下一个同步序号 = if 新消息数量 == 0 {
            0
        } else {
            let 最后同步序号: i64 = sqlx::query_scalar(
                r#"UPDATE "微信_会话"
                   SET "最后同步序号" = "最后同步序号" + $2
                   WHERE "会话编号" = $1
                   RETURNING "最后同步序号""#,
            )
            .bind(会话编号)
            .bind(新消息数量)
            .fetch_one(&mut *事务)
            .await?;
            最后同步序号 - 新消息数量 + 1
        };

        let mut 本会话新增 = 0usize;
        let mut 剩余消息数量 = 有效消息列表.len();
        for 消息 in 有效消息列表 {
            let 传入正文 = 消息.消息正文.trim();
            let 消息类型 = 消息.消息类型.trim();
            let 系统类型 = 统一消息类型(消息类型);
            let 当前同步序号 = 下一个同步序号;
            剩余消息数量 -= 1;
            if 剩余消息数量 > 0 {
                下一个同步序号 += 1;
            }
            let 发送者 = 消息.发送者.trim();
            let 创建时间 = 消息
                .消息时间戳
                .and_then(|秒| DateTime::<Utc>::from_timestamp(秒, 0))
                .unwrap_or_else(Utc::now);

            // 媒体消息：先把媒体绑到这条链路上，重复上报时已绑到同一目标，直接放行
            let 媒体时长 = match 消息.媒体编号 {
                Some(媒体编号) => {
                    绑定媒体归属(&mut 事务, 媒体编号, 共生编号, "微信链路", 链路编号).await?
                }
                None => 媒体时长 {
                    语音时长秒: None,
                    视频时长秒: None,
                },
            };
            let 正文 = if 传入正文.is_empty() {
                构造媒体正文(系统类型, &媒体时长)
            } else {
                传入正文.to_owned()
            };
            let 地址 = 构造消息媒体地址(系统类型, 消息.媒体编号);

            // local_id 唯一：重复上报命中冲突后不产生新记录，也就不会重复发事件
            let 记录 = sqlx::query(
                r#"INSERT INTO "微信_消息"
                   ("消息编号", "会话编号", "方向", "微信消息序号", "发送者",
                    "消息类型", "消息正文", "媒体编号", "同步序号", "投递状态", "创建时间")
                   VALUES ($1, $2, '微信来信', $3, $4, $5, $6, $7, $8, '已送达', $9)
                   ON CONFLICT ("会话编号", "微信消息序号") DO NOTHING
                   RETURNING "消息编号""#,
            )
            .bind(Uuid::new_v4())
            .bind(会话编号)
            .bind(消息.微信消息序号)
            .bind(发送者)
            .bind(消息类型)
            .bind(&正文)
            .bind(消息.媒体编号)
            .bind(当前同步序号)
            .bind(创建时间)
            .fetch_optional(&mut *事务)
            .await?;
            let Some(记录) = 记录 else {
                continue;
            };
            let 消息编号: Uuid = 记录.get("消息编号");
            本会话新增 += 1;
            新增条数 += 1;

            let 事件编号 = Uuid::new_v4();
            let 事件 = serde_json::json!({
                "事件编号": 事件编号,
                "事件类型": "微信消息已创建",
                "结构版本": 1,
                "发生时间": Utc::now(),
                "会话编号": 会话编号,
                "数据": {
                    "会话编号": 会话编号,
                    "消息编号": 消息编号,
                    "微信会话标识": 标识,
                    "微信消息序号": 消息.微信消息序号,
                    "发送者": 发送者,
                    "消息类型": 消息类型,
                    "消息正文": &正文,
                    "音频地址": 地址.音频地址,
                    "语音时长秒": 媒体时长.语音时长秒,
                    "媒体地址": 地址.媒体地址,
                    "视频时长秒": 媒体时长.视频时长秒,
                    "创建时间": 创建时间
                }
            });
            sqlx::query(
                r#"INSERT INTO "事务发件箱" ("事件编号", "事件类型", "主题", "事件内容")
                   VALUES ($1, '微信消息已创建', $2, $3)"#,
            )
            .bind(事件编号)
            .bind(构造微信中转主题(主账号编号))
            .bind(事件)
            .execute(&mut *事务)
            .await?;
            待投递事件.push(事件编号);
        }

        if 本会话新增 > 0 {
            // 会话摘要直接取库里最新一条，避免并发上报时摘要被旧消息盖回去
            sqlx::query(
                r#"UPDATE "微信_会话" c
                   SET "最近消息" = 最新."消息正文", "最近消息时间" = 最新."创建时间"
                   FROM (
                       SELECT "消息正文", "创建时间" FROM "微信_消息"
                       WHERE "会话编号" = $1
                       ORDER BY "创建时间" DESC, "消息编号" DESC
                       LIMIT 1
                   ) 最新
                   WHERE c."会话编号" = $1"#,
            )
            .bind(会话编号)
            .execute(&mut *事务)
            .await?;
        }

        // 游标取库里真实最大值：这一批全是重复消息时也能让客户端继续往前推
        let 已接收最大序号: i64 = sqlx::query_scalar(
            r#"SELECT COALESCE(MAX("微信消息序号"), 0) FROM "微信_消息"
               WHERE "会话编号" = $1"#,
        )
        .bind(会话编号)
        .fetch_one(&mut *事务)
        .await?;
        会话游标.push(会话游标视图 {
            微信会话标识: 标识.to_owned(),
            已接收最大序号,
        });
    }

    事务.commit().await?;
    立即投递事件(&状态, 待投递事件);

    Ok(Json(上报结果视图 {
        新增条数, 会话游标
    }))
}

// ============================================================
// 主账号侧：读消息、提交回复
// ============================================================

pub(super) async fn 查询微信会话消息(
    State(状态): State<应用状态>,
    Path(会话编号): Path<Uuid>,
    Query(条件): Query<微信消息查询条件>,
    用户: Option<Extension<当前用户>>,
) -> Result<Json<Vec<微信消息视图>>, 应用错误> {
    let 主账号编号 = 当前用户编号(用户)?;
    let after = 条件.after_sequence;
    crate::接口::消息::校验消息同步游标(after, None)?;
    let (链路编号, _) = 查询主账号链路(&状态.数据库, 主账号编号).await?;
    查询链路内会话(&状态.数据库, 链路编号, 会话编号).await?;

    let 限制 = 条件.数量上限.unwrap_or(100).clamp(1, 200);
    let 记录集 = if let Some(after) = after {
        sqlx::query(
            r#"SELECT m."消息编号", m."会话编号", m."同步序号", m."方向", m."微信消息序号",
                      m."发送者", m."消息类型", m."消息正文", m."投递状态", m."创建时间",
                      m."失败原因", m."失败时间", m."客户端消息编号", m."媒体编号",
                      f."语音时长秒", f."视频时长秒",
                      COALESCE(c."显示名", '') AS "发送者显示名"
               FROM (
                   SELECT * FROM "微信_消息"
                   WHERE "会话编号" = $1 AND "同步序号" > $2
                   ORDER BY "同步序号" ASC
                   LIMIT $3
               ) m
               LEFT JOIN "微信_联系人" c
                 ON c."链路编号" = $4 AND c."微信标识" = m."发送者"
               LEFT JOIN "媒体_文件" f ON f."媒体编号" = m."媒体编号"
               ORDER BY m."同步序号""#,
        )
        .bind(会话编号)
        .bind(after)
        .bind(限制)
        .bind(链路编号)
        .fetch_all(&状态.数据库)
        .await?
    } else {
        sqlx::query(
            r#"SELECT m."消息编号", m."会话编号", m."同步序号", m."方向", m."微信消息序号",
                      m."发送者", m."消息类型", m."消息正文", m."投递状态", m."创建时间",
                      m."失败原因", m."失败时间", m."客户端消息编号", m."媒体编号",
                      f."语音时长秒", f."视频时长秒",
                      COALESCE(c."显示名", '') AS "发送者显示名"
               FROM (
                   SELECT * FROM "微信_消息"
                   WHERE "会话编号" = $1
                   ORDER BY "同步序号" DESC
                   LIMIT $2
               ) m
               LEFT JOIN "微信_联系人" c
                 ON c."链路编号" = $3 AND c."微信标识" = m."发送者"
               LEFT JOIN "媒体_文件" f ON f."媒体编号" = m."媒体编号"
               ORDER BY m."创建时间", m."消息编号""#,
        )
        .bind(会话编号)
        .bind(限制)
        .bind(链路编号)
        .fetch_all(&状态.数据库)
        .await?
    };

    Ok(Json(记录集.iter().map(组装消息视图).collect()))
}

fn 可在失败后原编号重投(
    投递状态: &str,
    失败原因: Option<&str>,
    失败时间: Option<DateTime<Utc>>,
    当前时间: DateTime<Utc>,
) -> bool {
    if 投递状态 != "发送失败" {
        return false;
    }
    if !失败原因.map(|值| !值.trim().is_empty()).unwrap_or(false) {
        return false;
    }
    let Some(失败时间) = 失败时间 else {
        return false;
    };

    let 已失败时间 = 当前时间.signed_duration_since(失败时间);
    已失败时间 >= chrono::Duration::zero() && 已失败时间 <= chrono::Duration::minutes(2)
}

/// 构造一份回复事件：共生账号主题给中转执行，主账号主题给多端页面上屏。
fn 构造回复事件(
    消息编号: Uuid,
    会话编号: Uuid,
    微信会话标识: &str,
    微信会话名称: &str,
    发送者: &str,
    正文: &str,
    创建时间: DateTime<Utc>,
    是重发: bool,
) -> (Uuid, serde_json::Value, Uuid, serde_json::Value) {
    let 共生事件编号 = Uuid::new_v4();
    let 共生事件 = serde_json::json!({
        "事件编号": 共生事件编号,
        "事件类型": "微信回复已创建",
        "结构版本": 1,
        "发生时间": Utc::now(),
        "会话编号": 会话编号,
        "数据": {
            "回复编号": 消息编号,
            "会话编号": 会话编号,
            "微信会话标识": 微信会话标识,
            "微信会话名称": 微信会话名称,
            "消息正文": 正文,
            "创建时间": 创建时间,
            "是重发": 是重发
        }
    });
    let 页面事件编号 = Uuid::new_v4();
    let 页面事件 = serde_json::json!({
        "事件编号": 页面事件编号,
        "事件类型": "微信回复已创建",
        "结构版本": 1,
        "发生时间": Utc::now(),
        "会话编号": 会话编号,
        "数据": {
            "消息编号": 消息编号,
            "会话编号": 会话编号,
            "方向": "主人回复",
            "发送者": 发送者,
            "消息正文": 正文,
            "投递状态": "待发送",
            "创建时间": 创建时间
        }
    });
    (共生事件编号, 共生事件, 页面事件编号, 页面事件)
}

pub(super) async fn 提交微信回复(
    State(状态): State<应用状态>,
    Path(会话编号): Path<Uuid>,
    用户: Option<Extension<当前用户>>,
    Json(内容): Json<微信回复请求>,
) -> Result<Json<微信消息视图>, 应用错误> {
    let 主账号编号 = 当前用户编号(用户)?;
    let (链路编号, 共生账号编号) = 查询主账号链路(&状态.数据库, 主账号编号).await?;
    let (微信会话标识, 微信会话名称) = 查询链路内会话(&状态.数据库, 链路编号, 会话编号).await?;

    let 正文 = 内容.消息正文.trim();
    let 客户端消息编号 = 内容.客户端消息编号.trim();
    if !(1..=4000).contains(&正文.chars().count())
        || 客户端消息编号.is_empty()
        || 客户端消息编号.len() > 100
    {
        return Err(应用错误::请求错误(
            "消息内容不能为空且最多 4000 个字符，客户端消息编号最多 100 字节".into(),
        ));
    }

    let 主账号昵称: String =
        sqlx::query_scalar(r#"SELECT "昵称" FROM "系统_用户" WHERE "用户编号" = $1"#)
            .bind(主账号编号)
            .fetch_one(&状态.数据库)
            .await?;

    let mut 事务 = 状态.数据库.begin().await?;

    sqlx::query(r#"SELECT "会话编号" FROM "微信_会话" WHERE "会话编号" = $1 FOR UPDATE"#)
        .bind(会话编号)
        .fetch_one(&mut *事务)
        .await?;

    // 方案 C：先查同一客户端编号是否已存在，决定是新建、原编号重投还是拒绝重投
    let 已有 = sqlx::query(
        r#"SELECT "消息编号", "投递状态", "失败原因", "失败时间"
           FROM "微信_消息"
           WHERE "会话编号" = $1 AND "客户端消息编号" = $2"#,
    )
    .bind(会话编号)
    .bind(客户端消息编号)
    .fetch_optional(&mut *事务)
    .await?;

    let (记录, 待投递事件): (sqlx::postgres::PgRow, Vec<Uuid>) = if let Some(旧) = 已有 {
        let 旧编号: Uuid = 旧.get("消息编号");
        let 旧状态: String = 旧.get("投递状态");
        let 旧原因: Option<String> = 旧.get("失败原因");
        let 旧失败时间: Option<DateTime<Utc>> = 旧.get("失败时间");
        // 中转只有敲回车之前失败才会写「发送失败」（主程序.rs 执行发送），
        // 回执丢失会停在「待发送」。因此带明确失败原因的失败即确定性失败。
        // 窗口 2 分钟：超过则要求前端换新编号，保留旧失败记录供审计。
        let 当前时间 = Utc::now();
        let 允许原编号重投 =
            可在失败后原编号重投(&旧状态, 旧原因.as_deref(), 旧失败时间, 当前时间);

        if 允许原编号重投 {
            let 同步序号: i64 = sqlx::query_scalar(
                r#"UPDATE "微信_会话"
                   SET "最后同步序号" = "最后同步序号" + 1
                   WHERE "会话编号" = $1
                   RETURNING "最后同步序号""#,
            )
            .bind(会话编号)
            .fetch_one(&mut *事务)
            .await?;
            let 新记录 = sqlx::query(
                r#"UPDATE "微信_消息"
                   SET "投递状态" = '待发送', "失败原因" = NULL, "失败时间" = NULL,
                       "创建时间" = $3, "同步序号" = $2
                   WHERE "消息编号" = $1
                   RETURNING "消息编号", "会话编号", "同步序号", "方向", "微信消息序号",
                             "发送者", "消息类型", "消息正文", "投递状态",
                             "失败原因", "失败时间", "客户端消息编号", "创建时间""#,
            )
            .bind(旧编号)
            .bind(同步序号)
            .bind(当前时间)
            .fetch_one(&mut *事务)
            .await?;

            // 共生主题：让中转重新执行发送
            let (共生编号, 共生事件, _, _) = 构造回复事件(
                旧编号,
                会话编号,
                &微信会话标识,
                &微信会话名称,
                &主账号昵称,
                正文,
                当前时间,
                true,
            );
            sqlx::query(
                r#"INSERT INTO "事务发件箱" ("事件编号", "事件类型", "主题", "事件内容")
                   VALUES ($1, '微信回复已创建', $2, $3)"#,
            )
            .bind(共生编号)
            .bind(构造微信中转主题(共生账号编号))
            .bind(共生事件)
            .execute(&mut *事务)
            .await?;

            // 主账号主题：实体已存在，只需状态补丁把页面从「发送失败」改回「发送中」
            let 状态编号 = Uuid::new_v4();
            let 状态事件 = serde_json::json!({
                "事件编号": 状态编号,
                "事件类型": "微信回复状态已更新",
                "结构版本": 1,
                "发生时间": Utc::now(),
                "会话编号": 会话编号,
                "数据": {
                    "消息编号": 旧编号,
                    "会话编号": 会话编号,
                    "投递状态": "待发送",
                    "失败原因": null
                }
            });
            sqlx::query(
                r#"INSERT INTO "事务发件箱" ("事件编号", "事件类型", "主题", "事件内容")
                   VALUES ($1, '微信回复状态已更新', $2, $3)"#,
            )
            .bind(状态编号)
            .bind(构造微信中转主题(主账号编号))
            .bind(状态事件)
            .execute(&mut *事务)
            .await?;

            (新记录, vec![共生编号, 状态编号])
        } else {
            // 窗口外或不确定失败：不动旧记录，返回原样；前端本次已换新编号，正常不会走到这里
            let 旧记录 = sqlx::query(
                r#"SELECT "消息编号", "会话编号", "同步序号", "方向", "微信消息序号",
                          "发送者", "消息类型", "消息正文", "投递状态",
                          "失败原因", "失败时间", "客户端消息编号", "创建时间"
                   FROM "微信_消息" WHERE "消息编号" = $1"#,
            )
            .bind(旧编号)
            .fetch_one(&mut *事务)
            .await?;
            (旧记录, vec![])
        }
    } else {
        let 新编号 = Uuid::new_v4();
        let 同步序号: i64 = sqlx::query_scalar(
            r#"UPDATE "微信_会话"
               SET "最后同步序号" = "最后同步序号" + 1
               WHERE "会话编号" = $1
               RETURNING "最后同步序号""#,
        )
        .bind(会话编号)
        .fetch_one(&mut *事务)
        .await?;
        let 新记录 = sqlx::query(
            r#"INSERT INTO "微信_消息"
               ("消息编号", "会话编号", "方向", "发送者", "消息类型",
                "消息正文", "客户端消息编号", "投递状态", "同步序号")
               VALUES ($1, $2, '主人回复', $3, 'text', $4, $5, '待发送', $6)
               RETURNING "消息编号", "会话编号", "同步序号", "方向", "微信消息序号",
                         "发送者", "消息类型", "消息正文", "投递状态",
                         "失败原因", "失败时间", "客户端消息编号", "创建时间""#,
        )
        .bind(新编号)
        .bind(会话编号)
        .bind(&主账号昵称)
        .bind(正文)
        .bind(客户端消息编号)
        .bind(同步序号)
        .fetch_one(&mut *事务)
        .await?;

        let 创建时间: DateTime<Utc> = 新记录.get("创建时间");
        sqlx::query(
            r#"UPDATE "微信_会话"
               SET "最近消息" = $2, "最近消息时间" = $3
               WHERE "会话编号" = $1"#,
        )
        .bind(会话编号)
        .bind(正文)
        .bind(创建时间)
        .execute(&mut *事务)
        .await?;

        let (共生编号, 共生事件, 页面编号, 页面事件) = 构造回复事件(
            新编号,
            会话编号,
            &微信会话标识,
            &微信会话名称,
            &主账号昵称,
            正文,
            创建时间,
            false,
        );
        for (事件编号, 主题, 事件) in [
            (共生编号, 构造微信中转主题(共生账号编号), 共生事件),
            (页面编号, 构造微信中转主题(主账号编号), 页面事件),
        ] {
            sqlx::query(
                r#"INSERT INTO "事务发件箱" ("事件编号", "事件类型", "主题", "事件内容")
                   VALUES ($1, '微信回复已创建', $2, $3)"#,
            )
            .bind(事件编号)
            .bind(主题)
            .bind(事件)
            .execute(&mut *事务)
            .await?;
        }
        (新记录, vec![共生编号, 页面编号])
    };

    事务.commit().await?;
    立即投递事件(&状态, 待投递事件);

    Ok(Json(组装消息视图(&记录)))
}

// ============================================================
// 共生账号侧：拉待发回复、回执
// ============================================================

pub(super) async fn 查询待发回复(
    State(状态): State<应用状态>,
    Query(条件): Query<微信消息查询条件>,
    用户: Option<Extension<当前用户>>,
) -> Result<Json<Vec<待发回复视图>>, 应用错误> {
    let 共生编号 = 当前用户编号(用户)?;
    查询共生链路(&状态.数据库, 共生编号).await?;

    let 限制 = 条件.数量上限.unwrap_or(50).clamp(1, 200);
    let 记录集 = sqlx::query(
        r#"SELECT m."消息编号", m."会话编号", c."微信会话标识", c."微信会话名称",
                  m."消息正文", m."创建时间"
           FROM "微信_消息" m
           JOIN "微信_会话" c ON c."会话编号" = m."会话编号"
           JOIN "微信_链路" l ON l."链路编号" = c."链路编号"
           WHERE l."共生账号编号" = $1 AND l."链路状态" = '正常'
             AND m."方向" = '主人回复' AND m."投递状态" = '待发送'
           ORDER BY m."创建时间"
           LIMIT $2"#,
    )
    .bind(共生编号)
    .bind(限制)
    .fetch_all(&状态.数据库)
    .await?;

    Ok(Json(
        记录集
            .iter()
            .map(|记录| 待发回复视图 {
                回复编号: 记录.get("消息编号"),
                会话编号: 记录.get("会话编号"),
                微信会话标识: 记录.get("微信会话标识"),
                微信会话名称: 记录.get("微信会话名称"),
                消息正文: 记录.get("消息正文"),
                创建时间: 记录.get("创建时间"),
            })
            .collect(),
    ))
}

pub(super) async fn 提交回复回执(
    State(状态): State<应用状态>,
    Path(回复编号): Path<Uuid>,
    用户: Option<Extension<当前用户>>,
    Json(内容): Json<回复回执请求>,
) -> Result<Json<serde_json::Value>, 应用错误> {
    let 共生编号 = 当前用户编号(用户)?;
    let (_, 主账号编号) = 查询共生链路(&状态.数据库, 共生编号).await?;

    // 先确认这条回复确实属于当前共生账号的链路，再改状态
    let 归属 = sqlx::query(
        r#"SELECT m."会话编号" FROM "微信_消息" m
           JOIN "微信_会话" c ON c."会话编号" = m."会话编号"
           JOIN "微信_链路" l ON l."链路编号" = c."链路编号"
           WHERE m."消息编号" = $1 AND m."方向" = '主人回复'
             AND l."共生账号编号" = $2"#,
    )
    .bind(回复编号)
    .bind(共生编号)
    .fetch_optional(&状态.数据库)
    .await?
    .ok_or_else(|| 应用错误::未找到("回复不存在".into()))?;
    let 会话编号: Uuid = 归属.get("会话编号");

    let 投递状态 = if 内容.成功 {
        "已发送"
    } else {
        "发送失败"
    };
    let 失败原因 = 内容
        .失败原因
        .as_deref()
        .map(str::trim)
        .filter(|原因| !原因.is_empty());
    let 更新时间 = Utc::now();
    let 失败时间 = if 投递状态 == "发送失败" {
        Some(更新时间)
    } else {
        None
    };
    let mut 事务 = 状态.数据库.begin().await?;
    let 同步序号: i64 = sqlx::query_scalar(
        r#"UPDATE "微信_会话"
           SET "最后同步序号" = "最后同步序号" + 1
           WHERE "会话编号" = $1
           RETURNING "最后同步序号""#,
    )
    .bind(会话编号)
    .fetch_one(&mut *事务)
    .await?;
    // 只允许「待发送 → 终态」流转：重发场景下可能同时存在新旧回执，
    // 迟到的回执不能把已发送/已失败覆盖回去。
    let 更新结果 = sqlx::query(
        r#"UPDATE "微信_消息"
           SET "投递状态" = $2, "失败原因" = $3, "同步序号" = $4, "失败时间" = $5
           WHERE "消息编号" = $1 AND "投递状态" = '待发送'"#,
    )
    .bind(回复编号)
    .bind(投递状态)
    .bind(失败原因)
    .bind(同步序号)
    .bind(失败时间)
    .execute(&mut *事务)
    .await?;
    if 更新结果.rows_affected() == 0 {
        事务.rollback().await?;
        return Ok(Json(serde_json::json!({"消息": "状态已终结，忽略回执"})));
    }

    // 发送失败必须让主人看见，否则「点了回复但微信没发出去」会被当成成功
    let 事件编号 = Uuid::new_v4();
    let 事件 = serde_json::json!({
        "事件编号": 事件编号,
        "事件类型": "微信回复状态已更新",
        "结构版本": 1,
        "发生时间": 更新时间,
        "会话编号": 会话编号,
        "数据": {
            "消息编号": 回复编号,
            "会话编号": 会话编号,
            "投递状态": 投递状态,
            "失败原因": 失败原因
        }
    });
    sqlx::query(
        r#"INSERT INTO "事务发件箱" ("事件编号", "事件类型", "主题", "事件内容")
           VALUES ($1, '微信回复状态已更新', $2, $3)"#,
    )
    .bind(事件编号)
    .bind(构造微信中转主题(主账号编号))
    .bind(事件)
    .execute(&mut *事务)
    .await?;
    事务.commit().await?;
    立即投递事件(&状态, vec![事件编号]);

    Ok(Json(serde_json::json!({"消息": "回执已记录"})))
}

// ============================================================
// 补建共生账号（存量老账号用）
// ============================================================

pub(super) async fn 补建共生账号(
    State(状态): State<应用状态>,
    用户: Option<Extension<当前用户>>,
    Json(内容): Json<补建共生账号请求>,
) -> Result<Json<补建共生账号响应>, 应用错误> {
    let 主账号编号 = 当前用户编号(用户)?;
    if 内容.密码.is_empty() || 内容.密码.len() > 128 {
        return Err(应用错误::请求错误(
            "密码不能为空且不超过 128 字节".into(),
        ));
    }

    // 已有链路就不重复建，避免出现两个共生账号
    let 已有链路: bool =
        sqlx::query_scalar(r#"SELECT EXISTS (SELECT 1 FROM "微信_链路" WHERE "主账号编号" = $1)"#)
            .bind(主账号编号)
            .fetch_one(&状态.数据库)
            .await?;
    if 已有链路 {
        return Err(应用错误::冲突("共生账号已存在".into()));
    }

    let 主账号 = sqlx::query(
        r#"SELECT "登录名", "昵称", "密码摘要" FROM "系统_用户"
           WHERE "用户编号" = $1 AND "账号状态" = '正常'"#,
    )
    .bind(主账号编号)
    .fetch_optional(&状态.数据库)
    .await?
    .ok_or_else(|| 应用错误::未找到("账号不存在或已停用".into()))?;
    let 登录名: String = 主账号.get("登录名");
    let 昵称: String = 主账号.get("昵称");
    let 密码摘要: String = 主账号.get("密码摘要");

    // 共生账号密码必须与主账号一致，所以先验主账号密码，验不过就不建
    let 已解析摘要 = PasswordHash::new(&密码摘要)
        .map_err(|e| 应用错误::内部错误(anyhow::anyhow!(e.to_string())))?;
    if Argon2::default()
        .verify_password(内容.密码.as_bytes(), &已解析摘要)
        .is_err()
    {
        return Err(应用错误::未授权("密码不正确".into()));
    }

    let mut 事务 = 状态.数据库.begin().await?;
    let 共生编号 = crate::接口::认证::创建共生账号(
        &mut 事务,
        主账号编号,
        &登录名,
        &昵称,
        &内容.密码,
    )
    .await?;
    事务.commit().await?;

    Ok(Json(补建共生账号响应 {
        共生账号编号: 共生编号,
        共生登录名: format!("{登录名}_im"),
    }))
}

/// 按「备注 > 昵称 > 传入显示名 > wxid」取显示名，第一个非空值胜出。
fn 计算显示名(联系人: &联系人条目) -> String {
    for 候选 in [&联系人.备注, &联系人.昵称, &联系人.显示名] {
        let 值 = 候选.trim();
        if !值.is_empty() {
            return 值.to_owned();
        }
    }
    联系人.微信标识.trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 原编号重发窗口从最近一次失败时间计算() {
        let 现在 = Utc::now();
        let 失败时间 = 现在 - chrono::Duration::seconds(30);

        assert!(可在失败后原编号重投(
            "发送失败",
            Some("网络错误"),
            Some(失败时间),
            现在
        ));
        assert!(!可在失败后原编号重投(
            "发送失败",
            Some("网络错误"),
            Some(现在 - chrono::Duration::minutes(2) - chrono::Duration::milliseconds(1)),
            现在
        ));
        assert!(!可在失败后原编号重投(
            "发送失败",
            Some("  "),
            Some(失败时间),
            现在
        ));
    }
}

/// 窗口用共生账号登录，把本机读到的微信联系人整批同步上来。
/// 归属链路由 token 推导，不信任客户端传账号，避免串号。
/// 只增不删：命中的 upsert 更新字段，没选中的联系人保持不动。
pub(super) async fn 同步微信联系人(
    State(状态): State<应用状态>,
    用户: Option<Extension<当前用户>>,
    Json(内容): Json<同步联系人请求>,
) -> Result<Json<同步联系人响应>, 应用错误> {
    let 共生编号 = 当前用户编号(用户)?;
    let (链路编号, _) = 查询共生链路(&状态.数据库, 共生编号).await?;

    let mut 事务 = 状态.数据库.begin().await?;
    let mut 同步条数 = 0usize;

    for 联系人 in &内容.联系人列表 {
        let 标识 = 联系人.微信标识.trim();
        if 标识.is_empty() {
            continue;
        }
        let 显示名 = 计算显示名(联系人);
        let 类型 = {
            let 值 = 联系人.类型.trim();
            if 值.is_empty() { "个人" } else { 值 }
        };

        sqlx::query(
            r#"INSERT INTO "微信_联系人"
               ("联系人编号", "链路编号", "微信标识", "微信账号", "昵称", "备注",
                "显示名", "头像地址", "类型", "同步时间")
               VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, now())
               ON CONFLICT ("链路编号", "微信标识")
               DO UPDATE SET "微信账号" = EXCLUDED."微信账号",
                             "昵称" = EXCLUDED."昵称",
                             "备注" = EXCLUDED."备注",
                             "显示名" = EXCLUDED."显示名",
                             "头像地址" = EXCLUDED."头像地址",
                             "类型" = EXCLUDED."类型",
                             "同步时间" = now()"#,
        )
        .bind(Uuid::new_v4())
        .bind(链路编号)
        .bind(标识)
        .bind(联系人.微信账号.trim())
        .bind(联系人.昵称.trim())
        .bind(联系人.备注.trim())
        .bind(&显示名)
        .bind(联系人.头像地址.trim())
        .bind(类型)
        .execute(&mut *事务)
        .await?;
        同步条数 += 1;
    }

    事务.commit().await?;
    Ok(Json(同步联系人响应 { 同步条数 }))
}

/// 查询当前链路下已同步的联系人，供窗口做对比式同步。
pub(super) async fn 查询微信联系人(
    State(状态): State<应用状态>,
    用户: Option<Extension<当前用户>>,
) -> Result<Json<Vec<联系人视图>>, 应用错误> {
    let 共生编号 = 当前用户编号(用户)?;
    let (链路编号, _) = 查询共生链路(&状态.数据库, 共生编号).await?;

    let 记录 = sqlx::query(
        r#"SELECT "微信标识", "微信账号", "昵称", "备注", "显示名",
                  "头像地址", "类型", "同步时间"
           FROM "微信_联系人" WHERE "链路编号" = $1
           ORDER BY "显示名""#,
    )
    .bind(链路编号)
    .fetch_all(&状态.数据库)
    .await?;

    let 列表 = 记录
        .iter()
        .map(|行| 联系人视图 {
            微信标识: 行.get("微信标识"),
            微信账号: 行.get("微信账号"),
            昵称: 行.get("昵称"),
            备注: 行.get("备注"),
            显示名: 行.get("显示名"),
            头像地址: 行.get("头像地址"),
            类型: 行.get("类型"),
            同步时间: 行.get("同步时间"),
        })
        .collect();
    Ok(Json(列表))
}

#[cfg(test)]
mod 微信请求测试 {
    use super::{上报微信消息请求, 微信回复请求, 联系人条目};

    #[test]
    fn 上报请求同时接受中文字段与英文别名() {
        let 中文 = r#"{"会话列表":[{"微信会话标识":"wxid_a","微信会话名称":"张三","是否群聊":false,
            "消息列表":[{"微信消息序号":12,"发送者":"张三","消息类型":"text","消息正文":"在吗","消息时间戳":1760000000}]}]}"#;
        let 英文 = r#"{"conversations":[{"chat_id":"wxid_a","chat_name":"张三","is_group":false,
            "messages":[{"local_id":12,"sender":"张三","type":"text","text":"在吗","timestamp":1760000000}]}]}"#;

        for 原文 in [中文, 英文] {
            let 请求: 上报微信消息请求 = serde_json::from_str(原文).expect("上报请求应能解析");
            assert_eq!(请求.会话列表.len(), 1);
            let 会话 = &请求.会话列表[0];
            assert_eq!(会话.微信会话标识, "wxid_a");
            assert_eq!(会话.微信会话名称, "张三");
            assert!(!会话.是否群聊);
            assert_eq!(会话.消息列表[0].微信消息序号, 12);
            assert_eq!(会话.消息列表[0].消息正文, "在吗");
            assert_eq!(会话.消息列表[0].消息时间戳, Some(1760000000));
        }
    }

    #[test]
    fn 上报请求缺省消息类型与时间戳时仍可解析() {
        let 原文 = r#"{"会话列表":[{"微信会话标识":"wxid_a","微信会话名称":"张三",
            "消息列表":[{"微信消息序号":1,"消息正文":"你好"}]}]}"#;
        let 请求: 上报微信消息请求 = serde_json::from_str(原文).expect("上报请求应能解析");
        let 消息 = &请求.会话列表[0].消息列表[0];
        assert_eq!(消息.消息类型, "text");
        assert_eq!(消息.消息时间戳, None);
        assert_eq!(消息.发送者, "");
        assert_eq!(消息.媒体编号, None);
    }

    #[test]
    fn 语音上报可带媒体编号() {
        let 媒体编号 = uuid::Uuid::new_v4();
        let 原文 = format!(
            r#"{{"会话列表":[{{"微信会话标识":"wxid_a","微信会话名称":"张三",
            "消息列表":[{{"微信消息序号":7,"消息类型":"voice","消息正文":"[语音消息]",
            "媒体编号":"{媒体编号}"}}]}}]}}"#
        );
        let 请求: 上报微信消息请求 = serde_json::from_str(&原文).expect("语音上报应能解析");
        let 消息 = &请求.会话列表[0].消息列表[0];
        assert_eq!(消息.消息类型, "voice");
        assert_eq!(消息.媒体编号, Some(媒体编号));
    }

    fn 造联系人(昵称: &str, 备注: &str, 显示名: &str) -> 联系人条目 {
        联系人条目 {
            微信标识: "wxid_a".into(),
            微信账号: "".into(),
            昵称: 昵称.into(),
            备注: 备注.into(),
            显示名: 显示名.into(),
            头像地址: "".into(),
            类型: "个人".into(),
        }
    }

    #[test]
    fn 显示名按备注昵称显示名优先级取值() {
        assert_eq!(
            super::计算显示名(&造联系人("昵称", "备注", "旧显示名")),
            "备注"
        );
        assert_eq!(super::计算显示名(&造联系人("昵称", "", "旧显示名")), "昵称");
        assert_eq!(super::计算显示名(&造联系人("", "", "旧显示名")), "旧显示名");
        assert_eq!(super::计算显示名(&造联系人("", "", "")), "wxid_a");
    }

    #[test]
    fn 回复请求同时接受中文字段与英文别名() {
        let 中文: 微信回复请求 =
            serde_json::from_str(r#"{"客户端消息编号":"c-1","消息正文":"收到"}"#)
                .expect("中文回复请求应能解析");
        let 英文: 微信回复请求 =
            serde_json::from_str(r#"{"client_message_id":"c-1","content":"收到"}"#)
                .expect("英文回复请求应能解析");
        assert_eq!(中文.客户端消息编号, 英文.客户端消息编号);
        assert_eq!(中文.消息正文, 英文.消息正文);
    }
}
