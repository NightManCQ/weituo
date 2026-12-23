//! 中转模式：把本机微信消息经由共生账号送到后端，再把主账号的回复送回微信。
//!
//! 线程分工：
//!   - 异步运行时（本文件）：登录、订阅 MQTT、轮询微信读取 MCP、上报消息、回报发送结果
//!   - 主线程（主程序.rs）：串行执行 UI 自动化发送
//!
//! 两者之间只走两条通道。UI 自动化必须只有一个线程在跑，
//! 因为它要独占微信窗口焦点，并发发送会互相抢剪贴板和焦点。

// 局部名字里带 MQTT 这类缩写，混排时会被 snake_case 检查拦下，这里按模块放行
#![allow(non_snake_case)]

use std::collections::{HashMap, HashSet};
use std::sync::mpsc as 标准通道;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rumqttc::{AsyncClient, Event, MqttOptions, Packet, QoS, Transport};
use serde_json::{json, Value};

use crate::媒体导出::媒体导出器;
use crate::微信读取::微信读取;
use crate::语音导出::语音导出器;
use crate::配置::{self, 运行配置};

/// 交给主线程发送的一条回复
#[derive(Clone)]
pub struct 回复任务 {
    pub 回复编号: String,
    pub 微信会话标识: String,
    pub 微信会话名称: String,
    pub 消息正文: String,
    /// 后端短窗口重投时置 true，需绕开「已分发过」去重重新执行
    pub 是重发: bool,
}

/// 主线程发完一条回复后的结果
pub struct 发送结果 {
    pub 回复编号: String,
    pub 微信会话标识: String,
    pub 消息正文: String,
    pub 成功: bool,
    pub 失败原因: Option<String>,
}

/// 每个微信会话的本地游标：上次看过的会话时间戳，以及后端已接收的最大 local_id
struct 会话游标 {
    上次时间戳: i64,
    最大序号: i64,
}

/// 本程序自己发出的消息，用来在下一轮轮询里识别回声
struct 已发出记录 {
    微信会话标识: String,
    消息正文: String,
    发出时刻秒: u64,
}

/// 后端连接状态。令牌是长期有效的，但仍保留重新登录能力，接口返回 401 时用它自愈。
struct 后端连接 {
    客户端: reqwest::Client,
    接口地址: String,
    账号: String,
    密码: String,
    访问令牌: String,
    用户编号: String,
}

impl 后端连接 {
    fn 新建(运行配置: &运行配置, 开发CA: Option<Vec<u8>>) -> Result<Self, String> {
        let 客户端 = 配置::构建异步客户端(开发CA.as_deref(), Duration::from_secs(20))?;
        Ok(后端连接 {
            客户端,
            接口地址: 运行配置.接口地址.trim_end_matches('/').to_owned(),
            账号: 运行配置.账号.trim().to_owned(),
            密码: 运行配置.密码.clone(),
            访问令牌: String::new(),
            用户编号: String::new(),
        })
    }

    fn 授权头(&self) -> String {
        format!("Bearer {}", self.访问令牌)
    }

    /// 登录并记下访问令牌与本账号编号。
    async fn 登录(&mut self) -> Result<(), String> {
        let 响应 = self
            .客户端
            .post(format!("{}/auth/login", self.接口地址))
            .json(&json!({"login_name": self.账号, "password": self.密码}))
            .send()
            .await
            .map_err(|错误| format!("登录请求失败: {错误}"))?;
        let 状态码 = 响应.status();
        let 文本 = 响应
            .text()
            .await
            .map_err(|错误| format!("读取登录响应失败: {错误}"))?;
        if !状态码.is_success() {
            return Err(format!("登录失败（{状态码}）: {文本}"));
        }
        let 报文: Value =
            serde_json::from_str(&文本).map_err(|错误| format!("解析登录响应失败: {错误}"))?;
        self.访问令牌 = 报文["数据"]["访问令牌"]
            .as_str()
            .ok_or_else(|| "登录响应里没有访问令牌".to_owned())?
            .to_owned();
        self.用户编号 = 报文["数据"]["用户"]["用户编号"]
            .as_str()
            .ok_or_else(|| "登录响应里没有用户编号".to_owned())?
            .to_owned();
        println!("[后端] 登录成功，账号={} 编号={}", self.账号, self.用户编号);
        Ok(())
    }

    /// 换取 MQTT 专用令牌。普通访问令牌里的订阅主题是签发那一刻的快照，
    /// 微信会话随时会新增，所以必须用刷新出来的令牌连接 broker。
    async fn 刷新消息令牌(&self) -> Result<String, String> {
        let 响应 = self
            .客户端
            .post(format!("{}/auth/mqtt-token", self.接口地址))
            .header("Authorization", self.授权头())
            .send()
            .await
            .map_err(|错误| format!("换取 MQTT 令牌失败: {错误}"))?;
        let 状态码 = 响应.status();
        let 文本 = 响应
            .text()
            .await
            .map_err(|错误| format!("读取 MQTT 令牌响应失败: {错误}"))?;
        if !状态码.is_success() {
            return Err(format!("换取 MQTT 令牌失败（{状态码}）: {文本}"));
        }
        let 报文: Value = serde_json::from_str(&文本)
            .map_err(|错误| format!("解析 MQTT 令牌响应失败: {错误}"))?;
        报文["数据"]["访问令牌"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| "MQTT 令牌响应里没有访问令牌".to_owned())
    }
}

fn 当前秒() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|时长| 时长.as_secs())
        .unwrap_or(0)
}

/// 这条消息是不是本程序刚发出去的（十分钟内、同会话、同正文）。
fn 是本程序刚发出的(标识: &str, 正文: &str, 已发出: &[已发出记录]) -> bool {
    let 现在 = 当前秒();
    已发出.iter().any(|记录| {
        记录.微信会话标识 == 标识
            && 记录.消息正文 == 正文
            && 现在.saturating_sub(记录.发出时刻秒) <= 600
    })
}

/// 上游要先从运行中的微信派生密钥才能读库。
/// 首次运行、或微信重新登录后都要刷新一次，否则读会话会报「Cannot access session.db」。
async fn 刷新微信密钥(读取: &mut 微信读取) -> Result<(), String> {
    读取
        .调用工具("wechat_status", json!({"refresh_keys": true}))
        .await
        .map(|_| ())
}

/// 一轮采集的结果：待上报的会话消息，以及这一轮看过哪些会话的哪个时间戳。
/// 时间戳要等上报成功后才推进，否则上报失败时这些消息就被漏掉了。
struct 一轮采集 {
    待上报: Vec<Value>,
    本轮时间戳: Vec<(String, i64)>,
}

/// 模拟模式的假数据状态：两个假联系人轮流产生新消息，累计到上限后停止，
/// 免得联调时无限往数据库里灌消息。
struct 模拟状态 {
    已生成条数: i64,
    条数上限: i64,
}

