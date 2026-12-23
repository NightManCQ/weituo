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
    媒体时长, 是媒体消息类型, 构造媒体正文, 构造消息媒体地址, 绑定媒体归属, 重复消息内容一致,
};

#[derive(Serialize)]
pub(super) struct 好友视图 {
    pub(super) 用户编号: Uuid,
    pub(super) 登录名: String,
    pub(super) 昵称: String,
    pub(super) 建立时间: DateTime<Utc>,
}

#[derive(Serialize)]
pub(super) struct 用户详细信息视图 {
    pub(super) 用户编号: Uuid,
    pub(super) 登录名: String,
    pub(super) 昵称: String,
    pub(super) 账号状态: String,
    pub(super) 创建时间: DateTime<Utc>,
    pub(super) 是否好友: bool,
}

pub(super) async fn 查询用户详细信息(
    State(状态): State<应用状态>,
    Path(目标用户编号): Path<Uuid>,
    请求: axum::http::Request<axum::body::Body>,
) -> Result<Json<用户详细信息视图>, 应用错误> {
    let 当前编号 = 当前用户编号(&请求)?;
    let 记录 = sqlx::query(
        r#"SELECT u."用户编号", u."登录名", u."昵称", u."账号状态", u."创建时间",
                  EXISTS (
                      SELECT 1 FROM "好友_关系" f
                      WHERE (f."用户甲编号" = $1 AND f."用户乙编号" = u."用户编号")
                         OR (f."用户乙编号" = $1 AND f."用户甲编号" = u."用户编号")
                  ) AS "是否好友"
           FROM "系统_用户" u
           WHERE u."用户编号" = $2"#,
    )
    .bind(当前编号)
    .bind(目标用户编号)
    .fetch_optional(&状态.数据库)
    .await?
    .ok_or_else(|| 应用错误::未找到("用户不存在".into()))?;

    Ok(Json(用户详细信息视图 {
        用户编号: 记录.get("用户编号"),
        登录名: 记录.get("登录名"),
        昵称: 记录.get("昵称"),
        账号状态: 记录.get("账号状态"),
        创建时间: 记录.get("创建时间"),
        是否好友: 记录.get("是否好友"),
    }))
}

#[derive(Serialize)]
#[serde(tag = "项目类型")]
pub(super) enum 联系人列表项目 {
    好友 {
        拼英: String,
        用户编号: Uuid,
        登录名: String,
        昵称: String,
        建立时间: DateTime<Utc>,
    },
    群聊 {
        拼英: String,
        群组编号: Uuid,
        群组名称: String,
        群组公告: String,
        成员数: i64,
        最近消息: Option<String>,
        最近消息时间: Option<DateTime<Utc>>,
    },
    /// 本机微信好友：由窗口控制台从 MCP 缓存库同步上来，归属主账号的微信链路。
    /// 会话编号是「微信_会话」的编号，供通讯点击直接进对话页；没有会话时为 null。
    微信联系人 {
        拼英: String,
        微信标识: String,
        显示名: String,
        昵称: String,
        备注: String,
        微信账号: String,
        类型: String,
        会话编号: Option<Uuid>,
    },
}

impl 联系人列表项目 {
    fn 名称(&self) -> &str {
        match self {
            联系人列表项目::好友 { 昵称, .. } => 昵称,
            联系人列表项目::群聊 { 群组名称, .. } => 群组名称,
            联系人列表项目::微信联系人 { 显示名, .. } => 显示名,
        }
    }

    fn 拼英(&self) -> &str {
        match self {
            联系人列表项目::好友 { 拼英, .. } => 拼英,
            联系人列表项目::群聊 { 拼英, .. } => 拼英,
            联系人列表项目::微信联系人 { 拼英, .. } => 拼英,
        }
    }
}

#[derive(Serialize)]
pub(super) struct 联系人列表视图 {
    pub(super) 数据: Vec<联系人列表项目>,
    pub(super) 联系人个数: usize,
    pub(super) 群聊个数: usize,
    /// 微信联系人个数（单独统计，便于前端筛选分类显示）
    pub(super) 微信联系人数: usize,
}

#[derive(Serialize)]
pub(super) struct 用户搜索视图 {
    pub(super) 用户编号: Uuid,
    pub(super) 登录名: String,
    pub(super) 昵称: String,
    pub(super) 好友状态: String,
}

#[derive(Serialize)]
pub(super) struct 私聊消息视图 {
    pub(super) 消息编号: Uuid,
    pub(super) 会话编号: Uuid,
    pub(super) 同步序号: i64,
    pub(super) 发送者编号: Uuid,
    pub(super) 发送者昵称: String,
    pub(super) 客户端消息编号: String,
    pub(super) 消息类型: String,
    pub(super) 消息正文: String,
    /// 语音消息的播放地址（相对路径，前端拼主机与令牌）；其它类型为空
    pub(super) 音频地址: Option<String>,
    pub(super) 语音时长秒: Option<f64>,
    /// 图片与视频消息的媒体地址（相对路径，前端拼主机与令牌）；其它类型为空
    pub(super) 媒体地址: Option<String>,
    pub(super) 视频时长秒: Option<f64>,
    pub(super) 创建时间: DateTime<Utc>,
}

