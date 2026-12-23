use axum::{
    Json,
    body::Body,
    extract::{Path, State},
    http::Request,
};
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::{PgConnection, Row};
use uuid::Uuid;

use crate::共享::*;

#[cfg(test)]
mod 同步游标测试 {
    use super::校验消息同步游标;

    #[test]
    fn 增量游标允许零并拒绝负数() {
        assert!(校验消息同步游标(Some(0), None).is_ok());
        assert!(校验消息同步游标(Some(-1), None).is_err());
    }

    #[test]
    fn 群聊历史游标与增量游标不能同时使用() {
        assert!(校验消息同步游标(Some(1), Some(2)).is_err());
        assert!(校验消息同步游标(None, Some(2)).is_ok());
    }
}

pub(super) fn 校验消息同步游标(
    after_sequence: Option<i64>,
    before_sequence: Option<i64>,
) -> Result<(), 应用错误> {
    if after_sequence.is_some_and(|序号| 序号 < 0) {
        return Err(应用错误::请求错误("消息增量游标不能小于零".into()));
    }
    if before_sequence.is_some_and(|序号| 序号 < 1) {
        return Err(应用错误::请求错误("消息序号游标必须大于零".into()));
    }
    if after_sequence.is_some() && before_sequence.is_some() {
        return Err(应用错误::请求错误(
            "历史游标与增量游标不能同时使用".into(),
        ));
    }
    Ok(())
}

#[derive(Serialize)]
pub(super) struct 消息会话视图 {
    pub(super) 会话类型: String,
    pub(super) 会话编号: Uuid,
    pub(super) 关联编号: Uuid,
    pub(super) 任务编号: Option<Uuid>,
    pub(super) 会话名称: String,
    pub(super) 联系人昵称: Option<String>,
    pub(super) 会话说明: String,
    pub(super) 最近消息: Option<String>,
    pub(super) 最近消息时间: DateTime<Utc>,
    pub(super) 会话状态: Option<String>,
    pub(super) 成员数: Option<i64>,
    pub(super) 邀请人编号: Option<Uuid>,
    pub(super) 过期时间: Option<DateTime<Utc>>,
    #[serde(rename = "MQTT主题", skip_serializing_if = "Option::is_none")]
    pub(super) mqtt主题: Option<String>,
    pub(super) 申请人登录名: Option<String>,
    pub(super) 申请附言: Option<String>,
    /// 微信会话最新一条消息的投递状态（待发送 / 已发送 / 发送失败），供会话列表显示发送中/失败标志
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) 最近投递状态: Option<String>,
}

pub(super) async fn 查询我的消息会话(
    State(状态): State<应用状态>,
    请求: Request<Body>,
) -> Result<Json<Vec<消息会话视图>>, 应用错误> {
    let 用户编号 = 当前用户编号(&请求)?;
    let mut 数据库连接 = 状态.数据库.acquire().await?;
    Ok(Json(查询消息会话列表(&mut 数据库连接, 用户编号).await?))
}

fn 当前用户编号(请求: &Request<Body>) -> Result<Uuid, 应用错误> {
    请求
        .extensions()
        .get::<当前用户>()
        .map(|用户| 用户.编号)
        .ok_or_else(|| 应用错误::未授权("请先登录".into()))
}

