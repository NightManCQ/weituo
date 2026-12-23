/**
 * 本地数据库模块（Android 走原生 SQLite，Web 走 SQLite 官方 WASM）
 *
 * 对外接口全部使用中文，与 common/实时.ts 的风格保持一致。
 *
 * 职责：
 * 1. 打开本机数据库 im_renwu.db，并建好业务表（当前只有 会话列表 表）；
 * 2. 把服务端的 消息会话 数据落到本地，供页面离线首显；
 * 3. 提供会话的增删改查、未读数字段维护。
 *
 * 平台差异全部由 uni_modules/cq-mqtt 在插件内部消化：
 * 1. Android：原生 SQLite，进程起来就能用；
 * 2. Web：SQLite 官方 WebAssembly（kvvfs/localStorage），引擎要异步加载，
 *    加载完成后所有同步接口与 Android 一模一样；
 * 3. 业务层只需要记住一条：启动时 await 准备数据库() 一次，之后全程同步调用，
 *    不需要为某个平台写条件编译。
 *    数据库不可用时调用会抛错，调用方用 try/catch 兜住即可，不影响主流程。
 *
 * 调用约定：
 *   await 准备数据库()                 // 启动时调一次，两端通用
 *   保存会话(...) / 查询会话列表(...)   // 之后全程同步，两端通用
 */

import type { 消息会话, 好友联系人, 群聊联系人, 微信联系人 } from './类型'
import {
	打开数据库,
	关闭数据库,
	执行SQL,
	查询SQL,
	创建表,
	创建索引,
	表是否存在,
	数据库是否已打开,
	开启事务,
	提交事务,
	回滚事务,
	取得数据库文件路径,
	准备SQLite,
	SQLite是否已就绪
} from '@/uni_modules/cq-mqtt'

/* ---------------- 常量 ---------------- */

/** 数据库文件名，落在 /data/data/包名/databases/ 下 */
export const 数据库名 = 'im_renwu.db'

/**
 * 数据库结构版本，表结构变更时 +1
 * 说明：这里只记录版本号，不做历史迁移；改表名或加字段后旧表留在库里，不影响新表使用
 */
export const 数据库版本 = 3

/** 会话表名 */
export const 会话表名 = '会话列表'

/** 联系人表名 */
export const 联系人表名 = '联系人列表'

/* ---------------- 类型 ---------------- */

/**
 * 会话表的一行记录
 * 前面的字段与服务端 消息会话 对齐，后面几个是本地扩展字段
 */
export type 会话记录 = {
	/** 归属用户编号，用于多账号隔离 */
	归属用户编号 : string
	会话类型 : string
	会话编号 : string
	关联编号 : string
	任务编号 : string | null
	会话名称 : string
	联系人昵称 : string | null
	会话说明 : string
	最近消息 : string | null
	最近消息时间 : string
	会话状态 : string | null
	成员数 : number | null
	邀请人编号 : string | null
	过期时间 : string | null
	申请人登录名 : string | null
	申请附言 : string | null
	MQTT主题 : string
	/** 未读消息数，对应内存里的 新消息条数 */
	未读数 : number
	/** 是否置顶：0 否 1 是 */
	是否置顶 : number
	/** 是否免打扰：0 否 1 是 */
	是否免打扰 : number
	/** 未发送的草稿 */
	草稿 : string | null
	/** 本地最后更新时间（毫秒时间戳文本） */
	更新时间 : string
	/** 最后一次与服务端同步的时间（毫秒时间戳文本） */
	同步时间 : string
}

/**
 * 联系人表的一行记录
 * 三类联系人（好友 / 群聊 / 微信联系人）共用一张表，用 项目类型 区分；
 * 项目键 是跨端稳定的业务主键，避免用数组下标或展示名当键
 */
export type 联系人记录 = {
	归属用户编号 : string
	项目键 : string
	项目类型 : string
	拼英 : string
	用户编号 : string
	登录名 : string
	昵称 : string
	建立时间 : string
	群组编号 : string
	群组名称 : string
	群组公告 : string
	成员数 : number
	最近消息 : string | null
	最近消息时间 : string | null
	微信标识 : string
	显示名 : string
	备注 : string
	微信账号 : string
	类型 : string
	会话编号 : string | null
	更新时间 : string
	同步时间 : string
}

/** 初始化结果 */
export type 初始化结果 = {
	文件路径 : string
	版本 : number
	是否新建 : boolean
}

/* ---------------- 内部状态 ---------------- */

let 已初始化 = false

/* ---------------- 内部工具 ---------------- */

/** 取当前毫秒时间戳的文本形式 */
function 当前时间戳文本() : string {
	const 现在 = new Date()
	return '' + 现在.getTime()
}

