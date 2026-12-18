use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use chrono::Utc;
use serde::Deserialize;
use serde_json::json;
use sqlx::Row;
use sqlx::postgres::types::PgPoint;
use uuid::Uuid;

use super::提取幂等键;
use super::积分;
use crate::共享::*;
use crate::领域::{任务状态错误, 计算任务状态};

const 任务视图字段: &str = r#""任务编号", "发布者编号", "接单者编号", "标题", "描述",
    "任务状态", "截止时间", "投标截止时间", "创建时间", "版本号", "经纬", "国", "省", "市", "县", "镇", "村", "地址", "报酬积分""#;

// Only fixed SQL templates and the constant column list are interpolated here.
fn 任务记录查询(模板: &str) -> sqlx::AssertSqlSafe<String> {
    sqlx::AssertSqlSafe(模板.replace("{任务视图字段}", 任务视图字段))
}

pub(super) async fn 发布任务(
    State(状态): State<应用状态>,
    请求: axum::http::Request<axum::body::Body>,
) -> Result<(StatusCode, Json<任务视图>), 应用错误> {
    let 用户 = 请求
        .extensions()
        .get::<当前用户>()
        .cloned()
        .ok_or_else(|| 应用错误::未授权("请先登录".into()))?;
    let 幂等键 = 提取幂等键(请求.headers())?;
    let 事件内容: 任务内容请求 = serde_json::from_slice(
        &axum::body::to_bytes(请求.into_body(), 1_000_000)
            .await
            .map_err(|e| 应用错误::请求错误(e.to_string()))?,
    )
    .map_err(|e| 应用错误::请求错误(e.to_string()))?;
    为用户发布任务(&状态, 用户, 事件内容, 幂等键).await
}

async fn 为用户发布任务(
    状态: &应用状态,
    用户: 当前用户,
    事件内容: 任务内容请求,
    幂等键: String,
) -> Result<(StatusCode, Json<任务视图>), 应用错误> {
    let 标题 = 事件内容.标题.trim();
    let 描述 = 事件内容.描述.trim();
    校验任务内容(标题, 描述, 事件内容.截止时间)?;
    校验投标截止时间(事件内容.截止时间, 事件内容.投标截止时间)?;
    let 报酬积分 = 校验新委托报酬(事件内容.报酬积分)?;
    let 位置 = 校验任务位置(事件内容.位置)?;
    let 编号 = Uuid::new_v4();
    let mut 事务 = 状态.数据库.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1)::bigint)")
        .bind(format!("{}:{}", 用户.编号, 幂等键))
        .execute(&mut *事务)
        .await?;
    if let Some(已有记录) = sqlx::query(
        r#"SELECT "任务编号", "事件类型" FROM "委托_事件"
           WHERE "操作者编号" = $1 AND "请求幂等键" = $2"#,
    )
    .bind(用户.编号)
    .bind(&幂等键)
    .fetch_optional(&mut *事务)
    .await?
    {
        if 已有记录.get::<String, _>("事件类型") != "task.created" {
            return Err(应用错误::冲突("此幂等键已用于其他任务操作".into()));
        }
        let 已有编号: Uuid = 已有记录.get("任务编号");
        let 记录 = sqlx::query(任务记录查询(
            r#"SELECT {任务视图字段} FROM "委托" WHERE "任务编号" = $1"#,
        ))
        .bind(已有编号)
        .fetch_one(&mut *事务)
        .await?;
        事务.commit().await?;
        return Ok((StatusCode::OK, Json(映射任务记录(&记录))));
    }
    let 经纬 = 位置.as_ref().map(|位置| PgPoint {
        x: 位置.经度,
        y: 位置.纬度,
    });
    let 记录 = sqlx::query(任务记录查询(
        r#"INSERT INTO "委托"
           ("任务编号", "发布者编号", "标题", "描述", "任务状态", "截止时间",
            "经纬", "国", "省", "市", "县", "镇", "村", "地址", "报酬积分", "投标截止时间", "接单模式")
           VALUES ($1, $2, $3, $4, '投标中', $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, '竞标')
           RETURNING {任务视图字段}"#,
    ))
    .bind(编号)
    .bind(用户.编号)
    .bind(标题)
    .bind(描述)
    .bind(事件内容.截止时间)
    .bind(经纬)
    .bind(位置.as_ref().and_then(|值| 值.国.clone()))
    .bind(位置.as_ref().and_then(|值| 值.省.clone()))
    .bind(位置.as_ref().and_then(|值| 值.市.clone()))
    .bind(位置.as_ref().and_then(|值| 值.县.clone()))
    .bind(位置.as_ref().and_then(|值| 值.镇.clone()))
    .bind(位置.as_ref().and_then(|值| 值.村.clone()))
    .bind(位置.as_ref().and_then(|值| 值.地址.clone()))
    .bind(报酬积分)
    .bind(事件内容.投标截止时间)
    .fetch_one(&mut *事务)
    .await?;
    super::群聊::创建委托群聊(&mut 事务, 编号, 用户.编号, 标题).await?;
    积分::创建委托报酬托管(&mut 事务, 编号, 用户.编号, 报酬积分, 用户.编号, &幂等键).await?;
    let 任务 = 映射任务记录(&记录);
    let 事件编号 = Uuid::new_v4();
    // let 事件 = json!({
    //     "事件编号": 事件编号,
    //     "事件类型": "task.created",
    //     "结构版本": 2,
    //     "发生时间": Utc::now(),
    //     "任务编号": 编号,
    //     "数据": {"任务状态": "待接单"}
    // });
    // let 主题 = 查询任务事件主题(&mut 事务, 编号).await?;
    // sqlx::query(
    //     r#"INSERT INTO "事务发件箱" ("事件编号", "事件类型", "主题", "事件内容")
    //                VALUES ($1, 'task.created', $2, $3)"#,
    // )
    // .bind(事件编号)
    // .bind(主题)
    // .bind(事件)
    // .execute(&mut *事务)
    // .await?;
    sqlx::query(
        r#"INSERT INTO "委托_事件"
                   ("事件编号", "任务编号", "操作者编号", "事件类型", "新状态", "请求幂等键")
                   VALUES ($1, $2, $3, 'task.created', '投标中', $4)"#,
    )
    .bind(事件编号)
    .bind(编号)
    .bind(用户.编号)
    .bind(幂等键)
    .execute(&mut *事务)
    .await?;
    事务.commit().await?;
    // 根据委托的信息投递给某些用户
    // 根据定位投给定位附近的用户
    // 放到委托广场任人筛选
    // crate::工作者::发布单个发件箱事件(&状态.数据库, &状态.消息代理, 事件编号).await?;
    Ok((StatusCode::CREATED, Json(任务)))
}

