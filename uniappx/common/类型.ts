export type 用户 = {
  用户编号: string
  登录名: string
  昵称: string
}

/**
 * 登录与注册接口（/auth/login、/auth/register）返回的数据。
 * 后端外层还包了一层 { 状态码, 消息, 数据 }，网络层已经剥掉，这里只是 数据 部分。
 * 后端不再下发 MQTT 地址：MQTT 地址统一由用户在登录页填写。
 */
export type 认证响应 = {
  访问令牌: string
  令牌类型: string
  用户: 用户
}

/** POST /auth/mqtt-token 返回的令牌及其完整订阅授权主题 */
export type 消息凭据 = {
  访问令牌: string
  订阅主题: string[]
}

export type 用户详细信息 = {
  用户编号: string
  登录名: string
  昵称: string
  账号状态: string
  创建时间: string
  是否好友: boolean
}

export type 群聊成员详情 = {
  用户编号: string
  登录名: string
  昵称: string
  成员角色: string
  加入时间: string
}

export type 群聊详细信息 = {
  群组编号: string
  关联任务编号: string | null
  群组状态: string
  群组名称: string
  群组公告: string
  群主编号: string
  最后消息序号: number
  成员列表: 群聊成员详情[]
}

export type 任务位置 = {
  经度: number
  纬度: number
  国: string | null
  省: string | null
  市: string | null
  县: string | null
  镇: string | null
  村: string | null
  地址: string | null
}

// 地图中心点附近的一个可选地址（高德周边搜索 POI）
export type 周边地址 = {
  编号: string
  名称: string
  地址: string | null
  省: string | null
  市: string | null
  县: string | null
  经度: number
  纬度: number
  距离: number
}

export type 周边地址结果 = {
  经度: number
  纬度: number
  半径: number
  // 实际生效的关键词，null 表示这次是周边地址而不是关键词搜索
  关键词: string | null
  地址列表: 周边地址[]
}

export type 任务 = {
  任务编号: string
  发布者编号: string
  接单者编号: string | null
  标题: string
  描述: string
  任务状态: string
  截止时间: string | null
  创建时间: string
  版本号: number
  位置: 任务位置 | null
  报酬积分: number | null
  投标截止时间: string | null
}

export type 任务投标 = {
  投标编号: string
  任务编号: string
  投标用户编号: string
  投标状态: string
  报价积分: number
  投标说明: string
  预计完成时间: string | null
  创建时间: string
  更新时间: string
  投标用户昵称?: string
}

export type 消息会话 = {
  会话类型: '委托' | '好友' | '群聊' | '群邀请' | '好友验证' | '微信'
  会话编号: string
  关联编号: string
  任务编号?: string | null
  会话名称: string
  联系人昵称: string | null
  会话说明: string
  最近消息: string | null
  最近消息时间: string
  会话状态: string | null
  成员数: number | null
  邀请人编号?: string | null
  过期时间?: string | null
  申请人登录名?: string | null
  申请附言?: string | null
  新消息条数?: number
  MQTT主题?: string
  /** 微信会话最新一条消息的投递状态：待发送 / 已发送 / 发送失败；其他会话为 null */
  最近投递状态?: string | null
}

/** POST /my/message-conversations/{type}/{id}/restore 返回的数据 */
export type 消息会话恢复结果 = {
  消息: string
  是否已恢复: boolean
}

/**
 * 微信中转会话里的一条消息。
 * 方向为「微信来信」表示对方发来的消息，「主人回复」表示主人在本应用里回复的消息；
 * 投递状态只有回复才有意义：待发送 / 已发送 / 发送失败。
 */
export type 微信消息 = {
  消息编号: string
  会话编号: string
  同步序号: number
  方向: string
  微信消息序号: number | null
  发送者: string
  发送者显示名: string
  消息类型: string
  消息正文: string
  音频地址: string | null
  语音时长秒: number | null
  媒体地址: string | null
  视频时长秒: number | null
  投递状态: string
  失败原因: string | null
  客户端消息编号: string | null
  创建时间: string
}