/**
 * 把可能为空的文本统一成空串，避免往数据库里写 null
 * 入参必须写 any | null：UTS 的 any 编到 Kotlin 是非空 Any，
 * 声明成 any 时接收数据库读出的 any | null 会报「实际类型 Any?，预期类型 Any」
 */
function 文本(值 : any | null) : string {
	if (值 == null) {
		return ''
	}
	return '' + 值
}

/** 把可能为空的数字统一成 0，入参同样用 any | null */
function 数字(值 : any | null) : number {
	if (值 == null) {
		return 0
	}
	const 结果 = Number.parseFloat('' + 值)
	if (结果 != 结果) {
		return 0
	}
	return 结果
}

/** 取可空文本：数据库读出的是 any | null，不能直接赋给 string | null */
function 可空文本(值 : any | null) : string | null {
	if (值 == null) {
		return null
	}
	return '' + 值
}

/** 取可空数字：同理，不能把 any | null 直接赋给 number | null */
function 可空数字(值 : any | null) : number | null {
	if (值 == null) {
		return null
	}
	const 结果 = Number.parseFloat('' + 值)
	if (结果 != 结果) {
		return 0
	}
	return 结果
}

/** 把布尔转成 0 / 1，SQLite 没有布尔类型 */
function 是否(值 : boolean | null | undefined) : number {
	if (值 == true) {
		return 1
	}
	return 0
}

/* ---------------- 建表语句 ---------------- */

/** 会话表建表 SQL */
const 建会话表SQL = `
CREATE TABLE IF NOT EXISTS "会话列表" (
	"归属用户编号" TEXT NOT NULL,
	"会话类型" TEXT NOT NULL,
	"会话编号" TEXT NOT NULL,
	"关联编号" TEXT NOT NULL DEFAULT '',
	"任务编号" TEXT,
	"会话名称" TEXT NOT NULL DEFAULT '',
	"联系人昵称" TEXT,
	"会话说明" TEXT NOT NULL DEFAULT '',
	"最近消息" TEXT,
	"最近消息时间" TEXT NOT NULL DEFAULT '',
	"会话状态" TEXT,
	"成员数" INTEGER,
	"邀请人编号" TEXT,
	"过期时间" TEXT,
	"申请人登录名" TEXT,
	"申请附言" TEXT,
	"MQTT主题" TEXT NOT NULL DEFAULT '',
	"未读数" INTEGER NOT NULL DEFAULT 0,
	"是否置顶" INTEGER NOT NULL DEFAULT 0,
	"是否免打扰" INTEGER NOT NULL DEFAULT 0,
	"草稿" TEXT,
	"更新时间" TEXT NOT NULL DEFAULT '',
	"同步时间" TEXT NOT NULL DEFAULT '',
	PRIMARY KEY ("归属用户编号", "会话编号")
)
`

/** 会话表索引：按最近消息时间倒序取会话列表 */
const 建会话时间索引SQL = 'CREATE INDEX IF NOT EXISTS "索引_会话列表_最近消息时间" ON "会话列表" ("归属用户编号", "最近消息时间" DESC)'

/** 会话表索引：置顶 + 时间，列表排序用 */
const 建会话置顶索引SQL = 'CREATE INDEX IF NOT EXISTS "索引_会话列表_置顶" ON "会话列表" ("归属用户编号", "是否置顶" DESC, "最近消息时间" DESC)'

/** 联系人表建表 SQL：三类联系人共用一张表，按归属用户 + 项目键唯一 */
const 建联系人表SQL = `
CREATE TABLE IF NOT EXISTS "联系人列表" (
	"归属用户编号" TEXT NOT NULL,
	"项目键" TEXT NOT NULL,
	"项目类型" TEXT NOT NULL,
	"拼英" TEXT NOT NULL DEFAULT '',
	"用户编号" TEXT NOT NULL DEFAULT '',
	"登录名" TEXT NOT NULL DEFAULT '',
	"昵称" TEXT NOT NULL DEFAULT '',
	"建立时间" TEXT NOT NULL DEFAULT '',
	"群组编号" TEXT NOT NULL DEFAULT '',
	"群组名称" TEXT NOT NULL DEFAULT '',
	"群组公告" TEXT NOT NULL DEFAULT '',
	"成员数" INTEGER NOT NULL DEFAULT 0,
	"最近消息" TEXT,
	"最近消息时间" TEXT,
	"微信标识" TEXT NOT NULL DEFAULT '',
	"显示名" TEXT NOT NULL DEFAULT '',
	"备注" TEXT NOT NULL DEFAULT '',
	"微信账号" TEXT NOT NULL DEFAULT '',
	"类型" TEXT NOT NULL DEFAULT '',
	"会话编号" TEXT,
	"更新时间" TEXT NOT NULL DEFAULT '',
	"同步时间" TEXT NOT NULL DEFAULT '',
	PRIMARY KEY ("归属用户编号", "项目键")
)
`