fn 校验任务内容(
    标题: &str,
    描述: &str,
    截止时间: Option<chrono::DateTime<Utc>>,
) -> Result<(), 应用错误> {
    if 标题.is_empty() || 标题.chars().count() > 120 || 描述.chars().count() > 10_000 {
        return Err(应用错误::请求错误(
            "标题为 1-120 个字符，描述最多 10000 个字符".into(),
        ));
    }
    if 截止时间.is_some_and(|时间| 时间 <= Utc::now()) {
        return Err(应用错误::请求错误(
            "截止时间必须晚于当前时间".into(),
        ));
    }
    Ok(())
}

fn 校验投标截止时间(
    任务截止时间: Option<chrono::DateTime<Utc>>,
    投标截止时间: Option<chrono::DateTime<Utc>>,
) -> Result<(), 应用错误> {
    let 投标截止时间 = 投标截止时间
        .ok_or_else(|| 应用错误::请求错误("竞标委托必须设置投标截止时间".into()))?;
    if 投标截止时间 <= Utc::now() {
        return Err(应用错误::请求错误(
            "投标截止时间必须晚于当前时间".into(),
        ));
    }
    if 任务截止时间.is_some_and(|任务截止时间| 投标截止时间 >= 任务截止时间)
    {
        return Err(应用错误::请求错误(
            "投标截止时间必须早于委托截止时间".into(),
        ));
    }
    Ok(())
}

fn 校验报酬积分(报酬积分: Option<i64>) -> Result<(), 应用错误> {
    if 报酬积分.is_some_and(|积分| !(0..=积分::单笔积分上限).contains(&积分)) {
        return Err(应用错误::请求错误(format!(
            "委托报酬需为 0 至 {} 的整数积分",
            积分::单笔积分上限
        )));
    }
    Ok(())
}

fn 校验新委托报酬(报酬积分: Option<i64>) -> Result<i64, 应用错误> {
    let 报酬积分 = 报酬积分.unwrap_or(0);
    校验报酬积分(Some(报酬积分))?;
    Ok(报酬积分)
}

fn 校验任务位置(
    mut 位置: Option<任务位置>
) -> Result<Option<任务位置>, 应用错误> {
    if let Some(位置) = &mut 位置 {
        if !位置.经度.is_finite()
            || !位置.纬度.is_finite()
            || !(-180.0..=180.0).contains(&位置.经度)
            || !(-90.0..=90.0).contains(&位置.纬度)
        {
            return Err(应用错误::请求错误("任务经纬度超出有效范围".into()));
        }
        清理位置文本(&mut 位置.国, 100, "国家")?;
        清理位置文本(&mut 位置.省, 100, "省")?;
        清理位置文本(&mut 位置.市, 100, "市")?;
        清理位置文本(&mut 位置.县, 100, "县")?;
        清理位置文本(&mut 位置.镇, 100, "镇")?;
        清理位置文本(&mut 位置.村, 100, "村")?;
        清理位置文本(&mut 位置.地址, 1000, "地址")?;
    }
    Ok(位置)
}

fn 清理位置文本(
    字段: &mut Option<String>,
    最大长度: usize,
    字段名称: &str,
) -> Result<(), 应用错误> {
    if let Some(值) = 字段 {
        let 清理后 = 值.trim();
        if 清理后.chars().count() > 最大长度 {
            return Err(应用错误::请求错误(format!(
                "{字段名称}最多 {最大长度} 个字符"
            )));
        }
        *字段 = (!清理后.is_empty()).then(|| 清理后.to_owned());
    }
    Ok(())
}

/// 委托广场列表：只返回仍在「投标中」的委托。
/// 状态由服务端固定，不接收 status 参数，避免前端传了别的状态导致列表为空或报错；
/// 只保留可选的 limit 用于限制返回条数。
pub(super) async fn 查询任务列表(
    State(状态): State<应用状态>,
    Query(查询条件): Query<任务列表查询>,
) -> Result<Json<Vec<任务视图>>, 应用错误> {
    let 数量上限 = 查询条件.数量上限.unwrap_or(50).clamp(1, 100);
    let 记录集 = sqlx::query(任务记录查询(
        r#"SELECT {任务视图字段}
           FROM "委托"
           WHERE "任务状态" = '投标中'
           ORDER BY "创建时间" DESC, "任务编号" DESC
           LIMIT $1"#,
    ))
    .bind(数量上限)
    .fetch_all(&状态.数据库)
    .await?;
    Ok(Json(记录集.iter().map(映射任务记录).collect()))
}

pub(super) async fn 查询我的已接任务(
    State(状态): State<应用状态>,
    Query(查询条件): Query<任务列表查询>,
    请求: axum::http::Request<axum::body::Body>,
) -> Result<Json<Vec<任务视图>>, 应用错误> {
    let 用户 = 请求
        .extensions()
        .get::<当前用户>()
        .cloned()
        .ok_or_else(|| 应用错误::未授权("请先登录".into()))?;
    // 未传 limit 时保持历史行为（返回全部已接任务）；传了才按上限截断。
    // 用两条固定 SQL 模板，避免动态拼接。
    let 记录集 = if let Some(上限) = 查询条件.数量上限 {
        let 上限 = 上限.clamp(1, 200);
        sqlx::query(任务记录查询(
            r#"SELECT {任务视图字段}
               FROM "委托"
               WHERE "接单者编号" = $1
               ORDER BY "更新时间" DESC, "任务编号" DESC
               LIMIT $2"#,
        ))
        .bind(用户.编号)
        .bind(上限)
        .fetch_all(&状态.数据库)
        .await?
    } else {
        sqlx::query(任务记录查询(
            r#"SELECT {任务视图字段}
               FROM "委托"
               WHERE "接单者编号" = $1
               ORDER BY "更新时间" DESC, "任务编号" DESC"#,
        ))
        .bind(用户.编号)
        .fetch_all(&状态.数据库)
        .await?
    };
    Ok(Json(记录集.iter().map(映射任务记录).collect()))
}

#[derive(Deserialize)]
pub(super) struct 我发布的委托查询 {
    #[serde(rename = "status")]
    分类: Option<String>,
    #[serde(rename = "limit")]
    数量上限: Option<i64>,
    #[serde(rename = "offset")]
    偏移量: Option<i64>,
}

#[derive(serde::Serialize)]
pub(super) struct 分页委托响应 {
    任务列表: Vec<任务视图>,
    总数: i64,
}