async fn 查询消息会话列表(
    数据库: &mut PgConnection,
    用户编号: Uuid,
) -> Result<Vec<消息会话视图>, 应用错误> {
    let 记录集 = sqlx::query(
        r#"(
               SELECT '委托'::text AS "会话类型",
                      g."群组编号" AS "会话编号",
                      COALESCE(t."接单者编号", t."发布者编号") AS "关联编号",
                      t."任务编号" AS "任务编号",
                      t."标题" AS "会话名称",
                      联系人."昵称" AS "联系人昵称",
                      CASE WHEN t."接单者编号" IS NULL
                           THEN '等待接单'::text ELSE '委托沟通'::text
                      END AS "会话说明",
                      COALESCE(
                          latest."消息正文",
                          CASE WHEN t."接单者编号" IS NULL
                               THEN '委托已发布，等待接单'::text
                               ELSE '委托沟通已开始'::text
                          END
                      ) AS "最近消息",
                      COALESCE(latest."创建时间", g."创建时间")
                          AS "最近消息时间",
                      t."任务状态" AS "会话状态",
                      (SELECT count(*) FROM "群_成员" active
                       WHERE active."群组编号" = g."群组编号"
                         AND active."成员状态" = '有效') AS "成员数",
                      NULL::uuid AS "邀请人编号",
                      NULL::timestamptz AS "过期时间",
                      NULL::text AS "申请人登录名",
                      NULL::text AS "申请附言",
                      NULL::text AS "最近投递状态"
               FROM "委托" t
               JOIN "群_群组" g ON g."关联任务编号" = t."任务编号"
                                  AND g."群组状态" = '正常'
               JOIN "群_成员" own ON own."群组编号" = g."群组编号"
                                 AND own."用户编号" = $1
                                 AND own."成员状态" = '有效'
               LEFT JOIN "系统_用户" 联系人 ON 联系人."用户编号" = CASE
                   WHEN t."发布者编号" = $1 THEN t."接单者编号"
                   ELSE t."发布者编号"
               END
               LEFT JOIN LATERAL (
                   SELECT message."消息正文", message."创建时间"
                   FROM "群_消息" message
                   WHERE message."群组编号" = g."群组编号"
                     AND message."群内序号" >= own."可见起始序号"
                   ORDER BY message."群内序号" DESC
                   LIMIT 1
               ) latest ON TRUE
               WHERE t."发布者编号" = $1 OR t."接单者编号" = $1
               ORDER BY COALESCE(latest."创建时间", g."创建时间") DESC,
                        t."任务编号" DESC
               LIMIT 200
           )
           UNION ALL
           (
               SELECT '群邀请'::text AS "会话类型",
                      i."邀请编号" AS "会话编号",
                      i."群组编号" AS "关联编号",
                      NULL::uuid AS "任务编号",
                      g."群组名称" AS "会话名称",
                      inviter."昵称" AS "联系人昵称",
                      '群聊邀请'::text AS "会话说明",
                      ('邀请你加入群聊：' || g."群组名称") AS "最近消息",
                      i."创建时间" AS "最近消息时间",
                      '待接受'::text AS "会话状态",
                      NULL::bigint AS "成员数",
                      i."邀请人编号" AS "邀请人编号",
                      i."过期时间" AS "过期时间",
                      NULL::text AS "申请人登录名",
                      NULL::text AS "申请附言",
                      NULL::text AS "最近投递状态"
               FROM "群_邀请" i
               JOIN "群_群组" g ON g."群组编号" = i."群组编号"
               JOIN "系统_用户" inviter ON inviter."用户编号" = i."邀请人编号"
               WHERE i."受邀用户编号" = $1
                 AND i."邀请状态" = '待接受'
                 AND i."过期时间" > now()
                 AND g."群组状态" = '正常'
               ORDER BY i."创建时间" DESC
               LIMIT 100
           )
           UNION ALL
           (
               SELECT '好友验证'::text AS "会话类型",
                      a."申请编号" AS "会话编号",
                      a."申请人编号" AS "关联编号",
                      NULL::uuid AS "任务编号",
                      applicant."昵称" AS "会话名称",
                      applicant."昵称" AS "联系人昵称",
                      '好友验证'::text AS "会话说明",
                      a."申请附言" AS "最近消息",
                      a."创建时间" AS "最近消息时间",
                      '待接受'::text AS "会话状态",
                      NULL::bigint AS "成员数",
                      NULL::uuid AS "邀请人编号",
                      NULL::timestamptz AS "过期时间",
                      applicant."登录名" AS "申请人登录名",
                      a."申请附言" AS "申请附言",
                      NULL::text AS "最近投递状态"
               FROM "好友_申请" a
               JOIN "系统_用户" applicant ON applicant."用户编号" = a."申请人编号"
               WHERE a."目标用户编号" = $1
                 AND a."申请状态" = '待处理'
               ORDER BY a."创建时间" DESC
               LIMIT 100
           )
           UNION ALL
           (
               SELECT '好友'::text AS "会话类型",
                      s."会话编号",
                      contact."用户编号" AS "关联编号",
                      NULL::uuid AS "任务编号",
                      contact."昵称" AS "会话名称",
                      contact."昵称" AS "联系人昵称",
                      '好友私聊'::text AS "会话说明",
                      latest."消息正文" AS "最近消息",
                      COALESCE(latest."创建时间", s."创建时间") AS "最近消息时间",
                      NULL::text AS "会话状态",
                      NULL::bigint AS "成员数",
                      NULL::uuid AS "邀请人编号",
                      NULL::timestamptz AS "过期时间",
                      NULL::text AS "申请人登录名",
                      NULL::text AS "申请附言",
                      NULL::text AS "最近投递状态"
               FROM "好友_会话" s
               JOIN "好友_关系" f
                 ON f."用户甲编号" = s."用户甲编号"
                AND f."用户乙编号" = s."用户乙编号"
               JOIN "系统_用户" contact ON contact."用户编号" = CASE
                   WHEN s."用户甲编号" = $1 THEN s."用户乙编号"
                   ELSE s."用户甲编号"
               END
               LEFT JOIN LATERAL (
                   SELECT message."消息编号", message."消息正文", message."创建时间"
                   FROM "好友_消息" message
                   WHERE message."会话编号" = s."会话编号"
                   ORDER BY message."创建时间" DESC, message."消息编号" DESC
                   LIMIT 1
               ) latest ON TRUE
               WHERE (s."用户甲编号" = $1 OR s."用户乙编号" = $1)
                 AND NOT EXISTS (
                     SELECT 1
                     FROM "用户_隐藏会话" hidden
                     WHERE hidden."用户编号" = $1
                       AND hidden."会话类型" = '好友'
                       AND hidden."会话编号" = s."会话编号"
                       AND (
                           latest."消息编号" IS NULL
                           OR (
                               hidden."好友消息编号" IS NOT NULL
                               AND (latest."创建时间", latest."消息编号")
                                   <= (hidden."好友消息创建时间", hidden."好友消息编号")
                           )
                       )
                 )
               ORDER BY COALESCE(latest."创建时间", s."创建时间") DESC,
                        s."会话编号" DESC
               LIMIT 200
           )
           UNION ALL
           (
               SELECT '群聊'::text AS "会话类型",
                      g."群组编号" AS "会话编号",
                      g."群组编号" AS "关联编号",
                      NULL::uuid AS "任务编号",
                      g."群组名称" AS "会话名称",
                      NULL::text AS "联系人昵称",
                      '群聊'::text AS "会话说明",
                      latest."消息正文" AS "最近消息",
                      COALESCE(latest."创建时间", g."创建时间") AS "最近消息时间",
                      NULL::text AS "会话状态",
                      (SELECT count(*) FROM "群_成员" active
                       WHERE active."群组编号" = g."群组编号"
                         AND active."成员状态" = '有效') AS "成员数",
                      NULL::uuid AS "邀请人编号",
                      NULL::timestamptz AS "过期时间",
                      NULL::text AS "申请人登录名",
                      NULL::text AS "申请附言",
                      NULL::text AS "最近投递状态"
               FROM "群_群组" g
               JOIN "群_成员" member
                 ON member."群组编号" = g."群组编号"
                AND member."用户编号" = $1
                AND member."成员状态" = '有效'
               LEFT JOIN LATERAL (
                   SELECT message."消息正文", message."创建时间", message."群内序号"
                   FROM "群_消息" message
                   WHERE message."群组编号" = g."群组编号"
                     AND message."群内序号" >= member."可见起始序号"
                   ORDER BY message."群内序号" DESC
                   LIMIT 1
               ) latest ON TRUE
               WHERE g."群组状态" = '正常'
                 AND g."关联任务编号" IS NULL
                 AND NOT EXISTS (
                     SELECT 1
                     FROM "用户_隐藏会话" hidden
                     WHERE hidden."用户编号" = $1
                       AND hidden."会话类型" = '群聊'
                       AND hidden."会话编号" = g."群组编号"
                       AND (
                           latest."群内序号" IS NULL
                           OR (
                               hidden."群聊群内序号" IS NOT NULL
                               AND latest."群内序号" <= hidden."群聊群内序号"
                           )
                       )
                 )
               ORDER BY COALESCE(latest."创建时间", g."创建时间") DESC,
                        g."群组编号" DESC
               LIMIT 200
           )
           UNION ALL
           (
               -- 微信会话：会话名称由后端拼成「微信会话名称-微信」，前端直接用。
               -- 只返回有过消息的会话，否则监听全部微信会话会把几百个从未说话的联系人灌进列表。
               SELECT '微信'::text AS "会话类型",
                      c."会话编号",
                      c."会话编号" AS "关联编号",
                      NULL::uuid AS "任务编号",
                      (c."微信会话名称" || '-微信') AS "会话名称",
                      NULL::text AS "联系人昵称",
                      '微信消息'::text AS "会话说明",
                      c."最近消息" AS "最近消息",
                      c."最近消息时间" AS "最近消息时间",
                      NULL::text AS "会话状态",
                      NULL::bigint AS "成员数",
                      NULL::uuid AS "邀请人编号",
                      NULL::timestamptz AS "过期时间",
                      NULL::text AS "申请人登录名",
                      NULL::text AS "申请附言",
                      最新微信."投递状态" AS "最近投递状态"
               FROM "微信_会话" c
               JOIN "微信_链路" l ON l."链路编号" = c."链路编号"
               LEFT JOIN LATERAL (
                   SELECT message."投递状态"
                   FROM "微信_消息" message
                   WHERE message."会话编号" = c."会话编号"
                   ORDER BY message."创建时间" DESC, message."消息编号" DESC
                   LIMIT 1
               ) 最新微信 ON TRUE
               WHERE l."主账号编号" = $1
                 AND l."链路状态" = '正常'
                 AND c."最近消息时间" IS NOT NULL
               ORDER BY c."最近消息时间" DESC
               LIMIT 200
           )
           ORDER BY "最近消息时间" DESC, "会话编号" DESC
           LIMIT 500"#,
    )
    .bind(用户编号)
    .fetch_all(&mut *数据库)
    .await?;

    Ok(记录集
        .iter()
        .map(|记录| {
            let 会话类型: String = 记录.get("会话类型");
            let 会话编号: Uuid = 记录.get("会话编号");
            let 关联编号: Uuid = 记录.get("关联编号");
            let 任务编号 = if 会话类型 == "委托" {
                记录.get("任务编号")
            } else {
                None
            };
            let mqtt主题 = match 会话类型.as_str() {
                "委托" | "群聊" => Some(format!("q/{会话编号}")),
                // 好友私聊走 c/会话编号（数据源 好友_会话.会话编号）
                "好友" => Some(构造会话消息主题(会话编号)),
                // 微信中转不按会话拆主题：所有微信会话共用 w/用户编号，
                // 客户端按载荷里的 会话编号 区分，新微信联系人出现时不需要换令牌重连
                "微信" => Some(构造微信中转主题(用户编号)),
                // 好友验证/群邀请只是待处理通知，客户端已全局订阅 u/自己，不需要单独订阅
                _ => None,
            };
            消息会话视图 {
                会话类型,
                会话编号,
                关联编号,
                任务编号,
                会话名称: 记录.get("会话名称"),
                联系人昵称: 记录.get("联系人昵称"),
                会话说明: 记录.get("会话说明"),
                最近消息: 记录.get("最近消息"),
                最近消息时间: 记录.get("最近消息时间"),
                会话状态: 记录.get("会话状态"),
                成员数: 记录.get("成员数"),
                邀请人编号: 记录.get("邀请人编号"),
                过期时间: 记录.get("过期时间"),
                mqtt主题,
                申请人登录名: 记录.get("申请人登录名"),
                申请附言: 记录.get("申请附言"),
                最近投递状态: 记录.get("最近投递状态"),
            }
        })
        .collect())
}

