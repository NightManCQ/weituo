use anyhow::{Context, Result};
use apalis::prelude::*;
use apalis_postgres::PostgresStorage;
use chrono::Utc;
use jsonwebtoken::{EncodingKey, Header, encode};
use rumqttc::{AsyncClient, Event, MqttOptions, Outgoing, Packet, QoS, Transport};
use serde_json::{Value, json};
use sqlx::{PgPool, Row};
use std::{
    collections::{HashMap, VecDeque},
    env,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{
    sync::oneshot,
    time::{sleep, timeout},
};
use tracing::{error, info, warn};
use uuid::Uuid;

use crate::共享::*;

async fn 发布待投递事件(状态: &工作者状态) -> Result<()> {
    let 记录集 = sqlx::query(
        r#"SELECT "事件编号", "主题", "事件内容"
           FROM "事务发件箱"
           WHERE "投递状态" = '待投递' AND "下次尝试时间" <= now()
           ORDER BY "创建时间"
           LIMIT 50"#,
    )
    .fetch_all(&状态.数据库)
    .await?;
    for 记录 in 记录集 {
        let 编号: Uuid = 记录.get("事件编号");
        发布单个发件箱事件(&状态.数据库, &状态.消息代理, 编号).await?;
    }
    Ok(())
}

pub(crate) async fn 发布单个发件箱事件(
    数据库: &PgPool,
    消息代理: &消息发布器,
    事件编号: Uuid,
) -> Result<bool> {
    let mut 事务 = 数据库.begin().await?;
    let 已领取记录 = sqlx::query(
        r#"UPDATE "事务发件箱" SET "重试次数" = "重试次数" + 1,
                  "下次尝试时间" = now() + interval '30 seconds'
           WHERE "事件编号" = $1 AND "投递状态" = '待投递'
             AND "下次尝试时间" <= now()
           RETURNING "主题", "事件内容""#,
    )
    .bind(事件编号)
    .fetch_optional(&mut *事务)
    .await?;
    let Some(已领取记录) = 已领取记录 else {
        事务.rollback().await?;
        return Ok(false);
    };
    let 主题: String = 已领取记录.get("主题");
    let 事件内容: Value = 已领取记录.get("事件内容");
    事务.commit().await?;
    match 消息代理.确认发布消息(事件编号, &主题, 事件内容).await {
        Ok(()) => {
            sqlx::query(
                r#"UPDATE "事务发件箱" SET "投递状态" = '已投递', "投递时间" = now()
                   WHERE "事件编号" = $1"#,
            )
            .bind(事件编号)
            .execute(数据库)
            .await?;
            info!(%事件编号, %主题, "MQTT outbox event delivered");
            Ok(true)
        }
        Err(err) => {
            warn!(%事件编号, %主题, error = %err, "MQTT publish failed; event will retry");
            sqlx::query(
                r#"UPDATE "事务发件箱" SET "下次尝试时间" = now() + interval '5 seconds'
                   WHERE "事件编号" = $1 AND "投递状态" = '待投递'"#,
            )
            .bind(事件编号)
            .execute(数据库)
            .await?;
            Ok(false)
        }
    }
}

async fn 处理过期任务(数据库: &PgPool) -> Result<()> {
    loop {
        let mut 事务 = 数据库.begin().await?;
        let 记录集 = sqlx::query(
            r#"SELECT t."任务编号", t."发布者编号",
                  t."任务状态",
                  (SELECT g."群组编号" FROM "群_群组" g
                       WHERE g."关联任务编号" = t."任务编号") AS "群组编号"
               FROM "委托" t
               WHERE t."任务状态" IN ('待接单', '投标中') AND t."截止时间" <= now()
               ORDER BY t."截止时间"
               LIMIT 50
               FOR UPDATE OF t SKIP LOCKED"#,
        )
        .fetch_all(&mut *事务)
        .await?;
        if 记录集.is_empty() {
            事务.commit().await?;
            return Ok(());
        }

        for 记录 in &记录集 {
            let 任务编号: Uuid = 记录.get("任务编号");
            let 发布者编号: Uuid = 记录.get("发布者编号");
            let 群组编号: Option<Uuid> = 记录.get("群组编号");
            let 原任务状态: String = 记录.get("任务状态");
            let 主题 = 构造任务事件主题(群组编号, 发布者编号);
            let 事件编号 = Uuid::new_v4();
            // 先确认状态确实流转为「已过期」，成功后再退款，避免状态未变更却已退款。
            let 更新结果 = sqlx::query(
                r#"UPDATE "委托"
                   SET "任务状态" = '已过期', "版本号" = "版本号" + 1, "更新时间" = now()
                   WHERE "任务编号" = $1 AND "任务状态" IN ('待接单', '投标中')"#,
            )
            .bind(任务编号)
            .execute(&mut *事务)
            .await?;
            if 更新结果.rows_affected() == 0 {
                continue;
            }
            crate::接口::积分::退款委托报酬(&mut 事务, 任务编号, None, None).await?;
            sqlx::query(
                r#"INSERT INTO "委托_事件"
                   ("事件编号", "任务编号", "操作者编号", "事件类型", "原状态", "新状态")
                   VALUES ($1, $2, NULL, 'task.expired',
                           $3, '已过期')"#,
            )
            .bind(事件编号)
            .bind(任务编号)
            .bind(原任务状态)
            .execute(&mut *事务)
            .await?;
            let 事件 = json!({
                "事件编号": 事件编号,
                "事件类型": "task.expired",
                "结构版本": 2,
                "发生时间": Utc::now(),
                "任务编号": 任务编号,
                "数据": {"任务状态": "已过期"}
            });
            sqlx::query(
                r#"INSERT INTO "事务发件箱" ("事件编号", "事件类型", "主题", "事件内容")
                   VALUES ($1, 'task.expired', $2, $3)"#,
            )
            .bind(事件编号)
            .bind(主题)
            .bind(事件)
            .execute(&mut *事务)
            .await?;
            info!(%任务编号, %发布者编号, "task expired");
        }
        事务.commit().await?;
    }
}

async fn 处理发件箱任务(
    后台任务: 发件箱任务,
    状态: Data<工作者状态>,
) -> Result<(), BoxDynError> {
    let _ = 后台任务.事件编号;
    处理过期任务(&状态.数据库)
        .await
        .map_err(|e| Box::new(std::io::Error::other(e.to_string())) as BoxDynError)?;
    发布待投递事件(&状态)
        .await
        .map_err(|e| Box::new(std::io::Error::other(e.to_string())) as BoxDynError)
}

pub(crate) async fn 连接消息代理() -> Result<消息发布器> {
    let 消息主机 = env::var("MQTT_HOST").unwrap_or_else(|_| "127.0.0.1".to_owned());
    let 消息端口 = env::var("MQTT_PORT")
        .unwrap_or_else(|_| "1883".to_owned())
        .parse::<u16>()
        .context("MQTT_PORT 必须为有效端口")?;
    let 消息用户名 = env::var("MQTT_USERNAME").unwrap_or_else(|_| "renwu_worker".to_owned());
    let 消息签名密钥 = env::var("MQTT_JWT_SECRET").context("必须配置 MQTT_JWT_SECRET")?;
    anyhow::ensure!(消息签名密钥.len() >= 32, "MQTT_JWT_SECRET 至少需要 32 字节");
    let 消息令牌 = encode(
        &Header::default(),
        &消息令牌声明 {
            过期时间: None,
            用户名: 消息用户名.clone(),
            访问控制: 消息访问控制 {
                // c/+ 是好友私聊主题（数据源 好友_会话.会话编号）。
                // 缺这一条时 broker 仍会回 PUBACK，但消息被 ACL 静默丢弃，
                // 发件箱会标记「已投递」而客户端永远收不到私聊消息。
                发布权限: vec![
                    "renwu/+/events".to_owned(),
                    "q/+".to_owned(),
                    "u/+".to_owned(),
                    "c/+".to_owned(),
                    // 微信中转主题。缺这一条时 broker 仍会回 PUBACK，但消息被 ACL 静默丢弃，
                    // 发件箱会标记「已投递」而客户端永远收不到微信消息。
                    "w/+".to_owned(),
                ],
                订阅权限: Vec::new(),
            },
        },
        &EncodingKey::from_secret(消息签名密钥.as_bytes()),
    )
    .context("生成 MQTT worker JWT 失败")?;
    let mut 消息连接选项 = MqttOptions::new(
        env::var("MQTT_CLIENT_ID").unwrap_or_else(|_| "renwu-backend".to_owned()),
        消息主机,
        消息端口,
    );
    消息连接选项.set_keep_alive(Duration::from_secs(30));
    消息连接选项.set_credentials(消息用户名, 消息令牌);
    if env::var("MQTT_TLS").is_ok_and(|值| 值.eq_ignore_ascii_case("true")) {
        消息连接选项.set_transport(Transport::tls_with_default_config());
    }
    let (客户端, mut 事件循环) = AsyncClient::new(消息连接选项, 100);
    let 待发送队列: 待发布队列 = Arc::new(Mutex::new(VecDeque::new()));
    let 等待确认表: 发布确认表 = Arc::new(Mutex::new(HashMap::new()));
    let 待处理事件队列 = Arc::clone(&待发送队列);
    let 事件确认表 = Arc::clone(&等待确认表);
    tokio::spawn(async move {
        loop {
            match 事件循环.poll().await {
                Ok(Event::Incoming(Packet::ConnAck(_))) => {
                    info!("MQTT connected");
                    // 重连后旧会话的 packet_id 已失效：清理所有接收方已放弃的残留确认项，
                    // 避免陈旧条目与新 packet_id 错位配对。
                    事件确认表
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .retain(|_, (_, 发送者)| !发送者.is_closed());
                }
                Ok(Event::Incoming(Packet::PubAck(ack))) => {
                    if let Some((事件编号, 发送者)) = 事件确认表
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(&ack.pkid)
                    {
                        if !发送者.is_closed() {
                            info!(%事件编号, packet_id = ack.pkid, "MQTT QoS 1 event delivery acknowledged");
                            let _ = 发送者.send(());
                        }
                    }
                }
                Ok(Event::Outgoing(Outgoing::Publish(packet_id))) => {
                    if let Some(待确认项) = 待处理事件队列
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .pop_front()
                    {
                        // 若取出的是接收方已放弃的陈旧项，不再登记到确认表，
                        // 防止它占用 packet_id 导致后续确认错配。
                        if !待确认项.1.is_closed() {
                            事件确认表
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .insert(packet_id, 待确认项);
                        }
                    }
                }
                Ok(_) => {}
                Err(err) => {
                    warn!(error = %err, "MQTT disconnected; retrying");
                    sleep(Duration::from_secs(2)).await;
                }
            }
        }
    });
    Ok(消息发布器 {
        客户端,
        待发送队列,
        发布锁: Arc::new(tokio::sync::Mutex::new(())),
        发布确认表: 等待确认表,
    })
}

impl 消息发布器 {
    /// 清理某事件在「待发送队列」与「发布确认表」中的所有残留条目。
    /// 发布失败或 PubAck 超时后必须调用，否则陈旧条目会占用 packet_id 造成后续错配，
    /// 且 oneshot::Sender 会永久滞留在确认表中。
    fn 清理事件残留(&self, 事件编号: Uuid) {
        self.待发送队列
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|(pending_id, _)| *pending_id != 事件编号);
        self.发布确认表
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|_, (pending_id, _)| *pending_id != 事件编号);
    }

    pub(crate) async fn 确认发布消息(
        &self,
        事件编号: Uuid,
        主题: &str,
        事件内容: Value,
    ) -> Result<()> {
        let _guard = self.发布锁.lock().await;
        let (发送者, receiver) = oneshot::channel();
        self.待发送队列
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push_back((事件编号, 发送者));

        if let Err(err) = self
            .客户端
            .publish(
                主题,
                QoS::AtLeastOnce,
                false,
                serde_json::to_vec(&事件内容)?,
            )
            .await
        {
            self.清理事件残留(事件编号);
            return Err(err.into());
        }

        let 结果 = match timeout(Duration::from_secs(15), receiver).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(_)) => Err(anyhow::anyhow!("MQTT QoS 1 acknowledgement channel closed")),
            Err(_) => Err(anyhow::anyhow!("MQTT QoS 1 acknowledgement timed out")),
        };
        if 结果.is_err() {
            // 注意：超时或通道关闭时，事件可能刚被登记进确认表，此处统一清理两侧。
            self.清理事件残留(事件编号);
        }
        结果
    }
}

