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
	本地路径 : string   // App 端是临时文件路径；网页端是 blob 地址
	文件名 : string     // 带扩展名，后端在 multipart 缺内容类型时按它兜底判断
	时长秒 : number     // 视频时长，图片为 0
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
	// 网页端的临时路径是 blob 地址，先取回二进制再按裸字节上传，
	// 这样 Content-Type 由我们自己定，不必依赖 multipart 各平台的差异
	return new Promise<string>((resolve, reject) => {
		fetch(媒体.本地路径)
			.then((文件响应) => {
				const 文件内容类型 = 文件响应.headers.get('Content-Type') || ''
				return 文件响应.arrayBuffer().then((字节) => ({
					字节,
					文件内容类型,
				}))
			})
			.then((文件) => {
				// 查询参数用英文 duration：手机内置浏览器处理中文参数不稳，后端两个名字都认
				return fetch(接口前缀 + '/media?duration=' + 媒体.时长秒.toString(), {
					method : 'POST',
					headers : {
						'Content-Type' : 内容类型(媒体, 文件.文件内容类型),
						'Authorization' : 'Bearer ' + 获取令牌(),
					},
					body : 文件.字节,
				})
			})
			.then((响应) => {
				if (!响应.ok) {
					reject(new Error('上传失败 (' + 响应.status + ')'))
					return null
				}
				return 响应.json()
			})
			.then((内容) => {
				if (内容 == null) return
				const 报文 = 内容 as UTSJSONObject
				const 数据 = 报文['数据'] as UTSJSONObject | null
				const 媒体编号 = 数据 == null ? null : 数据['媒体编号']
				if (typeof 媒体编号 == 'string' && (媒体编号 as string).length > 0) {
					resolve(媒体编号 as string)
					return
				}
				reject(new Error('上传响应里没有媒体编号'))
			})
			.catch(() => {
				reject(new Error('上传失败，请检查网络'))
			})
	})
	// #endif
}