/// 模拟一轮微信读取：不碰微信，直接造一条新消息。
/// 字段与微信读取 MCP 的 wechat_get_messages 一致，所以上报链路完全复用。
fn 采集模拟一轮(模拟状态: &mut 模拟状态) -> 一轮采集 {
    if 模拟状态.已生成条数 >= 模拟状态.条数上限 {
        return 一轮采集 {
            待上报: Vec::new(),
            本轮时间戳: Vec::new(),
        };
    }

    const 假联系人: [(&str, &str); 2] = [
        ("wxid_moni_jia", "模拟联系人甲"),
        ("wxid_moni_yi", "模拟联系人乙"),
    ];
    let 轮次 = 模拟状态.已生成条数;
    模拟状态.已生成条数 += 1;
    let (标识, 名称) = 假联系人[(轮次 % 2) as usize];
    // 序号从 90 万起，不会和真实微信的 local_id 撞上
    let 序号 = 900_000 + 轮次;
    println!("[模拟] 产生第 {轮次} 条消息，来自「{名称}」");

    一轮采集 {
        待上报: vec![json!({
            "chat_id": 标识,
            "chat_name": 名称,
            "is_group": false,
            "messages": [{
                "local_id": 序号,
                "sender": 名称,
                "type": "text",
                "text": format!("模拟消息 {轮次}：你好，这是第 {轮次} 条模拟微信消息"),
                "timestamp": 当前秒() as i64
            }]
        })],
        本轮时间戳: Vec::new(),
    }
}

/// 从微信读取 MCP 采集一轮：先列会话，只对有变化的会话读消息。
/// 启动时静默建立游标：读一遍每个会话，把当前最大 local_id 和最后时间戳写进游标表，
/// 但不产生任何上报。这样启动后只上报「此后新来的消息」，不会把微信本地历史全量灌进后端。
///
/// 为什么需要：后端游标取自 `微信_消息.MAX(local_id)`，库被清空后游标归零；
/// 若中转启动时游标表也是空的，第一轮采集会把所有历史消息当成新消息全量上报。
/// 本函数在进入轮询前把游标顶到当前值，从源头掐断这个行为。
async fn 跳过历史建立游标(
    读取: &mut 微信读取,
    运行配置: &运行配置,
    游标表: &mut HashMap<String, 会话游标>,
    不可读会话: &mut HashSet<String>,
) -> Result<usize, String> {
    let 会话列表 = 读取
        .调用工具("wechat_list_sessions", json!({"limit": 100}))
        .await?;
    let 会话数组 = 会话列表["sessions"].as_array().cloned().unwrap_or_default();
    let mut 会话数 = 0;

    for 会话 in &会话数组 {
        let 标识 = 会话["chat_id"].as_str().unwrap_or("").to_owned();
        if 标识.is_empty() || 会话["is_group"].as_bool().unwrap_or(false) {
            continue;
        }
        if !运行配置.监听会话.is_empty() && !运行配置.监听会话.contains(&标识) {
            continue;
        }

        let 消息结果 = match 读取
            .调用工具(
                "wechat_get_messages",
                json!({"chat": 标识, "limit": 20, "include_media": false}),
            )
            .await
        {
            Ok(值) => 值,
            Err(错误) => {
                // 占位会话（公众号/折叠群）读不了，记一次后不再碰，跟采集逻辑一致
                不可读会话.insert(标识.clone());
                eprintln!("[启动跳过历史] 会话 {标识} 不可读，已跳过: {错误}");
                continue;
            }
        };
        let 消息数组 = 消息结果["messages"].as_array().cloned().unwrap_or_default();
        let 最大序号 = 消息数组
            .iter()
            .filter_map(|消息| 消息["local_id"].as_i64())
            .max()
            .unwrap_or(0);
        let 最后时间戳 = 会话["last_timestamp"].as_i64().unwrap_or(0);

        游标表.insert(
            标识,
            会话游标 {
                上次时间戳: 最后时间戳,
                最大序号,
            },
        );
        会话数 += 1;
    }
    Ok(会话数)
}

/// 上游消息类型 -> 中转上报的 (类型, 正文)。
/// 视频暂不支持中转，直接以文字消息告知对方，不进入媒体导出与占位降级流程。
fn 规范化消息(消息类型: &str, 正文: &str) -> Option<(&'static str, String)> {
    if 消息类型 == "video" {
        return Some(("text", "对方给你发了一个视频, 暂不支持视频消息".to_owned()));
    }
    // 只做文本、语音、图片；表情、文件、链接等先跳过
    let 上报类型: &'static str = match 消息类型 {
        "text" => "text",
        "voice" => "voice",
        "image" => "image",
        _ => return None,
    };
    let 正文 = 正文.trim();
    if 上报类型 == "text" && 正文.is_empty() {
        return None;
    }
    // 媒体消息的正文上游只给占位（「[语音消息]」「[图片]」），
    // 真正的文件由导出脚本在上报前补上；导出失败时前端按占位展示
    let 正文 = if 正文.is_empty() {
        match 上报类型 {
            "voice" => "[语音消息]",
            "image" => "[图片]",
            _ => "",
        }
        .to_owned()
    } else {
        正文.to_owned()
    };
    Some((上报类型, 正文))
}

///
/// 稳态下每轮只有一次列会话调用，只有真的来了消息才会去解密读取，
/// 这样监听全部会话也不会把成本放大到会话数量级。
async fn 采集微信一轮(
    读取: &mut 微信读取,
    运行配置: &运行配置,
    游标表: &mut HashMap<String, 会话游标>,
    已发出: &[已发出记录],
    不可读会话: &mut HashSet<String>,
) -> Result<一轮采集, String> {
    let 会话列表 = 读取
        .调用工具("wechat_list_sessions", json!({"limit": 100}))
        .await?;
    let 会话数组 = 会话列表["sessions"].as_array().cloned().unwrap_or_default();

    let mut 待上报 = Vec::new();
    let mut 本轮时间戳 = Vec::new();

    for 会话 in &会话数组 {
        let 标识 = 会话["chat_id"].as_str().unwrap_or("").to_owned();
        if 标识.is_empty() {
            continue;
        }
        // 群聊先不做，只处理私聊
        if 会话["is_group"].as_bool().unwrap_or(false) {
            continue;
        }
        if !运行配置.监听会话.is_empty() && !运行配置.监听会话.contains(&标识) {
            continue;
        }

        // 上游会把公众号占位会话列出来，但读它的消息会报 Chat not found。
        // 这类会话记一次就不再碰，否则一个坏会话会拖垮整轮采集。
        if 不可读会话.contains(&标识) {
            continue;
        }

        let 最后时间戳 = 会话["last_timestamp"].as_i64().unwrap_or(0);
        if let Some(游标) = 游标表.get(&标识) {
            // 会话没有新动静就不读，避免每轮都去解密
            if 游标.上次时间戳 >= 最后时间戳 {
                continue;
            }
        }

        let 消息结果 = match 读取
            .调用工具(
                "wechat_get_messages",
                json!({"chat": 标识, "limit": 20, "include_media": false}),
            )
            .await
        {
            Ok(值) => 值,
            Err(错误) => {
                不可读会话.insert(标识.clone());
                eprintln!("[轮询] 会话 {标识} 不可读，已跳过: {错误}");
                continue;
            }
        };
        let 消息数组 = 消息结果["messages"].as_array().cloned().unwrap_or_default();
        let 已接收最大序号 = 游标表.get(&标识).map(|游标| 游标.最大序号).unwrap_or(0);

        let mut 新消息 = Vec::new();
        for 消息 in &消息数组 {
            let 序号 = 消息["local_id"].as_i64().unwrap_or(0);
            if 序号 <= 已接收最大序号 {
                continue;
            }
            let 消息类型 = 消息["type"].as_str().unwrap_or("");
            let 原始正文 = 消息["text"].as_str().unwrap_or("");
            // 上游把自己发的消息显示成「我」，不回灌，否则回复发出去后
            // 下一轮又被当成新消息，形成回声循环
            if 消息["sender"].as_str().unwrap_or("") == "我" {
                continue;
            }
            if 消息类型 == "text"
                && (原始正文.trim().is_empty()
                    || 是本程序刚发出的(&标识, 原始正文.trim(), 已发出))
            {
                continue;
            }
            let Some((上报类型, 正文)) = 规范化消息(消息类型, 原始正文) else {
                continue;
            };
            // 私聊场景发送者就是对方本人，chat_id 即对方 wxid，终身不变。
            // 上游的 sender 是显示名（备注/昵称），改个名字就断链，不能用。
            // 只处理私聊（群聊在上面跳过），所以这里直接用标识当发送者身份。
            新消息.push(json!({
                "local_id": 序号,
                "sender": 标识,
                "type": 上报类型,
                "text": 正文,
                "timestamp": 消息["timestamp"].as_i64()
            }));
        }

        本轮时间戳.push((标识.clone(), 最后时间戳));
        if 新消息.is_empty() {
            continue;
        }
        待上报.push(json!({
            "chat_id": 标识,
            "chat_name": 会话["name"].as_str().unwrap_or(""),
            "is_group": false,
            "messages": 新消息
        }));
    }

    Ok(一轮采集 {
        待上报, 本轮时间戳
    })
}

