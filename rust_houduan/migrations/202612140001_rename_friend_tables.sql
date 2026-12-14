-- 统一好友域表命名：好友关系/好友申请/私聊会话/私聊消息 -> 好友_关系/好友_申请/好友_会话/好友_消息
-- 使用 RENAME 保留表数据、索引、约束与外键引用；不重建表。
-- 同步重命名索引与约束，避免残留旧表名前缀。

ALTER TABLE "好友关系" RENAME TO "好友_关系";
ALTER TABLE "好友申请" RENAME TO "好友_申请";
ALTER TABLE "私聊会话" RENAME TO "好友_会话";
ALTER TABLE "私聊消息" RENAME TO "好友_消息";

-- 约束支撑的索引（主键/唯一）：用 RENAME CONSTRAINT，PG 会同步更新索引名
ALTER TABLE "好友_关系" RENAME CONSTRAINT "好友关系_pkey" TO "好友_关系_pkey";
ALTER TABLE "好友_申请" RENAME CONSTRAINT "好友申请_pkey" TO "好友_申请_pkey";
ALTER TABLE "好友_会话" RENAME CONSTRAINT "私聊会话_pkey" TO "好友_会话_pkey";
ALTER TABLE "好友_会话" RENAME CONSTRAINT "私聊会话_用户甲编号_用户乙编号_key" TO "好友_会话_用户甲编号_用户乙编号_key";
ALTER TABLE "好友_消息" RENAME CONSTRAINT "私聊消息_pkey" TO "好友_消息_pkey";
ALTER TABLE "好友_消息" RENAME CONSTRAINT "私聊消息_会话编号_发送者编号_客户端消息_key" TO "好友_消息_会话编号_发送者编号_客户端消息_key";

-- 普通二级索引：用 ALTER INDEX RENAME
ALTER INDEX "好友关系_乙方_idx" RENAME TO "好友_关系_乙方_idx";
ALTER INDEX "好友申请_待处理双方_idx" RENAME TO "好友_申请_待处理双方_idx";
ALTER INDEX "好友申请_申请人状态时间_idx" RENAME TO "好友_申请_申请人状态时间_idx";
ALTER INDEX "好友申请_目标状态时间_idx" RENAME TO "好友_申请_目标状态时间_idx";
ALTER INDEX "私聊会话_乙方_idx" RENAME TO "好友_会话_乙方_idx";
ALTER INDEX "私聊消息_会话时间_idx" RENAME TO "好友_消息_会话时间_idx";
