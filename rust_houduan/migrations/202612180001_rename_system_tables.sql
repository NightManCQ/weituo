-- 统一系统域表命名：用户/角色/用户角色/操作审计 -> 系统_用户/系统_角色/系统用户角色/系统_操作审计
-- 幂等设计：全新库由历史迁移直接建出新表名，本迁移自动跳过；存量库执行 RENAME。
-- RENAME 为纯元数据操作，保留数据、索引、约束与外键引用，不重建表。

DO $$
BEGIN
    IF to_regclass('public."用户"') IS NOT NULL AND to_regclass('public."系统_用户"') IS NULL THEN
        ALTER TABLE "用户" RENAME TO "系统_用户";
    END IF;
    IF to_regclass('public."角色"') IS NOT NULL AND to_regclass('public."系统_角色"') IS NULL THEN
        ALTER TABLE "角色" RENAME TO "系统_角色";
    END IF;
    IF to_regclass('public."用户角色"') IS NOT NULL AND to_regclass('public."系统用户角色"') IS NULL THEN
        ALTER TABLE "用户角色" RENAME TO "系统用户角色";
    END IF;
    IF to_regclass('public."操作审计"') IS NOT NULL AND to_regclass('public."系统_操作审计"') IS NULL THEN
        ALTER TABLE "操作审计" RENAME TO "系统_操作审计";
    END IF;
END $$;

-- 约束名统一（主键/唯一/CHECK/外键）。主键与唯一约束的支撑索引会随 RENAME CONSTRAINT 同步改名。
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_constraint WHERE conname = '用户_pkey' AND conrelid = 'public."系统_用户"'::regclass) THEN
        ALTER TABLE "系统_用户" RENAME CONSTRAINT "用户_pkey" TO "系统_用户_pkey";
    END IF;
    IF EXISTS (SELECT 1 FROM pg_constraint WHERE conname = '用户_登录名_key' AND conrelid = 'public."系统_用户"'::regclass) THEN
        ALTER TABLE "系统_用户" RENAME CONSTRAINT "用户_登录名_key" TO "系统_用户_登录名_key";
    END IF;
    IF EXISTS (SELECT 1 FROM pg_constraint WHERE conname = '用户_账号状态_check' AND conrelid = 'public."系统_用户"'::regclass) THEN
        ALTER TABLE "系统_用户" RENAME CONSTRAINT "用户_账号状态_check" TO "系统_用户_账号状态_check";
    END IF;

    IF EXISTS (SELECT 1 FROM pg_constraint WHERE conname = '角色_pkey' AND conrelid = 'public."系统_角色"'::regclass) THEN
        ALTER TABLE "系统_角色" RENAME CONSTRAINT "角色_pkey" TO "系统_角色_pkey";
    END IF;
    IF EXISTS (SELECT 1 FROM pg_constraint WHERE conname = '角色_角色名称_key' AND conrelid = 'public."系统_角色"'::regclass) THEN
        ALTER TABLE "系统_角色" RENAME CONSTRAINT "角色_角色名称_key" TO "系统_角色_角色名称_key";
    END IF;

    IF EXISTS (SELECT 1 FROM pg_constraint WHERE conname = '用户角色_pkey' AND conrelid = 'public."系统用户角色"'::regclass) THEN
        ALTER TABLE "系统用户角色" RENAME CONSTRAINT "用户角色_pkey" TO "系统用户角色_pkey";
    END IF;
    IF EXISTS (SELECT 1 FROM pg_constraint WHERE conname = '用户角色_用户编号_fkey' AND conrelid = 'public."系统用户角色"'::regclass) THEN
        ALTER TABLE "系统用户角色" RENAME CONSTRAINT "用户角色_用户编号_fkey" TO "系统用户角色_用户编号_fkey";
    END IF;
    IF EXISTS (SELECT 1 FROM pg_constraint WHERE conname = '用户角色_角色编号_fkey' AND conrelid = 'public."系统用户角色"'::regclass) THEN
        ALTER TABLE "系统用户角色" RENAME CONSTRAINT "用户角色_角色编号_fkey" TO "系统用户角色_角色编号_fkey";
    END IF;

    IF EXISTS (SELECT 1 FROM pg_constraint WHERE conname = '操作审计_pkey' AND conrelid = 'public."系统_操作审计"'::regclass) THEN
        ALTER TABLE "系统_操作审计" RENAME CONSTRAINT "操作审计_pkey" TO "系统_操作审计_pkey";
    END IF;
    IF EXISTS (SELECT 1 FROM pg_constraint WHERE conname = '操作审计_操作者编号_fkey' AND conrelid = 'public."系统_操作审计"'::regclass) THEN
        ALTER TABLE "系统_操作审计" RENAME CONSTRAINT "操作审计_操作者编号_fkey" TO "系统_操作审计_操作者编号_fkey";
    END IF;
    IF EXISTS (SELECT 1 FROM pg_constraint WHERE conname = '操作审计_目标用户编号_fkey' AND conrelid = 'public."系统_操作审计"'::regclass) THEN
        ALTER TABLE "系统_操作审计" RENAME CONSTRAINT "操作审计_目标用户编号_fkey" TO "系统_操作审计_目标用户编号_fkey";
    END IF;
END $$;

-- 普通二级索引（非约束支撑）：用 ALTER INDEX RENAME
DO $$
BEGIN
    IF to_regclass('public."操作审计_时间_idx"') IS NOT NULL AND to_regclass('public."系统_操作审计_时间_idx"') IS NULL THEN
        ALTER INDEX "操作审计_时间_idx" RENAME TO "系统_操作审计_时间_idx";
    END IF;
END $$;