/** 联系人表索引：按归属用户 + 项目类型筛好友/群聊/微信联系人 */
const 建联系人类型索引SQL = 'CREATE INDEX IF NOT EXISTS "索引_联系人列表_项目类型" ON "联系人列表" ("归属用户编号", "项目类型")'

/** 联系人表索引：按拼音排序首显 */
const 建联系人拼英索引SQL = 'CREATE INDEX IF NOT EXISTS "索引_联系人列表_拼英" ON "联系人列表" ("归属用户编号", "拼英")'

/* ---------------- 初始化 ---------------- */

/** 建好全部业务表；打开数据库之后调用 */
function 建业务表() : void {
	创建表({
		数据库名: 数据库名,
		表名: 会话表名,
		建表SQL: 建会话表SQL
	})
	执行SQL({ 数据库名: 数据库名, SQL: 建会话时间索引SQL })
	执行SQL({ 数据库名: 数据库名, SQL: 建会话置顶索引SQL })
	创建表({
		数据库名: 数据库名,
		表名: 联系人表名,
		建表SQL: 建联系人表SQL
	})
	执行SQL({ 数据库名: 数据库名, SQL: 建联系人类型索引SQL })
	执行SQL({ 数据库名: 数据库名, SQL: 建联系人拼英索引SQL })
	已初始化 = true
}

/**
 * 打开数据库并建好全部业务表，重复调用是安全的
 * 注意：必须先 await 准备数据库() 把引擎准备好，否则会抛错
 */
export function 初始化数据库() : 初始化结果 {
	if (SQLite是否已就绪() == false) {
		throw new Error('SQLite 引擎尚未就绪，请先 await 准备数据库()')
	}
	const 打开结果 = 打开数据库({
		数据库名: 数据库名,
		版本: 数据库版本
	})
	建业务表()
	const 结果 : 初始化结果 = {
		文件路径: 打开结果.文件路径,
		版本: 打开结果.版本,
		是否新建: 打开结果.是否新建
	}
	return 结果
}

/**
 * 异步初始化，两端通用，应用启动时调一次即可
 * Android：引擎本来就绪，这里直接建库建表；
 * Web：先 await 加载 SQLite 官方 WASM，再建库建表
 */
export async function 准备数据库() : Promise<初始化结果> {
	await 准备SQLite()
	return 初始化数据库()
}

/** 等待数据库就绪的内部实现：失败只记日志，不往外抛 */
async function 准备数据库并记录() : Promise<void> {
	try {
		const 结果 = await 准备数据库()
		console.log('本地数据库已就绪', 结果)
	} catch (原因) {
		console.error('本地数据库初始化失败', 原因)
	}
}

/** 数据库就绪承诺：引擎加载与建库只做一次，谁先调用谁触发，后来者共用同一个 */
let 数据库就绪承诺 : Promise<void> | null = null

/**
 * 等待本地数据库就绪，读写本地数据前调用
 * 页面挂载和启动初始化可能同时进来，这里保证只准备一次；
 * 准备失败只记日志、不抛错，调用方继续走接口即可
 */
export function 等待数据库就绪() : Promise<void> {
	if (数据库就绪承诺 == null) {
		数据库就绪承诺 = 准备数据库并记录()
	}
	return 数据库就绪承诺!
}

/** 确保数据库已初始化；已打开时直接返回，页面不用每处都自己初始化 */
export function 确保已初始化() : void {
	if (已初始化 == true && 数据库是否已打开(数据库名) == true) {
		return
	}
	初始化数据库()
}

/** 关闭本地数据库，退出登录时可调用 */
export function 关闭本地数据库() : void {
	关闭数据库(数据库名)
	已初始化 = false
}

/** 取数据库文件的绝对路径，便于排查问题 */
export function 取得本地数据库路径() : string {
	确保已初始化()
	return 取得数据库文件路径(数据库名)
}

/** 会话表是否已经建好 */
export function 会话表是否已建() : boolean {
	确保已初始化()
	return 表是否存在({ 数据库名: 数据库名, 表名: 会话表名 })
}

/* ---------------- 写入 ---------------- */

/**
 * 新增会话的 SQL
 * 本地扩展字段（置顶 / 免打扰 / 草稿）用默认值，只有第一次插入时才会走到
 */
const 插入会话SQL = 'INSERT INTO "会话列表" (' +
	'"归属用户编号", "会话类型", "会话编号", "关联编号", "任务编号", "会话名称", "联系人昵称", ' +
	'"会话说明", "最近消息", "最近消息时间", "会话状态", "成员数", "邀请人编号", ' +
	'"过期时间", "申请人登录名", "申请附言", "MQTT主题", "未读数", "是否置顶", "是否免打扰", "草稿", ' +
	'"更新时间", "同步时间"' +
	') VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)'

