/**
 * 图片与视频消息的选择与上传。
 *
 * 需求是「直传不压缩」：选图强制原图，选视频关闭压缩，后端原样落盘，
 * 所以这里不做任何尺寸缩放、不转码、不重新编码。
 *
 * 上传走 POST /media（与语音同一接口），拿回媒体编号后，
 * 发消息时带上媒体编号即可，对方通过 /media/编号 按原图/原视频拉取。
 */

import { 获取API地址, 获取令牌 } from './网络'

/** 一次选中的媒体。图片没有时长，视频有时长。 */
export type 选中的媒体 = {
	类别 : string       // '图片' 或 '视频'，与后端消息类型一致
	本地路径 : string   // 临时路径、应用持久路径或 indexeddb:// 存储键
	预览地址? : string  // 网页端从 IndexedDB 恢复的临时对象地址，不写入 SQLite
	文件名 : string     // 带扩展名，后端在 multipart 缺内容类型时按它兜底判断
	时长秒 : number     // 视频时长，图片为 0
}

// ==================== 持久文件 ====================

// 网页端把原始 Blob 放入 IndexedDB；数据库只保存这个键，不保存媒体二进制。
// #ifdef WEB
const 网页媒体库名 = 'weituo_media_outbox'
const 网页媒体仓库名 = '文件'
const 网页媒体路径前缀 = 'indexeddb://'
const 网页媒体预览地址 = new Map<string, string>()

function 打开网页媒体库() : Promise<IDBDatabase> {
	return new Promise<IDBDatabase>((resolve, reject) => {
		const 请求 = indexedDB.open(网页媒体库名, 1)
		请求.onupgradeneeded = () => {
			const 数据库 = 请求.result
			if (!数据库.objectStoreNames.contains(网页媒体仓库名)) {
				数据库.createObjectStore(网页媒体仓库名)
			}
		}
		请求.onsuccess = () => resolve(请求.result)
		请求.onerror = () => reject(new Error('打开本地媒体存储失败'))
		请求.onblocked = () => reject(new Error('本地媒体存储正在升级，请关闭其它页面后重试'))
	})
}

function 写入网页媒体(编号 : string, 文件 : Blob) : Promise<void> {
	return 打开网页媒体库().then((数据库) => {
		return new Promise<void>((resolve, reject) => {
			const 事务 = 数据库.transaction(网页媒体仓库名, 'readwrite')
			const 请求 = 事务.objectStore(网页媒体仓库名).put(文件, 编号)
			请求.onerror = () => {
				数据库.close()
				reject(new Error('保存本地媒体文件失败'))
			}
			事务.oncomplete = () => {
				数据库.close()
				resolve()
			}
			事务.onabort = () => {
				数据库.close()
				reject(new Error('保存本地媒体文件失败'))
			}
		})
	})
}

export function 读取待发送媒体数据(路径 : string) : Promise<Blob> {
	if (!路径.startsWith(网页媒体路径前缀)) {
		return Promise.reject(new Error('网页媒体存储路径无效'))
	}
	const 编号 = 路径.substring(网页媒体路径前缀.length)
	return 打开网页媒体库().then((数据库) => {
		return new Promise<Blob>((resolve, reject) => {
			const 请求 = 数据库.transaction(网页媒体仓库名, 'readonly')
				.objectStore(网页媒体仓库名).get(编号)
			请求.onsuccess = () => {
				数据库.close()
				const 文件 = 请求.result
				if (文件 instanceof Blob) {
					resolve(文件)
					return
				}
				reject(new Error('本地媒体文件已不存在'))
			}
			请求.onerror = () => {
				数据库.close()
				reject(new Error('读取本地媒体文件失败'))
			}
		})
	})
}

export function 保存网页待发送媒体(媒体 : 选中的媒体, 编号 : string, 文件 : Blob) : Promise<选中的媒体> {
	if (文件.size <= 0) return Promise.reject(new Error('媒体文件为空'))
	const 存储路径 = 网页媒体路径前缀 + 编号
	return 写入网页媒体(编号, 文件).then(() => {
		let 地址 = 网页媒体预览地址.get(存储路径)
		if (地址 == null) {
			地址 = URL.createObjectURL(文件)
			网页媒体预览地址.set(存储路径, 地址)
		}
		return {
			...媒体,
			本地路径: 存储路径,
			预览地址: 地址
		}
	})
}
// #endif

export function 获取待发送媒体预览地址(路径 : string) : Promise<string> {
	if (路径.length == 0) return Promise.reject(new Error('本地媒体路径为空'))

	// #ifdef APP
	return Promise.resolve(路径)
	// #endif

	// #ifdef WEB
	if (!路径.startsWith(网页媒体路径前缀)) return Promise.resolve(路径)
	const 已有地址 = 网页媒体预览地址.get(路径)
	if (已有地址 != null) return Promise.resolve(已有地址)
	return 读取待发送媒体数据(路径).then((文件) => {
		const 地址 = URL.createObjectURL(文件)
		网页媒体预览地址.set(路径, 地址)
		return 地址
	})
	// #endif
}