export type 好友联系人 = {
  项目类型: '好友'
  拼英: string
  用户编号: string
  登录名: string
  昵称: string
  建立时间: string
}

/** GET /my/friends 返回的好友项；联系人列表里的好友项多 项目类型 与 拼英 两个字段 */
export type 好友 = {
  用户编号: string
  登录名: string
  昵称: string
  建立时间: string
}

/** GET /my/friend-conversations 返回的好友会话项；发消息前用它取会话编号 */
export type 好友聊天会话 = {
  会话编号: string
  联系人编号: string
  联系人昵称: string
  最近消息: string | null
  最近消息时间: string | null
}

export type 群聊联系人 = {
  项目类型: '群聊'
  拼英: string
  群组编号: string
  群组名称: string
  群组公告: string
  成员数: number
  最近消息: string | null
  最近消息时间: string | null
}

/** GET /my/contacts 返回的微信联系人项：由窗口控制台从本机同步上来，归属微信链路 */
export type 微信联系人 = {
  项目类型: '微信联系人'
  拼英: string
  微信标识: string
  显示名: string
  昵称: string
  备注: string
  微信账号: string
  类型: string
  会话编号: string | null
}

export type 联系人列表数据 = {
  数据: (好友联系人 | 群聊联系人 | 微信联系人)[]
  联系人个数: number
  群聊个数: number
  微信联系人数: number
}

export type 群邀请 = {
  邀请编号: string
  群组编号: string
  群组名称: string
  邀请人编号: string
  邀请人昵称: string
  创建时间: string
  过期时间: string
}

export type 群消息 = {
  消息编号: string
  群组编号: string
  群内序号: number
  发送者编号: string
  发送者昵称: string
  客户端消息编号: string
  消息类型: string
  消息正文: string
  音频地址: string | null
  语音时长秒: number | null
  媒体地址: string | null
  视频时长秒: number | null
  创建时间: string
}

export type 好友消息 = {
  消息编号: string
  会话编号: string
  同步序号: number
  发送者编号: string
  发送者昵称: string
  客户端消息编号: string
  消息类型: string
  消息正文: string
  音频地址: string | null
  语音时长秒: number | null
  媒体地址: string | null
  视频时长秒: number | null
  创建时间: string
}

/**
 * 好友私聊与群聊消息共用的字段：聊天页的去重、合并与渲染只用到这几项，
 * 所以两种会话共用一份消息列表，不为群聊另建一套结构。
 */
export type 聊天消息 = {
  消息编号: string
  发送者编号: string
  发送者昵称: string
  客户端消息编号: string
  消息正文: string
  创建时间: string
}

export type 聊天缓存类型 = '好友' | '群聊' | '微信'

export type 聊天缓存写入项 = {
  消息编号: string
  客户端消息编号: string | null
  同步序号: number
  创建时间: string
  消息JSON: string
}

export type 聊天缓存记录 = {
  归属用户编号: string
  会话类型: 聊天缓存类型
  会话编号: string
  消息编号: string
  客户端消息编号: string | null
  同步序号: number
  创建时间: string
  消息JSON: string
}

export type 聊天缓存分页游标 = {
  同步序号: number
  创建时间: string
  消息编号: string
}

export type 聊天缓存快照 = {
  消息列表: 聊天缓存记录[]
  同步序号: number
}

/** POST /my/friend-requests/{申请编号}/accept 的返回：会话编号来自 好友_会话 表 */
export type 同意好友申请结果 = {
  消息: string
  会话编号: string
  好友编号: string
}

export type 积分账户 = {
  可用积分: number
  冻结积分: number
  总积分: number
}

export type 积分流水 = {
  流水编号: string
  交易类型: string
  说明: string
  可用变动: number
  冻结变动: number
  创建时间: string
}
