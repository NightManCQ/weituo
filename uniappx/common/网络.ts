import type { 任务, 任务位置, 周边地址结果, 用户, 认证响应 } from './类型'
import {
	读取令牌,
	读取用户信息,
	读取委托位置 as 读取存储委托位置,
	移除登录信息,
	移除委托位置,
	存储令牌,
	存储用户信息,
} from './本地存储'
import { API地址 } from '../状态/全局'

type 请求选项 = {
	method ?: 'GET' | 'POST' | 'PUT' | 'PATCH' | 'DELETE'
	data ?: UTSJSONObject
	headers ?: Record<string, string>
}

const 进行中的GET请求 = new Map<string, Promise<unknown>>()

export class 请求错误 extends Error {
	状态码 : number
	constructor(消息 : string, 状态码 : number) {
		super(消息)
		this.name = '请求错误'
		this.状态码 = 状态码
	}
}

export function 获取令牌() : string {
	return 读取令牌()
}

export function 获取API地址() : string {
	return API地址.value.replace(/\/+$/, '')
}

export function 读取当前用户() : 用户 | null {
	const 内容 = 读取用户信息()
	if (typeof 内容 != 'object' || 内容 == null) return null
	const 用户信息 = 内容 as 用户
	if (
		typeof 用户信息.用户编号 == 'string' &&
		typeof 用户信息.登录名 == 'string' &&
		typeof 用户信息.昵称 == 'string'
	) return 用户信息
	const 旧资料 = 内容 as UTSJSONObject
	if (
		typeof 旧资料['user_id'] == 'string' &&
		typeof 旧资料['login_name'] == 'string' &&
		typeof 旧资料['nickname'] == 'string'
	) {
		const 迁移资料 : 用户 = {
			用户编号: 旧资料['user_id'] as string,
			登录名: 旧资料['login_name'] as string,
			昵称: 旧资料['nickname'] as string,
		}
		存储用户信息(迁移资料)
		return 迁移资料
	}
	移除登录信息()
	return null
}

export function 读取委托位置() : 任务位置 | null {
	const 内容 = 读取存储委托位置()
	if (typeof 内容 != 'object' || 内容 == null) return null
	const 位置 = 内容 as 任务位置
	if (typeof 位置.经度 == 'number' && typeof 位置.纬度 == 'number') return 位置
	移除委托位置()
	return null
}

function 执行请求<T>(路径 : string, 选项 : 请求选项 = {}) : Promise<T> {
	return new Promise<T>((resolve, reject) => {
		// 地址必填：没填就直接失败，避免拼成相对路径打到前端开发服务器上，
		// 那种请求会拿回一段 HTML，最后报成看不懂的「无法识别的响应结构」
		const 接口前缀 = 获取API地址()
		if (接口前缀.length == 0) {
			reject(new Error('请先在登录页填写接口地址'))
			return
		}

		const 请求头 : UTSJSONObject = { 'Content-Type': 'application/json' }
		if (选项.headers) {
			Object.keys(选项.headers).forEach((键) => {
				请求头[键] = 选项.headers![键]
			})
		}

		const 令牌 = 获取令牌()
		if (令牌.length > 0) 请求头['Authorization'] = 'Bearer ' + 令牌
		console.log("-----------网路请求", `${接口前缀}${路径}`);
		uni.request({
			url: `${接口前缀}${路径}`,
			method: 选项.method || 'GET',
			data: 选项.data || {},
			header: 请求头,
			timeout: 15000,
			success: (响应) => {
				const 内容 = 响应.data as UTSJSONObject | null
				if (响应.statusCode < 200 || 响应.statusCode >= 300) {
					// 登录/注册接口的 401 是账号密码错误，不是登录态失效：
					// 直接展示后端返回的 消息，也不能清掉本地登录信息
					const 是认证接口 = 路径 == '/auth/login' || 路径 == '/auth/register'
					if (响应.statusCode == 401 && !是认证接口) {
						移除登录信息()
					}
					const 后端消息 = 内容 != null && typeof 内容['消息'] == 'string' ? 内容['消息'] as string : ''
					let 消息 = `请求失败 (${响应.statusCode})`
					if (响应.statusCode == 401 && !是认证接口) {
						消息 = '登录状态已失效，请重新登录'
					} else if (后端消息.length > 0) {
						消息 = 后端消息
					}
					reject(new 请求错误(消息, 响应.statusCode))
					return
				}
				if (内容 == null || typeof 内容['数据'] == 'undefined' || typeof 内容['状态码'] != 'number') {
					reject(new Error('服务器返回了无法识别的响应结构'))
					return
				}
				if (内容['状态码'] != 响应.statusCode) {
					reject(new Error('服务器响应状态码与响应内容不一致'))
					return
				}
				resolve(内容['数据'] as T)
			},
			fail: (原因) => reject(new Error(
				原因.errMsg == 'request:fail'
					? '请求服务器失败，请确认 API 地址和服务状态'
					: 原因.errMsg || '网络请求失败，请检查 API 地址和网络',
			)),
		})
	})
}