/**
 * 更新已有会话的 SQL
 * 只覆盖服务端字段与未读数，本地的 置顶 / 免打扰 / 草稿 保持不动：
 * 这几个是纯本地状态，接口每刷一次就把它们清零的话，本地优先就失去意义了
 */
const 更新会话SQL = 'UPDATE "会话列表" SET ' +
	'"会话类型"=?, "关联编号"=?, "任务编号"=?, "会话名称"=?, "联系人昵称"=?, ' +
	'"会话说明"=?, "最近消息"=?, "最近消息时间"=?, "会话状态"=?, "成员数"=?, ' +
	'"邀请人编号"=?, "过期时间"=?, "申请人登录名"=?, "申请附言"=?, "MQTT主题"=?, ' +
	'"未读数"=?, "更新时间"=?, "同步时间"=? ' +
	'WHERE "归属用户编号"=? AND "会话编号"=?'

/**
 * 把一条服务端会话转成插入参数数组
 * 元素类型必须是 any | null：UTS 的 any 编译到 Kotlin 是非空 Any，放 null 会编译报错
 */
function 会话转插入参数(归属用户编号 : string, 会话 : 消息会话) : Array<any | null> {
	const 时间戳 = 当前时间戳文本()
	return [
		归属用户编号,
		文本(会话.会话类型),
		文本(会话.会话编号),
		文本(会话.关联编号),
		会话.任务编号 ?? null,
		文本(会话.会话名称),
		会话.联系人昵称 ?? null,
		文本(会话.会话说明),
		会话.最近消息 ?? null,
		文本(会话.最近消息时间),
		会话.会话状态 ?? null,
		会话.成员数 ?? null,
		会话.邀请人编号 ?? null,
		会话.过期时间 ?? null,
		会话.申请人登录名 ?? null,
		会话.申请附言 ?? null,
		文本(会话.MQTT主题),
		会话.新消息条数 ?? 0,
		0,
		0,
		null,
		时间戳,
		时间戳
	]
}

/** 把一条服务端会话转成更新参数数组，字段顺序与 更新会话SQL 一一对应 */
function 会话转更新参数(归属用户编号 : string, 会话 : 消息会话) : Array<any | null> {
	const 时间戳 = 当前时间戳文本()
	return [
		文本(会话.会话类型),
		文本(会话.关联编号),
		会话.任务编号 ?? null,
		文本(会话.会话名称),
		会话.联系人昵称 ?? null,
		文本(会话.会话说明),
		会话.最近消息 ?? null,
		文本(会话.最近消息时间),
		会话.会话状态 ?? null,
		会话.成员数 ?? null,
		会话.邀请人编号 ?? null,
		会话.过期时间 ?? null,
		会话.申请人登录名 ?? null,
		会话.申请附言 ?? null,
		文本(会话.MQTT主题),
		会话.新消息条数 ?? 0,
		时间戳,
		时间戳,
		归属用户编号,
		文本(会话.会话编号)
	]
}

/**
 * 写入一条会话：本地已有就只更新服务端字段，没有就整行插入
 * 返回受影响行数
 */
export function 保存会话(归属用户编号 : string, 会话 : 消息会话) : number {
	确保已初始化()
	const 已有记录 = 查询单个会话(归属用户编号, 会话.会话编号)
	if (已有记录 == null) {
		const 插入结果 = 执行SQL({
			数据库名: 数据库名,
			SQL: 插入会话SQL,
			参数: 会话转插入参数(归属用户编号, 会话)
		})
		return 插入结果.受影响行数
	}
	const 更新结果 = 执行SQL({
		数据库名: 数据库名,
		SQL: 更新会话SQL,
		参数: 会话转更新参数(归属用户编号, 会话)
	})
	return 更新结果.受影响行数
}

/**
 * 在一个事务里批量写入会话，全成功才提交，返回写入条数
 * 说明：不走 在一个事务里执行()，是因为它的 语句集合 是 Array<SQL语句>，
 * UTS 的 type 编译到 Kotlin 是名义类型，any[] 传不进去（泛型不协变）
 */
export function 批量保存会话(归属用户编号 : string, 会话列表 : 消息会话[]) : number {
	确保已初始化()
	if (会话列表.length == 0) {
		return 0
	}
	开启事务(数据库名)
	try {
		for (let 序号 = 0; 序号 < 会话列表.length; 序号++) {
			保存会话(归属用户编号, 会话列表[序号])
		}
		提交事务(数据库名)
	} catch (异常) {
		回滚事务(数据库名)
		throw 异常
	}
	return 会话列表.length
}

