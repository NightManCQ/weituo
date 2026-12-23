use argon2::{
    Argon2,
    password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString, rand_core::OsRng},
};
use axum::{
    Json,
    extract::State,
    http::{StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use jsonwebtoken::{DecodingKey, EncodingKey, Header, Validation, decode, encode};
use serde::Serialize;
use sqlx::Row;
use tracing::error;
use uuid::Uuid;

use crate::共享::*;

pub(super) async fn 验证可选身份(
    State(状态): State<应用状态>,
    mut 请求: axum::http::Request<axum::body::Body>,
    后续处理: Next,
) -> Response {
    if let Some(值) = 请求.headers().get(header::AUTHORIZATION) {
        let 认证内容 = 值.to_str().unwrap_or_default();
        if let Some(令牌) = 认证内容.strip_prefix("Bearer ") {
            let mut 校验规则 = Validation::default();
            校验规则.required_spec_claims.remove("exp");
            match decode::<令牌声明>(
                令牌,
                &DecodingKey::from_secret(状态.令牌密钥.as_bytes()),
                &校验规则,
            ) {
                Ok(令牌数据) => {
                    match sqlx::query(
                        r#"SELECT u."用户编号",
                                  COALESCE(array_agg(r."角色名称") FILTER (
                                      WHERE r."角色编号" IS NOT NULL
                                  ), ARRAY[]::text[]) AS "角色名称"
                           FROM "系统_用户" u
                           LEFT JOIN "系统用户角色" ur ON ur."用户编号" = u."用户编号"
                           LEFT JOIN "系统_角色" r ON r."角色编号" = ur."角色编号"
                           WHERE u."用户编号" = $1 AND u."账号状态" = '正常'
                           GROUP BY u."用户编号""#,
                    )
                    .bind(令牌数据.claims.主体)
                    .fetch_optional(&状态.数据库)
                    .await
                    {
                        Ok(Some(记录)) => {
                            请求.extensions_mut().insert(当前用户 {
                                编号: 记录.get("用户编号"),
                                角色列表: 记录.get("角色名称"),
                            });
                        }
                        Ok(None) => {
                            return (
                                StatusCode::UNAUTHORIZED,
                                Json(接口错误 {
                                    消息: "账号不存在或已停用".into(),
                                }),
                            )
                                .into_response();
                        }
                        Err(err) => {
                            error!(error = %err, "authentication lookup failed");
                            return (
                                StatusCode::INTERNAL_SERVER_ERROR,
                                Json(接口错误 {
                                    消息: "认证服务暂不可用".into(),
                                }),
                            )
                                .into_response();
                        }
                    }
                }
                Err(_) => {
                    return (
                        StatusCode::UNAUTHORIZED,
                        Json(接口错误 {
                            消息: "访问令牌无效或已过期".into(),
                        }),
                    )
                        .into_response();
                }
            }
        }
    }
    后续处理.run(请求).await
}

fn 签发访问令牌(
    用户编号: Uuid,
    密钥: &str,
    主题列表: Vec<String>,
    有效期秒: Option<usize>,
) -> Result<String, 应用错误> {
    // 有效期未配置时保持 None（无 exp 长期令牌）；配置后按当前时间推算 exp。
    let 过期时间 = 有效期秒
        .map(|秒| (chrono::Utc::now() + chrono::Duration::seconds(秒 as i64)).timestamp() as usize);
    let 令牌内容 = 令牌声明 {
        主体: 用户编号,
        过期时间,
        访问控制: Some(消息访问控制 {
            发布权限: Vec::new(),
            订阅权限: 主题列表,
        }),
    };
    encode(
        &Header::default(),
        &令牌内容,
        &EncodingKey::from_secret(密钥.as_bytes()),
    )
    .map_err(|e| 应用错误::内部错误(e.into()))
}

/// 校验访问令牌并确认账号正常，返回用户编号。
/// 供无法携带 Authorization 请求头的场景使用（音频播放器直接按地址拉媒体文件）。
pub(super) async fn 校验令牌取用户编号(
    状态: &应用状态,
    令牌: &str,
) -> Result<Uuid, 应用错误> {
    let mut 校验规则 = Validation::default();
    校验规则.required_spec_claims.remove("exp");
    let 令牌数据 = decode::<令牌声明>(
        令牌,
        &DecodingKey::from_secret(状态.令牌密钥.as_bytes()),
        &校验规则,
    )
    .map_err(|_| 应用错误::未授权("访问令牌无效或已过期".into()))?;

    let 账号正常: bool = sqlx::query_scalar(
        r#"SELECT EXISTS (SELECT 1 FROM "系统_用户"
           WHERE "用户编号" = $1 AND "账号状态" = '正常')"#,
    )
    .bind(令牌数据.claims.主体)
    .fetch_one(&状态.数据库)
    .await?;
    if !账号正常 {
        return Err(应用错误::未授权("账号不存在或已停用".into()));
    }
    Ok(令牌数据.claims.主体)
}

/// 用 Argon2 生成密码摘要。每次调用都使用新的随机盐值，
/// 因此主账号与共生账号密码相同，库里的摘要也不会相同。
pub(super) fn 生成密码摘要(密码: &str) -> Result<String, 应用错误> {
    let 盐值 = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(密码.as_bytes(), &盐值)
        .map(|摘要| 摘要.to_string())
        .map_err(|e| 应用错误::内部错误(anyhow::anyhow!(e.to_string())))
}

async fn 查询用户消息主题(
    数据库: &sqlx::PgPool,
    用户编号: Uuid,
) -> Result<Vec<String>, 应用错误> {
    let 群组编号列表: Vec<Uuid> = sqlx::query_scalar(
        r#"SELECT g."群组编号"
           FROM "群_成员" m
           JOIN "群_群组" g ON g."群组编号" = m."群组编号"
           WHERE m."用户编号" = $1
             AND m."成员状态" = '有效'
             AND g."群组状态" = '正常'
           ORDER BY g."群组编号""#,
    )
    .bind(用户编号)
    .fetch_all(数据库)
    .await?;
    let 会话编号列表: Vec<Uuid> = sqlx::query_scalar(
        r#"SELECT "会话编号"
           FROM "好友_会话"
           WHERE "用户甲编号" = $1 OR "用户乙编号" = $1
           ORDER BY "会话编号""#,
    )
    .bind(用户编号)
    .fetch_all(数据库)
    .await?;
    let mut 主题列表 = 群组编号列表
        .into_iter()
        .map(|群组编号| format!("q/{群组编号}"))
        .collect::<Vec<_>>();
    主题列表.extend(会话编号列表.into_iter().map(构造会话消息主题));
    主题列表.push(构造用户通知主题(用户编号));
    // 微信中转主题只发给链路两端：主账号用它收微信消息，共生账号用它收回复指令。
    // 普通用户没有链路，拿不到这个主题，也就订阅不到任何人的微信消息。
    let 在微信链路中: bool = sqlx::query_scalar(
        r#"SELECT EXISTS (
               SELECT 1 FROM "微信_链路"
               WHERE ("主账号编号" = $1 OR "共生账号编号" = $1)
                 AND "链路状态" = '正常')"#,
    )
    .bind(用户编号)
    .fetch_one(数据库)
    .await?;
    if 在微信链路中 {
        主题列表.push(构造微信中转主题(用户编号));
    }
    Ok(主题列表)
}

