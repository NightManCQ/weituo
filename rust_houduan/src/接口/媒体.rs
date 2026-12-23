use axum::{
    Json,
    body::Body,
    extract::{Extension, FromRequest, Multipart, Path, Query, Request, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::Response,
};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, Row};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use uuid::Uuid;

use crate::共享::*;

/// 单个媒体文件大小上限，按类型区分。
/// 语音最长按 60 秒算，5 MB 足够覆盖常见录音与 WAV；图片 10 MB、视频 50 MB 覆盖直传。
pub(super) const 音频大小上限: usize = 5 * 1024 * 1024;
pub(super) const 图片大小上限: usize = 10 * 1024 * 1024;
pub(super) const 视频大小上限: usize = 50 * 1024 * 1024;

/// 读上传请求体时的兜底上限：按最大的一类收，收到后再按实际类型校验，避免先读爆内存。
/// 路由层的 DefaultBodyLimit 也用这个值。
pub(super) const 上传请求体上限: usize = 视频大小上限;

/// 单次范围读取最多返回的字节数。播放器会接着要下一段，内存占用因此有上限。
const 单次范围上限: u64 = 8 * 1024 * 1024;

// ============================================================
// 请求与响应结构
// ============================================================

#[derive(Serialize)]
pub(super) struct 媒体视图 {
    pub(super) 媒体编号: Uuid,
    pub(super) 内容类型: String,
    pub(super) 字节大小: i64,
    pub(super) 语音时长秒: Option<f64>,
    pub(super) 视频时长秒: Option<f64>,
}

/// 媒体上记录的两类时长：音频记在语音列，视频记在视频列，图片两者都为空。
pub(super) struct 媒体时长 {
    pub(super) 语音时长秒: Option<f64>,
    pub(super) 视频时长秒: Option<f64>,
}

#[derive(Deserialize)]
pub(super) struct 上传参数 {
    /// 裸字节上传时用查询参数带时长；multipart 上传用表单字段
    #[serde(rename = "时长秒", alias = "duration", default)]
    pub(super) 时长秒: Option<f64>,
}

#[derive(Deserialize)]
pub(super) struct 读取媒体参数 {
    /// 播放器拉音频时带不了请求头，所以允许把访问令牌放在查询参数里
    #[serde(rename = "令牌", alias = "token", default)]
    pub(super) 令牌: Option<String>,
}

fn 当前用户编号(用户: Option<Extension<当前用户>>) -> Result<Uuid, 应用错误> {
    用户
        .map(|Extension(用户)| 用户.编号)
        .ok_or_else(|| 应用错误::未授权("请先登录".into()))
}

// ============================================================
// 上传
// ============================================================

