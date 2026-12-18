-- 任务域 -> 委托域：把现有库里的 任务/任务事件/任务_投标/任务_投标事件/委托报酬
-- 重命名为 委托/委托_事件/委托_投标/委托_投标事件/委托_报酬，并同步索引与约束名。
-- 幂等设计：历史迁移已改为直接建「委托」对象，全新库跑本迁移时旧对象不存在，全部跳过。
-- RENAME 仅改元数据，不重写数据、不丢索引/外键/权限。

DO $rename$
BEGIN
    -- ============ 表 ============
    IF to_regclass('public."任务"') IS NOT NULL THEN
        ALTER TABLE "任务" RENAME TO "委托";
    END IF;
    IF to_regclass('public."任务事件"') IS NOT NULL THEN
        ALTER TABLE "任务事件" RENAME TO "委托_事件";
    END IF;
    IF to_regclass('public."任务_投标"') IS NOT NULL THEN
        ALTER TABLE "任务_投标" RENAME TO "委托_投标";
    END IF;
    IF to_regclass('public."任务_投标事件"') IS NOT NULL THEN
        ALTER TABLE "任务_投标事件" RENAME TO "委托_投标事件";
    END IF;
    IF to_regclass('public."委托报酬"') IS NOT NULL THEN
        ALTER TABLE "委托报酬" RENAME TO "委托_报酬";
    END IF;

    -- ============ 委托表（原任务）约束 ============
    IF EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = '"委托"'::regclass AND conname = '任务_check') THEN
        ALTER TABLE "委托" RENAME CONSTRAINT "任务_check" TO "委托_check";
    END IF;
    IF EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = '"委托"'::regclass AND conname = '任务_任务状态_check') THEN
        ALTER TABLE "委托" RENAME CONSTRAINT "任务_任务状态_check" TO "委托_任务状态_check";
    END IF;
    IF EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = '"委托"'::regclass AND conname = '任务_报酬积分_check') THEN
        ALTER TABLE "委托" RENAME CONSTRAINT "任务_报酬积分_check" TO "委托_报酬积分_check";
    END IF;
    IF EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = '"委托"'::regclass AND conname = '任务_描述_check') THEN
        ALTER TABLE "委托" RENAME CONSTRAINT "任务_描述_check" TO "委托_描述_check";
    END IF;
    IF EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = '"委托"'::regclass AND conname = '任务_标题_check') THEN
        ALTER TABLE "委托" RENAME CONSTRAINT "任务_标题_check" TO "委托_标题_check";
    END IF;
    IF EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = '"委托"'::regclass AND conname = '任务_中标投标_fk') THEN
        ALTER TABLE "委托" RENAME CONSTRAINT "任务_中标投标_fk" TO "委托_中标投标_fk";
    END IF;
    IF EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = '"委托"'::regclass AND conname = '任务_发布者编号_fkey') THEN
        ALTER TABLE "委托" RENAME CONSTRAINT "任务_发布者编号_fkey" TO "委托_发布者编号_fkey";
    END IF;
    IF EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = '"委托"'::regclass AND conname = '任务_接单者编号_fkey') THEN
        ALTER TABLE "委托" RENAME CONSTRAINT "任务_接单者编号_fkey" TO "委托_接单者编号_fkey";
    END IF;
    IF EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = '"委托"'::regclass AND conname = '任务_pkey') THEN
        ALTER TABLE "委托" RENAME CONSTRAINT "任务_pkey" TO "委托_pkey";
    END IF;

    -- ============ 委托_事件（原任务事件）约束 ============
    IF EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = '"委托_事件"'::regclass AND conname = '任务事件_任务编号_fkey') THEN
        ALTER TABLE "委托_事件" RENAME CONSTRAINT "任务事件_任务编号_fkey" TO "委托_事件_任务编号_fkey";
    END IF;
    IF EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = '"委托_事件"'::regclass AND conname = '任务事件_操作者编号_fkey') THEN
        ALTER TABLE "委托_事件" RENAME CONSTRAINT "任务事件_操作者编号_fkey" TO "委托_事件_操作者编号_fkey";
    END IF;
    IF EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = '"委托_事件"'::regclass AND conname = '任务事件_pkey') THEN
        ALTER TABLE "委托_事件" RENAME CONSTRAINT "任务事件_pkey" TO "委托_事件_pkey";
    END IF;

    -- ============ 委托_投标 约束 ============
    IF EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = '"委托_投标"'::regclass AND conname = '任务_投标_投标状态_check') THEN
        ALTER TABLE "委托_投标" RENAME CONSTRAINT "任务_投标_投标状态_check" TO "委托_投标_投标状态_check";
    END IF;
    IF EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = '"委托_投标"'::regclass AND conname = '任务_投标_投标说明_check') THEN
        ALTER TABLE "委托_投标" RENAME CONSTRAINT "任务_投标_投标说明_check" TO "委托_投标_投标说明_check";
    END IF;
    IF EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = '"委托_投标"'::regclass AND conname = '任务_投标_报价积分_check') THEN
        ALTER TABLE "委托_投标" RENAME CONSTRAINT "任务_投标_报价积分_check" TO "委托_投标_报价积分_check";
    END IF;
    IF EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = '"委托_投标"'::regclass AND conname = '任务_投标_任务编号_fkey') THEN
        ALTER TABLE "委托_投标" RENAME CONSTRAINT "任务_投标_任务编号_fkey" TO "委托_投标_任务编号_fkey";
    END IF;
    IF EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = '"委托_投标"'::regclass AND conname = '任务_投标_投标用户编号_fkey') THEN
        ALTER TABLE "委托_投标" RENAME CONSTRAINT "任务_投标_投标用户编号_fkey" TO "委托_投标_投标用户编号_fkey";
    END IF;
    IF EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = '"委托_投标"'::regclass AND conname = '任务_投标_pkey') THEN
        ALTER TABLE "委托_投标" RENAME CONSTRAINT "任务_投标_pkey" TO "委托_投标_pkey";
    END IF;

    -- ============ 委托_投标事件 约束 ============
    IF EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = '"委托_投标事件"'::regclass AND conname = '任务_投标事件_任务编号_fkey') THEN
        ALTER TABLE "委托_投标事件" RENAME CONSTRAINT "任务_投标事件_任务编号_fkey" TO "委托_投标事件_任务编号_fkey";
    END IF;
    IF EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = '"委托_投标事件"'::regclass AND conname = '任务_投标事件_投标编号_fkey') THEN
        ALTER TABLE "委托_投标事件" RENAME CONSTRAINT "任务_投标事件_投标编号_fkey" TO "委托_投标事件_投标编号_fkey";
    END IF;
    IF EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = '"委托_投标事件"'::regclass AND conname = '任务_投标事件_操作者编号_fkey') THEN
        ALTER TABLE "委托_投标事件" RENAME CONSTRAINT "任务_投标事件_操作者编号_fkey" TO "委托_投标事件_操作者编号_fkey";
    END IF;
    IF EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = '"委托_投标事件"'::regclass AND conname = '任务_投标事件_pkey') THEN
        ALTER TABLE "委托_投标事件" RENAME CONSTRAINT "任务_投标事件_pkey" TO "委托_投标事件_pkey";
    END IF;

    -- ============ 委托_报酬 约束 ============
    IF EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = '"委托_报酬"'::regclass AND conname = '委托报酬_积分数量_check') THEN
        ALTER TABLE "委托_报酬" RENAME CONSTRAINT "委托报酬_积分数量_check" TO "委托_报酬_积分数量_check";
    END IF;
    IF EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = '"委托_报酬"'::regclass AND conname = '委托报酬_结算状态_check') THEN
        ALTER TABLE "委托_报酬" RENAME CONSTRAINT "委托报酬_结算状态_check" TO "委托_报酬_结算状态_check";
    END IF;
    IF EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = '"委托_报酬"'::regclass AND conname = '委托报酬_发布者编号_fkey') THEN
        ALTER TABLE "委托_报酬" RENAME CONSTRAINT "委托报酬_发布者编号_fkey" TO "委托_报酬_发布者编号_fkey";
    END IF;
    IF EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = '"委托_报酬"'::regclass AND conname = '委托报酬_委托编号_fkey') THEN
        ALTER TABLE "委托_报酬" RENAME CONSTRAINT "委托报酬_委托编号_fkey" TO "委托_报酬_委托编号_fkey";
    END IF;
    IF EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = '"委托_报酬"'::regclass AND conname = '委托报酬_接单者编号_fkey') THEN
        ALTER TABLE "委托_报酬" RENAME CONSTRAINT "委托报酬_接单者编号_fkey" TO "委托_报酬_接单者编号_fkey";
    END IF;
    IF EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = '"委托_报酬"'::regclass AND conname = '委托报酬_pkey') THEN
        ALTER TABLE "委托_报酬" RENAME CONSTRAINT "委托报酬_pkey" TO "委托_报酬_pkey";
    END IF;

    -- ============ 普通二级索引（用 ALTER INDEX RENAME） ============
    IF to_regclass('public.任务_待接单_创建时间_idx') IS NOT NULL THEN
        ALTER INDEX "任务_待接单_创建时间_idx" RENAME TO "委托_待接单_创建时间_idx";
    END IF;
    IF to_regclass('public.任务_发布者_创建时间_idx') IS NOT NULL THEN
        ALTER INDEX "任务_发布者_创建时间_idx" RENAME TO "委托_发布者_创建时间_idx";
    END IF;
    IF to_regclass('public.任务_接单者_创建时间_idx') IS NOT NULL THEN
        ALTER INDEX "任务_接单者_创建时间_idx" RENAME TO "委托_接单者_创建时间_idx";
    END IF;
    IF to_regclass('public.任务_经纬_空间_idx') IS NOT NULL THEN
        ALTER INDEX "任务_经纬_空间_idx" RENAME TO "委托_经纬_空间_idx";
    END IF;
    IF to_regclass('public.任务_投标截止时间_idx') IS NOT NULL THEN
        ALTER INDEX "任务_投标截止时间_idx" RENAME TO "委托_投标截止时间_idx";
    END IF;
    IF to_regclass('public.任务事件_操作者_幂等键_idx') IS NOT NULL THEN
        ALTER INDEX "任务事件_操作者_幂等键_idx" RENAME TO "委托_事件_操作者_幂等键_idx";
    END IF;
    IF to_regclass('public.任务_投标_任务用户唯一_idx') IS NOT NULL THEN
        ALTER INDEX "任务_投标_任务用户唯一_idx" RENAME TO "委托_投标_委托用户唯一_idx";
    END IF;
    IF to_regclass('public.任务_投标_任务中标唯一_idx') IS NOT NULL THEN
        ALTER INDEX "任务_投标_任务中标唯一_idx" RENAME TO "委托_投标_中标唯一_idx";
    END IF;
    IF to_regclass('public.任务_投标_任务状态_idx') IS NOT NULL THEN
        ALTER INDEX "任务_投标_任务状态_idx" RENAME TO "委托_投标_任务状态_idx";
    END IF;
    IF to_regclass('public.任务_投标_投标用户_idx') IS NOT NULL THEN
        ALTER INDEX "任务_投标_投标用户_idx" RENAME TO "委托_投标_投标用户_idx";
    END IF;
    IF to_regclass('public.任务_投标事件_任务时间_idx') IS NOT NULL THEN
        ALTER INDEX "任务_投标事件_任务时间_idx" RENAME TO "委托_投标事件_时间_idx";
    END IF;
    IF to_regclass('public.群_群组_关联任务唯一_idx') IS NOT NULL THEN
        ALTER INDEX "群_群组_关联任务唯一_idx" RENAME TO "群_群组_关联委托唯一_idx";
    END IF;
END
$rename$;
