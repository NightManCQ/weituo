import { ref } from "vue";
import { 获取令牌, 读取当前用户, 发送请求 } from "../common/网络";
import type { 消息会话 } from "../common/类型";

// 会话列表只保存后端 GET /my/message-conversations 的真实数据。
// 之前这里内联了一批设计稿假会话（含写死的 u/、q/ 主题），会混进 MQTT 订阅列表，
// 新账号订阅别人的主题会被 EMQX 按 ACL 拒绝，整批订阅可能一起失败。
export const 会话列表 = ref<消息会话[]>([]);
export const 会话列表正在加载 = ref(false);
export const 会话列表加载错误 = ref("");
// 设计稿演示会话的未读数。演示会话列表已整体注释掉，这里保持 0，
// 底栏角标与列表未读徽章只反映真实会话的新消息条数。
export const 演示未读数 = ref(0);

let 正在加载的请求: Promise<消息会话[]> | null = null;

// 当前正停留在哪个会话页：在页内的消息直接渲染，不计未读。
// 由聊天页 onLoad/onShow 设置、onHide 清除。
let 当前打开会话编号 = "";

// 兜底补拉的节流：MQTT 消息可能成批到达，不能每条都打一次 HTTP
let 上次兜底刷新 = 0;
let 兜底刷新任务: Promise<void> | null = null;
// 兜底补拉期间收到消息的会话：拉回来的列表里它们至少要显示 1 条未读
const 待补未读编号 = new Set<string>();

// ---------------- 会话列表变更通知 ----------------
// 页面不能只靠 computed 派生：uni-app x 原生端对「ref 数组整体替换 -> computed 派生数组」
// 这条链不一定重算，卡片里的 最近消息/未读 就停在旧值。
// 这里改成显式通知：数据一变就回调，页面自己重建一份列表并整表赋值。
type 会话列表监听器 = () => void;
const 会话列表监听器集合 = new Set<会话列表监听器>();

export function 监听会话列表变化(回调: 会话列表监听器): () => void {
  会话列表监听器集合.add(回调);
  return () => {
    会话列表监听器集合.delete(回调);
  };
}

function 通知会话列表变化(): void {
  会话列表监听器集合.forEach((回调) => {
    try {
      回调();
    } catch (原因) {
      console.error("会话列表变更监听失败", 原因);
    }
  });
}


export function 设置当前打开会话(会话编号: string): void {
  当前打开会话编号 = 会话编号;
}

export function 清除当前打开会话(会话编号?: string): void {
  if (会话编号 == null || 当前打开会话编号 == 会话编号) 当前打开会话编号 = "";
}

/** 会话键：类型 + 编号 才是唯一，不同表里的 uuid 撞车时不至于串行 */
function 会话键(会话: 消息会话): string {
  return `${会话.会话类型}:${会话.会话编号}`;
}

function 比较最近消息时间(左侧: 消息会话, 右侧: 消息会话): number {
  const 左侧时间 = new Date(左侧.最近消息时间).getTime();
  const 右侧时间 = new Date(右侧.最近消息时间).getTime();
  const 左侧有效 = !Number.isNaN(左侧时间);
  const 右侧有效 = !Number.isNaN(右侧时间);
  if (!左侧有效) return 右侧有效 ? 1 : 0;
  if (!右侧有效) return -1;
  return 右侧时间 - 左侧时间;
}

function 排序会话列表(列表: 消息会话[]): 消息会话[] {
  return 列表.slice().sort(比较最近消息时间);
}

/**
 * 查找会话。
 * 只按 会话编号 命中（群聊/委托的 会话编号 就是 群组编号），
 * 不再拿 关联编号 兜底：好友验证/群邀请的 关联编号 是申请人/群组编号，
 * 会让一条群消息错刷到邀请卡片上。MQTT主题 只在没给编号时用。
 */
function 查找会话索引(会话编号: string, MQTT主题: string = ""): number {
  if (会话编号 != "") {
    const 索引 = 会话列表.value.findIndex((会话) => 会话.会话编号 == 会话编号);
    if (索引 >= 0) return 索引;
  }
  if (MQTT主题 != "") {
    return 会话列表.value.findIndex((会话) => 会话.MQTT主题 != null && 会话.MQTT主题 == MQTT主题);
  }
  return -1;
}

/**
 * 收到实时消息后更新会话的「最近消息」。
 *
 * 必须整条替换 + 整表替换：uni-app x 里对数组元素内部字段赋值不一定触发视图刷新，
 * 直接 `会话.最近消息 = x` 会出现「数据变了、列表没动」。
 *
 * 返回 false 的两种情况：会话不在列表（调用方要去补拉）、事件时间不比现有新（重投/乱序）。
 */
