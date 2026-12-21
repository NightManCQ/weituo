-- 微信中转域：把本机微信消息经由共生账号中转到主账号，并支持主账号回复。
-- 三张表分别是：链路（主账号↔共生账号的绑定关系）、微信会话（一个微信 chat_id 一条）、
-- 微信消息（local_id 幂等，挡住轮询重读）。
-- 全部为新增表，不改动任何既有表结构。

CREATE TABLE IF NOT EXISTS "微信_链路" (
    "链路编号" uuid PRIMARY KEY,
    -- 一个主账号只绑定一条链路，一个共生账号也只服务一条链路
    "主账号编号" uuid NOT NULL UNIQUE REFERENCES "系统_用户" ("用户编号") ON DELETE CASCADE,
    "共生账号编号" uuid NOT NULL UNIQUE REFERENCES "系统_用户" ("用户编号") ON DELETE CASCADE,
    "链路状态" text NOT NULL DEFAULT '正常'
        CHECK ("链路状态" IN ('正常', '停用')),
    "创建时间" timestamptz NOT NULL DEFAULT now(),
    CHECK ("主账号编号" <> "共生账号编号")
);

CREATE TABLE IF NOT EXISTS "微信_会话" (
    "会话编号" uuid PRIMARY KEY,
    "链路编号" uuid NOT NULL REFERENCES "微信_链路" ("链路编号") ON DELETE CASCADE,
    -- 微信侧的会话标识：私聊是 wxid_xxx，群聊是 xxx@chatroom
    "微信会话标识" text NOT NULL,
    -- 微信侧的显示名（备注/昵称/群名），回复时要靠它搜索切会话
    "微信会话名称" text NOT NULL,
    "是否群聊" boolean NOT NULL DEFAULT false,
    "最近消息" text,
    "最近消息时间" timestamptz,
    "创建时间" timestamptz NOT NULL DEFAULT now(),
    UNIQUE ("链路编号", "微信会话标识")
);

-- 会话列表按链路取「最近有消息的会话」，这条索引直接支撑查询
CREATE INDEX IF NOT EXISTS "微信_会话_链路_最近消息时间_idx"
    ON "微信_会话" ("链路编号", "最近消息时间" DESC NULLS LAST);

CREATE TABLE IF NOT EXISTS "微信_消息" (
    "消息编号" uuid PRIMARY KEY,
    "会话编号" uuid NOT NULL REFERENCES "微信_会话" ("会话编号") ON DELETE CASCADE,
    -- 微信来信：微信侧读到的消息；主人回复：主账号在 App 里提交的回复
    "方向" text NOT NULL CHECK ("方向" IN ('微信来信', '主人回复')),
    -- 微信 local_id，单调递增，用作幂等键与排序键；主人回复为空
    "微信消息序号" bigint,
    "发送者" text NOT NULL DEFAULT '',
    "消息类型" text NOT NULL DEFAULT 'text',
    "消息正文" text NOT NULL CHECK (char_length(btrim("消息正文")) BETWEEN 1 AND 4000),
    -- 主账号提交回复时带的前端去重编号；微信来信为空
    "客户端消息编号" text,
    -- 微信来信落库即「已送达」；主人回复从「待发送」开始，由共生账号回执推进
    "投递状态" text NOT NULL DEFAULT '已送达'
        CHECK ("投递状态" IN ('已送达', '待发送', '已发送', '发送失败')),
    "失败原因" text,
    "创建时间" timestamptz NOT NULL DEFAULT now(),
    -- 同一条微信消息重复上报时命中唯一约束，不会产生第二条记录与第二个事件
    UNIQUE ("会话编号", "微信消息序号"),
    UNIQUE ("会话编号", "客户端消息编号")
);

CREATE INDEX IF NOT EXISTS "微信_消息_会话时间_idx"
    ON "微信_消息" ("会话编号", "创建时间" DESC, "消息编号" DESC);

-- 共生账号重连后要按链路捞「待发送」的回复，这条索引支撑兜底拉取
CREATE INDEX IF NOT EXISTS "微信_消息_待发送_idx"
    ON "微信_消息" ("会话编号", "创建时间")
    WHERE "投递状态" = '待发送';