pub(super) async fn 查询我发布的委托(
    State(状态): State<应用状态>,
    Query(查询条件): Query<我发布的委托查询>,
    请求: axum::http::Request<axum::body::Body>,
) -> Result<Json<分页委托响应>, 应用错误> {
    let 用户 = 请求
        .extensions()
        .get::<当前用户>()
        .cloned()
        .ok_or_else(|| 应用错误::未授权("请先登录".into()))?;
    let 分类 = 查询条件.分类.as_deref().unwrap_or("all");
    if !["all", "ongoing", "completed"].contains(&分类) {
        return Err(应用错误::请求错误("委托分类无效".into()));
    }
    let 数量上限 = 查询条件.数量上限.unwrap_or(10).clamp(1, 10);
    let 偏移量 = 查询条件.偏移量.unwrap_or(0).max(0);
    let 分类 = (分类 != "all").then_some(分类);
    let 条件 = r#"("发布者编号" = $1 AND (
        $2::text IS NULL
        OR ($2 = 'ongoing' AND "任务状态" IN ('待接单', '已接单', '进行中', '待验收'))
        OR ($2 = 'completed' AND "任务状态" = '已完成')
    ))"#;

    let 总数: i64 = sqlx::query_scalar(
        r#"SELECT count(*) FROM "委托"
           WHERE "发布者编号" = $1 AND (
               $2::text IS NULL
               OR ($2 = 'ongoing' AND "任务状态" IN ('待接单', '已接单', '进行中', '待验收'))
               OR ($2 = 'completed' AND "任务状态" = '已完成')
           )"#,
    )
    .bind(用户.编号)
    .bind(分类)
    .fetch_one(&状态.数据库)
    .await?;
    let 记录集 = sqlx::query(任务记录查询(&format!(
        r#"SELECT {{任务视图字段}} FROM "委托"
           WHERE {条件}
           ORDER BY "创建时间" DESC, "任务编号" DESC
           LIMIT $3 OFFSET $4"#
    )))
    .bind(用户.编号)
    .bind(分类)
    .bind(数量上限)
    .bind(偏移量)
    .fetch_all(&状态.数据库)
    .await?;

    Ok(Json(分页委托响应 {
        任务列表: 记录集.iter().map(映射任务记录).collect(),
        总数,
    }))
}

pub(super) async fn 查询我接单的委托(
    State(状态): State<应用状态>,
    Query(查询条件): Query<我发布的委托查询>,
    请求: axum::http::Request<axum::body::Body>,
) -> Result<Json<分页委托响应>, 应用错误> {
    let 用户 = 请求
        .extensions()
        .get::<当前用户>()
        .cloned()
        .ok_or_else(|| 应用错误::未授权("请先登录".into()))?;
    let 分类 = 查询条件.分类.as_deref().unwrap_or("all");
    if !["all", "ongoing", "completed"].contains(&分类) {
        return Err(应用错误::请求错误("委托分类无效".into()));
    }
    let 数量上限 = 查询条件.数量上限.unwrap_or(10).clamp(1, 10);
    let 偏移量 = 查询条件.偏移量.unwrap_or(0).max(0);
    let 分类 = (分类 != "all").then_some(分类);

    let 总数: i64 = sqlx::query_scalar(
        r#"SELECT count(*) FROM "委托"
           WHERE "接单者编号" = $1 AND (
               $2::text IS NULL
               OR ($2 = 'ongoing' AND "任务状态" IN ('已接单', '进行中', '待验收'))
               OR ($2 = 'completed' AND "任务状态" = '已完成')
           )"#,
    )
    .bind(用户.编号)
    .bind(分类)
    .fetch_one(&状态.数据库)
    .await?;
    let 记录集 = sqlx::query(任务记录查询(
        r#"SELECT {任务视图字段} FROM "委托"
           WHERE "接单者编号" = $1 AND (
               $2::text IS NULL
               OR ($2 = 'ongoing' AND "任务状态" IN ('已接单', '进行中', '待验收'))
               OR ($2 = 'completed' AND "任务状态" = '已完成')
           )
           ORDER BY "更新时间" DESC, "任务编号" DESC
           LIMIT $3 OFFSET $4"#,
    ))
    .bind(用户.编号)
    .bind(分类)
    .bind(数量上限)
    .bind(偏移量)
    .fetch_all(&状态.数据库)
    .await?;

    Ok(Json(分页委托响应 {
        任务列表: 记录集.iter().map(映射任务记录).collect(),
        总数,
    }))
}

pub(super) async fn 查询委托(
    State(状态): State<应用状态>,
    Path(编号): Path<Uuid>,
) -> Result<Json<任务视图>, 应用错误> {
    let 记录 = sqlx::query(任务记录查询(
        r#"SELECT {任务视图字段} FROM "委托" WHERE "任务编号" = $1"#,
    ))
    .bind(编号)
    .fetch_optional(&状态.数据库)
    .await?
    .ok_or_else(|| 应用错误::未找到("委托不存在".into()))?;
    Ok(Json(映射任务记录(&记录)))
}

fn 映射任务记录(记录: &sqlx::postgres::PgRow) -> 任务视图 {
    let 经纬: Option<PgPoint> = 记录.get("经纬");
    任务视图 {
        任务编号: 记录.get("任务编号"),
        发布者编号: 记录.get("发布者编号"),
        接单者编号: 记录.get("接单者编号"),
        标题: 记录.get("标题"),
        描述: 记录.get("描述"),
        任务状态: 记录.get("任务状态"),
        截止时间: 记录.get("截止时间"),
        创建时间: 记录.get("创建时间"),
        版本号: 记录.get("版本号"),
        报酬积分: 记录.get("报酬积分"),
        投标截止时间: 记录.get("投标截止时间"),
        位置: 经纬.map(|经纬| 任务位置 {
            经度: 经纬.x,
            纬度: 经纬.y,
            国: 记录.get("国"),
            省: 记录.get("省"),
            市: 记录.get("市"),
            县: 记录.get("县"),
            镇: 记录.get("镇"),
            村: 记录.get("村"),
            地址: 记录.get("地址"),
        }),
    }
}

pub(super) async fn 修改任务(
    State(状态): State<应用状态>,
    Path(编号): Path<Uuid>,
    请求: axum::http::Request<axum::body::Body>,
) -> Result<Json<任务视图>, 应用错误> {
    let 用户 = 请求
        .extensions()
        .get::<当前用户>()
        .cloned()
        .ok_or_else(|| 应用错误::未授权("请先登录".into()))?;
    let 幂等键 = 提取幂等键(请求.headers())?;
    let 内容: 任务内容请求 = serde_json::from_slice(
        &axum::body::to_bytes(请求.into_body(), 1_000_000)
            .await
            .map_err(|错误| 应用错误::请求错误(错误.to_string()))?,
    )
    .map_err(|错误| 应用错误::请求错误(错误.to_string()))?;
    修改用户任务(&状态, 用户, 编号, 内容, 幂等键).await
}