/// 上传媒体文件。前端 uni.uploadFile 发 multipart，微信中转客户端直接发裸字节，
/// 两种都接，省得两边各自造轮子。文件原样落盘，不转码。
pub(super) async fn 上传媒体(
    State(状态): State<应用状态>,
    用户: Option<Extension<当前用户>>,
    Query(参数): Query<上传参数>,
    请求: Request,
) -> Result<Json<媒体视图>, 应用错误> {
    let 上传者编号 = 当前用户编号(用户)?;
    let 内容类型头 = 请求
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|值| 值.to_str().ok())
        .unwrap_or_default()
        .to_owned();

    let (字节, 内容类型, 时长秒) = if 内容类型头.starts_with("multipart/form-data") {
        读取多部分上传(请求, 参数.时长秒).await?
    } else {
        let 字节 = axum::body::to_bytes(请求.into_body(), 上传请求体上限)
            .await
            .map_err(|_| 应用错误::请求错误("上传内容超过 50 MB 上限".into()))?
            .to_vec();
        (字节, 内容类型头, 参数.时长秒)
    };

    if 字节.is_empty() {
        return Err(应用错误::请求错误("上传内容为空".into()));
    }
    let 内容类型 = 规范化内容类型(&内容类型);
    // 只收音频、图片、视频三类，其它一律拒绝；大小上限按类型区分
    let 大小上限 = if 内容类型.starts_with("audio/") {
        音频大小上限
    } else if 内容类型.starts_with("image/") {
        图片大小上限
    } else if 内容类型.starts_with("video/") {
        视频大小上限
    } else {
        return Err(应用错误::请求错误(
            "只支持音频、图片和视频文件".into(),
        ));
    };
    if 字节.len() > 大小上限 {
        return Err(应用错误::请求错误(format!(
            "上传内容超过 {} MB 上限",
            大小上限 / 1024 / 1024
        )));
    }
    // 时长由上传方提供，落在合理区间外的一律丢弃，避免脏数据进库
    let 时长秒 = 时长秒.filter(|秒| 秒.is_finite() && *秒 > 0.0 && *秒 <= 600.0);
    // 音频的时长记语音列，视频的记视频列，图片不记时长
    let (语音时长秒, 视频时长秒) = if 内容类型.starts_with("audio/") {
        (时长秒, None)
    } else if 内容类型.starts_with("video/") {
        (None, 时长秒)
    } else {
        (None, None)
    };

    // 按年月分目录，避免单目录里堆满文件
    let 媒体编号 = Uuid::new_v4();
    let 目录 = 状态.媒体目录.join(Utc::now().format("%Y%m").to_string());
    tokio::fs::create_dir_all(&目录)
        .await
        .map_err(|错误| 应用错误::内部错误(anyhow::anyhow!("创建媒体目录失败: {错误}")))?;
    let 路径 = 目录.join(format!("{媒体编号}.{}", 扩展名(&内容类型)));
    tokio::fs::write(&路径, &字节)
        .await
        .map_err(|错误| 应用错误::内部错误(anyhow::anyhow!("写入媒体文件失败: {错误}")))?;
    let 磁盘路径 = 路径.to_string_lossy().into_owned();

    sqlx::query(
        r#"INSERT INTO "媒体_文件"
           ("媒体编号", "上传者编号", "磁盘路径", "内容类型", "字节大小", "语音时长秒", "视频时长秒")
           VALUES ($1, $2, $3, $4, $5, $6, $7)"#,
    )
    .bind(媒体编号)
    .bind(上传者编号)
    .bind(&磁盘路径)
    .bind(&内容类型)
    .bind(字节.len() as i64)
    .bind(语音时长秒)
    .bind(视频时长秒)
    .execute(&状态.数据库)
    .await?;

    Ok(Json(媒体视图 {
        媒体编号,
        内容类型,
        字节大小: 字节.len() as i64,
        语音时长秒,
        视频时长秒,
    }))
}

/// 读 multipart 上传：只取第一个文件字段，时长可以放在名为「时长秒」的文本字段里。
async fn 读取多部分上传(
    请求: Request,
    默认时长秒: Option<f64>,
) -> Result<(Vec<u8>, String, Option<f64>), 应用错误> {
    let mut 多部分 = Multipart::from_request(请求, &())
        .await
        .map_err(|错误| 应用错误::请求错误(format!("解析上传内容失败：{错误}")))?;

    let mut 文件字节: Option<Vec<u8>> = None;
    let mut 内容类型 = String::new();
    let mut 文件名 = String::new();
    let mut 时长秒 = 默认时长秒;

    while let Some(字段) = 多部分
        .next_field()
        .await
        .map_err(|错误| 应用错误::请求错误(format!("读取上传字段失败：{错误}")))?
    {
        let 字段名 = 字段.name().unwrap_or_default().to_owned();
        if 字段名 == "时长秒" || 字段名 == "duration" {
            let 文本 = 字段
                .text()
                .await
                .map_err(|错误| 应用错误::请求错误(format!("读取时长字段失败：{错误}")))?;
            时长秒 = 文本.trim().parse::<f64>().ok();
            continue;
        }
        // 只取第一个文件字段，多余的忽略
        if 文件字节.is_some() {
            continue;
        }
        if let Some(类型) = 字段.content_type() {
            内容类型 = 类型.to_owned();
        }
        if let Some(名字) = 字段.file_name() {
            文件名 = 名字.to_owned();
        }
        let 字节 = 字段
            .bytes()
            .await
            .map_err(|错误| 应用错误::请求错误(format!("读取上传文件失败：{错误}")))?;
        if 字节.len() > 上传请求体上限 {
            return Err(应用错误::请求错误("上传内容超过 50 MB 上限".into()));
        }
        文件字节 = Some(字节.to_vec());
    }

    let 文件字节 = 文件字节.ok_or_else(|| 应用错误::请求错误("缺少文件字段".into()))?;
    // App 端的 multipart 常常不给每个 part 带内容类型（默认 octet-stream），
    // 这时退回按文件名扩展名判断，否则会被当成“不是音频/图片/视频”拒掉
    let 内容类型 = 规范化内容类型(&内容类型);
    let 内容类型 = if 内容类型.is_empty()
        || 内容类型 == "application/octet-stream"
        || 内容类型 == "binary/octet-stream"
    {
        由扩展名推断内容类型(&文件名)
    } else {
        内容类型
    };
    Ok((文件字节, 内容类型, 时长秒))
}