export function 释放本地媒体预览() : void {
	// #ifdef WEB
	for (const 地址 of 网页媒体预览地址.values()) {
		URL.revokeObjectURL(地址)
	}
	网页媒体预览地址.clear()
	// #endif
}

/** 服务端确认后删除本机发件箱文件；失败消息仍需保留源文件以便重试。 */
export function 删除待发送媒体(路径 : string) : Promise<void> {
	if (路径.length == 0) return Promise.resolve()

	// #ifdef APP
	return new Promise<void>((resolve, reject) => {
		uni.removeSavedFile({
			filePath: 路径,
			success: () => resolve(),
			fail: () => reject(new Error('删除已发送的本地媒体失败'))
		})
	})
	// #endif

	// #ifdef WEB
	if (!路径.startsWith(网页媒体路径前缀)) return Promise.resolve()
	const 编号 = 路径.substring(网页媒体路径前缀.length)
	return 打开网页媒体库().then((数据库) => {
		return new Promise<void>((resolve, reject) => {
			const 事务 = 数据库.transaction(网页媒体仓库名, 'readwrite')
			const 请求 = 事务.objectStore(网页媒体仓库名).delete(编号)
			请求.onerror = () => {
				数据库.close()
				reject(new Error('删除已发送的本地媒体失败'))
			}
			事务.oncomplete = () => {
				数据库.close()
				const 地址 = 网页媒体预览地址.get(路径)
				if (地址 != null) {
					URL.revokeObjectURL(地址)
					网页媒体预览地址.delete(路径)
				}
				resolve()
			}
			事务.onabort = () => {
				数据库.close()
				reject(new Error('删除已发送的本地媒体失败'))
			}
		})
	})
	// #endif
}

/** 先把所选原文件保存到可跨重启读取的位置，再开始上传。 */
export function 持久化待发送媒体(媒体 : 选中的媒体, 编号 : string) : Promise<选中的媒体> {
	// #ifdef APP
	return new Promise<选中的媒体>((resolve, reject) => {
		uni.saveFile({
			tempFilePath: 媒体.本地路径,
			success: (结果) => {
				if (结果.savedFilePath == null || 结果.savedFilePath.length == 0) {
					reject(new Error('没有拿到媒体持久化路径'))
					return
				}
				resolve({
					...媒体,
					本地路径: 结果.savedFilePath,
					预览地址: 结果.savedFilePath
				})
			},
			fail: () => reject(new Error('保存媒体文件失败'))
		})
	})
	// #endif

	// #ifdef WEB
	const 网页媒体路径前缀 = 'indexeddb://'
	return fetch(媒体.本地路径).then((响应) => {
		if (!响应.ok) throw new Error('读取所选媒体文件失败')
		return 响应.blob()
	}).then((文件) => 保存网页待发送媒体(媒体, 编号, 文件))
	// #endif
}

// ==================== 选择 ====================

/**
 * 选图片：只从相册选，sizeType 固定 original，保证拿到原图。
 * 返回空数组表示用户取消，不算失败。
 */
export function 选择图片(最多张数 : number = 9) : Promise<选中的媒体[]> {
	return new Promise<选中的媒体[]>((resolve, reject) => {
		uni.chooseImage({
			count : 最多张数,
			sizeType : ['original'],
			sourceType : ['album'],
			success : (结果) => {
				const 路径列表 = 结果.tempFilePaths
				const 媒体列表 : 选中的媒体[] = []
				if (路径列表 == null) {
					resolve(媒体列表)
					return
				}
				for (let 序号 = 0; 序号 < 路径列表.length; 序号++) {
					const 路径 = 路径列表[序号]
					if (路径 == null || 路径.length == 0) continue
					媒体列表.push({
						类别 : '图片',
						本地路径 : 路径,
						文件名 : 从路径取文件名(路径, 'jpg'),
						时长秒 : 0,
					})
				}
				resolve(媒体列表)
			},
			fail : () => {
				// 用户点取消也会走这里，一律按「没选」处理，不弹错误提示
				resolve([] as 选中的媒体[])
			},
		})
	})
}