async fn 修改用户任务(
    状态: &应用状态,
    用户: 当前用户,
    任务编号: Uuid,
    内容: 任务内容请求,
    幂等键: String,
) -> Result<Json<任务视图>, 应用错误> {
    let 标题 = 内容.标题.trim();
    let 描述 = 内容.描述.trim();
    校验任务内容(标题, 描述, 内容.截止时间)?;
    校验报酬积分(内容.报酬积分)?;
    let 位置 = 校验任务位置(内容.位置)?;
    let 经纬 = 位置.as_ref().map(|位置| PgPoint {
        x: 位置.经度,
        y: 位置.纬度,
    });

    let mut 事务 = 状态.数据库.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1)::bigint)")
        .bind(format!("{}:{}", 用户.编号, 幂等键))
        .execute(&mut *事务)
        .await?;
    let 当前记录 = sqlx::query(
        r#"SELECT "发布者编号", "任务状态", "报酬积分"
           FROM "委托" WHERE "任务编号" = $1 FOR UPDATE"#,
    )
    .bind(任务编号)
    .fetch_optional(&mut *事务)
    .await?
    .ok_or_else(|| 应用错误::未找到("任务不存在".into()))?;
    if let Some(已有记录) = sqlx::query(
        r#"SELECT "任务编号", "事件类型" FROM "委托_事件"
           WHERE "操作者编号" = $1 AND "请求幂等键" = $2"#,
    )
    .bind(用户.编号)
    .bind(&幂等键)
    .fetch_optional(&mut *事务)
    .await?
    {
        if 已有记录.get::<Uuid, _>("任务编号") != 任务编号
            || 已有记录.get::<String, _>("事件类型") != "task.updated"
        {
            return Err(应用错误::冲突("此幂等键已用于其他任务操作".into()));
        }
        let 记录 = sqlx::query(任务记录查询(
            r#"SELECT {任务视图字段} FROM "委托" WHERE "任务编号" = $1"#,
        ))
        .bind(任务编号)
        .fetch_one(&mut *事务)
        .await?;
        事务.commit().await?;
        return Ok(Json(映射任务记录(&记录)));
    }

    if 当前记录.get::<Uuid, _>("发布者编号") != 用户.编号 {
        return Err(应用错误::禁止访问(
            "只有任务发布者可以修改任务".into(),
        ));
    }
    let 当前状态: String = 当前记录.get("任务状态");
    let 当前报酬: Option<i64> = 当前记录.get("报酬积分");
    if 当前状态 != "待接单" {
        return Err(应用错误::冲突("只有待接单任务可以修改".into()));
    }
    let 新报酬 = 内容.报酬积分.or(当前报酬);
    if let Some(报酬) = 新报酬 {
        积分::调整委托报酬(
            &mut 事务,
            任务编号,
            用户.编号,
            当前报酬,
            Some(报酬),
            用户.编号,
            &幂等键,
        )
        .await?;
    }

    let 记录 = sqlx::query(任务记录查询(
        r#"UPDATE "委托" SET
                  "标题" = $2, "描述" = $3, "截止时间" = $4,
                  "经纬" = $5, "国" = $6, "省" = $7, "市" = $8,
                  "县" = $9, "镇" = $10, "村" = $11, "地址" = $12,
                  "报酬积分" = $13,
                  "版本号" = "版本号" + 1, "更新时间" = now()
           WHERE "任务编号" = $1
           RETURNING {任务视图字段}"#,
    ))
    .bind(任务编号)
    .bind(标题)
    .bind(描述)
    .bind(内容.截止时间)
    .bind(经纬)
    .bind(位置.as_ref().and_then(|值| 值.国.clone()))
    .bind(位置.as_ref().and_then(|值| 值.省.clone()))
    .bind(位置.as_ref().and_then(|值| 值.市.clone()))
    .bind(位置.as_ref().and_then(|值| 值.县.clone()))
    .bind(位置.as_ref().and_then(|值| 值.镇.clone()))
    .bind(位置.as_ref().and_then(|值| 值.村.clone()))
    .bind(位置.as_ref().and_then(|值| 值.地址.clone()))
    .bind(新报酬)
    .fetch_one(&mut *事务)
    .await?;
    let 任务 = 映射任务记录(&记录);
    let 事件编号 = Uuid::new_v4();
    let 事件 = json!({
        "事件编号": 事件编号,
        "事件类型": "task.updated",
        "结构版本": 2,
        "发生时间": Utc::now(),
        "任务编号": 任务编号,
        "数据": {"任务状态": 当前状态, "版本号": 任务.版本号}
    });
    sqlx::query(
        r#"INSERT INTO "委托_事件"
                   ("事件编号", "任务编号", "操作者编号", "事件类型", "原状态", "新状态", "请求幂等键")
                   VALUES ($1, $2, $3, 'task.updated', $4, $4, $5)"#,
    )
    .bind(事件编号)
    .bind(任务编号)
    .bind(用户.编号)
    .bind(当前状态)
    .bind(幂等键)
    .execute(&mut *事务)
    .await?;
    let 主题 = 查询任务事件主题(&mut 事务, 任务编号).await?;
    sqlx::query(
        r#"INSERT INTO "事务发件箱" ("事件编号", "事件类型", "主题", "事件内容")
                   VALUES ($1, 'task.updated', $2, $3)"#,
    )
    .bind(事件编号)
    .bind(主题)
    .bind(事件)
    .execute(&mut *事务)
    .await?;
    事务.commit().await?;
    Ok(Json(任务))
}