/// 按文件名扩展名推断内容类型，认不出时返回空串（交给上层拒绝）。
fn 由扩展名推断内容类型(文件名: &str) -> String {
    let 扩展名 = 文件名
        .rsplit_once('.')
        .map(|(_, 后缀)| 后缀.to_ascii_lowercase())
        .unwrap_or_default();
    match 扩展名.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "heic" | "heif" => "image/heic",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "mkv" => "video/x-matroska",
        "3gp" => "video/3gpp",
        "avi" => "video/x-msvideo",
        "webm" => "video/webm",
        "wav" => "audio/wav",
        "mp3" => "audio/mpeg",
        "aac" => "audio/aac",
        "m4a" => "audio/mp4",
        "ogg" => "audio/ogg",
        "amr" => "audio/amr",
        "flac" => "audio/flac",
        _ => "",
    }
    .to_owned()
}

/// 去掉内容类型里的参数（如 `; charset=utf-8`）并统一小写，便于比对与落库。
fn 规范化内容类型(原始: &str) -> String {
    原始
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
}

/// 内容类型 → 磁盘文件扩展名。认不出的统一落 .bin，播放端靠内容类型识别。
fn 扩展名(内容类型: &str) -> &'static str {
    match 内容类型 {
        "audio/wav" | "audio/x-wav" | "audio/wave" => "wav",
        "audio/mpeg" | "audio/mp3" => "mp3",
        "audio/aac" => "aac",
        "audio/mp4" | "audio/m4a" | "audio/x-m4a" => "m4a",
        "audio/ogg" => "ogg",
        "audio/webm" => "webm",
        "audio/amr" => "amr",
        "audio/flac" => "flac",
        "image/jpeg" | "image/jpg" => "jpg",
        "image/png" => "png",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/bmp" => "bmp",
        "image/heic" | "image/heif" => "heic",
        "video/mp4" => "mp4",
        "video/quicktime" => "mov",
        "video/webm" => "webm",
        "video/x-matroska" => "mkv",
        "video/3gpp" => "3gp",
        "video/x-msvideo" => "avi",
        _ => "bin",
    }
}

// ============================================================
// 读取
// ============================================================