/**
 * 删除本地有、但服务端列表里已经没有的会话
 * 接口回来的会话列表是权威数据：本地多出来的旧会话不清掉，
 * 下次启动读本地会把已经消失的会话又渲染出来
 */
export function 删除多余会话(归属用户编号 : string, 保留的会话编号集合 : string[]) : number {
	确保已初始化()
	if (保留的会话编号集合.length == 0) {
		return 清空会话(归属用户编号)
	}

	let 占位符 = ''
	for (let 序号 = 0; 序号 < 保留的会话编号集合.length; 序号++) {
		占位符 += 序号 == 0 ? '?' : ',?'
	}
	const 参数 : Array<any | null> = [归属用户编号]
	for (let 序号 = 0; 序号 < 保留的会话编号集合.length; 序号++) {
		参数.push(保留的会话编号集合[序号])
	}

	const 结果 = 执行SQL({
		数据库名: 数据库名,
		SQL: 'DELETE FROM "会话列表" WHERE "归属用户编号"=? AND "会话编号" NOT IN (' + 占位符 + ')',
		参数: 参数
	})
	return 结果.受影响行数
}

/** 更新未读数 */
export function 更新未读数(归属用户编号 : string, 会话编号 : string, 未读数 : number) : number {
	确保已初始化()
	const 结果 = 执行SQL({
		数据库名: 数据库名,
		SQL: 'UPDATE "会话列表" SET "未读数"=?, "更新时间"=? WHERE "归属用户编号"=? AND "会话编号"=?',
		参数: [未读数, 当前时间戳文本(), 归属用户编号, 会话编号]
	})
	return 结果.受影响行数
}

/** 未读数累加，收到新消息时用；会话不存在则不做任何事 */
export function 累加未读数(归属用户编号 : string, 会话编号 : string, 增加数量 : number) : number {
	确保已初始化()
	const 结果 = 执行SQL({
		数据库名: 数据库名,
		SQL: 'UPDATE "会话列表" SET "未读数"="未读数"+?, "更新时间"=? WHERE "归属用户编号"=? AND "会话编号"=?',
		参数: [增加数量, 当前时间戳文本(), 归属用户编号, 会话编号]
	})
	return 结果.受影响行数
}

/** 未读数清零，进入会话页时用 */
export function 清零未读数(归属用户编号 : string, 会话编号 : string) : number {
	return 更新未读数(归属用户编号, 会话编号, 0)
}

/** 更新草稿 */
export function 更新草稿(归属用户编号 : string, 会话编号 : string, 草稿 : string | null) : number {
	确保已初始化()
	const 结果 = 执行SQL({
		数据库名: 数据库名,
		SQL: 'UPDATE "会话列表" SET "草稿"=?, "更新时间"=? WHERE "归属用户编号"=? AND "会话编号"=?',
		参数: [草稿, 当前时间戳文本(), 归属用户编号, 会话编号]
	})
	return 结果.受影响行数
}

/** 更新置顶 */
export function 更新置顶(归属用户编号 : string, 会话编号 : string, 是否置顶 : boolean) : number {
	确保已初始化()
	const 结果 = 执行SQL({
		数据库名: 数据库名,
		SQL: 'UPDATE "会话列表" SET "是否置顶"=?, "更新时间"=? WHERE "归属用户编号"=? AND "会话编号"=?',
		参数: [是否(是否置顶), 当前时间戳文本(), 归属用户编号, 会话编号]
	})
	return 结果.受影响行数
}

/** 更新免打扰 */
export function 更新免打扰(归属用户编号 : string, 会话编号 : string, 是否免打扰 : boolean) : number {
	确保已初始化()
	const 结果 = 执行SQL({
		数据库名: 数据库名,
		SQL: 'UPDATE "会话列表" SET "是否免打扰"=?, "更新时间"=? WHERE "归属用户编号"=? AND "会话编号"=?',
		参数: [是否(是否免打扰), 当前时间戳文本(), 归属用户编号, 会话编号]
	})
	return 结果.受影响行数
}

/** 删除一条会话 */
export function 删除会话(归属用户编号 : string, 会话编号 : string) : number {
	确保已初始化()
	const 结果 = 执行SQL({
		数据库名: 数据库名,
		SQL: 'DELETE FROM "会话列表" WHERE "归属用户编号"=? AND "会话编号"=?',
		参数: [归属用户编号, 会话编号]
	})
	return 结果.受影响行数
}

/** 清空某个账号的全部会话 */
export function 清空会话(归属用户编号 : string) : number {
	确保已初始化()
	const 结果 = 执行SQL({
		数据库名: 数据库名,
		SQL: 'DELETE FROM "会话列表" WHERE "归属用户编号"=?',
		参数: [归属用户编号]
	})
	return 结果.受影响行数
}

/* ---------------- 查询 ---------------- */