async fn 流转任务状态(
    状态: &应用状态,
    用户: 当前用户,
    任务编号: Uuid,
    操作: &str,
    幂等键: String,
) -> Result<Json<任务视图>, 应用错误> {
    let mut 事务 = 状态.数据库.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1)::bigint)")
        .bind(format!("{}:{}", 用户.编号, 幂等键))
        .execute(&mut *事务)
        .await?;
    let 当前记录 = sqlx::query(
        r#"SELECT "发布者编号", "接单者编号", "任务状态", "截止时间", "标题"
           FROM "委托" WHERE "任务编号" = $1 FOR UPDATE"#,
    )
    .bind(任务编号)
    .fetch_optional(&mut *事务)
    .await?
    .ok_or_else(|| 应用错误::未找到("任务不存在".into()))?;
    let 预期事件类型 = match 操作 {
        "claim" => "task.claimed",
        "start" => "task.started",
        "complete" => "task.completion_submitted",
        "accept-completion" => "task.completed",
        "cancel" => "task.cancelled",
        "release" => "task.released",
        _ => return Err(应用错误::请求错误("未知任务操作".into())),
    };
    if let Some(已有记录) = sqlx::query(
        r#"SELECT "任务编号", "事件类型" FROM "委托_事件"
           WHERE "操作者编号" = $1 AND "请求幂等键" = $2"#,
    )
    .bind(用户.编号)
    .bind(&幂等键)
    .fetch_optional(&mut *事务)
    .await?
    {
        if 已有记录.get::<Uuid, _>("任务编号") != 任务编号
            || 已有记录.get::<String, _>("事件类型") != 预期事件类型
        {
            return Err(应用错误::冲突("此幂等键已用于其他任务操作".into()));
        }
        let 记录 = sqlx::query(任务记录查询(
            r#"SELECT {任务视图字段} FROM "委托" WHERE "任务编号" = $1"#,
        ))
        .bind(任务编号)
        .fetch_one(&mut *事务)
        .await?;
        事务.commit().await?;
        return Ok(Json(映射任务记录(&记录)));
    }
    if 操作 == "claim"
        && 当前记录
            .get::<Option<chrono::DateTime<Utc>>, _>("截止时间")
            .is_some_and(|截止时间| 截止时间 <= Utc::now())
    {
        return Err(应用错误::冲突(
            "该委托已超过截止时间，不能接单".into(),
        ));
    }
    let 发布者: Uuid = 当前记录.get("发布者编号");
    let 接单者: Option<Uuid> = 当前记录.get("接单者编号");
    let 原任务状态: String = 当前记录.get("任务状态");
    let (new_status, new_claimant, 事件类型) =
        计算任务状态(操作, &原任务状态, 发布者, 接单者, 用户.编号).map_err(|err| match err {
            任务状态错误::禁止操作(消息) => 应用错误::禁止访问(消息.to_owned()),
            任务状态错误::状态不允许(状态) => {
                应用错误::冲突(format!("当前状态“{状态}”不允许此操作"))
            }
        })?;
    match 操作 {
        "claim" => {
            let 报酬状态 = sqlx::query(
                r#"SELECT "结算状态" FROM "委托_报酬"
                   WHERE "委托编号" = $1 FOR UPDATE"#,
            )
            .bind(任务编号)
            .fetch_optional(&mut *事务)
            .await?;
            let Some(报酬状态) = 报酬状态 else {
                return Err(应用错误::冲突(
                    "该历史委托没有积分报酬，暂不可接单".into(),
                ));
            };
            if 报酬状态.get::<String, _>("结算状态") != "托管中" {
                return Err(应用错误::冲突("该委托报酬未处于托管状态".into()));
            }
        }
        "complete" => 积分::提交委托报酬验收(&mut 事务, 任务编号).await?,
        "accept-completion" => {
            积分::发放委托报酬(
                &mut 事务,
                任务编号,
                接单者.ok_or_else(|| 应用错误::冲突("委托尚无接单者".into()))?,
                用户.编号,
                &幂等键,
            )
            .await?
        }
        "cancel" => 积分::退款委托报酬(&mut 事务, 任务编号, Some(用户.编号), Some(&幂等键)).await?,
        _ => {}
    }
    let 记录 = sqlx::query(任务记录查询(
        r#"UPDATE "委托" SET "任务状态" = $2, "接单者编号" = $3,
                  "接单时间" = CASE WHEN $2 = '已接单' THEN now()
                                    WHEN $2 = '待接单' THEN NULL ELSE "接单时间" END,
                  "版本号" = "版本号" + 1, "更新时间" = now()
           WHERE "任务编号" = $1
           RETURNING {任务视图字段}"#,
    ))
    .bind(任务编号)
    .bind(new_status)
    .bind(new_claimant)
    .fetch_one(&mut *事务)
    .await?;
    if 操作 == "claim" {
        let 接单者编号: Uuid = 记录
            .try_get::<Option<Uuid>, _>("接单者编号")?
            .ok_or_else(|| 应用错误::冲突("接单成功后未记录接单者".into()))?;
        super::群聊::加入委托群聊(&mut 事务, 任务编号, 接单者编号).await?;
    } else if 操作 == "release" {
        if let Some(接单者编号) = 接单者 {
            sqlx::query(
                r#"UPDATE "群_成员" member
                   SET "成员状态" = '主动退出', "离开时间" = now()
                   FROM "群_群组" group_chat
                   WHERE group_chat."关联任务编号" = $1
                     AND member."群组编号" = group_chat."群组编号"
                     AND member."用户编号" = $2
                     AND member."成员状态" = '有效'"#,
            )
            .bind(任务编号)
            .bind(接单者编号)
            .execute(&mut *事务)
            .await?;
        }
    }
    if 操作 == "accept-completion" {
        let 归档结果 = sqlx::query(
            r#"UPDATE "群_群组"
               SET "群组状态" = '已归档', "归档时间" = now(), "更新时间" = now()
               WHERE "关联任务编号" = $1 AND "群组状态" = '正常'"#,
        )
        .bind(任务编号)
        .execute(&mut *事务)
        .await?;
        if 归档结果.rows_affected() != 1 {
            return Err(应用错误::冲突(
                "委托群不存在或已归档，无法完成验收".into(),
            ));
        }
    }
    let 事件编号 = Uuid::new_v4();
    let 主题 = 查询任务事件主题(&mut 事务, 任务编号).await?;
    let 事件 = json!({
        "事件编号": 事件编号,
        "事件类型": 事件类型,
        "结构版本": 2,
        "发生时间": Utc::now(),
        "任务编号": 任务编号,
        "数据": {
            "任务状态": new_status,
            "发布者编号": 发布者,
            "标题": 当前记录.get::<String, _>("标题"),
            "消息": if 操作 == "claim" {
                format!("你的委托《{}》已被接单", 当前记录.get::<String, _>("标题"))
            } else {
                String::new()
            }
        }
    });
    sqlx::query(
        r#"INSERT INTO "委托_事件"
                   ("事件编号", "任务编号", "操作者编号", "事件类型", "原状态", "新状态", "请求幂等键")
                   VALUES ($1, $2, $3, $4, $5, $6, $7)"#,
    )
    .bind(事件编号)
    .bind(任务编号)
    .bind(用户.编号)
    .bind(事件类型)
    .bind(原任务状态)
    .bind(new_status)
    .bind(幂等键)
    .execute(&mut *事务)
    .await?;
    sqlx::query(
        r#"INSERT INTO "事务发件箱" ("事件编号", "事件类型", "主题", "事件内容")
                   VALUES ($1, $2, $3, $4)"#,
    )
    .bind(事件编号)
    .bind(事件类型)
    .bind(主题)
    .bind(事件)
    .execute(&mut *事务)
    .await?;
    事务.commit().await?;
    crate::工作者::发布单个发件箱事件(&状态.数据库, &状态.消息代理, 事件编号).await?;
    Ok(Json(映射任务记录(&记录)))
}

async fn 查询任务事件主题(
    事务: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    任务编号: Uuid,
) -> Result<String, 应用错误> {
    let 记录 = sqlx::query(
        r#"SELECT g."群组编号", t."发布者编号"
           FROM "委托" t
           LEFT JOIN "群_群组" g ON g."关联任务编号" = t."任务编号"
           WHERE t."任务编号" = $1"#,
    )
    .bind(任务编号)
    .fetch_optional(&mut **事务)
    .await?
    .ok_or_else(|| 应用错误::未找到("任务不存在，无法生成实时主题".into()))?;
    let 群组编号: Option<Uuid> = 记录.get("群组编号");
    let 发布者编号: Uuid = 记录.get("发布者编号");
    Ok(构造任务事件主题(群组编号, 发布者编号))
}