export function 更新会话最近消息(
  会话编号: string,
  最近消息: string,
  最近消息时间: string,
  MQTT主题: string = "",
  是自己发的: boolean = false,
): boolean {
  const 索引 = 查找会话索引(会话编号, MQTT主题);
  if (索引 < 0) return false;

  const 原会话 = 会话列表.value[索引];
  const 新时间 = 最近消息时间 != "" ? 最近消息时间 : new Date().toISOString();
  const 原时间值 = new Date(原会话.最近消息时间).getTime();
  const 新时间值 = new Date(新时间).getTime();
  // QoS 1 重投或乱序事件会带旧时间戳：不比现有时间新就不覆盖，避免未读数被重复累加
  if (!Number.isNaN(原时间值) && !Number.isNaN(新时间值) && 新时间值 <= 原时间值) return false;

  const 在会话页内 = 原会话.会话编号 == 当前打开会话编号;
  // 自己发的消息（同一账号在另一台设备上发的）只更新摘要，不计未读
  const 计入未读 = !在会话页内 && !是自己发的;
  const 新列表 = 会话列表.value.slice();
  新列表[索引] = {
    ...原会话,
    最近消息,
    最近消息时间: 新时间,
    新消息条数: 计入未读 ? (原会话.新消息条数 ?? 0) + 1 : (在会话页内 ? 0 : (原会话.新消息条数 ?? 0)),
  };
  会话列表.value = 排序会话列表(新列表);
  通知会话列表变化();
  return true;
}

/**
 * 收到实时消息（私聊/群聊）的统一入口，由 common/实时.ts 调用。
 *
 * 以前只调 更新会话最近消息：会话不在列表里（刚登录还没拉到列表、首次收到某个会话的消息、
 * 刚同意好友申请还没刷新）就直接丢弃，会话列表永远不出这条新消息。
 * 这里补上兜底：找不到会话就补拉一次 GET /my/message-conversations。
 */
export function 应用会话实时消息(
  会话编号: string,
  消息正文: string,
  创建时间: string,
  MQTT主题: string = "",
  是自己发的: boolean = false,
): void {
  // 先判存在性再更新：update 返回 false 有两种原因（会话不在列表、事件比现有更旧），
  // 只有前者才需要补拉；重投/乱序的老事件不能白白打一次 HTTP，还会吃掉节流窗口。
  const 索引 = 查找会话索引(会话编号, MQTT主题);
  console.log("[会话列表] 实时消息", 会话编号, MQTT主题, "命中索引=", 索引, "列表长度=", 会话列表.value.length);
  if (索引 >= 0) {
    更新会话最近消息(会话编号, 消息正文, 创建时间, MQTT主题, 是自己发的);
    return;
  }
  按需补拉会话列表(会话编号, 是自己发的);
}

function 按需补拉会话列表(会话编号: string, 是自己发的: boolean = false): void {
  // 自己发的消息补拉回来也不能算未读
  if (!是自己发的 && 会话编号 != "" && 会话编号 != 当前打开会话编号 && !待补未读编号.has(会话编号)) {
    待补未读编号.add(会话编号);
  }
  if (兜底刷新任务 != null) return;
  const 现在 = Date.now();
  if (现在 - 上次兜底刷新 < 2000) return;
  上次兜底刷新 = 现在;
  兜底刷新任务 = 刷新会话列表()
    .then(() => {})
    .catch((原因) => {
      console.error("会话列表兜底刷新失败", 原因);
    })
    .then(() => {
      兜底刷新任务 = null;
    });
}

export function 清零会话新消息条数(会话编号: string): void {
  const 索引 = 查找会话索引(会话编号, `q/${会话编号}`);
  if (索引 < 0) return;
  if ((会话列表.value[索引].新消息条数 ?? 0) == 0) return;
  const 新列表 = 会话列表.value.slice();
  新列表[索引] = { ...新列表[索引], 新消息条数: 0 };
  会话列表.value = 新列表;
  通知会话列表变化();
}

export function 全部清零会话新消息条数(): void {
  if (会话列表.value.length == 0) return;
  会话列表.value = 会话列表.value.map((会话) => ({ ...会话, 新消息条数: 0 }));
  通知会话列表变化();
}

export function 新增或刷新会话(会话: 消息会话): void {
  const 键 = 会话键(会话);
  const 索引 = 会话列表.value.findIndex((项目) => 会话键(项目) == 键);
  if (索引 < 0) {
    会话列表.value = [会话, ...会话列表.value];
    通知会话列表变化();
    return;
  }
  const 新列表 = 会话列表.value.slice();
  新列表[索引] = { ...新列表[索引], ...会话 };
  会话列表.value = 新列表;
  通知会话列表变化();
}

