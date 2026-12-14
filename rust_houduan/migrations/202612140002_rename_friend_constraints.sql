-- 延续 202612140001：把剩余 CHECK / 外键约束名里的旧表名前缀统一为 好友_xx
-- 仅重命名元数据，不影响约束行为、外键引用与数据。

ALTER TABLE "好友_关系" RENAME CONSTRAINT "好友关系_check" TO "好友_关系_check";
ALTER TABLE "好友_关系" RENAME CONSTRAINT "好友关系_用户甲编号_fkey" TO "好友_关系_用户甲编号_fkey";
ALTER TABLE "好友_关系" RENAME CONSTRAINT "好友关系_用户乙编号_fkey" TO "好友_关系_用户乙编号_fkey";

ALTER TABLE "好友_申请" RENAME CONSTRAINT "好友申请_check" TO "好友_申请_check";
ALTER TABLE "好友_申请" RENAME CONSTRAINT "好友申请_申请状态_check" TO "好友_申请_申请状态_check";
ALTER TABLE "好友_申请" RENAME CONSTRAINT "好友申请_申请附言_check" TO "好友_申请_申请附言_check";
ALTER TABLE "好友_申请" RENAME CONSTRAINT "好友申请_申请人编号_fkey" TO "好友_申请_申请人编号_fkey";
ALTER TABLE "好友_申请" RENAME CONSTRAINT "好友申请_目标用户编号_fkey" TO "好友_申请_目标用户编号_fkey";

ALTER TABLE "好友_会话" RENAME CONSTRAINT "私聊会话_check" TO "好友_会话_check";
ALTER TABLE "好友_会话" RENAME CONSTRAINT "私聊会话_用户甲编号_fkey" TO "好友_会话_用户甲编号_fkey";
ALTER TABLE "好友_会话" RENAME CONSTRAINT "私聊会话_用户乙编号_fkey" TO "好友_会话_用户乙编号_fkey";

ALTER TABLE "好友_消息" RENAME CONSTRAINT "私聊消息_消息正文_check" TO "好友_消息_消息正文_check";
ALTER TABLE "好友_消息" RENAME CONSTRAINT "私聊消息_会话编号_fkey" TO "好友_消息_会话编号_fkey";
ALTER TABLE "好友_消息" RENAME CONSTRAINT "私聊消息_发送者编号_fkey" TO "好友_消息_发送者编号_fkey";