/**
 * 把查询到的一行数据转成会话记录
 * 行是「列名 -> 值」的普通对象（插件两端已对齐），统一用 行['列名'] 取值
 */
function 行转会话(行 : any) : 会话记录 {
	return {
		归属用户编号: 文本(行['归属用户编号']),
		会话类型: 文本(行['会话类型']),
		会话编号: 文本(行['会话编号']),
		关联编号: 文本(行['关联编号']),
		任务编号: 可空文本(行['任务编号']),
		会话名称: 文本(行['会话名称']),
		联系人昵称: 可空文本(行['联系人昵称']),
		会话说明: 文本(行['会话说明']),
		最近消息: 可空文本(行['最近消息']),
		最近消息时间: 文本(行['最近消息时间']),
		会话状态: 可空文本(行['会话状态']),
		成员数: 可空数字(行['成员数']),
		邀请人编号: 可空文本(行['邀请人编号']),
		过期时间: 可空文本(行['过期时间']),
		申请人登录名: 可空文本(行['申请人登录名']),
		申请附言: 可空文本(行['申请附言']),
		MQTT主题: 文本(行['MQTT主题']),
		未读数: 数字(行['未读数']),
		是否置顶: 数字(行['是否置顶']),
		是否免打扰: 数字(行['是否免打扰']),
		草稿: 可空文本(行['草稿']),
		更新时间: 文本(行['更新时间']),
		同步时间: 文本(行['同步时间'])
	}
}

/** 查询某个账号的全部会话，置顶优先、再按最近消息时间倒序 */
export function 查询会话列表(归属用户编号 : string) : 会话记录[] {
	确保已初始化()
	const 结果 = 查询SQL({
		数据库名: 数据库名,
		SQL: 'SELECT * FROM "会话列表" WHERE "归属用户编号"=? ORDER BY "是否置顶" DESC, "最近消息时间" DESC',
		参数: [归属用户编号]
	})
	const 列表 : 会话记录[] = []
	const 行集合 = 结果.行集合
	for (let 序号 = 0; 序号 < 行集合.length; 序号++) {
		const 记录 = 行转会话(行集合[序号])
		// 读不到会话编号说明这一行的形态和预期不符，宁可跳过也不能把空数据渲染到页面上
		if (记录.会话编号.length == 0) {
			console.error('本地会话表读到一行没有会话编号的数据，已跳过')
			continue
		}
		列表.push(记录)
	}
	return 列表
}

/** 查询单条会话，不存在返回 null */
export function 查询单个会话(归属用户编号 : string, 会话编号 : string) : 会话记录 | null {
	确保已初始化()
	const 结果 = 查询SQL({
		数据库名: 数据库名,
		SQL: 'SELECT * FROM "会话列表" WHERE "归属用户编号"=? AND "会话编号"=? LIMIT 1',
		参数: [归属用户编号, 会话编号]
	})
	if (结果.行数 == 0) {
		return null
	}
	const 记录 = 行转会话(结果.行集合[0])
	if (记录.会话编号.length == 0) {
		return null
	}
	return 记录
}

/** 统计会话条数 */
export function 查询会话数量(归属用户编号 : string) : number {
	确保已初始化()
	const 结果 = 查询SQL({
		数据库名: 数据库名,
		SQL: 'SELECT COUNT(*) AS 总数 FROM "会话列表" WHERE "归属用户编号"=?',
		参数: [归属用户编号]
	})
	return 数字(结果.行集合[0]['总数'])
}

/** 统计未读总数，用于底部tab角标 */
export function 查询未读总数(归属用户编号 : string) : number {
	确保已初始化()
	const 结果 = 查询SQL({
		数据库名: 数据库名,
		SQL: 'SELECT COALESCE(SUM("未读数"), 0) AS 未读总数 FROM "会话列表" WHERE "归属用户编号"=?',
		参数: [归属用户编号]
	})
	return 数字(结果.行集合[0]['未读总数'])
}

/* ---------------- 联系人表：本地优先首显 + 接口整表对齐 ---------------- */

/** 联系人表是否已经建好 */
export function 联系人表是否已建() : boolean {
	确保已初始化()
	return 表是否存在({ 数据库名: 数据库名, 表名: 联系人表名 })
}

/**
 * 联系人的稳定业务主键：
 * 好友用 用户编号，群聊用 群组编号，微信联系人用 微信标识；
 * 不能用展示名或数组下标——改名、排序变化都会让本地缓存对不上服务端
 */
export function 联系人项目键(项 : 好友联系人 | 群聊联系人 | 微信联系人) : string {
	if (项.项目类型 == '好友') {
		return '好友:' + 文本(项.用户编号)
	}
	if (项.项目类型 == '群聊') {
		return '群聊:' + 文本(项.群组编号)
	}
	return '微信联系人:' + 文本(项.微信标识)
}