/// 按地址返回媒体文件本体。路径刻意不带 /api/v1 前缀：
/// 统一响应中间件会把 /api/v1 下的所有返回包成 JSON，音频二进制会被包坏。
pub(super) async fn 读取媒体(
    State(状态): State<应用状态>,
    Path(媒体编号): Path<Uuid>,
    Query(参数): Query<读取媒体参数>,
    用户: Option<Extension<当前用户>>,
    请求头: HeaderMap,
) -> Result<Response, 应用错误> {
    // 有请求头就走中间件验过的身份；没有请求头（播放器直连）就用查询参数里的令牌
    let 当前编号 = match 用户 {
        Some(Extension(用户)) => 用户.编号,
        None => {
            let 令牌 = 参数
                .令牌
                .as_deref()
                .map(str::trim)
                .filter(|值| !值.is_empty())
                .ok_or_else(|| 应用错误::未授权("请先登录".into()))?;
            crate::接口::认证::校验令牌取用户编号(&状态, 令牌).await?
        }
    };

    let 记录 = sqlx::query(
        r#"SELECT "上传者编号", "归属类型", "归属编号", "磁盘路径", "内容类型"
           FROM "媒体_文件" WHERE "媒体编号" = $1"#,
    )
    .bind(媒体编号)
    .fetch_optional(&状态.数据库)
    .await?
    .ok_or_else(|| 应用错误::未找到("媒体文件不存在".into()))?;

    let 上传者编号: Uuid = 记录.get("上传者编号");
    let 归属类型: String = 记录.get("归属类型");
    let 归属编号: Option<Uuid> = 记录.get("归属编号");
    if !允许读取(&状态.数据库, 当前编号, 上传者编号, &归属类型, 归属编号).await?
    {
        return Err(应用错误::禁止访问("无权访问该媒体文件".into()));
    }

    let 磁盘路径: String = 记录.get("磁盘路径");
    let 内容类型: String = 记录.get("内容类型");
    let mut 文件 = tokio::fs::File::open(&磁盘路径)
        .await
        .map_err(|_| 应用错误::未找到("媒体文件已丢失".into()))?;
    let 总长度 = 文件
        .metadata()
        .await
        .map_err(|_| 应用错误::未找到("媒体文件已丢失".into()))?
        .len();
    if 总长度 == 0 {
        return Err(应用错误::未找到("媒体文件已丢失".into()));
    }

    // 视频播放器会带 Range 分段拉取，不支持就没法拖进度（iOS 上甚至直接播不了）。
    // 带 Range：只给这一段，单次最多 8 MB，播放器会接着要下一段，内存占用因此有上限；
    // 不带 Range：整文件返回，客户端自己决定怎么读。
    let 请求范围 = 解析范围(
        请求头.get(header::RANGE).and_then(|值| 值.to_str().ok()),
        总长度,
    );
    let (状态码, 起, 止) = match 请求范围 {
        Some((起, 止)) => {
            let 止 = 起 + (止 - 起 + 1).min(单次范围上限) - 1;
            (StatusCode::PARTIAL_CONTENT, 起, 止)
        }
        None => (StatusCode::OK, 0, 总长度 - 1),
    };
    let 长度 = 止 - 起 + 1;
    文件
        .seek(std::io::SeekFrom::Start(起))
        .await
        .map_err(|错误| 应用错误::内部错误(anyhow::anyhow!("定位媒体文件失败: {错误}")))?;
    let mut 字节 = vec![0u8; 长度 as usize];
    文件
        .read_exact(&mut 字节)
        .await
        .map_err(|错误| 应用错误::内部错误(anyhow::anyhow!("读取媒体文件失败: {错误}")))?;

    let mut 响应 = Response::new(Body::from(字节));
    *响应.status_mut() = 状态码;
    let 响应头 = 响应.headers_mut();
    响应头.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(&内容类型)
            .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream")),
    );
    响应头.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    响应头.insert(
        header::CONTENT_LENGTH,
        HeaderValue::from_str(&长度.to_string()).unwrap_or_else(|_| HeaderValue::from_static("0")),
    );
    if 状态码 == StatusCode::PARTIAL_CONTENT {
        响应头.insert(
            header::CONTENT_RANGE,
            HeaderValue::from_str(&format!("bytes {起}-{止}/{总长度}"))
                .unwrap_or_else(|_| HeaderValue::from_static("bytes */*")),
        );
    }
    Ok(响应)
}