#[derive(Serialize)]
pub(super) struct 消息凭据响应 {
    pub(super) 访问令牌: String,
    pub(super) 订阅主题: Vec<String>,
}

fn 创建消息凭据响应(
    用户编号: Uuid,
    密钥: &str,
    主题列表: Vec<String>,
    有效期秒: Option<usize>,
) -> Result<消息凭据响应, 应用错误> {
    let 访问令牌 = 签发访问令牌(用户编号, 密钥, 主题列表.clone(), 有效期秒)?;
    Ok(消息凭据响应 {
        访问令牌,
        订阅主题: 主题列表,
    })
}

/// 重新签发带最新订阅权限的访问令牌。
/// EMQX 的订阅权限取自 JWT 的 acl 声明，登录时是一次性快照；
/// 新建好友会话（c/主题）或加入群组（q/主题）后必须换令牌重连才能订阅。
pub(super) async fn 刷新消息令牌(
    State(状态): State<应用状态>,
    请求: axum::http::Request<axum::body::Body>,
) -> Result<Json<消息凭据响应>, 应用错误> {
    let 用户编号 = 请求
        .extensions()
        .get::<当前用户>()
        .map(|用户| 用户.编号)
        .ok_or_else(|| 应用错误::未授权("请先登录".into()))?;
    let 主题列表 = 查询用户消息主题(&状态.数据库, 用户编号).await?;
    Ok(Json(创建消息凭据响应(
        用户编号,
        &状态.令牌密钥,
        主题列表,
        状态.访问令牌有效期秒,
    )?))
}