/**
 * 把一条联系人转成插入参数数组，字段顺序与 插入联系人SQL 一一对应（共 22 位）
 * 不用数组展开语法：UTS 编到 Kotlin 时展开语义与 TS 不完全一致，显式列全最稳
 */
function 联系人转参数(归属用户编号 : string, 项 : 好友联系人 | 群聊联系人 | 微信联系人, 时间戳 : string) : Array<any | null> {
	const 项目键 = 联系人项目键(项)
	const 参数 : Array<any | null> = [
		归属用户编号, 项目键, 文本(项.项目类型), 文本(项.拼英),
		'', '', '', '',
		'', '', '', 0, null, null,
		'', '', '', '', '', null,
		时间戳, 时间戳
	]
	if (项.项目类型 == '好友') {
		参数[4] = 文本(项.用户编号)
		参数[5] = 文本(项.登录名)
		参数[6] = 文本(项.昵称)
		参数[7] = 文本(项.建立时间)
	} else if (项.项目类型 == '群聊') {
		参数[8] = 文本(项.群组编号)
		参数[9] = 文本(项.群组名称)
		参数[10] = 文本(项.群组公告)
		参数[11] = 数字(项.成员数)
		参数[12] = 项.最近消息 ?? null
		参数[13] = 项.最近消息时间 ?? null
	} else {
		参数[14] = 文本(项.微信标识)
		参数[15] = 文本(项.显示名)
		参数[16] = 文本(项.备注)
		参数[17] = 文本(项.微信账号)
		参数[18] = 文本(项.类型)
		参数[19] = 项.会话编号 ?? null
	}
	return 参数
}

/** 插入联系人 SQL，共 22 列（与 联系人转参数 顺序一致） */
const 插入联系人SQL = 'INSERT INTO "联系人列表" (' +
	'"归属用户编号", "项目键", "项目类型", "拼英", "用户编号", "登录名", "昵称", "建立时间", ' +
	'"群组编号", "群组名称", "群组公告", "成员数", "最近消息", "最近消息时间", ' +
	'"微信标识", "显示名", "备注", "微信账号", "类型", "会话编号", "更新时间", "同步时间"' +
	') VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)'

/** 查询单个联系人的项目键是否已存在 */
function 查询联系人项目键(归属用户编号 : string, 项目键 : string) : boolean {
	const 结果 = 查询SQL({
		数据库名: 数据库名,
		SQL: 'SELECT "项目键" FROM "联系人列表" WHERE "归属用户编号"=? AND "项目键"=? LIMIT 1',
		参数: [归属用户编号, 项目键]
	})
	return 结果.行数 > 0
}

/** 更新已有联系人的 SQL：更新时间与同步时间刷新，其余字段以服务端为准 */
const 更新联系人SQL = 'UPDATE "联系人列表" SET ' +
	'"拼英"=?, "用户编号"=?, "登录名"=?, "昵称"=?, "建立时间"=?, ' +
	'"群组编号"=?, "群组名称"=?, "群组公告"=?, "成员数"=?, "最近消息"=?, "最近消息时间"=?, ' +
	'"微信标识"=?, "显示名"=?, "备注"=?, "微信账号"=?, "类型"=?, "会话编号"=?, ' +
	'"更新时间"=?, "同步时间"=? ' +
	'WHERE "归属用户编号"=? AND "项目键"=?'

/**
 * 写入一条联系人：已有就更新，没有就插入
 * 返回受影响行数
 */
export function 保存联系人(归属用户编号 : string, 项 : 好友联系人 | 群聊联系人 | 微信联系人) : number {
	确保已初始化()
	const 项目键 = 联系人项目键(项)
	const 时间戳 = 当前时间戳文本()
	const 参数 = 联系人转参数(归属用户编号, 项, 时间戳)
	if (查询联系人项目键(归属用户编号, 项目键) == false) {
		const 插入结果 = 执行SQL({
			数据库名: 数据库名,
			SQL: 插入联系人SQL,
			参数: 参数
		})
		return 插入结果.受影响行数
	}
	// 参数前 4 位是 归属用户编号 / 项目键 / 项目类型 / 拼英，更新语句从第 4 位开始
	const 更新参数 : Array<any | null> = [参数[3]]
	for (let 序号 = 4; 序号 < 20; 序号++) {
		更新参数.push(参数[序号])
	}
	更新参数.push(时间戳, 时间戳, 归属用户编号, 项目键)
	const 更新结果 = 执行SQL({
		数据库名: 数据库名,
		SQL: 更新联系人SQL,
		参数: 更新参数
	})
	return 更新结果.受影响行数
}