/// 解析 `Range: bytes=起-止`，返回闭区间 [起, 止]。
/// 只认单段范围；多段、格式不认识、起点越界的一律当作没带 Range，由调用方返回整文件。
fn 解析范围(原始: Option<&str>, 总长度: u64) -> Option<(u64, u64)> {
    let 文本 = 原始?.trim();
    let 范围部分 = 文本.strip_prefix("bytes=")?.split(',').next()?.trim();
    let (起文本, 止文本) = 范围部分.split_once('-')?;
    let 起文本 = 起文本.trim();
    let 止文本 = 止文本.trim();

    if 起文本.is_empty() {
        // `bytes=-N` 表示最后 N 个字节
        let 尾部 = 止文本.parse::<u64>().ok()?;
        if 尾部 == 0 {
            return None;
        }
        return Some((总长度.saturating_sub(尾部), 总长度 - 1));
    }
    let 起 = 起文本.parse::<u64>().ok()?;
    if 起 >= 总长度 {
        return None;
    }
    if 止文本.is_empty() {
        return Some((起, 总长度 - 1));
    }
    let 止 = 止文本.parse::<u64>().ok()?.min(总长度 - 1);
    if 止 < 起 {
        return None;
    }
    Some((起, 止))
}

/// 按归属范围判断能否读取。语音属于隐私内容，不能挂成公开静态目录。
async fn 允许读取(
    数据库: &PgPool,
    当前编号: Uuid,
    上传者编号: Uuid,
    归属类型: &str,
    归属编号: Option<Uuid>,
) -> Result<bool, 应用错误> {
    let Some(归属编号) = 归属编号 else {
        // 还没随消息发出，只有上传者本人能读
        return Ok(当前编号 == 上传者编号);
    };
    let 允许: bool = match 归属类型 {
        "好友会话" => {
            sqlx::query_scalar(
                r#"SELECT EXISTS (SELECT 1 FROM "好友_会话"
               WHERE "会话编号" = $1 AND ("用户甲编号" = $2 OR "用户乙编号" = $2))"#,
            )
            .bind(归属编号)
            .bind(当前编号)
            .fetch_one(数据库)
            .await?
        }
        "群聊" => {
            sqlx::query_scalar(
                r#"SELECT EXISTS (SELECT 1 FROM "群_成员"
               WHERE "群组编号" = $1 AND "用户编号" = $2 AND "成员状态" = '有效')"#,
            )
            .bind(归属编号)
            .bind(当前编号)
            .fetch_one(数据库)
            .await?
        }
        "微信链路" => {
            sqlx::query_scalar(
                r#"SELECT EXISTS (SELECT 1 FROM "微信_链路"
               WHERE "链路编号" = $1 AND "链路状态" = '正常'
                 AND ("主账号编号" = $2 OR "共生账号编号" = $2))"#,
            )
            .bind(归属编号)
            .bind(当前编号)
            .fetch_one(数据库)
            .await?
        }
        _ => false,
    };
    Ok(允许)
}

// ============================================================
// 给发消息的接口用
// ============================================================

/// 媒体编号 → 相对播放地址。前端拼上接口主机与访问令牌后可直接播放。
pub(super) fn 构造播放地址(媒体编号: Option<Uuid>) -> Option<String> {
    媒体编号.map(|编号| format!("/media/{编号}"))
}

/// 一条消息上的两个媒体地址字段：语音走音频地址，图片与视频走媒体地址。
pub(super) struct 消息媒体地址 {
    pub(super) 音频地址: Option<String>,
    pub(super) 媒体地址: Option<String>,
}

/// 按消息类型分配地址：语音走音频地址，图片与视频走媒体地址，文本两者都空。
pub(super) fn 构造消息媒体地址(
    消息类型: &str,
    媒体编号: Option<Uuid>,
) -> 消息媒体地址 {
    let 地址 = 构造播放地址(媒体编号);
    match 消息类型 {
        "语音" => 消息媒体地址 {
            音频地址: 地址,
            媒体地址: None,
        },
        "图片" | "视频" => 消息媒体地址 {
            音频地址: None,
            媒体地址: 地址,
        },
        _ => 消息媒体地址 {
            音频地址: None,
            媒体地址: None,
        },
    }
}

/// 需要带媒体文件的消息类型：文本不带，其余三类必须带媒体编号。
pub(super) fn 是媒体消息类型(消息类型: &str) -> bool {
    matches!(消息类型, "语音" | "图片" | "视频")
}