/// 创建共生账号并完成它的全部初始化：账号本体、普通用户角色、积分账户、
/// 微信链路（主账号↔共生账号），以及两个账号之间的好友关系与好友会话。
///
/// 注册接口和「补建共生账号」接口共用这一份逻辑，保证存量老账号补出来的共生账号
/// 与新注册出来的完全一致，不会出现「只建了账号、没建角色/积分/链路」的半初始化状态。
/// 调用方负责开启与提交事务。
pub(super) async fn 创建共生账号(
    事务: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    主账号编号: Uuid,
    主账号登录名: &str,
    主账号昵称: &str,
    密码: &str,
) -> Result<Uuid, 应用错误> {
    // 共生账号登录名为主账号登录名加 `_im`（changqing -> changqing_im），密码与主账号完全一致。
    let 共生登录名 = format!("{主账号登录名}_im");
    let 共生昵称 = format!("{主账号昵称}_im");
    let 共生密码摘要 = 生成密码摘要(密码)?;
    let 共生编号 = Uuid::new_v4();

    sqlx::query(
        r#"INSERT INTO "系统_用户" ("用户编号", "登录名", "密码摘要", "昵称")
           VALUES ($1, $2, $3, $4)"#,
    )
    .bind(共生编号)
    .bind(&共生登录名)
    .bind(&共生密码摘要)
    .bind(&共生昵称)
    .execute(&mut **事务)
    .await
    .map_err(|err| {
        if err
            .as_database_error()
            .is_some_and(|数据库| 数据库.code().as_deref() == Some("23505"))
        {
            应用错误::冲突("共生账号登录名已被使用".into())
        } else {
            应用错误::内部错误(err.into())
        }
    })?;

    sqlx::query(
        r#"INSERT INTO "系统用户角色" ("用户编号", "角色编号")
           SELECT $1, "角色编号" FROM "系统_角色" WHERE "角色名称" = '普通用户'"#,
    )
    .bind(共生编号)
    .execute(&mut **事务)
    .await?;
    crate::接口::积分::确保用户积分账户(&mut *事务, 共生编号).await?;

    // 微信链路：后端靠它判断「谁有资格上报微信消息、谁该收到微信消息」。
    // 缺这条记录，共生账号既拿不到 w/ 主题，也过不了微信接口的权限校验。
    sqlx::query(
        r#"INSERT INTO "微信_链路" ("链路编号", "主账号编号", "共生账号编号")
           VALUES ($1, $2, $3)"#,
    )
    .bind(Uuid::new_v4())
    .bind(主账号编号)
    .bind(共生编号)
    .execute(&mut **事务)
    .await?;

    // 共生账号是 AI 的载体，会主动给主人发消息，所以默认结为好友并建好会话，
    // 主账号的会话列表里能直接看到它。
    let (用户甲, 用户乙) = crate::接口::好友::好友编号对(主账号编号, 共生编号);
    sqlx::query(
        r#"INSERT INTO "好友_关系" ("用户甲编号", "用户乙编号")
           VALUES ($1, $2) ON CONFLICT DO NOTHING"#,
    )
    .bind(用户甲)
    .bind(用户乙)
    .execute(&mut **事务)
    .await?;
    sqlx::query(
        r#"INSERT INTO "好友_会话" ("会话编号", "用户甲编号", "用户乙编号")
           VALUES ($1, $2, $3)
           ON CONFLICT ("用户甲编号", "用户乙编号") DO NOTHING"#,
    )
    .bind(Uuid::new_v4())
    .bind(用户甲)
    .bind(用户乙)
    .execute(&mut **事务)
    .await?;

    Ok(共生编号)
}

