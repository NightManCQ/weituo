/**
 * 语音消息的录音、播放与上传。
 *
 * 音频文件本身由后端保存（POST /media），前端只负责：
 *   1. 录一段音频，拿到临时文件与时长；
 *   2. 把临时文件上传成媒体，拿回媒体编号；
 *   3. 发消息时带上媒体编号，对方就能听到原声。
 *
 * 播放用后端给的相对地址（/media/编号）拼上主机与令牌，
 * 播放器带不了请求头，所以令牌走查询参数。
 */

import { 获取API地址, 获取令牌 } from './网络'
import { 持久化待发送媒体 } from './媒体'
// #ifdef WEB
import { 保存网页待发送媒体, 读取待发送媒体数据 } from './媒体'
// #endif

export type 录音结果 = {
	临时路径 : string
	时长秒 : number
	本地媒体路径? : string
	本地媒体预览地址? : string
}

// ==================== 播放 ====================

// 全局只有一个音频对象：点第二条语音时先停掉第一条，避免两条同时响。
let 当前音频 : InnerAudioContext | null = null
let 当前结束回调 : () => void = () => {}

/**
 * 把后端给的媒体相对地址补成可直接播放的完整地址。
 * 已经是完整地址的原样返回，方便以后后端改成下发绝对地址。
 */
export function 构造媒体地址(音频地址 : string) : string {
	if (音频地址.startsWith('http://') || 音频地址.startsWith('https://')) return 音频地址
	if (音频地址.startsWith('blob:') || 音频地址.startsWith('file://') || 音频地址.startsWith('_doc/')) return 音频地址
	const 主机 = 获取API地址().replace(/\/api\/v1$/, '')
	const 令牌 = 获取令牌()
	const 分隔符 = 音频地址.indexOf('?') >= 0 ? '&' : '?'
	return 主机 + 音频地址 + 分隔符 + 'token=' + encodeURIComponent(令牌)
}

/** 停掉正在播的语音，并回调它的结束函数（气泡据此复位动画）。 */
export function 停止语音() : void {
	if (当前音频 == null) return
	const 音频 = 当前音频
	const 结束回调 = 当前结束回调
	当前音频 = null
	当前结束回调 = () => {}
	try {
		音频.stop()
		音频.destroy()
	} catch (原因) {
		// 已经停掉的音频再停一次会报错，忽略即可
	}
	结束回调()
}

/**
 * 播放一段语音。进度回调给 0~1 的比例，播完或被别的语音顶掉时走结束回调，
 * 加载失败走失败回调（气泡上显示「无法播放」）。
 */
export function 播放语音(
	音频地址 : string,
	进度回调 : (比例 : number) => void,
	结束回调 : () => void,
	失败回调 : (原因 : string) => void,
) : void {
	停止语音()

	const 音频 = uni.createInnerAudioContext()
	当前音频 = 音频
	当前结束回调 = 结束回调

	音频.src = 构造媒体地址(音频地址)
	音频.autoplay = false
	音频.onTimeUpdate(() => {
		const 总时长 = 音频.duration
		if (总时长 > 0) 进度回调(Math.min(1, 音频.currentTime / 总时长))
	})
	音频.onEnded(() => {
		停止语音()
	})
	音频.onError(() => {
		// 失败时不要走结束回调：气泡需要显示「无法播放」而不是复位
		当前音频 = null
		当前结束回调 = () => {}
		音频.destroy()
		失败回调('语音加载失败')
	})
	音频.play()
}

// ==================== 录音 ====================
// App 端用 uni.getRecorderManager（网页端不支持），网页端用浏览器自带的 MediaRecorder。
// 两边对外的接口一样：开始录音 / 停止录音 / 上传语音，页面代码不用区分平台。

let 录音开始时刻 = 0

// 录音器的回调全局只能注册一次，所以用两个可替换的函数把结果交给当前等待的人
const 录音回调 = {
	成功 : (结果 : 录音结果) => {},
	失败 : (原因 : string) => {},
}

// #ifdef APP
let 录音器 : RecorderManager | null = null

function 获取录音器() : RecorderManager {
	if (录音器 != null) return 录音器 as RecorderManager

	const 新录音器 = uni.getRecorderManager()
	新录音器.onStop((结果) => {
		const 路径 = 结果.tempFilePath
		if (路径 == null || 路径.length == 0) {
			录音回调.失败('没有拿到录音文件')
			return
		}
		// 优先用录音器给的时长；它没给就按按下到松开的实际耗时算
		const 毫秒 = 结果.duration > 0 ? 结果.duration : (Date.now() - 录音开始时刻)
		录音回调.成功({
			临时路径 : 路径,
			时长秒 : Math.max(1, Math.round(毫秒 / 1000)),
		})
	})
	新录音器.onError(() => {
		录音回调.失败('录音失败，请检查麦克风权限')
	})
	录音器 = 新录音器
	return 新录音器
}
// #endif