export function 移除会话(会话编号: string, 会话类型?: string): void {
  const 过滤后 = 会话列表.value.filter((会话) =>
    会话.会话编号 != 会话编号 ||
    (会话类型 != null && 会话.会话类型 != 会话类型),
  );
  if (过滤后.length == 会话列表.value.length) return;
  会话列表.value = 过滤后;
  通知会话列表变化();
}

/**
 * 同意好友申请后，把「好友验证」卡片换成真正的「好友」会话。
 * 会话编号必须是后端 好友_会话.会话编号（同意接口返回），不能前端拼：
 * 客户端订阅的是 c/会话编号，拼一个假编号既订阅不到消息，也违反「会话编号全局唯一数据源」。
 */
export function 转换好友验证为好友会话(申请编号: string, 会话编号: string): void {
  const 验证会话索引 = 会话列表.value.findIndex((会话) =>
    会话.会话编号 == 申请编号 && 会话.会话类型 == "好友验证",
  );
  if (验证会话索引 < 0) return;
  const 验证会话 = 会话列表.value[验证会话索引];
  const 好友会话: 消息会话 = {
    会话类型: "好友",
    会话编号,
    关联编号: 验证会话.关联编号,
    会话名称: 验证会话.会话名称,
    联系人昵称: 验证会话.联系人昵称,
    会话说明: "好友私聊",
    最近消息: null,
    最近消息时间: 验证会话.最近消息时间,
    会话状态: null,
    成员数: null,
    MQTT主题: `c/${会话编号}`,
  };
  会话列表.value = [
    好友会话,
    ...会话列表.value.filter((会话, 索引) => 索引 != 验证会话索引),
  ];
  通知会话列表变化();
}

/**
 * 拉取真实会话列表。
 *
 * 后端不返回未读条数，刷新时必须把本地已累计的 新消息条数 按会话键带过去，
 * 否则「收到消息 → 兜底刷新」会把刚亮起来的角标清掉。
 */
export function 刷新会话列表(): Promise<消息会话[]> {
  if (!获取令牌() || !读取当前用户()) {
    会话列表.value = [];
    会话列表加载错误.value = "";
    return Promise.resolve([]);
  }

  if (正在加载的请求) return 正在加载的请求;

  会话列表正在加载.value = true;
  正在加载的请求 = 发送请求<消息会话[]>("/my/message-conversations")
    .then((列表) => {
      会话列表.value = 合并本地未读(列表, 会话列表.value);
      会话列表加载错误.value = "";
      通知会话列表变化();
      return 会话列表.value;
    })
    .catch((原因) => {
      会话列表加载错误.value = 原因 instanceof Error ? 原因.message : "会话列表加载失败";
      throw 原因;
    })
    .finally(() => {
      正在加载的请求 = null;
      会话列表正在加载.value = false;
    });
  return 正在加载的请求;
}

function 合并本地未读(新列表: 消息会话[], 旧列表: 消息会话[]): 消息会话[] {
  const 旧未读 = new Map<string, number>();
  旧列表.forEach((会话) => 旧未读.set(会话键(会话), 会话.新消息条数 ?? 0));
  const 合并后 = 新列表.map((会话) => {
    let 条数 = 旧未读.get(会话键(会话)) ?? 0;
    if (待补未读编号.has(会话.会话编号)) 条数 = Math.max(条数, 1);
    if (会话.会话编号 == 当前打开会话编号) 条数 = 0;
    return { ...会话, 新消息条数: 条数 };
  });
  待补未读编号.clear();
  return 排序会话列表(合并后);
}


// ---------------- 实时业务事件处理 ----------------
// 由 common/实时.ts 在解析出标准化事件后调用：把「事件 -> 会话列表变更」的业务规则
// 收敛在状态层，实时层只负责连接与解析，不再反向依赖会话页面的内部函数。

function 读取事件值(记录: Record<string, unknown>, 名称列表: string[]): unknown {
  for (const 名称 of 名称列表) {
    const 值 = 记录[名称];
    if (值 !== undefined && 值 !== null) return 值;
  }
  return undefined;
}

