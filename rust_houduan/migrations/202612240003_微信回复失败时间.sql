ALTER TABLE "微信_消息"
    ADD COLUMN IF NOT EXISTS "失败时间" timestamptz;

UPDATE "微信_消息"
SET "失败时间" = "创建时间"
WHERE "投递状态" = '发送失败'
  AND "失败时间" IS NULL;