/// 已上传媒体的缓存：会话标识 -> 消息序号 -> 后端媒体编号。
/// 只在这一轮进程内有效，够用且不落盘。
type 媒体缓存表 = HashMap<String, HashMap<i64, String>>;

/// 本机确实没有媒体文件、重试也不会成功的（会话标识, 消息序号）。
/// 这些消息降级为占位文本上报，避免一个缺失文件把整个会话永久卡住。
type 降级媒体表 = HashSet<(String, i64)>;
type 告警时刻表 = HashMap<String, u64>;
/// 可恢复失败的首次时刻：超过 30 分钟仍恢复不了就降级，避免永久卡住会话
type 重试起点表 = HashMap<(String, i64), u64>;
const 媒体降级宽限秒: u64 = 30 * 60;

/// 同一会话的媒体告警 30 秒内最多打印一次，避免持续抖动时刷屏。
fn 节流告警(会话: &str, 时刻表: &mut 告警时刻表, 内容: &str) {
    let 现在 = 当前秒();
    let 上次 = 时刻表.get(会话).copied().unwrap_or(0);
    if 现在.saturating_sub(上次) >= 30 {
        时刻表.insert(会话.to_owned(), 现在);
        eprintln!("{内容}");
    }
}

/// 记录一次可恢复失败；超过宽限期则转为降级，返回是否仍需暂缓该会话。
fn 记录可重试失败(
    标识: &str,
    序号: i64,
    原因: &str,
    重试起点: &mut 重试起点表,
    降级媒体: &mut 降级媒体表,
    告警时刻: &mut 告警时刻表,
) -> bool {
    let 键 = (标识.to_owned(), 序号);
    let 现在 = 当前秒();
    let 首次 = *重试起点.entry(键.clone()).or_insert(现在);
    if 现在.saturating_sub(首次) >= 媒体降级宽限秒 {
        重试起点.remove(&键);
        if 降级媒体.insert(键) {
            eprintln!(
                "[媒体] 会话={标识} 序号={序号} 导出持续失败超过 30 分钟，降级为占位文本上报: {原因}"
            );
        }
        return false;
    }
    节流告警(
        标识,
        告警时刻,
        &format!("[媒体] 会话={标识} 序号={序号} 导出失败（可重试）: {原因}"),
    );
    true
}

/// 把降级媒体改成占位文本，并清掉可能残留的 media_id。
fn 应用媒体降级(待上报: &mut [Value], 降级媒体: &降级媒体表) {
    for 会话 in 待上报.iter_mut() {
        let 标识 = 会话["chat_id"].as_str().unwrap_or("").to_owned();
        let Some(消息数组) = 会话["messages"].as_array_mut() else {
            continue;
        };
        for 消息 in 消息数组.iter_mut() {
            let Some(序号) = 消息["local_id"].as_i64() else {
                continue;
            };
            if !降级媒体.contains(&(标识.clone(), 序号)) {
                continue;
            }
            let 占位 = match 消息["type"].as_str().unwrap_or("") {
                "image" => "[图片（本机未下载）]",
                "video" => "[视频（本机未下载）]",
                "voice" => "[语音消息]",
                _ => continue,
            };
            消息["text"] = json!(占位);
            if let Some(对象) = 消息.as_object_mut() {
                对象.remove("media_id");
            }
        }
    }
}