fn 好友消息晚于隐藏游标(
    最新消息游标: Option<(DateTime<Utc>, Uuid)>,
    隐藏消息游标: Option<(DateTime<Utc>, Uuid)>,
) -> bool {
    match (最新消息游标, 隐藏消息游标) {
        (Some(最新), Some(隐藏)) => 最新 > 隐藏,
        (Some(_), None) => true,
        (None, _) => false,
    }
}

fn 群聊消息晚于隐藏序号(
    最新消息序号: Option<i64>, 隐藏序号: Option<i64>
) -> bool {
    match (最新消息序号, 隐藏序号) {
        (Some(最新), Some(隐藏)) => 最新 > 隐藏,
        (Some(_), None) => true,
        (None, _) => false,
    }
}

pub(super) async fn 隐藏消息会话(
    State(状态): State<应用状态>,
    Path((会话类型, 会话编号)): Path<(String, Uuid)>,
    请求: Request<Body>,
) -> Result<Json<serde_json::Value>, 应用错误> {
    let 用户编号 = 当前用户编号(&请求)?;
    let mut 事务 = 状态.数据库.begin().await?;
    match 会话类型.as_str() {
        "好友" => 隐藏好友会话(&mut 事务, 用户编号, 会话编号).await?,
        "群聊" => 隐藏普通群聊(&mut 事务, 用户编号, 会话编号).await?,
        _ => {
            return Err(应用错误::请求错误(
                "仅支持隐藏好友或普通群聊会话".into(),
            ));
        }
    }
    事务.commit().await?;
    Ok(Json(serde_json::json!({"消息": "会话已隐藏"})))
}