export function 处理实时业务事件(
  事件类型: string,
  事件数据: Record<string, unknown>,
  原始事件: Record<string, unknown>,
  会话编号: string | undefined,
  主题: string,
  当前用户编号: string | undefined,
): void {
  if (事件类型 == "私聊消息已创建") {
    const 消息正文 = 读取事件值(事件数据, ["消息正文", "message_body"]);
    const 创建时间 = 读取事件值(事件数据, ["创建时间", "created_at", "发生时间"]);
    const 私聊会话编号 = 读取事件值(事件数据, ["会话编号", "conversation_id"]) ?? 会话编号;
    const 发送者编号 = 读取事件值(事件数据, ["发送者编号", "sender_id"]);
    // c/主题是会话级主题：发送方自己也会收到一份，用来在别的端/会话列表侧同步，
    // 但自己发的消息不能计未读，否则同一账号在另一台设备上发的消息会亮红点。
    const 是自己发的 = typeof 发送者编号 == "string" && 发送者编号 == 当前用户编号;
    if (typeof 私聊会话编号 == "string" && typeof 消息正文 == "string") {
      应用会话实时消息(私聊会话编号, 消息正文, typeof 创建时间 == "string" ? 创建时间 : new Date().toISOString(), 主题, 是自己发的);
    }
  }

  if (事件类型 == "群聊消息已创建") {
    const 消息正文 = 读取事件值(事件数据, ["消息正文", "message_body"]);
    const 创建时间 = 读取事件值(事件数据, ["创建时间", "created_at", "发生时间"]);
    const 群组编号 = 读取事件值(事件数据, ["群组编号", "group_id"]);
    const 发送者编号 = 读取事件值(事件数据, ["发送者编号", "sender_id"]);
    // 自己发的群消息也要更新会话列表（多端登录时另一台设备只靠 q/ 主题才能看到最新一条），
    // 但同样不计未读；重复投递/乱序由 应用会话实时消息 的时间戳比较挡掉。
    const 是自己发的 = typeof 发送者编号 == "string" && 发送者编号 == 当前用户编号;
    if (typeof 消息正文 == "string") {
      应用会话实时消息(typeof 群组编号 == "string" ? 群组编号 : "", 消息正文, typeof 创建时间 == "string" ? 创建时间 : new Date().toISOString(), 主题, 是自己发的);
    }
  }

  const 是当前用户通知主题 = 主题 == `u/${当前用户编号}`;

  if (是当前用户通知主题 && 事件类型 == "好友验证已创建") {
    const 申请编号 = 读取事件值(事件数据, ["申请编号", "request_id"]);
    const 申请人编号 = 读取事件值(事件数据, ["申请人编号", "request_user_id"]);
    const 申请人登录名 = 读取事件值(事件数据, ["申请人登录名", "requester_login_name"]);
    const 申请人昵称 = 读取事件值(事件数据, ["申请人昵称", "requester_nickname"]);
    const 申请附言 = 读取事件值(事件数据, ["申请附言", "request_message"]);
    if (typeof 申请编号 == "string" && typeof 申请人编号 == "string") {
      新增或刷新会话({
        会话类型: "好友验证",
        会话编号: 申请编号,
        关联编号: 申请人编号,
        会话名称: typeof 申请人昵称 == "string" ? 申请人昵称 : typeof 申请人登录名 == "string" ? 申请人登录名 : "好友验证",
        联系人昵称: typeof 申请人昵称 == "string" ? 申请人昵称 : null,
        会话说明: "好友验证",
        最近消息: typeof 申请附言 == "string" ? 申请附言 : "请求添加你为好友",
        最近消息时间: typeof 原始事件.发生时间 == "string" ? 原始事件.发生时间 : new Date().toISOString(),
        会话状态: "待接受",
        成员数: null,
        申请人登录名: typeof 申请人登录名 == "string" ? 申请人登录名 : null,
        申请附言: typeof 申请附言 == "string" ? 申请附言 : null,
      });
    }
  }

  if (是当前用户通知主题 && 事件类型 == "群聊邀请已创建") {
    const 邀请编号 = 读取事件值(事件数据, ["邀请编号", "invitation_id"]);
    const 群组编号 = 读取事件值(事件数据, ["群组编号", "group_id"]);
    const 群组名称 = 读取事件值(事件数据, ["群组名称", "group_name"]);
    const 邀请人编号 = 读取事件值(事件数据, ["邀请人编号", "inviter_user_id"]);
    if (typeof 邀请编号 == "string" && typeof 群组编号 == "string") {
      新增或刷新会话({
        会话类型: "群邀请",
        会话编号: 邀请编号,
        关联编号: 群组编号,
        会话名称: typeof 群组名称 == "string" ? 群组名称 : "群聊邀请",
        联系人昵称: null,
        会话说明: "群聊邀请",
        最近消息: typeof 群组名称 == "string" ? `邀请你加入群聊：${群组名称}` : "邀请你加入群聊",
        最近消息时间: typeof 原始事件.发生时间 == "string" ? 原始事件.发生时间 : new Date().toISOString(),
        会话状态: "待接受",
        成员数: null,
      });
    }
  }
}