/// 发件箱扫描节拍（秒）。
///
/// 说明：apalis 的 `Persisted` 在 fetch 到空批后会把 waker 挂起，只有两种情况会
/// 重新拉取——① 心跳定时器到期；② 收到 LISTEN/NOTIFY 推送。心跳间隔默认 30 秒，
/// 因此在没有 pubsub 的老配置下，扫描任务实际是「每 30 秒成批处理一次」，
/// 生产侧每 2 秒入队就会持续顶到背压阈值并刷告警。
/// 这里把「入队间隔」与「心跳周期」统一到同一节拍：空队列时最迟一个节拍就会被
/// 重新拉取，既不让告警重现，也不会像以前那样堆积无用任务行。
fn 发件箱扫描间隔() -> Duration {
    let 秒 = env::var("OUTBOX_SCAN_SECONDS")
        .ok()
        .and_then(|值| 值.trim().parse::<u64>().ok())
        .filter(|秒| (1..=60).contains(秒))
        .unwrap_or(2);
    Duration::from_secs(秒)
}

async fn 运行工作循环(数据库: PgPool, 消息代理: 消息发布器) -> Result<()> {
    PostgresStorage::<()>::setup(&数据库)
        .await
        .context("Apalis storage setup failed")?;
    let 扫描间隔 = 发件箱扫描间隔();
    // 孤儿判定窗口固定约 5 分钟，不随心跳变密而缩短，避免慢任务被误判为失联。
    let 漏跳次数 = (300 / 扫描间隔.as_secs().max(1)).max(2) as usize;
    let 存储后端 = PostgresStorage::<发件箱任务>::new(&数据库)
        .with_config(
            apalis_postgres::Config::default()
                .queue("renwu-outbox")
                .heartbeat_interval(扫描间隔)
                .missed_heartbeats(漏跳次数),
        )
        // 广播唤醒：apalis.jobs 的 AFTER INSERT 触发器会 pg_notify 到
        // apalis::job::insert，订阅后入队即可唤醒 worker，无需等下一个节拍。
        .with_pubsub();
    let 状态 = 工作者状态 {
        数据库: 数据库.clone(),
        消息代理,
    };
    let 工作者编号 = format!("renwu-outbox-worker-{}", Uuid::new_v4());
    let 工作者 = WorkerBuilder::new(工作者编号)
        .backend(存储后端)
        .data(状态.clone())
        .build(处理发件箱任务);
    let mut 入队存储 = PostgresStorage::<发件箱任务>::new(&数据库)
        .with_config(apalis_postgres::Config::default().queue("renwu-outbox"));
    // 入队去重：队列中已有待处理扫描任务时不再重复 push，避免单批处理超过
    // 调度间隔导致队列无限增长。阈值留有余量，正常消费速度下不会积压。
    const 最大待处理扫描数: usize = 3;
    // 告警节流：持续饱和时最多每 30 秒提示一次，其余轮次只计数，避免刷屏。
    const 告警间隔: Duration = Duration::from_secs(30);
    tokio::spawn(async move {
        let mut 上次告警: Option<Instant> = None;
        let mut 抑制次数: u64 = 0;
        loop {
            match 入队存储
                .list_tasks(&Filter {
                    status: Some(Status::Pending),
                    page: 1,
                    page_size: Some(最大待处理扫描数 as u32 + 1),
                })
                .await
            {
                Ok(待处理) if 待处理.len() > 最大待处理扫描数 => {
                    if 上次告警.is_none_or(|时刻: Instant| 时刻.elapsed() >= 告警间隔) {
                        warn!(
                            已有 = 待处理.len(),
                            已抑制轮次 = 抑制次数,
                            "outbox scan queue saturated; skipping enqueue"
                        );
                        上次告警 = Some(Instant::now());
                        抑制次数 = 0;
                    } else {
                        抑制次数 += 1;
                    }
                }
                Ok(_) => {
                    let 后台任务 = TaskBuilder::new(发件箱任务 {
                        事件编号: Uuid::nil(),
                    })
                    .build();
                    if let Err(err) = 入队存储.push_task(后台任务).await {
                        error!(error = %err, "failed to enqueue outbox scan");
                    }
                }
                Err(err) => {
                    error!(error = %err, "failed to inspect outbox scan queue");
                }
            }
            sleep(扫描间隔).await;
        }
    });
    info!(节拍秒 = 扫描间隔.as_secs(), "outbox worker started");
    工作者.run().await.context("Apalis worker stopped")?;
    Ok(())
}

pub(crate) async fn 启动(数据库: PgPool, 消息代理: 消息发布器) -> Result<()> {
    运行工作循环(数据库, 消息代理).await
}