pub(super) async fn 恢复消息会话(
    State(状态): State<应用状态>,
    Path((会话类型, 会话编号)): Path<(String, Uuid)>,
    请求: Request<Body>,
) -> Result<Json<serde_json::Value>, 应用错误> {
    let 用户编号 = 当前用户编号(&请求)?;
    let mut 事务 = 状态.数据库.begin().await?;
    let 是否已恢复 = match 会话类型.as_str() {
        "好友" => 恢复好友会话(&mut 事务, 用户编号, 会话编号).await?,
        "群聊" => 恢复普通群聊(&mut 事务, 用户编号, 会话编号).await?,
        _ => {
            return Err(应用错误::请求错误(
                "仅支持恢复好友或普通群聊会话".into(),
            ));
        }
    };
    事务.commit().await?;
    Ok(Json(
        serde_json::json!({"消息": "会话已恢复", "是否已恢复": 是否已恢复}),
    ))
}

async fn 查询好友消息游标(
    数据库: &mut PgConnection,
    用户编号: Uuid,
    会话编号: Uuid,
) -> Result<Option<(DateTime<Utc>, Uuid)>, 应用错误> {
    let 记录 = sqlx::query(
        r#"SELECT latest."创建时间", latest."消息编号"
               FROM "好友_会话" conversation
               JOIN "好友_关系" relation
                 ON relation."用户甲编号" = conversation."用户甲编号"
                AND relation."用户乙编号" = conversation."用户乙编号"
               LEFT JOIN LATERAL (
                   SELECT message."创建时间", message."消息编号"
                   FROM "好友_消息" message
                   WHERE message."会话编号" = conversation."会话编号"
                   ORDER BY message."创建时间" DESC, message."消息编号" DESC
                   LIMIT 1
               ) latest ON TRUE
               WHERE conversation."会话编号" = $1
                 AND (conversation."用户甲编号" = $2 OR conversation."用户乙编号" = $2)"#,
    )
    .bind(会话编号)
    .bind(用户编号)
    .fetch_optional(&mut *数据库)
    .await?
    .ok_or_else(|| 应用错误::禁止访问("好友会话不存在或当前账号无权操作".into()))?;

    let 创建时间: Option<DateTime<Utc>> = 记录.get("创建时间");
    let 消息编号: Option<Uuid> = 记录.get("消息编号");
    match (创建时间, 消息编号) {
        (Some(创建时间), Some(消息编号)) => Ok(Some((创建时间, 消息编号))),
        (None, None) => Ok(None),
        _ => Err(应用错误::内部错误(anyhow::anyhow!(
            "好友会话消息游标字段不完整"
        ))),
    }
}