#[derive(Serialize)]
pub(super) struct 好友聊天会话视图 {
    pub(super) 会话编号: Uuid,
    pub(super) 联系人编号: Uuid,
    pub(super) 联系人昵称: String,
    pub(super) 最近消息: Option<String>,
    pub(super) 最近消息时间: Option<DateTime<Utc>>,
}

#[derive(Deserialize)]
pub(super) struct 用户搜索条件 {
    #[serde(rename = "登录名", alias = "login_name")]
    登录名: String,
}

#[derive(Deserialize)]
pub(super) struct 好友申请请求 {
    /// 参数名与 好友_申请.目标用户编号 一致；target_user_id 仅作旧客户端兼容
    #[serde(rename = "目标用户编号", alias = "target_user_id")]
    目标用户编号: Uuid,
    #[serde(rename = "申请附言", alias = "message", default)]
    申请附言: String,
}

#[derive(Deserialize)]
pub(super) struct 私聊消息请求 {
    #[serde(rename = "客户端消息编号", alias = "client_message_id")]
    客户端消息编号: String,
    #[serde(rename = "消息正文", alias = "content")]
    消息正文: String,
    /// 文本（默认）、语音、图片或视频；后三类必须同时带媒体编号
    #[serde(rename = "消息类型", alias = "message_type", default = "默认消息类型")]
    消息类型: String,
    #[serde(rename = "媒体编号", alias = "media_id", default)]
    媒体编号: Option<Uuid>,
}

fn 默认消息类型() -> String {
    "文本".to_owned()
}

#[derive(Deserialize)]
pub(super) struct 消息查询条件 {
    #[serde(rename = "limit")]
    数量上限: Option<i64>,
    after_sequence: Option<i64>,
}

