-- 语音消息支持：媒体文件记账表，以及好友私聊、群聊、微信消息的类型与媒体字段。
-- 媒体文件本体落在后端项目目录的 媒体/ 下，库里只记路径与归属范围。

CREATE TABLE IF NOT EXISTS "媒体_文件" (
    "媒体编号" uuid PRIMARY KEY,
    "上传者编号" uuid NOT NULL REFERENCES "系统_用户" ("用户编号") ON DELETE CASCADE,
    -- 未绑定：刚上传、还没随消息发出，只有上传者本人可读
    -- 好友会话 / 群聊 / 微信链路：随消息发出后绑定归属，读取时按归属范围校验
    "归属类型" text NOT NULL DEFAULT '未绑定'
        CHECK ("归属类型" IN ('未绑定', '好友会话', '群聊', '微信链路')),
    "归属编号" uuid,
    "磁盘路径" text NOT NULL,
    "内容类型" text NOT NULL,
    "字节大小" bigint NOT NULL CHECK ("字节大小" > 0),
    "语音时长秒" double precision,
    "创建时间" timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS "媒体_文件_上传者_idx"
    ON "媒体_文件" ("上传者编号", "创建时间" DESC);

COMMENT ON TABLE "媒体_文件" IS '语音等二进制附件的记账表；文件本体落在后端项目目录的 媒体/ 下。';

-- 好友私聊消息原本没有消息类型，这里补上；语音消息的正文统一写成「[语音 x.xs]」
ALTER TABLE "好友_消息"
    ADD COLUMN IF NOT EXISTS "消息类型" text NOT NULL DEFAULT '文本';
ALTER TABLE "好友_消息"
    DROP CONSTRAINT IF EXISTS "好友_消息_消息类型_check";
ALTER TABLE "好友_消息"
    ADD CONSTRAINT "好友_消息_消息类型_check" CHECK ("消息类型" IN ('文本', '语音'));
ALTER TABLE "好友_消息"
    ADD COLUMN IF NOT EXISTS "媒体编号" uuid REFERENCES "媒体_文件" ("媒体编号");

-- 群聊消息的类型约束原本只允许「文本」，放宽到含语音。
-- 约束名由 Postgres 自动生成（可能是 群_消息_消息类型_check，也可能被改过），
-- 所以按定义内容查出来再删，避免删错或漏删。
DO $$
DECLARE 约束名 text;
BEGIN
    FOR 约束名 IN
        SELECT conname FROM pg_constraint
        WHERE conrelid = '"群_消息"'::regclass
          AND contype = 'c'
          AND pg_get_constraintdef(oid) LIKE '%消息类型%'
    LOOP
        EXECUTE format('ALTER TABLE "群_消息" DROP CONSTRAINT %I', 约束名);
    END LOOP;
END $$;
ALTER TABLE "群_消息"
    ADD CONSTRAINT "群_消息_消息类型_check" CHECK ("消息类型" IN ('文本', '语音'));
ALTER TABLE "群_消息"
    ADD COLUMN IF NOT EXISTS "媒体编号" uuid REFERENCES "媒体_文件" ("媒体编号");

-- 微信消息的类型字段已存在（text / voice），只补媒体
ALTER TABLE "微信_消息"
    ADD COLUMN IF NOT EXISTS "媒体编号" uuid REFERENCES "媒体_文件" ("媒体编号");
