-- 外部通讯录域：微信联系人由窗口控制台从本机 MCP 缓存库同步上来，
-- 归属到「链路」下（链路已隐含主人账号），与微信_会话用同一链路编号关联。
-- QQ_联系人 是同构预留表，当前只有表结构，没有同步功能。
-- 两张表都是新增，不改动任何既有表。

CREATE TABLE IF NOT EXISTS "微信_联系人" (
    "联系人编号" uuid PRIMARY KEY,
    -- 归属链路：一个微信机器一条链路，不同主人的通讯录物理隔离
    "链路编号" uuid NOT NULL REFERENCES "微信_链路" ("链路编号") ON DELETE CASCADE,
    -- 微信标识 = contact.db 的 username（wxid_xxx 或老式号），终身不变，用作对比键
    "微信标识" text NOT NULL,
    -- 微信号 = contact.db 的 alias，可为空、用户可改，仅展示
    "微信账号" text NOT NULL DEFAULT '',
    "昵称" text NOT NULL DEFAULT '',
    "备注" text NOT NULL DEFAULT '',
    "显示名" text NOT NULL DEFAULT '',
    -- qlogo.cn 公网头像地址，存 URL 不存图片
    "头像地址" text NOT NULL DEFAULT '',
    -- 个人 / 群聊 / 公众号 / 系统号
    "类型" text NOT NULL DEFAULT '个人',
    "同步时间" timestamptz NOT NULL DEFAULT now(),
    -- 同一链路下同一 wxid 只存一条，重同步走 ON CONFLICT 更新
    UNIQUE ("链路编号", "微信标识")
);

CREATE INDEX IF NOT EXISTS "微信_联系人_链路_显示名_idx"
    ON "微信_联系人" ("链路编号", "显示名");

-- QQ 预留表：结构与微信联系人对齐，未来加 QQ 同步时不用改表
CREATE TABLE IF NOT EXISTS "QQ_联系人" (
    "联系人编号" uuid PRIMARY KEY,
    "链路编号" uuid NOT NULL REFERENCES "微信_链路" ("链路编号") ON DELETE CASCADE,
    -- QQ 号是外部唯一标识
    "QQ号" text NOT NULL,
    "昵称" text NOT NULL DEFAULT '',
    "备注" text NOT NULL DEFAULT '',
    "显示名" text NOT NULL DEFAULT '',
    "头像地址" text NOT NULL DEFAULT '',
    "同步时间" timestamptz NOT NULL DEFAULT now(),
    UNIQUE ("链路编号", "QQ号")
);

CREATE INDEX IF NOT EXISTS "QQ_联系人_链路_显示名_idx"
    ON "QQ_联系人" ("链路编号", "显示名");