async fn 查询普通群聊消息序号(
    数据库: &mut PgConnection,
    用户编号: Uuid,
    群组编号: Uuid,
) -> Result<Option<i64>, 应用错误> {
    let 记录 = sqlx::query(
        r#"SELECT latest."群内序号"
               FROM "群_群组" group_chat
               JOIN "群_成员" member
                 ON member."群组编号" = group_chat."群组编号"
                AND member."用户编号" = $2
                AND member."成员状态" = '有效'
               LEFT JOIN LATERAL (
                   SELECT message."群内序号"
                   FROM "群_消息" message
                   WHERE message."群组编号" = group_chat."群组编号"
                     AND message."群内序号" >= member."可见起始序号"
                   ORDER BY message."群内序号" DESC
                   LIMIT 1
               ) latest ON TRUE
               WHERE group_chat."群组编号" = $1
                 AND group_chat."群组状态" = '正常'
                 AND group_chat."关联任务编号" IS NULL"#,
    )
    .bind(群组编号)
    .bind(用户编号)
    .fetch_optional(&mut *数据库)
    .await?
    .ok_or_else(|| 应用错误::禁止访问("普通群聊不存在或当前账号无权操作".into()))?;

    Ok(记录.get("群内序号"))
}

async fn 隐藏好友会话(
    数据库: &mut PgConnection,
    用户编号: Uuid,
    会话编号: Uuid,
) -> Result<(), 应用错误> {
    let 最新游标 = 查询好友消息游标(数据库, 用户编号, 会话编号).await?;
    let 隐藏记录 = sqlx::query(
        r#"SELECT "好友消息创建时间", "好友消息编号"
               FROM "用户_隐藏会话"
               WHERE "用户编号" = $1 AND "会话类型" = '好友' AND "会话编号" = $2"#,
    )
    .bind(用户编号)
    .bind(会话编号)
    .fetch_optional(&mut *数据库)
    .await?;

    if let Some(隐藏记录) = 隐藏记录 {
        let 隐藏时间: Option<DateTime<Utc>> = 隐藏记录.get("好友消息创建时间");
        let 隐藏消息编号: Option<Uuid> = 隐藏记录.get("好友消息编号");
        let 隐藏游标 = match (隐藏时间, 隐藏消息编号) {
            (Some(时间), Some(消息编号)) => Some((时间, 消息编号)),
            (None, None) => None,
            _ => {
                return Err(应用错误::内部错误(anyhow::anyhow!(
                    "好友隐藏游标字段不完整"
                )));
            }
        };
        if !好友消息晚于隐藏游标(最新游标, 隐藏游标) {
            return Ok(());
        }

        let Some((创建时间, 消息编号)) = 最新游标 else {
            return Ok(());
        };
        sqlx::query(
            r#"UPDATE "用户_隐藏会话"
                   SET "好友消息创建时间" = $3, "好友消息编号" = $4
                   WHERE "用户编号" = $1 AND "会话类型" = '好友' AND "会话编号" = $2
                     AND (
                         "好友消息编号" IS NULL
                         OR ($3, $4) > ("好友消息创建时间", "好友消息编号")
                     )"#,
        )
        .bind(用户编号)
        .bind(会话编号)
        .bind(创建时间)
        .bind(消息编号)
        .execute(&mut *数据库)
        .await?;
        return Ok(());
    }

    let (创建时间, 消息编号) = 最新游标
        .map(|(时间, 编号)| (Some(时间), Some(编号)))
        .unwrap_or((None, None));
    sqlx::query(
        r#"INSERT INTO "用户_隐藏会话"
                   ("用户编号", "会话类型", "会话编号", "好友消息创建时间", "好友消息编号")
               VALUES ($1, '好友', $2, $3, $4)
               ON CONFLICT ("用户编号", "会话类型", "会话编号") DO UPDATE
                   SET "好友消息创建时间" = EXCLUDED."好友消息创建时间",
                       "好友消息编号" = EXCLUDED."好友消息编号"
                   WHERE EXCLUDED."好友消息编号" IS NOT NULL
                     AND (
                         "用户_隐藏会话"."好友消息编号" IS NULL
                         OR (EXCLUDED."好友消息创建时间", EXCLUDED."好友消息编号")
                            > ("用户_隐藏会话"."好友消息创建时间",
                               "用户_隐藏会话"."好友消息编号")
                     )"#,
    )
    .bind(用户编号)
    .bind(会话编号)
    .bind(创建时间)
    .bind(消息编号)
    .execute(&mut *数据库)
    .await?;
    Ok(())
}