// #ifdef WEB
let 网页录音器 : MediaRecorder | null = null
let 网页录音流 : MediaStream | null = null
let 网页音频块 : Blob[] = []
// 录完的音频留在内存里，上传时直接取；网页端没有临时文件路径
let 网页录音结果 : Blob | null = null

function 释放网页麦克风() : void {
	if (网页录音流 == null) return
	const 轨道列表 = (网页录音流 as MediaStream).getTracks()
	for (let 序号 = 0; 序号 < 轨道列表.length; 序号++) {
		轨道列表[序号].stop()
	}
	网页录音流 = null
}
// #endif

/** 开始录音。单声道 16 kHz，60 秒自动停，文件体积小、上传快。 */
export function 开始录音() : Promise<void> {
	return new Promise<void>((resolve, reject) => {
		录音回调.成功 = () => {}
		录音回调.失败 = (原因) => reject(new Error(原因))
		录音开始时刻 = Date.now()

		// #ifdef APP
		try {
			获取录音器().start({
				duration : 60000,
				sampleRate : 16000,
				numberOfChannels : 1,
				encodeBitRate : 48000,
				format : 'mp3',
			})
			resolve()
		} catch (原因) {
			reject(new Error('无法开始录音，请检查麦克风权限'))
		}
		// #endif

		// #ifdef WEB
		网页录音结果 = null
		网页音频块 = []
		// 整段包一层：executor 里同步抛错会被 Promise 原样 reject，
		// 界面上就会显示「Cannot read properties of undefined」这种天书，这里统一换成人话
		try {
			// 浏览器只在安全上下文（HTTPS 或 localhost）里提供麦克风接口。
			// 手机通过局域网 IP + HTTP 打开页面时 navigator.mediaDevices 是 undefined，
			// 直接调用会抛「Cannot read properties of undefined (reading 'getUserMedia')」。
			const 媒体设备 = navigator.mediaDevices
			if (媒体设备 == null || typeof 媒体设备.getUserMedia != 'function') {
				console.error('网页录音不可用：浏览器没有提供麦克风接口', '协议=' + location.protocol)
				reject(new Error('浏览器禁止录音：请用 HTTPS 打开页面，或改用 App'))
				return
			}
			if (typeof MediaRecorder == 'undefined') {
				console.error('网页录音不可用：浏览器不支持 MediaRecorder')
				reject(new Error('当前浏览器不支持网页录音，请改用 App'))
				return
			}

			媒体设备.getUserMedia({ audio : true }).then((流) => {
				网页录音流 = 流
				const 录制器 = new MediaRecorder(流)
				网页录音器 = 录制器
				录制器.ondataavailable = (事件) => {
					if (事件.data != null && 事件.data.size > 0) 网页音频块.push(事件.data)
				}
				录制器.onerror = () => {
					录音回调.失败('录音失败，请检查麦克风权限')
				}
				录制器.start()
				resolve()
			}).catch((原因) => {
				// 浏览器给的原始错误只留在控制台，界面上给一句能看懂的人话
				console.error('开始录音失败', 原因)
				let 提示 = '无法开始录音，请检查麦克风权限'
				const 错误名 = 原因 != null && 原因.name != null ? '' + 原因.name : ''
				if (错误名 == 'NotAllowedError' || 错误名 == 'SecurityError') {
					提示 = '麦克风权限被拒绝，请在浏览器里允许麦克风'
				} else if (错误名 == 'NotFoundError') {
					提示 = '没有找到麦克风设备'
				} else if (错误名 == 'NotReadableError') {
					提示 = '麦克风被其它程序占用'
				}
				reject(new Error(提示))
			})
		} catch (原因) {
			console.error('开始录音失败', 原因)
			reject(new Error('无法开始录音，请检查麦克风权限'))
		}
		// #endif
	})
}