pub(super) async fn 接取任务(
    State(s): State<应用状态>,
    Path(编号): Path<Uuid>,
    请求: axum::http::Request<axum::body::Body>,
) -> Result<Json<任务视图>, 应用错误> {
    let 用户 = 请求
        .extensions()
        .get::<当前用户>()
        .cloned()
        .ok_or_else(|| 应用错误::未授权("请先登录".into()))?;
    let 键 = 提取幂等键(请求.headers())?;
    流转任务状态(&s, 用户, 编号, "claim", 键).await
}

pub(super) async fn 开始任务(
    State(s): State<应用状态>,
    Path(编号): Path<Uuid>,
    请求: axum::http::Request<axum::body::Body>,
) -> Result<Json<任务视图>, 应用错误> {
    let 用户 = 请求
        .extensions()
        .get::<当前用户>()
        .cloned()
        .ok_or_else(|| 应用错误::未授权("请先登录".into()))?;
    let 键 = 提取幂等键(请求.headers())?;
    流转任务状态(&s, 用户, 编号, "start", 键).await
}

pub(super) async fn 完成任务(
    State(s): State<应用状态>,
    Path(编号): Path<Uuid>,
    请求: axum::http::Request<axum::body::Body>,
) -> Result<Json<任务视图>, 应用错误> {
    let 用户 = 请求
        .extensions()
        .get::<当前用户>()
        .cloned()
        .ok_or_else(|| 应用错误::未授权("请先登录".into()))?;
    let 键 = 提取幂等键(请求.headers())?;
    流转任务状态(&s, 用户, 编号, "complete", 键).await
}

pub(super) async fn 验收完成任务(
    State(s): State<应用状态>,
    Path(编号): Path<Uuid>,
    请求: axum::http::Request<axum::body::Body>,
) -> Result<Json<任务视图>, 应用错误> {
    let 用户 = 请求
        .extensions()
        .get::<当前用户>()
        .cloned()
        .ok_or_else(|| 应用错误::未授权("请先登录".into()))?;
    let 键 = 提取幂等键(请求.headers())?;
    流转任务状态(&s, 用户, 编号, "accept-completion", 键).await
}

pub(super) async fn 取消任务(
    State(s): State<应用状态>,
    Path(编号): Path<Uuid>,
    请求: axum::http::Request<axum::body::Body>,
) -> Result<Json<任务视图>, 应用错误> {
    let 用户 = 请求
        .extensions()
        .get::<当前用户>()
        .cloned()
        .ok_or_else(|| 应用错误::未授权("请先登录".into()))?;
    let 键 = 提取幂等键(请求.headers())?;
    流转任务状态(&s, 用户, 编号, "cancel", 键).await
}

pub(super) async fn 释放任务(
    State(s): State<应用状态>,
    Path(编号): Path<Uuid>,
    请求: axum::http::Request<axum::body::Body>,
) -> Result<Json<任务视图>, 应用错误> {
    let 用户 = 请求
        .extensions()
        .get::<当前用户>()
        .cloned()
        .ok_or_else(|| 应用错误::未授权("请先登录".into()))?;
    let 键 = 提取幂等键(请求.headers())?;
    流转任务状态(&s, 用户, 编号, "release", 键).await
}

pub(super) async fn 提交任务投标(
    State(状态): State<应用状态>,
    Path(任务编号): Path<Uuid>,
    请求: axum::http::Request<axum::body::Body>,
) -> Result<(StatusCode, Json<任务投标视图>), 应用错误> {
    let 用户 = 请求
        .extensions()
        .get::<当前用户>()
        .cloned()
        .ok_or_else(|| 应用错误::未授权("请先登录".into()))?;
    let 内容: 任务投标请求 = serde_json::from_slice(
        &axum::body::to_bytes(请求.into_body(), 1_000_000)
            .await
            .map_err(|错误| 应用错误::请求错误(错误.to_string()))?,
    )
    .map_err(|错误| 应用错误::请求错误(错误.to_string()))?;
    if 内容.投标说明.chars().count() > 4000 {
        return Err(应用错误::请求错误(
            "投标说明最多 4000 个字符".into(),
        ));
    }
    if 内容.报价积分 < 0 {
        return Err(应用错误::请求错误("报价积分不能小于 0".into()));
    }
    let mut 事务 = 状态.数据库.begin().await?;
    let 任务 = sqlx::query(
        r#"SELECT "发布者编号", "任务状态", "投标截止时间", "截止时间"
           FROM "委托" WHERE "任务编号" = $1 FOR UPDATE"#,
    )
    .bind(任务编号)
    .fetch_optional(&mut *事务)
    .await?
    .ok_or_else(|| 应用错误::未找到("委托不存在".into()))?;
    let 发布者: Uuid = 任务.get("发布者编号");
    if 发布者 == 用户.编号 {
        return Err(应用错误::禁止访问(
            "发布者不能投标自己的委托".into(),
        ));
    }
    if 任务.get::<String, _>("任务状态") != "投标中" {
        return Err(应用错误::冲突("委托当前不在投标阶段".into()));
    }
    let 投标截止时间: Option<chrono::DateTime<Utc>> = 任务.get("投标截止时间");
    if 投标截止时间.is_none_or(|时间| 时间 <= Utc::now()) {
        return Err(应用错误::冲突("委托投标已截止".into()));
    }
    if let Some(预计完成时间) = 内容.预计完成时间 {
        if let Some(委托截止时间) = 任务.get::<Option<chrono::DateTime<Utc>>, _>("截止时间")
        {
            if 预计完成时间 > 委托截止时间 {
                return Err(应用错误::请求错误(
                    "预计完成时间不能晚于委托截止时间".into(),
                ));
            }
        }
    }
    let 投标编号 = Uuid::new_v4();
    let 记录 = sqlx::query(
        r#"INSERT INTO "委托_投标"
           ("投标编号", "任务编号", "投标用户编号", "投标状态", "报价积分", "投标说明", "预计完成时间")
           VALUES ($1, $2, $3, '投标中', $4, $5, $6)
           ON CONFLICT ("任务编号", "投标用户编号") DO UPDATE SET
               "投标状态" = CASE WHEN "委托_投标"."投标状态" = '已撤回' THEN '投标中' ELSE "委托_投标"."投标状态" END,
               "报价积分" = EXCLUDED."报价积分",
               "投标说明" = EXCLUDED."投标说明",
               "预计完成时间" = EXCLUDED."预计完成时间",
               "更新时间" = now(),
               "版本号" = "委托_投标"."版本号" + 1
           WHERE "委托_投标"."投标状态" IN ('投标中', '已撤回')
           RETURNING "投标编号", "任务编号", "投标用户编号", "投标状态",
                     "报价积分", "投标说明", "预计完成时间", "创建时间", "更新时间""#,
    )
    .bind(投标编号).bind(任务编号).bind(用户.编号)
    .bind(内容.报价积分).bind(内容.投标说明.trim()).bind(内容.预计完成时间)
    .fetch_optional(&mut *事务).await?
    .ok_or_else(|| 应用错误::冲突("投标已中标或已落选，不能再次投标".into()))?;
    let 投标编号: Uuid = 记录.get("投标编号");
    sqlx::query(
        r#"INSERT INTO "委托_投标事件"
           ("事件编号", "任务编号", "投标编号", "操作者编号", "事件类型", "事件内容")
           VALUES ($1, $2, $3, $4, 'task.bid.submitted', '{}'::jsonb)"#,
    )
    .bind(Uuid::new_v4())
    .bind(任务编号)
    .bind(投标编号)
    .bind(用户.编号)
    .execute(&mut *事务)
    .await?;
    事务.commit().await?;
    Ok((StatusCode::CREATED, Json(映射投标记录(&记录))))
}

