ALTER TABLE "好友_会话"
    ADD COLUMN "最后同步序号" bigint NOT NULL DEFAULT 0;
ALTER TABLE "好友_消息"
    ADD COLUMN "同步序号" bigint NOT NULL DEFAULT 0;

WITH 私聊消息排序 AS (
    SELECT "消息编号",
           row_number() OVER (
               PARTITION BY "会话编号"
               ORDER BY "创建时间", "消息编号"
           ) AS "同步序号"
    FROM "好友_消息"
)
UPDATE "好友_消息" message
SET "同步序号" = 排序."同步序号"
FROM 私聊消息排序 排序
WHERE message."消息编号" = 排序."消息编号";

UPDATE "好友_会话" conversation
SET "最后同步序号" = COALESCE(message."最大序号", 0)
FROM (
    SELECT "会话编号", max("同步序号") AS "最大序号"
    FROM "好友_消息"
    GROUP BY "会话编号"
) message
WHERE conversation."会话编号" = message."会话编号";

CREATE INDEX "好友_消息_会话同步序号_idx"
    ON "好友_消息" ("会话编号", "同步序号");

ALTER TABLE "微信_会话"
    ADD COLUMN "最后同步序号" bigint NOT NULL DEFAULT 0;
ALTER TABLE "微信_消息"
    ADD COLUMN "同步序号" bigint NOT NULL DEFAULT 0;

WITH 微信消息排序 AS (
    SELECT "消息编号",
           row_number() OVER (
               PARTITION BY "会话编号"
               ORDER BY "创建时间", "消息编号"
           ) AS "同步序号"
    FROM "微信_消息"
)
UPDATE "微信_消息" message
SET "同步序号" = 排序."同步序号"
FROM 微信消息排序 排序
WHERE message."消息编号" = 排序."消息编号";

UPDATE "微信_会话" conversation
SET "最后同步序号" = COALESCE(message."最大序号", 0)
FROM (
    SELECT "会话编号", max("同步序号") AS "最大序号"
    FROM "微信_消息"
    GROUP BY "会话编号"
) message
WHERE conversation."会话编号" = message."会话编号";

CREATE INDEX "微信_消息_会话同步序号_idx"
    ON "微信_消息" ("会话编号", "同步序号");