/// 把消息缺的媒体补上：导出文件 → 上传拿媒体编号 → 写回消息体。
/// 可恢复的失败（脚本异常、上传失败）暂缓上报该会话并节流告警；
/// 本机确实没有文件的永久缺失降级为占位文本，让会话与游标正常推进。
/// 缓存按（会话标识, 消息序号）记住已上传的编号，同一批消息重报时直接复用，
/// 不会反复上传同一个文件。
async fn 补齐媒体(
    后端: &后端连接,
    语音导出器: &语音导出器,
    图片视频导出器: &媒体导出器,
    待上报: &mut [Value],
    媒体缓存: &mut 媒体缓存表,
    降级媒体: &mut 降级媒体表,
    告警时刻: &mut 告警时刻表,
    重试起点: &mut 重试起点表,
) -> HashSet<String> {
    let mut 未就绪会话 = HashSet::new();

    // 第一遍只读：按会话分别收集还缺音频的语音、还缺文件的图片视频
    let mut 待导出语音: Vec<(String, Vec<i64>)> = Vec::new();
    let mut 待导出图片视频: Vec<(String, Vec<i64>)> = Vec::new();
    for 会话 in 待上报.iter() {
        let 标识 = 会话["chat_id"].as_str().unwrap_or("").to_owned();
        if 标识.is_empty() {
            continue;
        }
        let 已缓存 = 媒体缓存.get(&标识);
        let mut 缺语音 = Vec::new();
        let mut 缺图片视频 = Vec::new();
        let 消息数组 = 会话["messages"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        for 消息 in 消息数组 {
            let Some(序号) = 消息["local_id"].as_i64() else {
                continue;
            };
            if 已缓存.is_some_and(|表| 表.contains_key(&序号))
                || 降级媒体.contains(&(标识.clone(), 序号))
            {
                continue;
            }
            match 消息["type"].as_str().unwrap_or("") {
                "voice" => 缺语音.push(序号),
                "image" | "video" => 缺图片视频.push(序号),
                _ => {}
            }
        }
        if !缺语音.is_empty() {
            待导出语音.push((标识.clone(), 缺语音));
        }
        if !缺图片视频.is_empty() {
            待导出图片视频.push((标识, 缺图片视频));
        }
    }

    // 语音：导出 WAV 后按音频上传
    for (标识, 序号列表) in 待导出语音 {
        match 语音导出器.导出(&标识, &序号列表).await {
            Ok(列表) => {
                let 成功序号: HashSet<i64> = 列表.iter().map(|条目| 条目.序号).collect();
                for 条目 in 列表 {
                    match 上传媒体(后端, &条目.路径, "audio/wav", 条目.时长秒).await
                    {
                        Ok(媒体编号) => {
                            媒体缓存
                                .entry(标识.clone())
                                .or_default()
                                .insert(条目.序号, 媒体编号);
                            // 传完就删本地临时文件
                            let _ = std::fs::remove_file(&条目.路径);
                        }
                        Err(错误) => 节流告警(
                            &标识,
                            告警时刻,
                            &format!("[语音] 上传失败 会话={标识} 序号={}: {错误}", 条目.序号),
                        ),
                    }
                }
                // 导出脚本没给出文件的语音：不阻塞会话，但记住不再重复尝试
                for 序号 in &序号列表 {
                    if !成功序号.contains(序号) {
                        降级媒体.insert((标识.clone(), *序号));
                        节流告警(
                            &标识,
                            告警时刻,
                            &format!("[语音] 会话={标识} 序号={序号} 本机没有这条语音，降级为占位文本上报"),
                        );
                    }
                }
            }
            Err(错误) => 节流告警(
                &标识,
                告警时刻,
                &format!("[语音] 导出失败 会话={标识}: {错误}"),
            ),
        }
    }

    // 图片与视频：导出后按各自的内容类型上传
    for (标识, 序号列表) in 待导出图片视频 {
        let 结果 = match 图片视频导出器.导出(&标识, &序号列表).await {
            Ok(结果) => 结果,
            Err(错误) => {
                for 序号 in &序号列表 {
                    if 记录可重试失败(
                        &标识,
                        *序号,
                        &错误,
                        重试起点,
                        降级媒体,
                        告警时刻,
                    ) {
                        未就绪会话.insert(标识.clone());
                    }
                }
                continue;
            }
        };
        for 失败 in 结果.失败 {
            if 失败.永久 {
                重试起点.remove(&(标识.clone(), 失败.序号));
                let 新降级 = 降级媒体.insert((标识.clone(), 失败.序号));
                if 新降级 {
                    eprintln!(
                        "[媒体] 会话={标识} 序号={} 媒体永久缺失，降级为占位文本上报: {}",
                        失败.序号, 失败.原因
                    );
                }
            } else if 记录可重试失败(
                &标识,
                失败.序号,
                &失败.原因,
                重试起点,
                降级媒体,
                告警时刻,
            ) {
                未就绪会话.insert(标识.clone());
            }
        }
        for 条目 in 结果.成功 {
            let 内容类型 = match 条目.类型.as_str() {
                "图片" => "image/jpeg",
                "视频" => "video/mp4",
                _ => {
                    eprintln!(
                        "[媒体] 导出类型不支持 会话={标识} 序号={} 类型={}",
                        条目.序号, 条目.类型
                    );
                    未就绪会话.insert(标识.clone());
                    continue;
                }
            };
            match 上传媒体(后端, &条目.路径, 内容类型, 条目.时长秒).await {
                Ok(媒体编号) => {
                    重试起点.remove(&(标识.clone(), 条目.序号));
                    媒体缓存
                        .entry(标识.clone())
                        .or_default()
                        .insert(条目.序号, 媒体编号);
                    let _ = std::fs::remove_file(&条目.路径);
                }
                Err(错误) => {
                    let 原因 = format!("上传失败（{}）: {错误}", 条目.类型);
                    if 记录可重试失败(
                        &标识,
                        条目.序号,
                        &原因,
                        重试起点,
                        降级媒体,
                        告警时刻,
                    ) {
                        未就绪会话.insert(标识.clone());
                    }
                }
            }
        }

        let 已缓存 = 媒体缓存.get(&标识);
        if 序号列表.iter().any(|序号| {
            !已缓存.is_some_and(|缓存| 缓存.contains_key(序号))
                && !降级媒体.contains(&(标识.clone(), *序号))
        }) {
            未就绪会话.insert(标识.clone());
        }
    }

    // 降级消息写占位文本；可恢复失败则从本轮移除，留待下轮重试
    应用媒体降级(待上报, 降级媒体);

    // 第二遍写回：给语音、图片、视频消息挂上媒体编号
    for 会话 in 待上报.iter_mut() {
        let 标识 = 会话["chat_id"].as_str().unwrap_or("").to_owned();
        let Some(缓存) = 媒体缓存.get(&标识) else {
            continue;
        };
        let Some(消息数组) = 会话["messages"].as_array_mut() else {
            continue;
        };
        for 消息 in 消息数组.iter_mut() {
            if !matches!(
                消息["type"].as_str().unwrap_or(""),
                "voice" | "image" | "video"
            ) {
                continue;
            }
            let Some(序号) = 消息["local_id"].as_i64() else {
                continue;
            };
            if let Some(媒体编号) = 缓存.get(&序号) {
                消息["media_id"] = json!(媒体编号);
            }
        }
    }

    未就绪会话
}

fn 移除媒体未就绪会话(采集: &mut 一轮采集, 未就绪会话: &HashSet<String>) {
    if 未就绪会话.is_empty() {
        return;
    }

    采集.待上报.retain(|会话| {
        let 标识 = 会话["chat_id"].as_str().unwrap_or_default();
        !未就绪会话.contains(标识)
    });
    采集
        .本轮时间戳
        .retain(|(标识, _)| !未就绪会话.contains(标识));
}

#[cfg(test)]
mod 中转测试 {
    use super::{一轮采集, 应用媒体降级, 规范化消息, 移除媒体未就绪会话};
    use serde_json::json;
    use std::collections::HashSet;

    #[test]
    fn 视频消息直接转成文字提示且不进入媒体导出() {
        let (类型, 正文) = 规范化消息("video", "[视频消息]").unwrap();
        assert_eq!(类型, "text");
        assert_eq!(正文, "对方给你发了一个视频, 暂不支持视频消息");

        assert!(规范化消息("emoji", "[表情]").is_none());
        assert!(规范化消息("text", "   ").is_none());

        let (类型, 正文) = 规范化消息("image", "").unwrap();
        assert_eq!(类型, "image");
        assert_eq!(正文, "[图片]");
        let (类型, 正文) = 规范化消息("text", "  你好  ").unwrap();
        assert_eq!(类型, "text");
        assert_eq!(正文, "你好");
    }

    #[test]
    fn 媒体未就绪只暂停对应会话及时间戳() {
        let mut 采集 = 一轮采集 {
            待上报: vec![
                json!({"chat_id": "媒体未就绪"}),
                json!({"chat_id": "媒体已就绪"}),
            ],
            本轮时间戳: vec![("媒体未就绪".to_owned(), 10), ("媒体已就绪".to_owned(), 20)],
        };
        let 未就绪会话 = HashSet::from(["媒体未就绪".to_owned()]);

        移除媒体未就绪会话(&mut 采集, &未就绪会话);

        assert_eq!(采集.待上报.len(), 1);
        assert_eq!(采集.待上报[0]["chat_id"].as_str(), Some("媒体已就绪"));
        assert_eq!(采集.本轮时间戳, vec![("媒体已就绪".to_owned(), 20)]);
    }

    #[test]
    fn 永久缺失的媒体降级为占位文本且不残留媒体编号() {
        let mut 待上报 = vec![json!({
            "chat_id": "wxid_a",
            "messages": [
                {"local_id": 2150, "type": "image", "text": "[图片]", "media_id": "旧编号"},
                {"local_id": 2151, "type": "video", "text": "[视频]"},
                {"local_id": 2152, "type": "image", "text": "[图片]", "media_id": "正常编号"}
            ]
        })];
        let 降级媒体 = HashSet::from([
            ("wxid_a".to_owned(), 2150),
            ("wxid_a".to_owned(), 2151),
        ]);

        应用媒体降级(&mut 待上报, &降级媒体);

        let 消息 = 待上报[0]["messages"].as_array().unwrap();
        assert_eq!(消息[0]["text"], "[图片（本机未下载）]");
        assert!(消息[0].get("media_id").is_none());
        assert_eq!(消息[1]["text"], "[视频（本机未下载）]");
        assert_eq!(消息[2]["text"], "[图片]");
        assert_eq!(消息[2]["media_id"], "正常编号");
    }
}

/// 上传一个媒体文件，返回后端分配的媒体编号。
/// 内容类型决定后端识别的媒体类别（音频 / 图片 / 视频），时长秒对视频才有意义。
async fn 上传媒体(
    后端: &后端连接,
    路径: &str,
    内容类型: &str,
    时长秒: f64,
) -> Result<String, String> {
    let 字节 = tokio::fs::read(路径)
        .await
        .map_err(|错误| format!("读取媒体文件失败: {错误}"))?;
    let 响应 = 后端
        .客户端
        .post(format!("{}/media", 后端.接口地址))
        .header("Authorization", 后端.授权头())
        .header("Content-Type", 内容类型)
        .query(&[("时长秒", 时长秒)])
        .body(字节)
        .send()
        .await
        .map_err(|错误| format!("上传媒体失败: {错误}"))?;
    let 状态码 = 响应.status();
    let 文本 = 响应
        .text()
        .await
        .map_err(|错误| format!("读取上传响应失败: {错误}"))?;
    if !状态码.is_success() {
        return Err(format!("上传媒体失败（{状态码}）: {文本}"));
    }
    let 报文: Value =
        serde_json::from_str(&文本).map_err(|错误| format!("解析上传响应失败: {错误}"))?;
    报文["数据"]["媒体编号"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| "上传响应里没有媒体编号".to_owned())
}

/// 上报这一轮采到的消息，成功后才推进游标。
async fn 上报并推进游标(
    后端: &mut 后端连接,
    mut 采集: 一轮采集,
    游标表: &mut HashMap<String, 会话游标>,
    已发出: &mut Vec<已发出记录>,
    导出器: &语音导出器,
    图片视频导出器: &媒体导出器,
    媒体缓存: &mut 媒体缓存表,
    降级媒体: &mut 降级媒体表,
    告警时刻: &mut 告警时刻表,
    重试起点: &mut 重试起点表,
) -> Result<(), String> {
    if !采集.待上报.is_empty() {
        // 图片或视频暂时未补齐时只暂停对应会话，其它会话仍可继续上报。
        let 未就绪会话 = 补齐媒体(
            后端,
            导出器,
            图片视频导出器,
            &mut 采集.待上报,
            媒体缓存,
            降级媒体,
            告警时刻,
            重试起点,
        )
        .await;
        移除媒体未就绪会话(&mut 采集, &未就绪会话);
    }

    if !采集.待上报.is_empty() {
        let 响应 = 后端
            .客户端
            .post(format!("{}/wechat/messages", 后端.接口地址))
            .header("Authorization", 后端.授权头())
            .json(&json!({"conversations": 采集.待上报}))
            .send()
            .await
            .map_err(|错误| format!("上报微信消息失败: {错误}"))?;
        let 状态码 = 响应.status();
        let 文本 = 响应
            .text()
            .await
            .map_err(|错误| format!("读取上报响应失败: {错误}"))?;
        if 状态码.as_u16() == 401 {
            后端.登录().await?;
            return Err("访问令牌已失效，已重新登录，下一轮重试".to_owned());
        }
        if !状态码.is_success() {
            return Err(format!("上报微信消息失败（{状态码}）: {文本}"));
        }
        let 报文: Value =
            serde_json::from_str(&文本).map_err(|错误| format!("解析上报响应失败: {错误}"))?;
        println!("[上报] 新增 {} 条", 报文["数据"]["新增条数"]);
        // 游标以后端返回的真实最大值为准：这一批全是重复消息时也能继续往前推
        for 游标 in 报文["数据"]["会话游标"]
            .as_array()
            .cloned()
            .unwrap_or_default()
        {
            let 标识 = 游标["微信会话标识"].as_str().unwrap_or("").to_owned();
            if 标识.is_empty() {
                continue;
            }
            let 条目 = 游标表.entry(标识).or_insert(会话游标 {
                上次时间戳: 0,
                最大序号: 0,
            });
            条目.最大序号 = 条目
                .最大序号
                .max(游标["已接收最大序号"].as_i64().unwrap_or(0));
        }
    }

    // 上报成功后才推进时间戳：失败时下一轮要重读，不能把消息漏掉
    for (标识, 时间戳) in 采集.本轮时间戳 {
        let 条目 = 游标表.entry(标识).or_insert(会话游标 {
            上次时间戳: 0,
            最大序号: 0,
        });
        条目.上次时间戳 = 时间戳;
    }

    // 过期记录及时清掉，避免无限增长
    let 现在 = 当前秒();
    已发出.retain(|记录| 现在.saturating_sub(记录.发出时刻秒) <= 600);
    Ok(())
}

/// 把主线程的发送结果回报给后端。发送失败必须回报，
/// 否则「点了回复但微信没发出去」会被主人当成成功。
///
/// 这是独立任务：自己建连接、自己登录、自己上报，绝不能放进主 select 循环。
/// 微信有焦点时 MCP 读库会变慢，`采集微信一轮` 会长时间占住 select 的轮询分支；
/// 回执若也在 select 里 await，就会被饿死——消息发出去了，状态却一直卡「待发送」，
/// 直到微信失焦、轮询分支让出才补报。独立任务不受轮询阻塞影响。
async fn 独立上报回执(
    接口地址: String, 账号: String, 密码: String, 结果: 发送结果, 开发CA: Option<Vec<u8>>
) {
    let 客户端 = match 配置::构建异步客户端(开发CA.as_deref(), Duration::from_secs(20)) {
        Ok(客户端) => 客户端,
        Err(错误) => {
            eprintln!("[回执] 创建客户端失败: {错误}");
            return;
        }
    };
    let 接口地址 = 接口地址.trim_end_matches('/').to_owned();

    // 回执令牌独立管理：主循环的令牌会随 401 重登变化，这里自己登录一次即可。
    let 登录响应 = 客户端
        .post(format!("{接口地址}/auth/login"))
        .json(&json!({"login_name": 账号, "password": 密码}))
        .send()
        .await;
    let 登录响应 = match 登录响应 {
        Ok(响应) => 响应,
        Err(错误) => {
            eprintln!("[回执] 登录失败: {错误}");
            return;
        }
    };
    let 登录报文: Value = match 登录响应.json().await {
        Ok(报文) => 报文,
        Err(错误) => {
            eprintln!("[回执] 解析登录响应失败: {错误}");
            return;
        }
    };
    let 令牌 = match 登录报文["数据"]["访问令牌"].as_str() {
        Some(令牌) => 令牌.to_owned(),
        None => {
            eprintln!("[回执] 登录响应里没有访问令牌");
            return;
        }
    };

    let 响应 = 客户端
        .post(format!(
            "{接口地址}/wechat/replies/{}/result",
            结果.回复编号
        ))
        .header("Authorization", format!("Bearer {令牌}"))
        .json(&json!({"success": 结果.成功, "error": 结果.失败原因}))
        .send()
        .await;
    match 响应 {
        Ok(响应) if 响应.status().is_success() => {
            println!("[回执] 已上报 {}（成功={}）", 结果.回复编号, 结果.成功);
        }
        Ok(响应) => {
            let 状态码 = 响应.status();
            let 文本 = 响应.text().await.unwrap_or_default();
            eprintln!("[回执] 上报失败（{状态码}）: {文本}");
        }
        Err(错误) => eprintln!("[回执] 上报失败: {错误}"),
    }
}

/// 拉取待发送的回复。MQTT 期间漏掉的事件靠它补上：
/// 后端发件箱收到 PUBACK 就算投递成功，客户端不在线时不会重投。
async fn 拉取待发回复(后端: &后端连接) -> Result<Vec<回复任务>, String> {
    let 响应 = 后端
        .客户端
        .get(format!("{}/wechat/pending-replies", 后端.接口地址))
        .header("Authorization", 后端.授权头())
        .send()
        .await
        .map_err(|错误| format!("拉取待发回复失败: {错误}"))?;
    let 状态码 = 响应.status();
    let 文本 = 响应
        .text()
        .await
        .map_err(|错误| format!("读取待发回复失败: {错误}"))?;
    if !状态码.is_success() {
        return Err(format!("拉取待发回复失败（{状态码}）: {文本}"));
    }
    let 报文: Value =
        serde_json::from_str(&文本).map_err(|错误| format!("解析待发回复失败: {错误}"))?;

    let mut 任务列表 = Vec::new();
    for 条目 in 报文["数据"].as_array().cloned().unwrap_or_default() {
        let 回复编号 = 条目["回复编号"].as_str().unwrap_or("").to_owned();
        if 回复编号.is_empty() {
            continue;
        }
        任务列表.push(回复任务 {
            回复编号,
            微信会话标识: 条目["微信会话标识"].as_str().unwrap_or("").to_owned(),
            微信会话名称: 条目["微信会话名称"].as_str().unwrap_or("").to_owned(),
            消息正文: 条目["消息正文"].as_str().unwrap_or("").to_owned(),
            // 兜底拉取只补首次分发，不主动触发重发
            是重发: false,
        });
    }
    Ok(任务列表)
}

/// 把一条回复交给主线程。同一条回复可能既从 MQTT 到达、又出现在兜底拉取里，
/// 这里按回复编号去重，避免同一条回复在微信里发两遍。
/// 后端明确标记「是重发」的指令绕过去重、重新注册并分发。
/// 返回是否成功分发；false 时调用方需上报失败回执，避免前端卡在「发送中」。
fn 分发回复任务(
    任务: 回复任务,
    已分发编号: &mut HashSet<String>,
    回复发送端: &标准通道::Sender<回复任务>,
    跳过结果发送端: &tokio::sync::mpsc::UnboundedSender<发送结果>,
) {
    if 任务.回复编号.is_empty() {
        return;
    }
    if !任务.是重发 && !已分发编号.insert(任务.回复编号.clone()) {
        // 正常去重（MQTT 与兜底拉取指向同一批指令），首次分发会正常回执，
        // 这里不能报失败，否则会把正在发送中的消息误判成失败。
        println!("[回复] {} 已分发过，跳过", 任务.回复编号);
        return;
    }
    // 重发覆盖旧键，随后的兜底拉取不会把同一批指令再发一遍
    if 任务.是重发 {
        println!("[回复] {} 是重发，绕过去重重试", 任务.回复编号);
        已分发编号.insert(任务.回复编号.clone());
    }
    // 集合只用于短期去重，涨到一定规模就清空一次（那时的条目早已回报完成）
    if 已分发编号.len() > 2000 {
        已分发编号.clear();
    }
    if 回复发送端.send(任务.clone()).is_err() {
        eprintln!("[回复] 主线程已退出，回复无法发送");
        上报跳过结果(跳过结果发送端, 任务);
    }
}

/// 跳过或分发失败时也必须回报失败，否则后端停留在「待发送」，前端一直转圈
fn 上报跳过结果(
    发送端: &tokio::sync::mpsc::UnboundedSender<发送结果>, 任务: 回复任务
) {
    let _ = 发送端.send(发送结果 {
        回复编号: 任务.回复编号,
        微信会话标识: 任务.微信会话标识,
        消息正文: 任务.消息正文,
        成功: false,
        失败原因: Some("中转跳过执行（回复已分发过或主线程已退出）".into()),
    });
}

/// 按 MQTT 地址构造 rumqttc 连接选项，支持原生 mqtt:// 与 mqtts://（ssl:// 同义）。
/// 开发环境加载 CA证书路径 指定的自签 CA；生产留空则使用系统根证书。
fn 构造MQTT选项(
    地址: &str,
    客户端编号: String,
    开发CA: Option<&[u8]>,
) -> Result<MqttOptions, String> {
    let (协议, 剩余) = 地址
        .split_once("://")
        .ok_or_else(|| format!("MQTT地址 必须包含协议前缀（mqtt:// 或 mqtts://）: {地址}"))?;
    let 协议 = 协议.trim().to_ascii_lowercase();
    let (主机端口, _) = 剩余.split_once('/').unwrap_or((剩余, ""));
    let mut 片段 = 主机端口.split(':');
    let 主机 = 片段.next().unwrap_or("").trim().to_owned();
    let 使用TLS = matches!(协议.as_str(), "mqtts" | "ssl");
    let 默认端口 = if 使用TLS { 8883 } else { 1883 };
    let 端口 = 片段
        .next()
        .and_then(|值| 值.trim().parse::<u16>().ok())
        .unwrap_or(默认端口);
    if 主机.is_empty() {
        return Err(format!("MQTT地址 无法解析: {地址}"));
    }
    if matches!(协议.as_str(), "ws" | "wss") {
        return Err(format!("Windows 中转使用原生 MQTT，请填 mqtt:// 或 mqtts://，当前为: {地址}"));
    }
    let mut 选项 = MqttOptions::new(客户端编号, 主机, 端口);
    if 使用TLS {
        let TLS配置 = 配置::构建TLS客户端配置(开发CA)?;
        选项.set_transport(Transport::tls_with_config(TLS配置.into()));
    }
    Ok(选项)
}

/// 中转主循环。返回即表示中转停止。
pub async fn 启动中转(
    运行配置: 运行配置,
    回复发送端: 标准通道::Sender<回复任务>,
    结果接收端: 标准通道::Receiver<发送结果>,
) -> Result<(), String> {
    let mcp目录 = 配置::解析相对路径(&运行配置.MCP目录)
        .to_string_lossy()
        .to_string();
    // Python 由客户机自行安装：纯命令名交给系统 PATH 查找，
    // 只有显式写了路径才按程序目录/工作目录解析。
    let python路径 = if 运行配置.Python路径.contains(std::path::MAIN_SEPARATOR)
        || 运行配置.Python路径.contains('/')
    {
        配置::解析相对路径(&运行配置.Python路径)
            .to_string_lossy()
            .to_string()
    } else {
        运行配置.Python路径.clone()
    };
    // 数据目录相对 MCP 目录解析：它可能还不存在（首次运行由 MCP 自己创建），
    // 所以不能走「先看存不存在」的路径推断，否则会被错判成程序目录
    let mcp数据目录 = match &运行配置.MCP数据目录 {
        Some(值) if std::path::Path::new(值).is_absolute() => 值.clone(),
        Some(值) => std::path::Path::new(&mcp目录)
            .join(值)
            .to_string_lossy()
            .to_string(),
        None => std::path::Path::new(&mcp目录)
            .join(".mcp_data")
            .to_string_lossy()
            .to_string(),
    };

    // 开发自签 CA 只读一次，HTTP 与 MQTT 共用同一份信任根；生产留空则不加载任何证书
    let 开发CA = 配置::读取开发CA(运行配置.CA证书路径.as_deref())?;
    let mut 后端 = 后端连接::新建(&运行配置, 开发CA.clone())?;
    后端.登录().await?;
    let MQTT令牌 = 后端.刷新消息令牌().await?;

    // 模拟模式不启动微信读取 MCP，也不碰微信窗口，只造假消息
    // 微信进程编号：上游自己看不到微信进程时，本程序用窗口枚举找到并通过 --pid 指定
    let mut 微信进程编号: Option<u32> = None;
    let mut 读取 = if 运行配置.模拟微信消息 {
        println!("[模拟] 已开启模拟微信消息：不启动微信读取 MCP，改用假消息");
        None
    } else {
        // 先按上游默认方式启动（它自己用 tasklist 找微信进程）
        let mut 新读取 =
            微信读取::启动(&python路径, &mcp目录, Some(mcp数据目录.as_str()), None).await?;
        println!("[MCP] 微信读取已启动，目录={mcp目录}");

        // 自检：上游能不能看到微信进程、数据库解锁了没有
        let 状态 = 新读取.调用工具("wechat_status", json!({})).await;
        let (可见进程数, 已解锁库数) = match &状态 {
            Ok(值) => (
                值["running_wechat_pids"]
                    .as_array()
                    .map(|数组| 数组.len())
                    .unwrap_or(0),
                值["databases_unlocked"].as_u64().unwrap_or(0),
            ),
            Err(错误) => {
                eprintln!("[MCP] 查询状态失败: {错误}");
                (0, 0)
            }
        };
        println!("[MCP] 上游看到的微信进程数={可见进程数} 已解锁数据库数={已解锁库数}");

        // 上游看不到微信进程时，用本程序自己的窗口枚举找到微信主窗进程，
        // 带上 --pid 重启上游，让它跳过 tasklist 直接扫这个进程
        if 可见进程数 == 0 {
            match crate::查找微信主进程编号() {
                Some(进程编号) => {
                    println!("[MCP] 上游看不到微信进程，改用本机检测到的主窗进程 {进程编号} 重启");
                    let 带编号 = 微信读取::启动(
                        &python路径,
                        &mcp目录,
                        Some(mcp数据目录.as_str()),
                        Some(进程编号),
                    )
                    .await?;
                    新读取.关闭().await;
                    新读取 = 带编号;
                    微信进程编号 = Some(进程编号);
                }
                None => eprintln!("[MCP] 本机也没找到微信主窗口，微信可能没启动或没登录"),
            }
        }

        // 数据库已经解锁就不要再动密钥：强制刷新反而可能把能用的状态弄坏
        if 已解锁库数 > 0 {
            println!("[MCP] 数据库已解锁，无需重新派生密钥");
        } else {
            // 启动时先刷一次密钥：微信刚登录、或换了账号时都必须派生一次
            match 刷新微信密钥(&mut 新读取).await {
                Ok(_) => println!("[MCP] 微信密钥已就绪"),
                Err(错误) => eprintln!(
                    "[MCP] 初始化微信密钥失败（稍后轮询会重试）: {错误}\n       \
                     如果这里一直失败，多半是微信以管理员身份运行，本程序读不到它的内存，请用管理员终端启动"
                ),
            }
        }
        Some(新读取)
    };
    // 读会话报「Cannot access session.db」时按需再刷，60 秒内不重复刷
    let mut 上次刷新密钥时刻 = 当前秒();
    let mut 模拟状态 = 模拟状态 {
        已生成条数: 0,
        条数上限: 20,
    };

    // 订阅 w/{用户编号}：下行回复走这个主题，载荷里带会话编号，
    // 所以一个主题足够，不需要按微信会话拆主题
    let mut 选项 = 构造MQTT选项(
        &运行配置.MQTT地址,
        format!("微信自动回复-{}", 后端.用户编号),
        开发CA.as_deref(),
    )?;
    选项.set_credentials(后端.用户编号.clone(), MQTT令牌);
    选项.set_keep_alive(Duration::from_secs(30));
    选项.set_clean_session(true);
    let (MQTT客户端, mut 事件循环) = AsyncClient::new(选项, 10);

    let (回复任务发送端, mut 回复任务接收端) = tokio::sync::mpsc::unbounded_channel::<回复任务>();
    tokio::spawn(async move {
        loop {
            match 事件循环.poll().await {
                Ok(事件) => {
                    let Event::Incoming(Packet::Publish(发布)) = 事件 else {
                        // 打印连接、订阅、断开等生命周期事件，方便排查「连不上 / 被踢下线」这类问题
                        eprintln!("[MQTT事件] {事件:?}");
                        continue;
                    };
                    let 文本 = String::from_utf8_lossy(&发布.payload).to_string();
                    let Ok(报文) = serde_json::from_str::<Value>(&文本) else {
                        continue;
                    };
                    if 报文["事件类型"] != "微信回复已创建" {
                        continue;
                    }
                    let 数据 = &报文["数据"];
                    let 任务 = 回复任务 {
                        回复编号: 数据["回复编号"].as_str().unwrap_or("").to_owned(),
                        微信会话标识: 数据["微信会话标识"].as_str().unwrap_or("").to_owned(),
                        微信会话名称: 数据["微信会话名称"].as_str().unwrap_or("").to_owned(),
                        消息正文: 数据["消息正文"].as_str().unwrap_or("").to_owned(),
                        是重发: 数据["是重发"].as_bool().unwrap_or(false),
                    };
                    if 任务.回复编号.is_empty() {
                        continue;
                    }
                    let _ = 回复任务发送端.send(任务);
                }
                Err(错误) => {
                    eprintln!("[MQTT] 连接异常，5 秒后重试: {错误}");
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
            }
        }
    });

    let 微信中转主题 = format!("w/{}", 后端.用户编号);
    MQTT客户端
        .subscribe(&微信中转主题, QoS::AtLeastOnce)
        .await
        .map_err(|错误| format!("订阅 {微信中转主题} 失败: {错误}"))?;
    println!("[MQTT] 已订阅 {微信中转主题}");

    // 主线程的发送结果走标准通道，这里用阻塞任务转成异步通道再参与 select
    let (异步结果发送端, mut 异步结果接收端) = tokio::sync::mpsc::unbounded_channel::<发送结果>();
    let 跳过结果发送端 = 异步结果发送端.clone();
    tokio::task::spawn_blocking(move || {
        while let Ok(结果) = 结果接收端.recv() {
            if 异步结果发送端.send(结果).is_err() {
                break;
            }
        }
    });

    let mut 游标表: HashMap<String, 会话游标> = HashMap::new();
    let mut 已发出: Vec<已发出记录> = Vec::new();
    let mut 已分发编号: HashSet<String> = HashSet::new();
    let mut 不可读会话: HashSet<String> = HashSet::new();
    // 语音导出器、图片视频导出器与「已上传媒体」缓存：只在这一轮进程内有效，够用且不落盘
    let 导出器 = 语音导出器::新建(&python路径, &mcp目录, &mcp数据目录, 微信进程编号);
    let 图片视频导出器 = 媒体导出器::新建(&python路径, &mcp目录, &mcp数据目录, 微信进程编号);
    let mut 媒体缓存: 媒体缓存表 = HashMap::new();
    let mut 降级媒体: 降级媒体表 = HashSet::new();
    let mut 告警时刻: 告警时刻表 = HashMap::new();
    let mut 重试起点: 重试起点表 = HashMap::new();

    // 启动跳过历史：先把游标顶到各会话当前值，避免把微信本地历史全量上报。
    // 只在真实模式调用；模拟模式没有历史概念，且 MCP 未启动。
    if 运行配置.启动时跳过历史 && !运行配置.模拟微信消息 {
        if let Some(读取实例) = 读取.as_mut() {
            match 跳过历史建立游标(读取实例, &运行配置, &mut 游标表, &mut 不可读会话).await
            {
                Ok(会话数) => {
                    println!("[启动] 已跳过 {会话数} 个会话的历史消息，只上报此后新消息")
                }
                Err(错误) => eprintln!("[启动] 跳过历史失败（可能全量上报）: {错误}"),
            }
        }
    } else if !运行配置.启动时跳过历史 {
        println!("[启动] 已关闭「启动时跳过历史」，将上报全部历史消息");
    }

    // 启动时先补一次待发回复，覆盖「程序停机期间主人回复过」的情况
    match 拉取待发回复(&后端).await {
        Ok(任务列表) => {
            for 任务 in 任务列表 {
                分发回复任务(任务, &mut 已分发编号, &回复发送端, &跳过结果发送端);
            }
        }
        Err(错误) => eprintln!("[兜底] {错误}"),
    }

    let mut 轮询计时 = tokio::time::interval(Duration::from_secs(运行配置.刷新间隔秒));
    let mut 兜底计时 = tokio::time::interval(Duration::from_secs(60));
    let mut 轮询轮次: u64 = 0;
    loop {
        tokio::select! {
            _ = 轮询计时.tick() => {
                轮询轮次 += 1;
                let 开始时刻 = std::time::Instant::now();
                eprintln!("[轮询] 开始第 {轮询轮次} 轮消息采集（每 {} 秒触发一次）", 运行配置.刷新间隔秒);
                let 采集结果 = if 运行配置.模拟微信消息 {
                    Ok(采集模拟一轮(&mut 模拟状态))
                } else if let Some(读取实例) = 读取.as_mut() {
                    采集微信一轮(读取实例, &运行配置, &mut 游标表, &已发出, &mut 不可读会话)
                        .await
                } else {
                    Err("微信读取未启动".to_owned())
                };

                match 采集结果 {
                    Ok(采集) => {
                        if let Err(错误) = 上报并推进游标(
                            &mut 后端,
                            采集,
                            &mut 游标表,
                            &mut 已发出,
                            &导出器,
                            &图片视频导出器,
                            &mut 媒体缓存,
                            &mut 降级媒体,
                            &mut 告警时刻,
                            &mut 重试起点,
                        )
                        .await
                        {
                            eprintln!("[上报] {错误}");
                        }
                    }
                    Err(错误) => {
                        eprintln!("[轮询] {错误}");
                        if 错误.contains("进程已退出") {
                            // 子进程没了就重启一个，否则后面每一轮都会失败
                            match 微信读取::启动(
                                &python路径,
                                &mcp目录,
                                Some(mcp数据目录.as_str()),
                                微信进程编号,
                            )
                            .await
                            {
                                Ok(新读取) => {
                                    if let Some(旧读取) = 读取.replace(新读取) {
                                        旧读取.关闭().await;
                                    }
                                    println!("[MCP] 已重启");
                                }
                                Err(重启错误) => eprintln!("[MCP] 重启失败: {重启错误}"),
                            }
                        } else if 错误.contains("Cannot access session.db")
                            && 当前秒().saturating_sub(上次刷新密钥时刻) > 60
                        {
                            // 微信重新登录过，密钥失效了，刷新一次再继续
                            上次刷新密钥时刻 = 当前秒();
                            if let Some(读取实例) = 读取.as_mut() {
                                match 刷新微信密钥(读取实例).await {
                                    Ok(_) => println!("[MCP] 微信密钥已刷新"),
                                    Err(刷新错误) => eprintln!("[MCP] 刷新微信密钥失败: {刷新错误}"),
                                }
                            }
                        }
                    }
                }
                eprintln!(
                    "[轮询] 结束第 {轮询轮次} 轮消息采集，耗时 {} 毫秒",
                    开始时刻.elapsed().as_millis()
                );
            }
            Some(任务) = 回复任务接收端.recv() => {
                分发回复任务(任务, &mut 已分发编号, &回复发送端, &跳过结果发送端);
            }
            Some(结果) = 异步结果接收端.recv() => {
                if 结果.成功 {
                    已发出.push(已发出记录 {
                        微信会话标识: 结果.微信会话标识.clone(),
                        消息正文: 结果.消息正文.clone(),
                        发出时刻秒: 当前秒(),
                    });
                }
                // 回执上报交给独立任务，不占 select 循环。
                // 否则微信有焦点时 MCP 读库慢，轮询分支会长时间占住 select，
                // 回执被饿死，前端状态卡在「发送中」直到微信失焦才补报。
                tokio::spawn(独立上报回执(
                    运行配置.接口地址.clone(),
                    运行配置.账号.clone(),
                    运行配置.密码.clone(),
                    结果,
                    开发CA.clone(),
                ));
            }
            _ = 兜底计时.tick() => {
                match 拉取待发回复(&后端).await {
                    Ok(任务列表) => {
                        for 任务 in 任务列表 {
                            分发回复任务(任务, &mut 已分发编号, &回复发送端, &跳过结果发送端);
                        }
                    }
                    Err(错误) => eprintln!("[兜底] {错误}"),
                }
            }
        }
    }
}