async fn 隐藏普通群聊(
    数据库: &mut PgConnection,
    用户编号: Uuid,
    群组编号: Uuid,
) -> Result<(), 应用错误> {
    let 最新序号 = 查询普通群聊消息序号(数据库, 用户编号, 群组编号).await?;
    let 隐藏记录 = sqlx::query(
        r#"SELECT "群聊群内序号"
               FROM "用户_隐藏会话"
               WHERE "用户编号" = $1 AND "会话类型" = '群聊' AND "会话编号" = $2"#,
    )
    .bind(用户编号)
    .bind(群组编号)
    .fetch_optional(&mut *数据库)
    .await?;

    if let Some(隐藏记录) = 隐藏记录 {
        let 隐藏序号: Option<i64> = 隐藏记录.get("群聊群内序号");
        if !群聊消息晚于隐藏序号(最新序号, 隐藏序号) {
            return Ok(());
        }
        sqlx::query(
            r#"UPDATE "用户_隐藏会话"
                   SET "群聊群内序号" = $3
                   WHERE "用户编号" = $1 AND "会话类型" = '群聊' AND "会话编号" = $2
                     AND $3 IS NOT NULL
                     AND ("群聊群内序号" IS NULL OR $3 > "群聊群内序号")"#,
        )
        .bind(用户编号)
        .bind(群组编号)
        .bind(最新序号)
        .execute(&mut *数据库)
        .await?;
        return Ok(());
    }

    sqlx::query(
        r#"INSERT INTO "用户_隐藏会话"
                   ("用户编号", "会话类型", "会话编号", "群聊群内序号")
               VALUES ($1, '群聊', $2, $3)
               ON CONFLICT ("用户编号", "会话类型", "会话编号") DO UPDATE
                   SET "群聊群内序号" = EXCLUDED."群聊群内序号"
                   WHERE EXCLUDED."群聊群内序号" IS NOT NULL
                     AND (
                         "用户_隐藏会话"."群聊群内序号" IS NULL
                         OR EXCLUDED."群聊群内序号" > "用户_隐藏会话"."群聊群内序号"
                     )"#,
    )
    .bind(用户编号)
    .bind(群组编号)
    .bind(最新序号)
    .execute(&mut *数据库)
    .await?;
    Ok(())
}

async fn 恢复好友会话(
    数据库: &mut PgConnection,
    用户编号: Uuid,
    会话编号: Uuid,
) -> Result<bool, 应用错误> {
    查询好友消息游标(数据库, 用户编号, 会话编号).await?;
    let 结果 = sqlx::query(
        r#"DELETE FROM "用户_隐藏会话"
               WHERE "用户编号" = $1 AND "会话类型" = '好友' AND "会话编号" = $2"#,
    )
    .bind(用户编号)
    .bind(会话编号)
    .execute(&mut *数据库)
    .await?;
    Ok(结果.rows_affected() > 0)
}

async fn 恢复普通群聊(
    数据库: &mut PgConnection,
    用户编号: Uuid,
    群组编号: Uuid,
) -> Result<bool, 应用错误> {
    查询普通群聊消息序号(数据库, 用户编号, 群组编号).await?;
    let 结果 = sqlx::query(
        r#"DELETE FROM "用户_隐藏会话"
               WHERE "用户编号" = $1 AND "会话类型" = '群聊' AND "会话编号" = $2"#,
    )
    .bind(用户编号)
    .bind(群组编号)
    .execute(&mut *数据库)
    .await?;
    Ok(结果.rows_affected() > 0)
}

#[cfg(test)]
mod 隐藏游标测试 {
    use super::好友消息晚于隐藏游标;
    use chrono::Utc;
    use uuid::Uuid;

    #[test]
    fn 好友隐藏游标_相同时间按消息编号排序() {
        let 时间 = Utc::now();
        let 较小消息编号 = Uuid::from_u128(1);
        let 较大消息编号 = Uuid::from_u128(2);

        assert!(!好友消息晚于隐藏游标(
            Some((时间, 较小消息编号)),
            Some((时间, 较小消息编号)),
        ));
        assert!(好友消息晚于隐藏游标(
            Some((时间, 较大消息编号)),
            Some((时间, 较小消息编号)),
        ));
        assert!(!好友消息晚于隐藏游标(
            Some((时间, 较小消息编号)),
            Some((时间, 较大消息编号)),
        ));
        assert!(好友消息晚于隐藏游标(
            Some((时间, 较小消息编号)),
            None,
        ));
        assert!(!好友消息晚于隐藏游标(None, None));
    }
}

