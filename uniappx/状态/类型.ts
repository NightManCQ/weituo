import type { 用户 } from "../common/类型"

/** App.uvue 在 onLaunch 里由 uni.getSystemInfo 填充的系统信息 */
export type 系统信息类型 = {
  设备类型?: string
  系统主题?: string
  系统名?: string
  系统版本?: string
  屏幕宽度?: number
  屏幕高度?: number
  设备品牌?: string
  设备型号?: string
  窗口顶高?: number
  窗口底高?: number
  系统语言?: string
}

/** 全局 store 持有的状态 */
export type 全局状态 = {
  系统信息: 系统信息类型
  用户信息: 用户 | null
}
