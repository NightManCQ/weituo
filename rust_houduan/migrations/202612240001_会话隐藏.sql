CREATE TABLE "用户_隐藏会话" (
    "用户编号" uuid NOT NULL
        REFERENCES "系统_用户" ("用户编号") ON DELETE CASCADE,
    "会话类型" text NOT NULL CHECK ("会话类型" IN ('好友', '群聊')),
    "会话编号" uuid NOT NULL,
    "好友消息创建时间" timestamptz,
    "好友消息编号" uuid,
    "群聊群内序号" bigint,
    PRIMARY KEY ("用户编号", "会话类型", "会话编号"),
    CHECK (
        (
            "会话类型" = '好友'
            AND "群聊群内序号" IS NULL
            AND (
                ("好友消息创建时间" IS NULL AND "好友消息编号" IS NULL)
                OR ("好友消息创建时间" IS NOT NULL AND "好友消息编号" IS NOT NULL)
            )
        )
        OR (
            "会话类型" = '群聊'
            AND "好友消息创建时间" IS NULL
            AND "好友消息编号" IS NULL
            AND ("群聊群内序号" IS NULL OR "群聊群内序号" >= 0)
        )
    )
);

COMMENT ON TABLE "用户_隐藏会话" IS
    '仅隐藏当前用户的好友或普通群聊会话；记录隐藏时的消息游标，不删除会话及消息。';