/// 校验重复请求是否仍指向同一条消息；媒体正文为空时以后端生成的正文为准。
pub(super) fn 重复消息内容一致(
    已有类型: &str,
    已有正文: &str,
    已有媒体编号: Option<Uuid>,
    新类型: &str,
    新正文: &str,
    新媒体编号: Option<Uuid>,
) -> bool {
    已有类型 == 新类型 && 已有媒体编号 == 新媒体编号 && (新正文.is_empty() || 已有正文 == 新正文)
}

/// 把媒体绑定到归属范围，返回媒体上记录的时长。
/// 只有上传者本人、且媒体还没绑到别处（或已绑到同一目标，幂等重发）才放行。
pub(super) async fn 绑定媒体归属(
    事务: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    媒体编号: Uuid,
    上传者编号: Uuid,
    归属类型: &str,
    归属编号: Uuid,
) -> Result<媒体时长, 应用错误> {
    let 记录 = sqlx::query(
        r#"SELECT "上传者编号", "归属类型", "归属编号", "语音时长秒", "视频时长秒"
           FROM "媒体_文件" WHERE "媒体编号" = $1 FOR UPDATE"#,
    )
    .bind(媒体编号)
    .fetch_optional(&mut **事务)
    .await?
    .ok_or_else(|| 应用错误::未找到("媒体文件不存在".into()))?;

    if 记录.get::<Uuid, _>("上传者编号") != 上传者编号 {
        return Err(应用错误::禁止访问("不能使用他人上传的媒体".into()));
    }
    let 已绑类型: String = 记录.get("归属类型");
    let 已绑编号: Option<Uuid> = 记录.get("归属编号");
    let 已绑到同一目标 = 已绑类型 == 归属类型 && 已绑编号 == Some(归属编号);
    if 已绑类型 != "未绑定" && !已绑到同一目标 {
        return Err(应用错误::冲突("媒体文件已用于其他消息".into()));
    }
    if 已绑类型 == "未绑定" {
        sqlx::query(
            r#"UPDATE "媒体_文件" SET "归属类型" = $2, "归属编号" = $3
               WHERE "媒体编号" = $1"#,
        )
        .bind(媒体编号)
        .bind(归属类型)
        .bind(归属编号)
        .execute(&mut **事务)
        .await?;
    }
    Ok(媒体时长 {
        语音时长秒: 记录.get("语音时长秒"),
        视频时长秒: 记录.get("视频时长秒"),
    })
}

/// 语音消息的默认正文：会话列表摘要与气泡都用它，前端可以不传正文。
pub(super) fn 构造语音正文(时长秒: Option<f64>) -> String {
    match 时长秒 {
        Some(秒) if 秒 > 0.0 => format!("[语音 {:.1}s]", 秒),
        _ => "[语音]".to_owned(),
    }
}