/** 在一个事务里批量写入联系人，全成功才提交，返回写入条数 */
export function 批量保存联系人(归属用户编号 : string, 列表 : Array<好友联系人 | 群聊联系人 | 微信联系人>) : number {
	确保已初始化()
	if (列表.length == 0) {
		return 0
	}
	开启事务(数据库名)
	try {
		for (let 序号 = 0; 序号 < 列表.length; 序号++) {
			保存联系人(归属用户编号, 列表[序号])
		}
		提交事务(数据库名)
	} catch (异常) {
		回滚事务(数据库名)
		throw 异常
	}
	return 列表.length
}

/**
 * 删除本地有、但服务端已经没有的联系人
 * 接口回来的列表是权威数据，不清掉旧行下次首显会把已删除的人又画出来
 */
export function 删除多余联系人(归属用户编号 : string, 保留的项目键集合 : string[]) : number {
	确保已初始化()
	if (保留的项目键集合.length == 0) {
		return 清空联系人(归属用户编号)
	}
	let 占位符 = ''
	for (let 序号 = 0; 序号 < 保留的项目键集合.length; 序号++) {
		占位符 += 序号 == 0 ? '?' : ',?'
	}
	const 参数 : Array<any | null> = [归属用户编号]
	for (let 序号 = 0; 序号 < 保留的项目键集合.length; 序号++) {
		参数.push(保留的项目键集合[序号])
	}
	const 结果 = 执行SQL({
		数据库名: 数据库名,
		SQL: 'DELETE FROM "联系人列表" WHERE "归属用户编号"=? AND "项目键" NOT IN (' + 占位符 + ')',
		参数: 参数
	})
	return 结果.受影响行数
}

/** 清空某个账号的全部联系人 */
export function 清空联系人(归属用户编号 : string) : number {
	确保已初始化()
	const 结果 = 执行SQL({
		数据库名: 数据库名,
		SQL: 'DELETE FROM "联系人列表" WHERE "归属用户编号"=?',
		参数: [归属用户编号]
	})
	return 结果.受影响行数
}

/** 把查询到的一行联系人还原成联合类型，字段与 common/类型.ts 严格对齐 */
function 行转联系人(行 : any) : 好友联系人 | 群聊联系人 | 微信联系人 {
	const 项目类型 = 文本(行['项目类型'])
	if (项目类型 == '好友') {
		return {
			项目类型: '好友',
			拼英: 文本(行['拼英']),
			用户编号: 文本(行['用户编号']),
			登录名: 文本(行['登录名']),
			昵称: 文本(行['昵称']),
			建立时间: 文本(行['建立时间'])
		}
	}
	if (项目类型 == '群聊') {
		return {
			项目类型: '群聊',
			拼英: 文本(行['拼英']),
			群组编号: 文本(行['群组编号']),
			群组名称: 文本(行['群组名称']),
			群组公告: 文本(行['群组公告']),
			成员数: 数字(行['成员数']),
			最近消息: 可空文本(行['最近消息']),
			最近消息时间: 可空文本(行['最近消息时间'])
		}
	}
	return {
		项目类型: '微信联系人',
		拼英: 文本(行['拼英']),
		微信标识: 文本(行['微信标识']),
		显示名: 文本(行['显示名']),
		昵称: 文本(行['昵称']),
		备注: 文本(行['备注']),
		微信账号: 文本(行['微信账号']),
		类型: 文本(行['类型']),
		会话编号: 可空文本(行['会话编号'])
	}
}

/** 查询某个账号的全部联系人，按拼音升序，保证首显顺序稳定 */
export function 查询联系人列表(归属用户编号 : string) : Array<好友联系人 | 群聊联系人 | 微信联系人> {
	确保已初始化()
	const 结果 = 查询SQL({
		数据库名: 数据库名,
		SQL: 'SELECT * FROM "联系人列表" WHERE "归属用户编号"=? ORDER BY "拼英" ASC, "项目键" ASC',
		参数: [归属用户编号]
	})
	const 列表 : Array<好友联系人 | 群聊联系人 | 微信联系人> = []
	const 行集合 = 结果.行集合
	for (let 序号 = 0; 序号 < 行集合.length; 序号++) {
		const 项 = 行转联系人(行集合[序号])
		const 项目键 = 联系人项目键(项)
		if (项目键.charAt(项目键.length - 1) == ':') {
			console.error('本地联系人表读到一行缺少业务主键的数据，已跳过')
			continue
		}
		列表.push(项)
	}
	return 列表
}

/** 统计联系人条数 */
export function 查询联系人数量(归属用户编号 : string) : number {
	确保已初始化()
	const 结果 = 查询SQL({
		数据库名: 数据库名,
		SQL: 'SELECT COUNT(*) AS 总数 FROM "联系人列表" WHERE "归属用户编号"=?',
		参数: [归属用户编号]
	})
	return 数字(结果.行集合[0]['总数'])
}