pub(super) async fn 注册用户(
    State(状态): State<应用状态>,
    Json(事件内容): Json<注册请求>,
) -> Result<(StatusCode, Json<认证响应>), 应用错误> {
    let 登录用户 = 事件内容.登录名.trim();
    let 昵称 = 事件内容.昵称.trim();
    if !(3..=64).contains(&登录用户.chars().count())
        || 事件内容.密码.len() < 10
        || 事件内容.密码.len() > 128
        || !(1..=40).contains(&昵称.chars().count())
    {
        return Err(应用错误::请求错误(
            "登录名需为 3-64 个字符，密码需为 10-128 字节，昵称需为 1-40 个字符".into(),
        ));
    }
    let 密码摘要 = 生成密码摘要(&事件内容.密码)?;
    let 编号 = Uuid::new_v4();
    let mut 事务 = 状态.数据库.begin().await?;
    let 记录 = sqlx::query(
        r#"INSERT INTO "系统_用户" ("用户编号", "登录名", "密码摘要", "昵称")
           VALUES ($1, $2, $3, $4)
           RETURNING "用户编号", "登录名", "昵称""#,
    )
    .bind(编号)
    .bind(登录用户)
    .bind(密码摘要)
    .bind(昵称)
    .fetch_one(&mut *事务)
    .await
    .map_err(|err| {
        if err
            .as_database_error()
            .is_some_and(|数据库| 数据库.code().as_deref() == Some("23505"))
        {
            应用错误::冲突("登录名已被使用".into())
        } else {
            应用错误::内部错误(err.into())
        }
    })?;
    sqlx::query(
        r#"INSERT INTO "系统用户角色" ("用户编号", "角色编号")
           SELECT $1, "角色编号" FROM "系统_角色" WHERE "角色名称" = '普通用户'"#,
    )
    .bind(编号)
    .execute(&mut *事务)
    .await?;
    crate::接口::积分::确保用户积分账户(&mut 事务, 编号).await?;

    // 共生账号与主账号共用同一事务：任一方入库失败都整体回滚，不会出现只注册了一半的账号。
    创建共生账号(&mut 事务, 编号, 登录用户, 昵称, &事件内容.密码).await?;

    事务.commit().await?;
    let 用户 = 用户视图 {
        用户编号: 记录.get("用户编号"),
        登录名: 记录.get("登录名"),
        昵称: 记录.get("昵称"),
    };
    let 主题列表 = 查询用户消息主题(&状态.数据库, 用户.用户编号).await?;
    let 令牌 = 签发访问令牌(
        用户.用户编号,
        &状态.令牌密钥,
        主题列表,
        状态.访问令牌有效期秒,
    )?;
    Ok((
        StatusCode::CREATED,
        Json(认证响应 {
            访问令牌: 令牌,
            令牌类型: "Bearer",
            用户,
        }),
    ))
}

pub(super) async fn 登录用户(
    State(状态): State<应用状态>,
    Json(事件内容): Json<登录请求>,
) -> Result<Json<认证响应>, 应用错误> {
    let 登录名 = 事件内容.登录名.trim();
    // 前端登录页已做必填与长度上限校验，这里再兜一次：
    // 空串和超长串直接挡在数据库和 Argon2 之外，避免白查一次库、白算一次哈希。
    // 注意只校验上限不校验下限：历史上密码短于 10 字节的老账号仍要能登录。
    if 登录名.is_empty() || 事件内容.密码.is_empty() {
        return Err(应用错误::请求错误("登录名与密码不能为空".into()));
    }
    if 登录名.chars().count() > 64 || 事件内容.密码.len() > 128 {
        return Err(应用错误::请求错误("登录名或密码格式不正确".into()));
    }
    let 记录 = sqlx::query(
        r#"SELECT "用户编号", "登录名", "密码摘要", "昵称"
           FROM "系统_用户" WHERE "登录名" = $1 AND "账号状态" = '正常'"#,
    )
    .bind(登录名)
    .fetch_optional(&状态.数据库)
    .await?
    .ok_or_else(|| 应用错误::未授权("登录名或密码错误".into()))?;
    let 摘要: String = 记录.get("密码摘要");
    let 已解析摘要 = PasswordHash::new(&摘要)
        .map_err(|e| 应用错误::内部错误(anyhow::anyhow!(e.to_string())))?;
    if Argon2::default()
        .verify_password(事件内容.密码.as_bytes(), &已解析摘要)
        .is_err()
    {
        return Err(应用错误::未授权("登录名或密码错误".into()));
    }
    let 用户 = 用户视图 {
        用户编号: 记录.get("用户编号"),
        登录名: 记录.get("登录名"),
        昵称: 记录.get("昵称"),
    };
    let 主题列表 = 查询用户消息主题(&状态.数据库, 用户.用户编号).await?;
    let 令牌 = 签发访问令牌(
        用户.用户编号,
        &状态.令牌密钥,
        主题列表,
        状态.访问令牌有效期秒,
    )?;
    Ok(Json(认证响应 {
        访问令牌: 令牌,
        令牌类型: "Bearer",
        用户,
    }))
}