#[cfg(test)]
mod 私聊消息查询条件测试 {
    use super::消息查询条件;

    #[test]
    fn 查询条件可解析增量游标() {
        let 条件: 消息查询条件 =
            serde_json::from_str(r#"{"after_sequence":142,"limit":100}"#).unwrap();
        assert_eq!(条件.after_sequence, Some(142));
        assert_eq!(条件.数量上限, Some(100));
    }
}

use pinyin::ToPinyin;

fn 当前用户编号(
    请求: &axum::http::Request<axum::body::Body>
) -> Result<Uuid, 应用错误> {
    请求
        .extensions()
        .get::<当前用户>()
        .map(|用户| 用户.编号)
        .ok_or_else(|| 应用错误::未授权("请先登录".into()))
}

/// 好友_关系 的主键要求「用户甲编号 < 用户乙编号」，插入前必须先排好序。
/// 注册与补建共生账号时也要用，所以对同层模块开放。
pub(super) fn 好友编号对(用户甲: Uuid, 用户乙: Uuid) -> (Uuid, Uuid) {
    if 用户甲 < 用户乙 {
        (用户甲, 用户乙)
    } else {
        (用户乙, 用户甲)
    }
}

fn 汉字拼英(文本: &str) -> String {
    文本
        .chars()
        .map(|字符| {
            字符
                .to_pinyin()
                .map(|拼音| 拼音.plain().to_string())
                .unwrap_or_else(|| 字符.to_string())
        })
        .collect::<Vec<_>>()
        .join("-")
}

pub(super) async fn 查询我的好友(
    State(状态): State<应用状态>,
    请求: axum::http::Request<axum::body::Body>,
) -> Result<Json<Vec<好友视图>>, 应用错误> {
    let 当前编号 = 当前用户编号(&请求)?;
    let 记录集 = sqlx::query(
        r#"SELECT u."用户编号", u."登录名", u."昵称", f."建立时间"
           FROM "好友_关系" f
           JOIN "系统_用户" u ON u."用户编号" = CASE
               WHEN f."用户甲编号" = $1 THEN f."用户乙编号"
               ELSE f."用户甲编号"
           END
           WHERE f."用户甲编号" = $1 OR f."用户乙编号" = $1
           ORDER BY u."昵称", u."用户编号""#,
    )
    .bind(当前编号)
    .fetch_all(&状态.数据库)
    .await?;
    Ok(Json(
        记录集
            .iter()
            .map(|记录| 好友视图 {
                用户编号: 记录.get("用户编号"),
                登录名: 记录.get("登录名"),
                昵称: 记录.get("昵称"),
                建立时间: 记录.get("建立时间"),
            })
            .collect(),
    ))
}

pub(super) async fn 查询联系人列表(
    State(状态): State<应用状态>,
    请求: axum::http::Request<axum::body::Body>,
) -> Result<Json<联系人列表视图>, 应用错误> {
    let 当前编号 = 当前用户编号(&请求)?;
    let 好友记录集 = sqlx::query(
        r#"SELECT u."用户编号", u."登录名", u."昵称", f."建立时间"
           FROM "好友_关系" f
           JOIN "系统_用户" u ON u."用户编号" = CASE
               WHEN f."用户甲编号" = $1 THEN f."用户乙编号"
               ELSE f."用户甲编号"
           END
           WHERE f."用户甲编号" = $1 OR f."用户乙编号" = $1
           ORDER BY u."昵称", u."用户编号""#,
    )
    .bind(当前编号)
    .fetch_all(&状态.数据库)
    .await?;
    let 联系人数组 = 好友记录集
        .iter()
        .map(|记录| {
            let 昵称: String = 记录.get("昵称");
            联系人列表项目::好友 {
                拼英: 汉字拼英(&昵称),
                用户编号: 记录.get("用户编号"),
                登录名: 记录.get("登录名"),
                昵称,
                建立时间: 记录.get("建立时间"),
            }
        })
        .collect::<Vec<_>>();

    let 群聊记录集 = sqlx::query(
        r#"SELECT g."群组编号", g."群组名称", g."群组公告",
                  (SELECT count(*) FROM "群_成员" active
                   WHERE active."群组编号" = g."群组编号" AND active."成员状态" = '有效')
                    AS "成员数",
                  latest."消息正文" AS "最近消息",
                  latest."创建时间" AS "最近消息时间"
           FROM "群_群组" g
           JOIN "群_成员" m ON m."群组编号" = g."群组编号"
                            AND m."用户编号" = $1 AND m."成员状态" = '有效'
           LEFT JOIN LATERAL (
               SELECT message."消息正文", message."创建时间", message."群内序号"
               FROM "群_消息" message
               WHERE message."群组编号" = g."群组编号"
                 AND message."群内序号" >= m."可见起始序号"
               ORDER BY message."群内序号" DESC
               LIMIT 1
           ) latest ON TRUE
           WHERE g."群组状态" = '正常'
             AND g."关联任务编号" IS NULL
           ORDER BY COALESCE(latest."群内序号", g."最后消息序号") DESC,
                    g."创建时间" DESC
           LIMIT 200"#,
    )
    .bind(当前编号)
    .fetch_all(&状态.数据库)
    .await?;
    let 群聊数组 = 群聊记录集
        .iter()
        .map(|记录| {
            let 群组名称: String = 记录.get("群组名称");
            联系人列表项目::群聊 {
                拼英: 汉字拼英(&群组名称),
                群组编号: 记录.get("群组编号"),
                群组名称,
                群组公告: 记录.get("群组公告"),
                成员数: 记录.get("成员数"),
                最近消息: 记录.get("最近消息"),
                最近消息时间: 记录.get("最近消息时间"),
            }
        })
        .collect::<Vec<_>>();
    // 微信联系人：按「主账号」查绑定链路（当前登录的就是主账号）。
    // 没有链路是正常情况（未绑定微信的账号），此时忽略、不报错，通讯录照常返回好友与群聊。
    let 微信联系人数组 = sqlx::query(
        r#"SELECT c."微信标识", c."显示名", c."昵称", c."备注",
                  c."微信账号", c."类型", s."会话编号"
           FROM "微信_联系人" c
           JOIN "微信_链路" l ON l."链路编号" = c."链路编号"
                             AND l."主账号编号" = $1
                             AND l."链路状态" = '正常'
           LEFT JOIN "微信_会话" s ON s."链路编号" = c."链路编号"
                                  AND s."微信会话标识" = c."微信标识"
           WHERE c."类型" = '个人'"#,
    )
    .bind(当前编号)
    .fetch_all(&状态.数据库)
    .await?
    .iter()
    .map(|记录| {
        let 显示名: String = 记录.get("显示名");
        联系人列表项目::微信联系人 {
            拼英: 汉字拼英(&显示名),
            微信标识: 记录.get("微信标识"),
            显示名,
            昵称: 记录.get("昵称"),
            备注: 记录.get("备注"),
            微信账号: 记录.get("微信账号"),
            类型: 记录.get("类型"),
            会话编号: 记录.get("会话编号"),
        }
    })
    .collect::<Vec<_>>();

    let 联系人个数 = 联系人数组.len();
    let 群聊个数 = 群聊数组.len();
    let 微信联系人数 = 微信联系人数组.len();
    let mut 列表 = 联系人数组;
    列表.extend(群聊数组);
    列表.extend(微信联系人数组);
    列表.sort_by(|甲, 乙| {
        甲.拼英()
            .cmp(乙.拼英())
            .then_with(|| 甲.名称().cmp(乙.名称()))
    });

    Ok(Json(联系人列表视图 {
        数据: 列表,
        联系人个数,
        群聊个数,
        微信联系人数,
    }))
}

pub(super) async fn 查询好友聊天会话(
    State(状态): State<应用状态>,
    请求: axum::http::Request<axum::body::Body>,
) -> Result<Json<Vec<好友聊天会话视图>>, 应用错误> {
    let 当前编号 = 当前用户编号(&请求)?;
    let 记录集 = sqlx::query(
        r#"SELECT s."会话编号",
                  contact."用户编号" AS "联系人编号",
                  contact."昵称" AS "联系人昵称",
                  latest."消息正文" AS "最近消息",
                  latest."创建时间" AS "最近消息时间"
           FROM "好友_会话" s
           JOIN "好友_关系" f
             ON f."用户甲编号" = s."用户甲编号"
            AND f."用户乙编号" = s."用户乙编号"
           JOIN "系统_用户" contact
             ON contact."用户编号" = CASE
                 WHEN s."用户甲编号" = $1 THEN s."用户乙编号"
                 ELSE s."用户甲编号"
             END
           LEFT JOIN LATERAL (
               SELECT "消息正文", "创建时间"
               FROM "好友_消息"
               WHERE "会话编号" = s."会话编号"
               ORDER BY "创建时间" DESC, "消息编号" DESC
               LIMIT 1
           ) latest ON TRUE
           WHERE s."用户甲编号" = $1 OR s."用户乙编号" = $1
           ORDER BY COALESCE(latest."创建时间", s."创建时间") DESC,
                    s."会话编号" DESC
           LIMIT 200"#,
    )
    .bind(当前编号)
    .fetch_all(&状态.数据库)
    .await?;
    Ok(Json(
        记录集
            .iter()
            .map(|记录| 好友聊天会话视图 {
                会话编号: 记录.get("会话编号"),
                联系人编号: 记录.get("联系人编号"),
                联系人昵称: 记录.get("联系人昵称"),
                最近消息: 记录.get("最近消息"),
                最近消息时间: 记录.get("最近消息时间"),
            })
            .collect(),
    ))
}

pub(super) async fn 搜索用户(
    State(状态): State<应用状态>,
    Query(条件): Query<用户搜索条件>,
    请求: axum::http::Request<axum::body::Body>,
) -> Result<Json<Vec<用户搜索视图>>, 应用错误> {
    let 当前编号 = 当前用户编号(&请求)?;
    let 登录名 = 条件.登录名.trim();
    if !(3..=64).contains(&登录名.chars().count()) {
        return Err(应用错误::请求错误(
            "请输入完整登录名（3-64 个字符）".into(),
        ));
    }
    let 记录集 = sqlx::query(
        r#"SELECT u."用户编号", u."登录名", u."昵称",
                  CASE
                    WHEN EXISTS (
                        SELECT 1 FROM "好友_关系" f
                        WHERE (f."用户甲编号" = $1 AND f."用户乙编号" = u."用户编号")
                           OR (f."用户乙编号" = $1 AND f."用户甲编号" = u."用户编号")
                    ) THEN '已是好友'
                    WHEN EXISTS (
                        SELECT 1 FROM "好友_申请" a
                        WHERE a."申请状态" = '待处理'
                          AND a."申请人编号" = u."用户编号"
                          AND a."目标用户编号" = $1
                    ) THEN '待你处理'
                    WHEN EXISTS (
                        SELECT 1 FROM "好友_申请" a
                        WHERE a."申请状态" = '待处理'
                          AND a."申请人编号" = $1
                          AND a."目标用户编号" = u."用户编号"
                    ) THEN '已发送申请'
                    ELSE '可添加'
                  END AS "好友状态"
           FROM "系统_用户" u
           WHERE lower(u."登录名") = lower($2)
             AND u."账号状态" = '正常'
             AND u."用户编号" <> $1
           LIMIT 1"#,
    )
    .bind(当前编号)
    .bind(登录名)
    .fetch_all(&状态.数据库)
    .await?;
    Ok(Json(
        记录集
            .iter()
            .map(|记录| 用户搜索视图 {
                用户编号: 记录.get("用户编号"),
                登录名: 记录.get("登录名"),
                昵称: 记录.get("昵称"),
                好友状态: 记录.get("好友状态"),
            })
            .collect(),
    ))
}

pub(super) async fn 创建好友申请(
    State(状态): State<应用状态>,
    用户: Option<Extension<当前用户>>,
    Json(申请): Json<好友申请请求>,
) -> Result<Json<serde_json::Value>, 应用错误> {
    let 当前编号 = 用户
        .map(|Extension(用户)| 用户.编号)
        .ok_or_else(|| 应用错误::未授权("请先登录".into()))?;
    let 附言 = 申请.申请附言.trim();
    if 当前编号 == 申请.目标用户编号 {
        return Err(应用错误::请求错误("不能添加自己为好友".into()));
    }
    if 附言.chars().count() > 200 {
        return Err(应用错误::请求错误("申请附言最多 200 个字符".into()));
    }
    let 目标用户有效: Option<i32> = sqlx::query_scalar(
        r#"SELECT 1 FROM "系统_用户"
           WHERE "用户编号" = $1 AND "账号状态" = '正常'"#,
    )
    .bind(申请.目标用户编号)
    .fetch_optional(&状态.数据库)
    .await?;
    if 目标用户有效.is_none() {
        return Err(应用错误::未找到("用户不存在或已停用".into()));
    }
    let (用户甲, 用户乙) = 好友编号对(当前编号, 申请.目标用户编号);
    let 已是好友 = sqlx::query(
        r#"SELECT 1 FROM "好友_关系"
           WHERE "用户甲编号" = $1 AND "用户乙编号" = $2"#,
    )
    .bind(用户甲)
    .bind(用户乙)
    .fetch_optional(&状态.数据库)
    .await?;
    if 已是好友.is_some() {
        return Err(应用错误::冲突("你们已经是好友".into()));
    }
    let 对方申请 = sqlx::query(
        r#"SELECT 1 FROM "好友_申请"
           WHERE "申请人编号" = $1 AND "目标用户编号" = $2
             AND "申请状态" = '待处理'"#,
    )
    .bind(申请.目标用户编号)
    .bind(当前编号)
    .fetch_optional(&状态.数据库)
    .await?;
    if 对方申请.is_some() {
        return Err(应用错误::冲突(
            "对方已向你发送好友申请，请在申请列表中处理".into(),
        ));
    }

    let 申请编号 = Uuid::new_v4();
    let mut 事务 = 状态.数据库.begin().await?;
    let 插入结果 = sqlx::query(
        r#"INSERT INTO "好友_申请"
           ("申请编号", "申请人编号", "目标用户编号", "申请附言")
           VALUES ($1, $2, $3, $4)"#,
    )
    .bind(申请编号)
    .bind(当前编号)
    .bind(申请.目标用户编号)
    .bind(附言)
    .execute(&mut *事务)
    .await;
    if let Err(错误) = 插入结果 {
        if 错误
            .as_database_error()
            .is_some_and(|数据库| 数据库.code().as_deref() == Some("23505"))
        {
            return Err(应用错误::冲突("已有待处理的好友申请".into()));
        }
        return Err(错误.into());
    }

    let 申请人信息: (String, String) =
        sqlx::query_as(r#"SELECT "登录名", "昵称" FROM "系统_用户" WHERE "用户编号" = $1"#)
            .bind(当前编号)
            .fetch_one(&状态.数据库)
            .await?;
    let 事件编号 = Uuid::new_v4();
    let 事件 = serde_json::json!({
        "事件编号": 事件编号,
        "事件类型": "好友验证已创建",
        "结构版本": 1,
        "发生时间": Utc::now(),
        "通知用户编号": 申请.目标用户编号,
        "数据": {
            "申请编号": 申请编号,
            "申请人编号": 当前编号,
            "申请人登录名": 申请人信息.0,
            "申请人昵称": 申请人信息.1,
            "目标用户编号": 申请.目标用户编号,
            "申请附言": 附言
        }
    });
    sqlx::query(
        r#"INSERT INTO "事务发件箱" ("事件编号", "事件类型", "主题", "事件内容")
           VALUES ($1, '好友验证已创建', $2, $3)"#,
    )
    .bind(事件编号)
    .bind(构造用户通知主题(申请.目标用户编号))
    .bind(事件)
    .execute(&mut *事务)
    .await?;
    事务.commit().await?;

    let 数据库 = 状态.数据库.clone();
    let 消息代理 = 状态.消息代理.clone();
    tokio::spawn(async move {
        if let Err(错误) =
            crate::工作者::发布单个发件箱事件(&数据库, &消息代理, 事件编号).await
        {
            tracing::error!(%事件编号, error = %错误, "immediate friend request MQTT delivery failed");
        }
    });

    Ok(Json(serde_json::json!({"消息": "好友申请已发送"})))
}

#[derive(Serialize)]
pub(super) struct 同意好友申请响应 {
    pub(super) 消息: &'static str,
    /// 好友_会话.会话编号，客户端据此订阅 c/会话编号 并打开私聊页
    pub(super) 会话编号: Uuid,
    pub(super) 好友编号: Uuid,
}

pub(super) async fn 同意好友申请(
    State(状态): State<应用状态>,
    Path(申请编号): Path<Uuid>,
    请求: axum::http::Request<axum::body::Body>,
) -> Result<Json<同意好友申请响应>, 应用错误> {
    let (会话编号, 好友编号) =
        处理好友申请(&状态.数据库, 当前用户编号(&请求)?, 申请编号, true)
            .await?
            .ok_or_else(|| {
                应用错误::内部错误(anyhow::anyhow!("同意好友申请后缺少会话编号"))
            })?;
    Ok(Json(同意好友申请响应 {
        消息: "已添加好友",
        会话编号,
        好友编号,
    }))
}

pub(super) async fn 拒绝好友申请(
    State(状态): State<应用状态>,
    Path(申请编号): Path<Uuid>,
    请求: axum::http::Request<axum::body::Body>,
) -> Result<Json<serde_json::Value>, 应用错误> {
    let _ = 处理好友申请(&状态.数据库, 当前用户编号(&请求)?, 申请编号, false).await?;
    Ok(Json(serde_json::json!({"消息": "已拒绝好友申请"})))
}

/// 同意时返回 (好友_会话.会话编号, 申请人编号)；拒绝返回 None。
async fn 处理好友申请(
    数据库: &PgPool,
    当前编号: Uuid,
    申请编号: Uuid,
    同意: bool,
) -> Result<Option<(Uuid, Uuid)>, 应用错误> {
    let mut 事务 = 数据库.begin().await?;
    let 申请记录 = sqlx::query(
        r#"SELECT "申请人编号", "目标用户编号", "申请状态"
           FROM "好友_申请"
           WHERE "申请编号" = $1 AND "目标用户编号" = $2
           FOR UPDATE"#,
    )
    .bind(申请编号)
    .bind(当前编号)
    .fetch_optional(&mut *事务)
    .await?
    .ok_or_else(|| 应用错误::未找到("好友申请不存在".into()))?;
    let 申请人编号: Uuid = 申请记录.get("申请人编号");
    let 状态: String = 申请记录.get("申请状态");
    if 状态 != "待处理" {
        return Err(应用错误::冲突("该好友申请已处理".into()));
    }

    let mut 处理结果 = None;
    if 同意 {
        let 用户对 = 好友编号对(当前编号, 申请人编号);
        sqlx::query(
            r#"INSERT INTO "好友_关系" ("用户甲编号", "用户乙编号")
               VALUES ($1, $2) ON CONFLICT DO NOTHING"#,
        )
        .bind(用户对.0)
        .bind(用户对.1)
        .execute(&mut *事务)
        .await?;
        let 会话 = sqlx::query(
            r#"INSERT INTO "好友_会话" ("会话编号", "用户甲编号", "用户乙编号")
               VALUES ($1, $2, $3)
               ON CONFLICT ("用户甲编号", "用户乙编号")
               DO UPDATE SET "用户甲编号" = EXCLUDED."用户甲编号"
               RETURNING "会话编号""#,
        )
        .bind(Uuid::new_v4())
        .bind(用户对.0)
        .bind(用户对.1)
        .fetch_one(&mut *事务)
        .await?;
        处理结果 = Some((会话.get("会话编号"), 申请人编号));
    }
    sqlx::query(
        r#"UPDATE "好友_申请"
           SET "申请状态" = $2, "处理时间" = now()
           WHERE "申请编号" = $1"#,
    )
    .bind(申请编号)
    .bind(if 同意 { "已同意" } else { "已拒绝" })
    .execute(&mut *事务)
    .await?;
    事务.commit().await?;
    Ok(处理结果)
}

pub(super) async fn 删除好友(
    State(状态): State<应用状态>,
    Path(好友编号): Path<Uuid>,
    请求: axum::http::Request<axum::body::Body>,
) -> Result<Json<serde_json::Value>, 应用错误> {
    let 当前编号 = 当前用户编号(&请求)?;
    if 当前编号 == 好友编号 {
        return Err(应用错误::请求错误("好友编号无效".into()));
    }
    let 用户对 = 好友编号对(当前编号, 好友编号);
    let 结果 = sqlx::query(
        r#"DELETE FROM "好友_关系"
           WHERE "用户甲编号" = $1 AND "用户乙编号" = $2"#,
    )
    .bind(用户对.0)
    .bind(用户对.1)
    .execute(&状态.数据库)
    .await?;
    if 结果.rows_affected() == 0 {
        return Err(应用错误::未找到("好友关系不存在".into()));
    }
    Ok(Json(serde_json::json!({"消息": "已删除好友"})))
}

pub(super) async fn 查询私聊消息(
    State(状态): State<应用状态>,
    Path(好友编号): Path<Uuid>,
    Query(条件): Query<消息查询条件>,
    请求: axum::http::Request<axum::body::Body>,
) -> Result<Json<Vec<私聊消息视图>>, 应用错误> {
    let 当前编号 = 当前用户编号(&请求)?;
    let after = 条件.after_sequence;
    crate::接口::消息::校验消息同步游标(after, None)?;
    let 会话编号: Uuid = if let Some(会话) = sqlx::query(
        r#"SELECT "会话编号", "用户甲编号", "用户乙编号" FROM "好友_会话"
           WHERE "会话编号" = $1 AND ("用户甲编号" = $2 OR "用户乙编号" = $2)"#,
    )
    .bind(好友编号)
    .bind(当前编号)
    .fetch_optional(&状态.数据库)
    .await?
    {
        会话.get("会话编号")
    } else {
        if 当前编号 == 好友编号 {
            return Err(应用错误::请求错误("好友编号无效".into()));
        }
        let (用户甲, 用户乙) = 好友编号对(当前编号, 好友编号);
        let 会话 = sqlx::query(
            r#"SELECT "会话编号" FROM "好友_会话"
               WHERE "用户甲编号" = $1 AND "用户乙编号" = $2"#,
        )
        .bind(用户甲)
        .bind(用户乙)
        .fetch_optional(&状态.数据库)
        .await?;
        if let Some(会话) = 会话 {
            会话.get("会话编号")
        } else {
            let 是好友 = sqlx::query(
                r#"SELECT 1 FROM "好友_关系"
               WHERE "用户甲编号" = $1 AND "用户乙编号" = $2"#,
            )
            .bind(用户甲)
            .bind(用户乙)
            .fetch_optional(&状态.数据库)
            .await?;
            if 是好友.is_none() {
                return Err(应用错误::禁止访问("你们还不是好友".into()));
            }
            sqlx::query(
                r#"INSERT INTO "好友_会话" ("会话编号", "用户甲编号", "用户乙编号")
               VALUES ($1, $2, $3)
               ON CONFLICT ("用户甲编号", "用户乙编号")
               DO UPDATE SET "用户甲编号" = EXCLUDED."用户甲编号"
               RETURNING "会话编号""#,
            )
            .bind(Uuid::new_v4())
            .bind(用户甲)
            .bind(用户乙)
            .fetch_one(&状态.数据库)
            .await?
            .get("会话编号")
        }
    };
    let 限制 = 条件.数量上限.unwrap_or(100).clamp(1, 200);
    let 记录集 = if let Some(after) = after {
        sqlx::query(
            r#"SELECT m."消息编号", m."会话编号", m."同步序号", m."发送者编号", u."昵称",
                      m."客户端消息编号", m."消息类型", m."消息正文", m."创建时间",
                      m."媒体编号", f."语音时长秒", f."视频时长秒"
               FROM (
                   SELECT * FROM "好友_消息"
                   WHERE "会话编号" = $1 AND "同步序号" > $2
                   ORDER BY "同步序号" ASC
                   LIMIT $3
               ) m
               JOIN "系统_用户" u ON u."用户编号" = m."发送者编号"
               LEFT JOIN "媒体_文件" f ON f."媒体编号" = m."媒体编号"
               ORDER BY m."同步序号""#,
        )
        .bind(会话编号)
        .bind(after)
        .bind(限制)
        .fetch_all(&状态.数据库)
        .await?
    } else {
        sqlx::query(
            r#"SELECT m."消息编号", m."会话编号", m."同步序号", m."发送者编号", u."昵称",
                      m."客户端消息编号", m."消息类型", m."消息正文", m."创建时间",
                      m."媒体编号", f."语音时长秒", f."视频时长秒"
               FROM (
                   SELECT * FROM "好友_消息"
                   WHERE "会话编号" = $1
                   ORDER BY "同步序号" DESC
                   LIMIT $2
               ) m
               JOIN "系统_用户" u ON u."用户编号" = m."发送者编号"
               LEFT JOIN "媒体_文件" f ON f."媒体编号" = m."媒体编号"
               ORDER BY m."创建时间", m."消息编号""#,
        )
        .bind(会话编号)
        .bind(限制)
        .fetch_all(&状态.数据库)
        .await?
    };
    Ok(Json(
        记录集
            .iter()
            .map(|记录| {
                let 消息类型: String = 记录.get("消息类型");
                let 地址 = 构造消息媒体地址(&消息类型, 记录.get("媒体编号"));
                私聊消息视图 {
                    消息编号: 记录.get("消息编号"),
                    会话编号: 记录.get("会话编号"),
                    同步序号: 记录.get("同步序号"),
                    发送者编号: 记录.get("发送者编号"),
                    发送者昵称: 记录.get("昵称"),
                    客户端消息编号: 记录.get("客户端消息编号"),
                    消息类型,
                    消息正文: 记录.get("消息正文"),
                    音频地址: 地址.音频地址,
                    语音时长秒: 记录.get("语音时长秒"),
                    媒体地址: 地址.媒体地址,
                    视频时长秒: 记录.get("视频时长秒"),
                    创建时间: 记录.get("创建时间"),
                }
            })
            .collect(),
    ))
}

pub(super) async fn 发送私聊消息(
    State(状态): State<应用状态>,
    Path(好友编号): Path<Uuid>,
    用户: Option<Extension<当前用户>>,
    Json(内容): Json<私聊消息请求>,
) -> Result<Json<私聊消息视图>, 应用错误> {
    let 当前编号 = 用户
        .map(|Extension(用户)| 用户.编号)
        .ok_or_else(|| 应用错误::未授权("请先登录".into()))?;

    let 传入正文 = 内容.消息正文.trim();
    let 正文长度 = 传入正文.chars().count();
    let 消息类型 = 内容.消息类型.trim();
    let 客户端消息编号 = 内容.客户端消息编号.trim();
    // 语音、图片、视频必须带媒体、文本不能带媒体，避免出现「有类型没文件」的半截消息；
    // 媒体消息的正文可以留空，由后端按类型补齐。
    let 带媒体 = 是媒体消息类型(消息类型);
    if 当前编号 == 好友编号
        || 客户端消息编号.is_empty()
        || 客户端消息编号.len() > 100
        || !(消息类型 == "文本" || 带媒体)
        || 带媒体 != 内容.媒体编号.is_some()
        || 正文长度 > 4000
        || (消息类型 == "文本" && 正文长度 == 0)
    {
        return Err(应用错误::请求错误(
            "消息类型只能是文本、语音、图片或视频；语音、图片、视频必须附带媒体文件；文本不能为空，消息最多 4000 个字符，客户端消息编号最多 100 字节".into(),
        ));
    }
    let (用户甲, 用户乙) = 好友编号对(当前编号, 好友编号);
    let mut 事务 = 状态.数据库.begin().await?;
    let 好友状态 = sqlx::query(
        r#"SELECT sender."昵称" AS "发送者昵称",
                  recipient."昵称" AS "好友昵称"
           FROM "好友_关系" f
           JOIN "系统_用户" sender ON sender."用户编号" = $1 AND sender."账号状态" = '正常'
           JOIN "系统_用户" recipient ON recipient."用户编号" = $2 AND recipient."账号状态" = '正常'
           WHERE f."用户甲编号" = $3 AND f."用户乙编号" = $4
           FOR SHARE OF f"#,
    )
    .bind(当前编号)
    .bind(好友编号)
    .bind(用户甲)
    .bind(用户乙)
    .fetch_optional(&mut *事务)
    .await?
    .ok_or_else(|| 应用错误::禁止访问("只有正常账号之间的好友可以发送私聊".into()))?;
    let 发送者昵称: String = 好友状态.get("发送者昵称");
    let _好友昵称: String = 好友状态.get("好友昵称");
    let mut 待发布事件编号 = None;
    let 会话编号: Uuid = sqlx::query(
        r#"INSERT INTO "好友_会话" ("会话编号", "用户甲编号", "用户乙编号")
           VALUES ($1, $2, $3)
           ON CONFLICT ("用户甲编号", "用户乙编号")
           DO UPDATE SET "用户甲编号" = EXCLUDED."用户甲编号"
           RETURNING "会话编号""#,
    )
    .bind(Uuid::new_v4())
    .bind(用户甲)
    .bind(用户乙)
    .fetch_one(&mut *事务)
    .await?
    .get("会话编号");

    let 同步序号: i64 = sqlx::query_scalar(
        r#"UPDATE "好友_会话"
           SET "最后同步序号" = "最后同步序号" + 1
           WHERE "会话编号" = $1
           RETURNING "最后同步序号""#,
    )
    .bind(会话编号)
    .fetch_one(&mut *事务)
    .await?;

    let 新消息编号 = Uuid::new_v4();
    // 媒体消息：先把媒体绑到这条会话上，正文留空时按类型补齐
    let 媒体时长 = match 内容.媒体编号 {
        Some(媒体编号) => {
            绑定媒体归属(&mut 事务, 媒体编号, 当前编号, "好友会话", 会话编号).await?
        }
        None => 媒体时长 {
            语音时长秒: None,
            视频时长秒: None,
        },
    };
    let 地址 = 构造消息媒体地址(消息类型, 内容.媒体编号);
    let 正文 = if 传入正文.is_empty() {
        构造媒体正文(消息类型, &媒体时长)
    } else {
        传入正文.to_owned()
    };
    let 记录 = sqlx::query(
        r#"INSERT INTO "好友_消息"
           ("消息编号", "会话编号", "发送者编号", "客户端消息编号", "消息类型",
            "消息正文", "媒体编号", "同步序号")
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
           ON CONFLICT ("会话编号", "发送者编号", "客户端消息编号") DO UPDATE
             SET "客户端消息编号" = EXCLUDED."客户端消息编号"
           RETURNING "消息编号", "会话编号", "发送者编号", "客户端消息编号",
                     "消息类型", "消息正文", "媒体编号", "同步序号", "创建时间""#,
    )
    .bind(新消息编号)
    .bind(会话编号)
    .bind(当前编号)
    .bind(客户端消息编号)
    .bind(消息类型)
    .bind(&正文)
    .bind(内容.媒体编号)
    .bind(同步序号)
    .fetch_one(&mut *事务)
    .await?;
    let 已有消息类型: String = 记录.get("消息类型");
    let 已有消息正文: String = 记录.get("消息正文");
    let 已有媒体编号: Option<Uuid> = 记录.get("媒体编号");
    if !重复消息内容一致(
        &已有消息类型,
        &已有消息正文,
        已有媒体编号,
        消息类型,
        传入正文,
        内容.媒体编号,
    ) {
        return Err(应用错误::冲突(
            "该客户端消息编号已用于其他消息内容".into(),
        ));
    }
    if 记录.get::<Uuid, _>("消息编号") == 新消息编号 {
        // 私聊只投递一份：主题 c/会话编号，收发双方（含各自多端）订阅同一主题。
        // 发送方自己的消息由 HTTP 响应回显，客户端按 客户端消息编号 去重。
        let 事件编号 = Uuid::new_v4();
        let 事件 = serde_json::json!({
            "事件编号": 事件编号,
            "事件类型": "私聊消息已创建",
            "结构版本": 1,
            "发生时间": Utc::now(),
            "会话编号": 会话编号,
            "数据": {
                "消息编号": 记录.get::<Uuid, _>("消息编号"),
                "会话编号": 会话编号,
                "发送者编号": 当前编号,
                "发送者昵称": 发送者昵称,
                "客户端消息编号": 记录.get::<String, _>("客户端消息编号"),
                "消息类型": 记录.get::<String, _>("消息类型"),
                "消息正文": 记录.get::<String, _>("消息正文"),
                "音频地址": 地址.音频地址.clone(),
                "语音时长秒": 媒体时长.语音时长秒,
                "媒体地址": 地址.媒体地址.clone(),
                "视频时长秒": 媒体时长.视频时长秒,
                "创建时间": 记录.get::<DateTime<Utc>, _>("创建时间")
            }
        });
        sqlx::query(
            r#"INSERT INTO "事务发件箱" ("事件编号", "事件类型", "主题", "事件内容")
               VALUES ($1, '私聊消息已创建', $2, $3)"#,
        )
        .bind(事件编号)
        .bind(构造会话消息主题(会话编号))
        .bind(事件)
        .execute(&mut *事务)
        .await?;
        待发布事件编号 = Some(事件编号);
    }
    事务.commit().await?;
    let 数据库 = 状态.数据库.clone();
    let 消息代理 = 状态.消息代理.clone();
    if let Some(事件编号) = 待发布事件编号 {
        tokio::spawn(async move {
            if let Err(错误) =
                crate::工作者::发布单个发件箱事件(&数据库, &消息代理, 事件编号).await
            {
                tracing::error!(%事件编号, error = %错误, "immediate friend MQTT delivery failed");
            }
        });
    }
    Ok(Json(私聊消息视图 {
        消息编号: 记录.get("消息编号"),
        会话编号: 记录.get("会话编号"),
        同步序号: 记录.get("同步序号"),
        发送者编号: 记录.get("发送者编号"),
        发送者昵称,
        客户端消息编号: 记录.get("客户端消息编号"),
        消息类型: 记录.get("消息类型"),
        消息正文: 记录.get("消息正文"),
        // 地址与时长都取自本次请求绑定的媒体，重发命中旧记录时与库里一致
        音频地址: 地址.音频地址,
        语音时长秒: 媒体时长.语音时长秒,
        媒体地址: 地址.媒体地址,
        视频时长秒: 媒体时长.视频时长秒,
        创建时间: 记录.get("创建时间"),
    }))
}