/** 停止录音并等录音器交出音频。 */
export function 停止录音() : Promise<录音结果> {
	return new Promise<录音结果>((resolve, reject) => {
		录音回调.成功 = (结果) => resolve(结果)
		录音回调.失败 = (原因) => reject(new Error(原因))

		// #ifdef APP
		获取录音器().stop()
		// #endif

		// #ifdef WEB
		const 录制器 = 网页录音器
		if (录制器 == null) {
			reject(new Error('没有正在进行的录音'))
			return
		}
		录制器.onstop = () => {
			const 音频 = new Blob(网页音频块, { type : 录制器.mimeType })
			网页音频块 = []
			网页录音器 = null
			释放网页麦克风()
			if (音频.size == 0) {
				录音回调.失败('没有拿到录音文件')
				return
			}
			网页录音结果 = 音频
			录音回调.成功({
				临时路径 : '',
				时长秒 : Math.max(1, Math.round((Date.now() - 录音开始时刻) / 1000)),
			})
		}
		录制器.stop()
		// #endif
	})
}

// ==================== 上传 ====================

/** 录音停止后立即把原始音频存到可跨重启读取的位置。 */
export function 保存待发送录音(录音 : 录音结果, 客户端消息编号 : string) : Promise<录音结果> {
	const 媒体 = {
		类别: '语音',
		本地路径: 录音.临时路径,
		文件名: 'voice-' + 客户端消息编号 + '.webm',
		时长秒: 录音.时长秒
	}

	// #ifdef APP
	return 持久化待发送媒体(媒体, 客户端消息编号).then((已保存) => ({
		...录音,
		临时路径: 已保存.本地路径,
		本地媒体路径: 已保存.本地路径,
		本地媒体预览地址: 已保存.预览地址 || 已保存.本地路径
	}))
	// #endif

	// #ifdef WEB
	const 音频 = 网页录音结果
	if (音频 == null) return Promise.reject(new Error('没有录音数据'))
	return 保存网页待发送媒体(媒体, 客户端消息编号, 音频).then((已保存) => {
		网页录音结果 = null
		return {
			...录音,
			临时路径: 已保存.本地路径,
			本地媒体路径: 已保存.本地路径,
			本地媒体预览地址: 已保存.预览地址 || ''
		}
	})
	// #endif
}

/** 上传一段录音，返回后端分配的媒体编号。 */
export function 上传语音(临时路径 : string, 时长秒 : number) : Promise<string> {
	const 接口前缀 = 获取API地址()
	if (接口前缀.length == 0) {
		return Promise.reject(new Error('请先在登录页填写接口地址'))
	}

	// #ifdef APP
	return new Promise<string>((resolve, reject) => {
		uni.uploadFile({
			url : 接口前缀 + '/media',
			filePath : 临时路径,
			name : '文件',
			formData : { 时长秒 : 时长秒.toString() },
			header : { Authorization : 'Bearer ' + 获取令牌() },
			success : (响应) => {
				if (响应.statusCode < 200 || 响应.statusCode >= 300) {
					reject(new Error('上传语音失败 (' + 响应.statusCode + ')'))
					return
				}
				try {
					const 内容 = JSON.parse(响应.data) as UTSJSONObject
					const 数据 = 内容['数据'] as UTSJSONObject | null
					const 媒体编号 = 数据 == null ? null : 数据['媒体编号']
					if (typeof 媒体编号 == 'string' && (媒体编号 as string).length > 0) {
						resolve(媒体编号 as string)
						return
					}
					reject(new Error('上传响应里没有媒体编号'))
				} catch (原因) {
					reject(new Error('解析上传响应失败'))
				}
			},
			fail : () => reject(new Error('上传语音失败，请检查网络')),
		})
	})
	// #endif

	// #ifdef WEB
	const 音频Promise = 临时路径.startsWith('indexeddb://')
		? 读取待发送媒体数据(临时路径)
		: (网页录音结果 == null
			? Promise.reject(new Error('没有录音数据'))
			: Promise.resolve(网页录音结果))
	return 音频Promise.then((音频) => {
		return fetch(接口前缀 + '/media?duration=' + 时长秒.toString(), {
			method : 'POST',
			headers : {
				'Content-Type' : 音频.type.length > 0 ? 音频.type : 'audio/webm',
				'Authorization' : 'Bearer ' + 获取令牌(),
			},
			body : 音频,
		})
	}).then((响应) => {
		if (!响应.ok) throw new Error('上传语音失败 (' + 响应.status + ')')
		return 响应.json()
	}).then((内容) => {
		const 报文 = 内容 as UTSJSONObject
		const 数据 = 报文['数据'] as UTSJSONObject | null
		const 媒体编号 = 数据 == null ? null : 数据['媒体编号']
		if (typeof 媒体编号 == 'string' && (媒体编号 as string).length > 0) {
			网页录音结果 = null
			return 媒体编号 as string
		}
		throw new Error('上传响应里没有媒体编号')
	}).catch((原因) => {
		const 错误 = 原因 as Error
		return Promise.reject(new Error(错误.message || '上传语音失败，请检查网络'))
	})
	// #endif
}