#[cfg(test)]
mod 访问令牌测试 {
    use super::{创建消息凭据响应, 生成密码摘要, 签发访问令牌};
    use crate::共享::令牌声明;
    use jsonwebtoken::{DecodingKey, Validation, decode};
    use uuid::Uuid;

    fn 校验令牌(令牌: &str, 密钥: &str) -> 令牌声明 {
        let mut 校验规则 = Validation::default();
        校验规则.required_spec_claims.remove("exp");
        decode::<令牌声明>(令牌, &DecodingKey::from_secret(密钥.as_bytes()), &校验规则)
            .expect("访问令牌应能通过校验")
            .claims
    }

    #[test]
    fn 未配置有效期时令牌不含过期时间且可通过校验() {
        let 用户编号 = Uuid::new_v4();
        let 密钥 = "测试用的访问令牌签名密钥";
        let 令牌 = 签发访问令牌(用户编号, 密钥, vec![format!("u/{用户编号}")], None)
            .expect("访问令牌应能签发");
        let 声明 = 校验令牌(&令牌, 密钥);

        assert_eq!(声明.主体, 用户编号);
        assert_eq!(声明.过期时间, None);
    }

    #[test]
    fn 配置有效期后令牌带过期时间且仍可通过校验() {
        let 用户编号 = Uuid::new_v4();
        let 密钥 = "测试用的访问令牌签名密钥";
        let 前瞻 = chrono::Utc::now() + chrono::Duration::seconds(3600);
        let 令牌 = 签发访问令牌(用户编号, 密钥, vec![], Some(3600)).expect("访问令牌应能签发");
        let 声明 = 校验令牌(&令牌, 密钥);

        assert_eq!(声明.主体, 用户编号);
        let 过期时间 = 声明.过期时间.expect("配置有效期后应带 exp");
        assert!(过期时间 >= 前瞻.timestamp() as usize - 2);
        assert!(过期时间 <= 前瞻.timestamp() as usize + 2);
    }

    #[test]
    fn 消息凭据响应主题与令牌授权主题一致() {
        let 用户编号 = Uuid::new_v4();
        let 密钥 = "测试用的访问令牌签名密钥";
        let 主题列表 = vec![
            format!("c/{}", Uuid::new_v4()),
            format!("q/{}", Uuid::new_v4()),
            format!("u/{用户编号}"),
            format!("w/{用户编号}"),
        ];
        let 凭据 =
            创建消息凭据响应(用户编号, 密钥, 主题列表.clone(), None).expect("消息凭据应能生成");
        let 声明 = 校验令牌(&凭据.访问令牌, 密钥);
        let 授权主题 = 声明.访问控制.expect("消息令牌应包含访问控制").订阅权限;

        assert_eq!(凭据.订阅主题, 主题列表);
        assert_eq!(凭据.订阅主题, 授权主题);
    }

    #[test]
    fn 已过期令牌应被拒绝() {
        let 密钥 = "测试用的访问令牌签名密钥";
        // 有效期设为刚过期的绝对时间点，绕过 Validation 默认的 60 秒时钟宽限。
        let 已过期时间 = (chrono::Utc::now() - chrono::Duration::seconds(1)).timestamp() as usize;
        let 令牌声明 = 令牌声明 {
            主体: Uuid::new_v4(),
            过期时间: Some(已过期时间),
            访问控制: None,
        };
        let 令牌 = jsonwebtoken::encode(
            &jsonwebtoken::Header::default(),
            &令牌声明,
            &jsonwebtoken::EncodingKey::from_secret(密钥.as_bytes()),
        )
        .expect("测试令牌应能签发");
        let mut 校验规则 = Validation::default();
        校验规则.required_spec_claims.remove("exp");
        校验规则.leeway = 0;
        assert!(
            decode::<令牌声明>(&令牌, &DecodingKey::from_secret(密钥.as_bytes()), &校验规则)
                .is_err()
        );
    }

    #[test]
    fn 共生账号与主账号密码相同但摘要不同() {
        use argon2::{
            Argon2,
            password_hash::{PasswordHash, PasswordVerifier},
        };

        let 密码 = "1234567890";
        let 主账号摘要 = 生成密码摘要(密码).expect("主账号摘要应能生成");
        let 共生账号摘要 = 生成密码摘要(密码).expect("共生账号摘要应能生成");

        // 盐值不同，摘要必然不同；但两份摘要都能用同一个密码校验通过。
        assert_ne!(主账号摘要, 共生账号摘要);
        for 摘要 in [&主账号摘要, &共生账号摘要] {
            let 已解析 = PasswordHash::new(摘要).expect("摘要应可解析");
            assert!(
                Argon2::default()
                    .verify_password(密码.as_bytes(), &已解析)
                    .is_ok()
            );
        }
    }
}