pub(super) async fn 查询任务投标(
    State(状态): State<应用状态>,
    Path(任务编号): Path<Uuid>,
    请求: axum::http::Request<axum::body::Body>,
) -> Result<Json<Vec<任务投标视图>>, 应用错误> {
    let 用户 = 请求
        .extensions()
        .get::<当前用户>()
        .cloned()
        .ok_or_else(|| 应用错误::未授权("请先登录".into()))?;
    let 发布者: Option<Uuid> =
        sqlx::query_scalar(r#"SELECT "发布者编号" FROM "委托" WHERE "任务编号" = $1"#)
            .bind(任务编号)
            .fetch_optional(&状态.数据库)
            .await?
            .ok_or_else(|| 应用错误::未找到("委托不存在".into()))?;
    let 记录集 = if 发布者 == Some(用户.编号) {
        sqlx::query(
            r#"SELECT "投标编号", "任务编号", "投标用户编号", "投标状态", "报价积分",
                      "投标说明", "预计完成时间", "创建时间", "更新时间"
               FROM "委托_投标" WHERE "任务编号" = $1
               ORDER BY "创建时间" DESC"#,
        )
        .bind(任务编号)
        .fetch_all(&状态.数据库)
        .await?
    } else {
        sqlx::query(
            r#"SELECT "投标编号", "任务编号", "投标用户编号", "投标状态", "报价积分",
                      "投标说明", "预计完成时间", "创建时间", "更新时间"
               FROM "委托_投标" WHERE "任务编号" = $1 AND "投标用户编号" = $2
               ORDER BY "创建时间" DESC"#,
        )
        .bind(任务编号)
        .bind(用户.编号)
        .fetch_all(&状态.数据库)
        .await?
    };
    Ok(Json(记录集.iter().map(映射投标记录).collect()))
}

pub(super) async fn 撤回任务投标(
    State(状态): State<应用状态>,
    Path((任务编号, 投标编号)): Path<(Uuid, Uuid)>,
    请求: axum::http::Request<axum::body::Body>,
) -> Result<Json<任务投标视图>, 应用错误> {
    let 用户 = 请求
        .extensions()
        .get::<当前用户>()
        .cloned()
        .ok_or_else(|| 应用错误::未授权("请先登录".into()))?;
    let mut 事务 = 状态.数据库.begin().await?;
    let 记录 = sqlx::query(
        r#"UPDATE "委托_投标" 投标 SET
               "投标状态" = '已撤回', "撤回时间" = now(), "更新时间" = now(),
               "版本号" = 投标."版本号" + 1
           FROM "委托" 任务
           WHERE 投标."投标编号" = $1 AND 投标."任务编号" = $2
             AND 投标."投标用户编号" = $3 AND 投标."投标状态" = '投标中'
             AND 任务."任务编号" = 投标."任务编号" AND 任务."任务状态" = '投标中'
             AND 任务."投标截止时间" > now()
           RETURNING 投标."投标编号", 投标."任务编号", 投标."投标用户编号",
                     投标."投标状态", 投标."报价积分", 投标."投标说明",
                     投标."预计完成时间", 投标."创建时间", 投标."更新时间""#,
    )
    .bind(投标编号)
    .bind(任务编号)
    .bind(用户.编号)
    .fetch_optional(&mut *事务)
    .await?
    .ok_or_else(|| 应用错误::冲突("投标不存在、已结束或无权撤回".into()))?;
    sqlx::query(
        r#"INSERT INTO "委托_投标事件"
           ("事件编号", "任务编号", "投标编号", "操作者编号", "事件类型")
           VALUES ($1, $2, $3, $4, 'task.bid.withdrawn')"#,
    )
    .bind(Uuid::new_v4())
    .bind(任务编号)
    .bind(投标编号)
    .bind(用户.编号)
    .execute(&mut *事务)
    .await?;
    事务.commit().await?;
    Ok(Json(映射投标记录(&记录)))
}

pub(super) async fn 选择任务投标(
    State(状态): State<应用状态>,
    Path((任务编号, 投标编号)): Path<(Uuid, Uuid)>,
    请求: axum::http::Request<axum::body::Body>,
) -> Result<Json<任务视图>, 应用错误> {
    let 用户 = 请求
        .extensions()
        .get::<当前用户>()
        .cloned()
        .ok_or_else(|| 应用错误::未授权("请先登录".into()))?;
    let 幂等键 = 提取幂等键(请求.headers())?;
    let mut 事务 = 状态.数据库.begin().await?;
    let 任务 = sqlx::query(
        r#"SELECT "发布者编号", "任务状态", "投标截止时间"
           FROM "委托" WHERE "任务编号" = $1 FOR UPDATE"#,
    )
    .bind(任务编号)
    .fetch_optional(&mut *事务)
    .await?
    .ok_or_else(|| 应用错误::未找到("委托不存在".into()))?;
    if 任务.get::<Uuid, _>("发布者编号") != 用户.编号 {
        return Err(应用错误::禁止访问(
            "只有委托发布者可以选择承接用户".into(),
        ));
    }
    if 任务.get::<String, _>("任务状态") != "投标中" {
        return Err(应用错误::冲突("委托投标已结束".into()));
    }
    let 投标用户: Option<Uuid> = sqlx::query_scalar(
        r#"SELECT "投标用户编号" FROM "委托_投标"
           WHERE "投标编号" = $1 AND "任务编号" = $2 AND "投标状态" = '投标中'
           FOR UPDATE"#,
    )
    .bind(投标编号)
    .bind(任务编号)
    .fetch_optional(&mut *事务)
    .await?;
    let 投标用户 = 投标用户.ok_or_else(|| 应用错误::冲突("投标不存在或已失效".into()))?;
    sqlx::query(
        r#"UPDATE "委托_投标" SET "投标状态" = '已中标', "选定时间" = now(),
                   "更新时间" = now(), "版本号" = "版本号" + 1
           WHERE "投标编号" = $1"#,
    )
    .bind(投标编号)
    .execute(&mut *事务)
    .await?;
    sqlx::query(
        r#"UPDATE "委托_投标" SET "投标状态" = '已落选', "更新时间" = now(),
                   "版本号" = "版本号" + 1
           WHERE "任务编号" = $1 AND "投标编号" <> $2 AND "投标状态" = '投标中'"#,
    )
    .bind(任务编号)
    .bind(投标编号)
    .execute(&mut *事务)
    .await?;
    let 记录 = sqlx::query(任务记录查询(
        r#"UPDATE "委托" SET "接单者编号" = $2, "任务状态" = '已接单',
                   "接单时间" = now(), "中标投标编号" = $3,
                   "版本号" = "版本号" + 1, "更新时间" = now()
           WHERE "任务编号" = $1 AND "任务状态" = '投标中'
           RETURNING {任务视图字段}"#,
    ))
    .bind(任务编号)
    .bind(投标用户)
    .bind(投标编号)
    .fetch_optional(&mut *事务)
    .await?
    .ok_or_else(|| 应用错误::冲突("委托状态已变化，请刷新后重试".into()))?;
    super::群聊::加入委托群聊(&mut 事务, 任务编号, 投标用户).await?;
    let 发件箱事件编号 = Uuid::new_v4();
    sqlx::query(
        r#"INSERT INTO "委托_投标事件"
           ("事件编号", "任务编号", "投标编号", "操作者编号", "事件类型", "事件内容")
           VALUES ($1, $2, $3, $4, 'task.bid.selected', jsonb_build_object('请求幂等键', $5::text))"#,
    ).bind(Uuid::new_v4()).bind(任务编号).bind(投标编号).bind(用户.编号).bind(&幂等键)
    .execute(&mut *事务).await?;
    sqlx::query(
        r#"INSERT INTO "委托_事件"
           ("事件编号", "任务编号", "操作者编号", "事件类型", "原状态", "新状态", "请求幂等键")
           VALUES ($1, $2, $3, 'task.bid.selected', '投标中', '已接单', $4)"#,
    )
    .bind(Uuid::new_v4())
    .bind(任务编号)
    .bind(用户.编号)
    .bind(幂等键)
    .execute(&mut *事务)
    .await?;
    let 标题: String = sqlx::query_scalar(r#"SELECT "标题" FROM "委托" WHERE "任务编号" = $1"#)
        .bind(任务编号)
        .fetch_one(&mut *事务)
        .await?;
    let 主题 = 查询任务事件主题(&mut 事务, 任务编号).await?;
    let 事件 = json!({
        "事件编号": 发件箱事件编号,
        "事件类型": "task.bid.selected",
        "结构版本": 2,
        "发生时间": Utc::now(),
        "任务编号": 任务编号,
        "数据": {
            "任务状态": "已接单",
            "接单者编号": 投标用户,
            "发布者编号": 用户.编号,
            "标题": 标题,
            "消息": format!("你的委托《{标题}》已被接受承接")
        }
    });
    sqlx::query(
        r#"INSERT INTO "事务发件箱" ("事件编号", "事件类型", "主题", "事件内容")
           VALUES ($1, 'task.bid.selected', $2, $3)"#,
    )
    .bind(发件箱事件编号)
    .bind(主题)
    .bind(事件)
    .execute(&mut *事务)
    .await?;
    事务.commit().await?;
    crate::工作者::发布单个发件箱事件(&状态.数据库, &状态.消息代理, 发件箱事件编号).await?;
    Ok(Json(映射任务记录(&记录)))
}

fn 映射投标记录(记录: &sqlx::postgres::PgRow) -> 任务投标视图 {
    任务投标视图 {
        投标编号: 记录.get("投标编号"),
        任务编号: 记录.get("任务编号"),
        投标用户编号: 记录.get("投标用户编号"),
        投标状态: 记录.get("投标状态"),
        报价积分: 记录.get("报价积分"),
        投标说明: 记录.get("投标说明"),
        预计完成时间: 记录.get("预计完成时间"),
        创建时间: 记录.get("创建时间"),
        更新时间: 记录.get("更新时间"),
    }
}

#[cfg(test)]
mod 位置校验测试 {
    use super::*;

    #[test]
    fn 任务创建请求可接收地图位置并序列化为中文字段() {
        let 请求: 任务内容请求 = serde_json::from_str(
            r#"{
                "title":"测试任务",
                "description":"",
                "location":{
                    "longitude":116.397428,
                    "latitude":39.90923,
                    "country":"中国",
                    "province":"北京市",
                    "city":"北京市",
                    "county":"东城区",
                    "town":"东华门街道",
                    "village":"示例社区",
                    "address":"示例门牌"
                }
            }"#,
        )
        .expect("应解析英文 API 位置字段");
        assert_eq!(校验新委托报酬(请求.报酬积分).unwrap(), 0);
        let 位置 = 请求.位置.expect("应包含位置");
        let 数据 = serde_json::to_value(位置).expect("位置应可序列化");
        assert_eq!(数据["经度"], 116.397428);
        assert_eq!(数据["纬度"], 39.90923);
        assert_eq!(数据["县"], "东城区");
        assert_eq!(数据["地址"], "示例门牌");
    }

    #[test]
    fn 任务位置拒绝超范围坐标并清理地址字段() {
        let 错误 = 校验任务位置(Some(任务位置 {
            经度: 181.0,
            纬度: 39.9,
            国: None,
            省: None,
            市: None,
            县: None,
            镇: None,
            村: None,
            地址: None,
        }))
        .expect_err("无效经度必须被拒绝");
        assert!(matches!(错误, 应用错误::请求错误(_)));

        let 位置 = 校验任务位置(Some(任务位置 {
            经度: 116.4,
            纬度: 39.9,
            国: Some(" 中国 ".into()),
            省: None,
            市: None,
            县: None,
            镇: None,
            村: None,
            地址: Some("   ".into()),
        }))
        .expect("有效位置应通过校验")
        .expect("位置应保留");
        assert_eq!(位置.国.as_deref(), Some("中国"));
        assert_eq!(位置.地址, None);
    }

    #[test]
    fn 新委托报酬可省略或为零且不超过上限() {
        assert_eq!(校验新委托报酬(Some(1)).unwrap(), 1);
        assert_eq!(校验新委托报酬(Some(0)).unwrap(), 0);
        assert_eq!(校验新委托报酬(None).unwrap(), 0);
        assert_eq!(
            校验新委托报酬(Some(积分::单笔积分上限)).unwrap(),
            积分::单笔积分上限
        );
        assert!(matches!(
            校验新委托报酬(Some(-1)),
            Err(应用错误::请求错误(_))
        ));
        assert!(matches!(
            校验新委托报酬(Some(积分::单笔积分上限 + 1)),
            Err(应用错误::请求错误(_))
        ));
    }
}