/** 选视频：compressed 固定 false，拿到的是原始视频文件。 */
export function 选择视频() : Promise<选中的媒体[]> {
	return new Promise<选中的媒体[]>((resolve, reject) => {
		uni.chooseVideo({
			sourceType : ['album'],
			compressed : false,
			success : (结果) => {
				const 路径 = 结果.tempFilePath
				if (路径 == null || 路径.length == 0) {
					reject(new Error('没有拿到视频文件'))
					return
				}
				// duration 在不同平台上可能缺失，缺了就让后端按 0 存，播放器自己读时长
				const 时长 = Number(结果.duration)
				resolve([{
					类别 : '视频',
					本地路径 : 路径,
					文件名 : 从路径取文件名(路径, 'mp4'),
					时长秒 : 时长 > 0 ? 时长 : 0,
				}])
			},
			fail : () => {
				resolve([] as 选中的媒体[])
			},
		})
	})
}

/** 从路径里取文件名，取不到就按类别给个兜底名（后端靠扩展名判断类型）。 */
function 从路径取文件名(路径 : string, 兜底扩展名 : string) : string {
	const 位置 = 路径.lastIndexOf('/')
	if (位置 < 0 || 位置 == 路径.length - 1) return 'file.' + 兜底扩展名
	const 名字 = 路径.substring(位置 + 1)
	// 网页端的 blob 地址没有扩展名，补一个，否则后端认不出类型
	if (名字.indexOf('.') < 0) return 名字 + '.' + 兜底扩展名
	return 名字
}

/** 按类别给出上传用的内容类型。图片再按扩展名细分，避免 png 被当成 jpg。 */
function 内容类型(媒体 : 选中的媒体, 实际内容类型 : string = '') : string {
	const 小写实际类型 = 实际内容类型.split(';')[0].trim().toLowerCase()
	if (媒体.类别 == '视频' && 小写实际类型.startsWith('video/')) return 小写实际类型
	if (媒体.类别 == '图片' && 小写实际类型.startsWith('image/')) return 小写实际类型

	const 小写名 = 媒体.文件名.toLowerCase()
	if (媒体.类别 == '视频') {
		if (小写名.endsWith('.mov')) return 'video/quicktime'
		if (小写名.endsWith('.webm')) return 'video/webm'
		return 'video/mp4'
	}
	if (小写名.endsWith('.png')) return 'image/png'
	if (小写名.endsWith('.gif')) return 'image/gif'
	if (小写名.endsWith('.webp')) return 'image/webp'
	if (小写名.endsWith('.heic') || 小写名.endsWith('.heif')) return 'image/heic'
	return 'image/jpeg'
}

// ==================== 上传 ====================

/** 上传一个图片或视频，返回后端分配的媒体编号。 */
export function 上传媒体文件(媒体 : 选中的媒体) : Promise<string> {
	const 接口前缀 = 获取API地址()
	if (接口前缀.length == 0) {
		return Promise.reject(new Error('请先在登录页填写接口地址'))
	}

	// #ifdef APP
	return new Promise<string>((resolve, reject) => {
		uni.uploadFile({
			url : 接口前缀 + '/media',
			filePath : 媒体.本地路径,
			name : '文件',
			// 时长放文本字段，后端读 multipart 时会认
			formData : { 时长秒 : 媒体.时长秒.toString() },
			header : { Authorization : 'Bearer ' + 获取令牌() },
			success : (响应) => {
				if (响应.statusCode < 200 || 响应.statusCode >= 300) {
					reject(new Error('上传失败 (' + 响应.statusCode + ')'))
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
			fail : () => reject(new Error('上传失败，请检查网络')),
		})
	})
	// #endif

	// #ifdef WEB
	// 重试时从 IndexedDB 取回原 Blob，新发送首次调用也走同一持久路径。
	const 网页媒体路径前缀 = 'indexeddb://'
	const 文件Promise = 媒体.本地路径.startsWith(网页媒体路径前缀)
		? 读取待发送媒体数据(媒体.本地路径)
		: fetch(媒体.本地路径).then((响应) => {
			if (!响应.ok) throw new Error('读取所选媒体文件失败')
			return 响应.blob()
		})
	return 文件Promise.then((文件) => {
		return fetch(接口前缀 + '/media?duration=' + 媒体.时长秒.toString(), {
			method : 'POST',
			headers : {
				'Content-Type' : 内容类型(媒体, 文件.type),
				'Authorization' : 'Bearer ' + 获取令牌(),
			},
			body : 文件,
		})
	}).then((响应) => {
		if (!响应.ok) throw new Error('上传失败 (' + 响应.status + ')')
		return 响应.json()
	}).then((内容) => {
		const 报文 = 内容 as UTSJSONObject
		const 数据 = 报文['数据'] as UTSJSONObject | null
		const 媒体编号 = 数据 == null ? null : 数据['媒体编号']
		if (typeof 媒体编号 == 'string' && (媒体编号 as string).length > 0) {
			return 媒体编号 as string
		}
		throw new Error('上传响应里没有媒体编号')
	}).catch((原因) => {
		const 错误 = 原因 as Error
		return Promise.reject(new Error(错误.message || '上传失败，请检查网络'))
	})
	// #endif
}