/// 媒体消息正文留空时的占位：会话列表摘要与气泡都用它，前端可以不传正文。
pub(super) fn 构造媒体正文(消息类型: &str, 时长: &媒体时长) -> String {
    match 消息类型 {
        "语音" => 构造语音正文(时长.语音时长秒),
        "图片" => "[图片]".to_owned(),
        "视频" => "[视频]".to_owned(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod 媒体测试 {
    use super::{
        媒体时长, 扩展名, 构造媒体正文, 构造播放地址, 构造语音正文, 由扩展名推断内容类型,
        规范化内容类型, 解析范围, 重复消息内容一致,
    };
    use uuid::Uuid;

    #[test]
    fn 内容类型去掉参数并统一小写() {
        assert_eq!(规范化内容类型("Audio/WAV; charset=utf-8"), "audio/wav");
        assert_eq!(规范化内容类型(" audio/mpeg "), "audio/mpeg");
        assert_eq!(规范化内容类型(""), "");
    }

    #[test]
    fn 常见音频类型映射到扩展名() {
        assert_eq!(扩展名("audio/wav"), "wav");
        assert_eq!(扩展名("audio/mpeg"), "mp3");
        assert_eq!(扩展名("audio/mp4"), "m4a");
        assert_eq!(扩展名("audio/unknown"), "bin");
    }

    #[test]
    fn 图片与视频类型映射到扩展名() {
        assert_eq!(扩展名("image/jpeg"), "jpg");
        assert_eq!(扩展名("image/png"), "png");
        assert_eq!(扩展名("image/webp"), "webp");
        assert_eq!(扩展名("video/mp4"), "mp4");
        assert_eq!(扩展名("video/quicktime"), "mov");
        assert_eq!(扩展名("video/unknown"), "bin");
    }

    #[test]
    fn 文件扩展名兜底推断内容类型() {
        assert_eq!(由扩展名推断内容类型("a.jpg"), "image/jpeg");
        assert_eq!(由扩展名推断内容类型("B.PNG"), "image/png");
        assert_eq!(由扩展名推断内容类型("v.mp4"), "video/mp4");
        assert_eq!(由扩展名推断内容类型("v.mov"), "video/quicktime");
        assert_eq!(由扩展名推断内容类型("录音.wav"), "audio/wav");
        // 没有扩展名或认不出的一律返回空串，交给上层拒绝
        assert_eq!(由扩展名推断内容类型("无扩展名"), "");
        assert_eq!(由扩展名推断内容类型("a.xyz"), "");
    }

    #[test]
    fn 播放地址按媒体编号生成且空媒体返回空() {
        let 编号 = Uuid::nil();
        assert_eq!(构造播放地址(Some(编号)), Some(format!("/media/{编号}")));
        assert_eq!(构造播放地址(None), None);
    }

    #[test]
    fn 语音正文带时长或退化为占位() {
        assert_eq!(构造语音正文(Some(3.24)), "[语音 3.2s]");
        assert_eq!(构造语音正文(None), "[语音]");
        assert_eq!(构造语音正文(Some(0.0)), "[语音]");
    }

    #[test]
    fn 媒体正文按类型给占位() {
        let 语音 = 媒体时长 {
            语音时长秒: Some(2.0),
            视频时长秒: None,
        };
        let 视频 = 媒体时长 {
            语音时长秒: None,
            视频时长秒: Some(12.0),
        };
        assert_eq!(构造媒体正文("语音", &语音), "[语音 2.0s]");
        assert_eq!(构造媒体正文("图片", &视频), "[图片]");
        assert_eq!(构造媒体正文("视频", &视频), "[视频]");
        assert_eq!(构造媒体正文("文本", &视频), "");
    }

    #[test]
    fn 重复发送只有类型正文和媒体编号都一致才算同一消息() {
        let 已有媒体编号 = Uuid::new_v4();
        let 新媒体编号 = Uuid::new_v4();

        assert!(重复消息内容一致(
            "图片",
            "[图片]",
            Some(已有媒体编号),
            "图片",
            "",
            Some(已有媒体编号),
        ));
        assert!(!重复消息内容一致(
            "图片",
            "[图片]",
            Some(已有媒体编号),
            "图片",
            "",
            Some(新媒体编号),
        ));
        assert!(!重复消息内容一致(
            "图片",
            "[图片]",
            Some(已有媒体编号),
            "视频",
            "",
            Some(已有媒体编号),
        ));
        assert!(!重复消息内容一致(
            "图片",
            "[图片]",
            Some(已有媒体编号),
            "图片",
            "[另一段正文]",
            Some(已有媒体编号),
        ));
    }

    #[test]
    fn 范围头解析成闭区间且越界按整文件处理() {
        assert_eq!(解析范围(Some("bytes=0-99"), 1000), Some((0, 99)));
        assert_eq!(解析范围(Some("bytes=100-"), 1000), Some((100, 999)));
        assert_eq!(解析范围(Some("bytes=-50"), 1000), Some((950, 999)));
        // 止位置超出文件长度时截到最后一个字节
        assert_eq!(解析范围(Some("bytes=900-5000"), 1000), Some((900, 999)));
        // 起点越界、格式不认识、多段范围：一律当没带 Range
        assert_eq!(解析范围(Some("bytes=1000-"), 1000), None);
        assert_eq!(解析范围(Some("items=0-99"), 1000), None);
        assert_eq!(解析范围(None, 1000), None);
    }
}