#[cfg(test)]
mod 隐藏会话数据库测试 {
    use super::{
        恢复好友会话, 查询消息会话列表, 隐藏好友会话, 隐藏普通群聊
    };
    use chrono::Utc;
    use sqlx::postgres::PgPoolOptions;
    use uuid::Uuid;

    #[tokio::test]
    #[ignore = "需要 rust_houduan/.env 中配置 PostgreSQL"]
    async fn 隐藏会话按用户隔离且仅新消息恢复() {
        let _ = dotenvy::dotenv();
        let 数据库地址 = std::env::var("DATABASE_URL").expect("DATABASE_URL 未配置");
        let 数据库 = PgPoolOptions::new()
            .max_connections(2)
            .connect(&数据库地址)
            .await
            .expect("连接 PostgreSQL 失败");
        sqlx::migrate!("./migrations")
            .run(&数据库)
            .await
            .expect("运行数据库迁移失败");

        let 用户甲 = Uuid::new_v4();
        let 好友乙 = Uuid::new_v4();
        let 好友丙 = Uuid::new_v4();
        let 非群成员 = Uuid::new_v4();
        let 好友会话编号 = Uuid::new_v4();
        let 空历史会话编号 = Uuid::new_v4();
        let 普通群组编号 = Uuid::new_v4();
        let 委托编号 = Uuid::new_v4();
        let 委托群组编号 = Uuid::new_v4();
        let 首条消息编号 = Uuid::new_v4();
        let 后续消息编号 = Uuid::from_u128(
            首条消息编号
                .as_u128()
                .checked_add(1)
                .expect("消息编号不应溢出"),
        );
        let 消息时间 = Utc::now();
        let mut 事务 = 数据库.begin().await.expect("开始测试事务失败");

        for (用户编号, 后缀) in [
            (用户甲, "owner"),
            (好友乙, "friend"),
            (好友丙, "empty"),
            (非群成员, "outsider"),
        ] {
            sqlx::query(
                r#"INSERT INTO "系统_用户" ("用户编号", "登录名", "密码摘要", "昵称")
                   VALUES ($1, $2, 'test-only', $3)"#,
            )
            .bind(用户编号)
            .bind(format!("hidden-test-{用户编号}-{后缀}"))
            .bind(后缀)
            .execute(&mut *事务)
            .await
            .expect("创建测试用户失败");
        }

        for 好友编号 in [好友乙, 好友丙] {
            let (用户甲编号, 用户乙编号) = if 用户甲 < 好友编号 {
                (用户甲, 好友编号)
            } else {
                (好友编号, 用户甲)
            };
            sqlx::query(
                r#"INSERT INTO "好友_关系" ("用户甲编号", "用户乙编号")
                   VALUES ($1, $2)"#,
            )
            .bind(用户甲编号)
            .bind(用户乙编号)
            .execute(&mut *事务)
            .await
            .expect("创建测试好友关系失败");
        }
        let (好友会话用户甲, 好友会话用户乙) = if 用户甲 < 好友乙 {
            (用户甲, 好友乙)
        } else {
            (好友乙, 用户甲)
        };
        sqlx::query(
            r#"INSERT INTO "好友_会话" ("会话编号", "用户甲编号", "用户乙编号")
               VALUES ($1, $2, $3), ($4, $5, $6)"#,
        )
        .bind(好友会话编号)
        .bind(好友会话用户甲)
        .bind(好友会话用户乙)
        .bind(空历史会话编号)
        .bind(if 用户甲 < 好友丙 {
            用户甲
        } else {
            好友丙
        })
        .bind(if 用户甲 < 好友丙 {
            好友丙
        } else {
            用户甲
        })
        .execute(&mut *事务)
        .await
        .expect("创建测试好友会话失败");
        sqlx::query(
            r#"INSERT INTO "好友_消息"
               ("消息编号", "会话编号", "发送者编号", "客户端消息编号", "消息正文", "创建时间")
               VALUES ($1, $2, $3, 'first', '第一条消息', $4)"#,
        )
        .bind(首条消息编号)
        .bind(好友会话编号)
        .bind(好友乙)
        .bind(消息时间)
        .execute(&mut *事务)
        .await
        .expect("创建测试私聊消息失败");

        sqlx::query(
            r#"INSERT INTO "群_群组" ("群组编号", "群组名称", "群主编号")
               VALUES ($1, '普通测试群', $2)"#,
        )
        .bind(普通群组编号)
        .bind(用户甲)
        .execute(&mut *事务)
        .await
        .expect("创建普通测试群失败");
        for 用户编号 in [用户甲, 好友乙] {
            sqlx::query(
                r#"INSERT INTO "群_成员" ("成员编号", "群组编号", "用户编号")
                   VALUES ($1, $2, $3)"#,
            )
            .bind(Uuid::new_v4())
            .bind(普通群组编号)
            .bind(用户编号)
            .execute(&mut *事务)
            .await
            .expect("创建普通测试群成员失败");
        }
        sqlx::query(
            r#"INSERT INTO "群_消息"
               ("消息编号", "群组编号", "群内序号", "发送者编号",
                "客户端消息编号", "消息正文")
               VALUES ($1, $2, 1, $3, 'group-first', '群聊第一条消息')"#,
        )
        .bind(Uuid::new_v4())
        .bind(普通群组编号)
        .bind(用户甲)
        .execute(&mut *事务)
        .await
        .expect("创建普通群测试消息失败");

        sqlx::query(
            r#"INSERT INTO "委托" ("任务编号", "发布者编号", "标题", "描述", "任务状态")
               VALUES ($1, $2, '委托测试', '', '待接单')"#,
        )
        .bind(委托编号)
        .bind(用户甲)
        .execute(&mut *事务)
        .await
        .expect("创建测试委托失败");
        sqlx::query(
            r#"INSERT INTO "群_群组"
               ("群组编号", "群组名称", "群主编号", "关联任务编号")
               VALUES ($1, '委托测试群', $2, $3)"#,
        )
        .bind(委托群组编号)
        .bind(用户甲)
        .bind(委托编号)
        .execute(&mut *事务)
        .await
        .expect("创建委托测试群失败");
        sqlx::query(
            r#"INSERT INTO "群_成员" ("成员编号", "群组编号", "用户编号")
               VALUES ($1, $2, $3)"#,
        )
        .bind(Uuid::new_v4())
        .bind(委托群组编号)
        .bind(用户甲)
        .execute(&mut *事务)
        .await
        .expect("创建委托测试群成员失败");

        隐藏好友会话(&mut 事务, 用户甲, 好友会话编号)
            .await
            .expect("好友应能隐藏自己的会话");
        隐藏好友会话(&mut 事务, 用户甲, 好友会话编号)
            .await
            .expect("重复隐藏应保持幂等");
        let 好友隐藏行数: i64 = sqlx::query_scalar(
            r#"SELECT count(*) FROM "用户_隐藏会话"
               WHERE "用户编号" = $1 AND "会话类型" = '好友' AND "会话编号" = $2"#,
        )
        .bind(用户甲)
        .bind(好友会话编号)
        .fetch_one(&mut *事务)
        .await
        .expect("查询好友隐藏记录失败");
        assert_eq!(好友隐藏行数, 1);
        let 甲会话列表 = 查询消息会话列表(&mut 事务, 用户甲)
            .await
            .expect("查询用户甲会话失败");
        assert!(!甲会话列表.iter().any(|项| 项.会话编号 == 好友会话编号));
        let 乙会话列表 = 查询消息会话列表(&mut 事务, 好友乙)
            .await
            .expect("查询好友乙会话失败");
        assert!(乙会话列表.iter().any(|项| 项.会话编号 == 好友会话编号));

        sqlx::query(
            r#"INSERT INTO "好友_消息"
               ("消息编号", "会话编号", "发送者编号", "客户端消息编号", "消息正文", "创建时间")
               VALUES ($1, $2, $3, 'second', '相同时间的后续消息', $4)"#,
        )
        .bind(后续消息编号)
        .bind(好友会话编号)
        .bind(好友乙)
        .bind(消息时间)
        .execute(&mut *事务)
        .await
        .expect("创建相同时间的后续私聊消息失败");
        let 甲会话列表 = 查询消息会话列表(&mut 事务, 用户甲)
            .await
            .expect("查询新消息后的用户甲会话失败");
        assert!(甲会话列表.iter().any(|项| 项.会话编号 == 好友会话编号));

        隐藏好友会话(&mut 事务, 用户甲, 空历史会话编号)
            .await
            .expect("应能隐藏没有历史消息的好友会话");
        let 甲会话列表 = 查询消息会话列表(&mut 事务, 用户甲)
            .await
            .expect("查询空历史隐藏会话失败");
        assert!(!甲会话列表.iter().any(|项| 项.会话编号 == 空历史会话编号));
        sqlx::query(
            r#"INSERT INTO "好友_消息"
               ("消息编号", "会话编号", "发送者编号", "客户端消息编号", "消息正文")
               VALUES ($1, $2, $3, 'first-after-hide', '隐藏后首条消息')"#,
        )
        .bind(Uuid::new_v4())
        .bind(空历史会话编号)
        .bind(好友丙)
        .execute(&mut *事务)
        .await
        .expect("创建隐藏后首条私聊消息失败");
        let 甲会话列表 = 查询消息会话列表(&mut 事务, 用户甲)
            .await
            .expect("查询空历史新消息后的会话失败");
        assert!(甲会话列表.iter().any(|项| 项.会话编号 == 空历史会话编号));
        let 好友会话已恢复 = 恢复好友会话(&mut 事务, 用户甲, 好友会话编号)
            .await
            .expect("好友应能恢复自己的会话");
        assert!(好友会话已恢复, "存在隐藏记录时应报告已恢复");
        let 好友会话已恢复 = 恢复好友会话(&mut 事务, 用户甲, 好友会话编号)
            .await
            .expect("重复恢复好友会话应成功");
        assert!(!好友会话已恢复, "重复恢复不应报告发生了状态变化");

        隐藏普通群聊(&mut 事务, 用户甲, 普通群组编号)
            .await
            .expect("有效群成员应能隐藏普通群聊");
        assert!(
            隐藏普通群聊(&mut 事务, 非群成员, 普通群组编号)
                .await
                .is_err(),
            "非群成员不能隐藏群聊"
        );
        assert!(
            隐藏普通群聊(&mut 事务, 用户甲, 委托群组编号).await.is_err(),
            "委托群聊不能手动隐藏"
        );
        let 甲会话列表 = 查询消息会话列表(&mut 事务, 用户甲)
            .await
            .expect("查询隐藏群聊失败");
        assert!(
            !甲会话列表.iter().any(|项| {
                项.会话类型 == "群聊" && 项.会话编号 == 普通群组编号
            })
        );
        sqlx::query(
            r#"INSERT INTO "群_消息"
               ("消息编号", "群组编号", "群内序号", "发送者编号",
                "客户端消息编号", "消息正文")
               VALUES ($1, $2, 2, $3, 'group-second', '隐藏后群聊消息')"#,
        )
        .bind(Uuid::new_v4())
        .bind(普通群组编号)
        .bind(好友乙)
        .execute(&mut *事务)
        .await
        .expect("创建隐藏后群聊消息失败");
        let 甲会话列表 = 查询消息会话列表(&mut 事务, 用户甲)
            .await
            .expect("查询新消息后的群聊失败");
        assert!(
            甲会话列表.iter().any(|项| {
                项.会话类型 == "群聊" && 项.会话编号 == 普通群组编号
            })
        );

        事务.rollback().await.expect("回滚测试数据失败");
    }
}
