import { ref } from 'vue'
import { 获取令牌, 读取当前用户, 发送请求 } from '../../common/网络'
import {
  等待数据库就绪,
  联系人项目键,
  查询联系人列表,
  批量保存联系人,
  删除多余联系人,
} from '../../common/数据库'
import type { 联系人列表数据 } from '../../common/类型'

/**
 * 联系人列表状态：与 状态/会话列表.ts 一致的「本地优先」流程。
 *
 * 1. 进入通讯录页时，先等本地数据库就绪，把 SQLite 联系人表渲染出来（不等接口、不清空首屏）；
 * 2. 并行发 GET /my/contacts，接口回来后覆盖内存并整表对齐本地 SQLite：
 *    逐条 upsert + 删除服务端已不存在的旧行；
 * 3. 本地读写全部包在 try/catch 里，数据库不可用只记日志，页面照常走接口；
 * 4. 按 归属用户编号 隔离数据，换号时先清内存再读新账号的本地缓存，避免串号。
 */
export const 联系人列表 = ref<联系人列表数据>({
  数据: [],
  联系人个数: 0,
  群聊个数: 0,
  微信联系人数: 0,
})
export const 联系人列表正在加载 = ref(false)
export const 联系人列表加载错误 = ref('')

let 正在加载联系人列表的请求: Promise<联系人列表数据> | null = null
let 上次用户编号 = ''

/** 读本地联系人表并直接渲染 */
async function 读取并渲染本地联系人(归属用户编号: string): Promise<void> {
  await 等待数据库就绪()
  try {
    const 记录 = 查询联系人列表(归属用户编号)
    let 好友数 = 0
    let 群聊数 = 0
    let 微信数 = 0
    for (let 序号 = 0; 序号 < 记录.length; 序号++) {
      if (记录[序号].项目类型 == '好友') 好友数++
      else if (记录[序号].项目类型 == '群聊') 群聊数++
      else 微信数++
    }
    联系人列表.value = {
      数据: 记录,
      联系人个数: 好友数,
      群聊个数: 群聊数,
      微信联系人数: 微信数,
    }
    console.log('本地联系人首显', 归属用户编号, 记录.length)
  } catch (原因) {
    console.error('读取本地联系人列表失败', 原因)
  }
}

/** 用接口返回的权威联系人列表整表对齐本地 SQLite */
function 落库全部联系人(归属用户编号: string, 列表: 联系人列表数据): void {
  try {
    批量保存联系人(归属用户编号, 列表.数据)
    const 保留键: string[] = []
    for (let 序号 = 0; 序号 < 列表.数据.length; 序号++) {
      保留键.push(联系人项目键(列表.数据[序号]))
    }
    删除多余联系人(归属用户编号, 保留键)
  } catch (原因) {
    console.error('联系人列表写入本地数据库失败', 原因)
  }
}

export function 刷新联系人列表(): Promise<联系人列表数据> {
  const 用户 = 读取当前用户()
  if (!获取令牌() || 用户 == null) {
    联系人列表.value = {
      数据: [],
      联系人个数: 0,
      群聊个数: 0,
      微信联系人数: 0,
    }
    上次用户编号 = ''
    联系人列表加载错误.value = ''
    return Promise.resolve(联系人列表.value)
  }

  if (正在加载联系人列表的请求) return 正在加载联系人列表的请求

  const 归属用户编号 = 用户.用户编号
  const 换号 = 归属用户编号 != 上次用户编号
  上次用户编号 = 归属用户编号
  if (换号) {
    联系人列表.value = {
      数据: [],
      联系人个数: 0,
      群聊个数: 0,
      微信联系人数: 0,
    }
  }

  联系人列表正在加载.value = true
  // 两路并行，接口不等本地读；合并与回写等本地读完，避免本地数据晚到把接口结果盖掉
  const 本地读取: Promise<void> = 联系人列表.value.数据.length == 0
    ? 读取并渲染本地联系人(归属用户编号)
    : Promise.resolve()
  const 接口请求: Promise<联系人列表数据> = 发送请求<联系人列表数据>('/my/contacts')
  const 两路: [Promise<void>, Promise<联系人列表数据>] = [本地读取, 接口请求]
  正在加载联系人列表的请求 = Promise.all(两路)
    .then((结果) => {
      const 列表 = 结果[1]
      const 规范化: 联系人列表数据 = {
        数据: Array.isArray(列表?.数据) ? 列表.数据 : [],
        联系人个数: typeof 列表?.联系人个数 == 'number' ? 列表.联系人个数 : 0,
        群聊个数: typeof 列表?.群聊个数 == 'number' ? 列表.群聊个数 : 0,
        微信联系人数: typeof 列表?.微信联系人数 == 'number' ? 列表.微信联系人数 : 0,
      }
      联系人列表.value = 规范化
      联系人列表加载错误.value = ''
      // 接口回来的列表是权威数据：整表对齐本地，下次启动才能先渲染出正确内容
      落库全部联系人(归属用户编号, 规范化)
      return 规范化
    })
    .catch((原因) => {
      联系人列表加载错误.value = 原因 instanceof Error ? 原因.message : '加载联系人列表失败'
      throw 原因
    })
    .finally(() => {
      正在加载联系人列表的请求 = null
      联系人列表正在加载.value = false
    })
  return 正在加载联系人列表的请求
}

export function 发送好友申请(目标用户编号 : string, 附言 : string) : Promise<unknown> {
 return 发送请求('/my/friend-requests', {
   method: 'POST',
   data: {
     目标用户编号: 目标用户编号,
     申请附言: 附言,
   } as UTSJSONObject,
 })
}