export function 发送请求<T>(路径 : string, 选项 : 请求选项 = {}) : Promise<T> {
	const 方法 = 选项.method || 'GET'
	if (方法 != 'GET') return 执行请求<T>(路径, 选项)

	const 请求键 = `${获取API地址()}${路径}|${获取令牌()}`
	const 进行中的请求 = 进行中的GET请求.get(请求键)
	if (进行中的请求) return 进行中的请求 as Promise<T>

	const 请求 = 执行请求<T>(路径, 选项)
	进行中的GET请求.set(请求键, 请求)
	void 请求.then(
		() => 进行中的GET请求.delete(请求键),
		() => 进行中的GET请求.delete(请求键),
	)
	return 请求
}

export function 创建编号() : string {
	const 随机 = `${Math.random().toString(36).slice(2)}${Math.random().toString(36).slice(2)}`
	return `${Date.now()}-${随机.slice(0, 20)}`
}

/**
 * 逆地理编码：把地图中心点解析成可读地址。
 * 解析由后端调用高德完成，App 与 Web 走同一条链路，端上不保存地图密钥。
 */
export async function 解析坐标地址(经度 : number, 纬度 : number) : Promise<任务位置> {
	return await 发送请求<任务位置>(`/map/reverse-geocode?longitude=${经度}&latitude=${纬度}`)
}

/**
 * 周边地址：列出地图中心点附近的地址（或与关键词匹配的地址），按距离由近到远。
 * 不带关键词时后端优先按 50 米搜索，数量不足会自动放大半径，实际半径在结果的 半径 字段里；
 * 带关键词时后端在中心点周边大范围搜索，本地按距离排序，结果里 关键词 字段会回显。
 */
export async function 查询周边地址(经度 : number, 纬度 : number, 关键词 : string = '') : Promise<周边地址结果> {
	const 词 = 关键词.trim()
	const 关键词参数 = 词.length > 0 ? `&keywords=${encodeURIComponent(词)}` : ''
	return await 发送请求<周边地址结果>(`/map/nearby-addresses?longitude=${经度}&latitude=${纬度}&count=10${关键词参数}`)
}

export async function 发布委托(
	标题 : string,
	描述 : string,
	截止时间 : string,
	投标截止时间 : string,
	报酬积分 : number,
	位置 : 任务位置 | null,
) : Promise<任务> {
	const 幂等键 = 创建编号()
	return await 发送请求<任务>('/tasks', {
		method: 'POST',
		headers: { 'Idempotency-Key': 幂等键 },
		data: {
			title: 标题,
			description: 描述,
			deadline: 截止时间 ? new Date(截止时间).toISOString() : null,
			bidding_deadline: new Date(投标截止时间).toISOString(),
			reward_points: 报酬积分,
			location: 位置 == null ? null : {
				longitude: 位置.经度,
				latitude: 位置.纬度,
				country: 位置.国,
				province: 位置.省,
				city: 位置.市,
				county: 位置.县,
				town: 位置.镇,
				village: 位置.村,
				address: 位置.地址,
			},
		} as UTSJSONObject,
	})
}

export async function 加载积分() : Promise<积分账户> {
	return await 发送请求<积分账户>('/my/points')
}

/**
 * 登录。请求体字段必须与后端 登录请求 一致：login_name、password。
 * 成功后立刻把令牌与用户信息写入本地，App 重启时的登录态判断依赖这两项。
 */
export async function 请求登录(登录名 : string, 密码 : string) : Promise<认证响应> {
	const 结果 = await 发送请求<认证响应>('/auth/login', {
		method: 'POST',
		data: {
			login_name: 登录名,
			password: 密码,
		} as UTSJSONObject,
	})
	保存登录结果(结果)
	return 结果
}

/**
 * 注册。后端比登录多要一个 nickname（1-40 个字符），
 * 并会自动创建一个登录名为「登录名_im」的共生账号，前端不需要处理这件事。
 */
export async function 请求注册(登录名 : string, 密码 : string, 昵称 : string) : Promise<认证响应> {
	const 结果 = await 发送请求<认证响应>('/auth/register', {
		method: 'POST',
		data: {
			login_name: 登录名,
			password: 密码,
			nickname: 昵称,
		} as UTSJSONObject,
	})
	保存登录结果(结果)
	return 结果
}

/**
 * 落地登录凭据。
 * 后端不再下发 MQTT 地址，前端只使用用户在登录页填写的地址（默认值只是预填），
 * 所以这里只存令牌和用户信息，不再碰 MQTT 配置。
 */
function 保存登录结果(结果 : 认证响应) : void {
	存储令牌(结果.访问令牌)
	存储用户信息(结果.用户)
}