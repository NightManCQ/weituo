-- 图片与视频消息支持：媒体表补视频时长列，好友私聊与群聊的消息类型放宽到图片、视频。
-- 文件本体仍落在后端项目目录的 媒体/ 下，与语音同一个位置，库里只记路径与归属范围。

-- 音频用 语音时长秒，图片两者都为空，视频用这一列，避免「视频时长存在语音列里」的歧义
ALTER TABLE "媒体_文件"
    ADD COLUMN IF NOT EXISTS "视频时长秒" double precision;

COMMENT ON COLUMN "媒体_文件"."视频时长秒" IS '视频时长（秒）；音频记在 语音时长秒，图片两者都为空。';

-- 好友私聊：上一轮迁移显式建过约束名，直接按名字替换
ALTER TABLE "好友_消息"
    DROP CONSTRAINT IF EXISTS "好友_消息_消息类型_check";
ALTER TABLE "好友_消息"
    ADD CONSTRAINT "好友_消息_消息类型_check"
        CHECK ("消息类型" IN ('文本', '语音', '图片', '视频'));

-- 群聊：约束名由 Postgres 自动生成、也可能被改过，按定义内容查出来再删，避免删错或漏删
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
    ADD CONSTRAINT "群_消息_消息类型_check"
        CHECK ("消息类型" IN ('文本', '语音', '图片', '视频'));
