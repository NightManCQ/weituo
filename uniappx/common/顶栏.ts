/**
 * 顶栏统一返回逻辑。
 *
 * 各页面原先各写一份：有的 navigateBack 失败回首页、有的回通讯录、有的只弹提示，
 * 行为不一致。这里收敛成一条规则，页面顶栏与自绘顶栏都调它。
 *
 * 规则：
 *   1. 页面栈里有上一页就 navigateBack 退回；
 *   2. 页面栈只剩自己（用户直接打开页面、从分享链接进入）时回首页消息列表；
 *   3. navigateBack 本身失败（上一页已被销毁）同样回首页，避免停在无路可退的页面。
 *
 * 兜底统一用 reLaunch：首页不是 pages.json 的 tabBar 页（tabBar 未配置 list），
 * 用 switchTab 会失败；reLaunch 还能清掉残留的页面栈，避免返回时再次卡住。
 */
const 首页消息地址 = '/pages/shou_ye/shou_ye?tab=消息'

export function 顶栏返回() {
  const 页面栈 = getCurrentPages()
  if (页面栈.length > 1) {
    uni.navigateBack({
      fail: () => { uni.reLaunch({ url: 首页消息地址 }) }
    })
    return
  }
  uni.reLaunch({ url: 首页消息地址 })
}
