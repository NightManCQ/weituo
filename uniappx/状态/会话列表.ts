import { ref } from "vue";
import { 获取令牌, 读取当前用户, 发送请求 } from "../common/网络";
import type { 消息会话, 消息会话恢复结果 } from "../common/类型";
import {
  保存会话,
  批量保存会话,
  删除会话,
  删除多余会话,
  等待数据库就绪,
  查询会话列表 as 查询本地会话列表,
} from "../common/数据库";
import type { 会话记录 } from "../common/数据库";

// 会话列表只保存后端 GET /my/message-conversations 的真实数据。
// 之前这里内联了一批设计稿假会话（含写死的 u/、q/ 主题），会混进 MQTT 订阅列表，
// 新账号订阅别人的主题会被 EMQX 按 ACL 拒绝，整批订阅可能一起失败。
export const 会话列表 = ref<消息会话[]>([]);
export const 会话列表正在加载 = ref(false);
export const 会话列表加载错误 = ref("");

let 正在加载的请求: Promise<消息会话[]> | null = null;

// 上次成功刷新的时间戳：启动时登录初始化已经拉过一次，
// 消息页紧接着挂载再拉就是重复请求，刚拉过就让页面直接用现成数据
let 上次刷新成功时间 = 0;

/** 会话列表是否刚拉过（默认 1.5 秒内算刚拉过），用来避免启动时重复请求 */
export function 会话列表刚刚刷新过(毫秒数: number = 1500): boolean {
  return Date.now() - 上次刷新成功时间 < 毫秒数;
}

// 当前正停留在哪个会话页：在页内的消息直接渲染，不计未读。
// 由聊天页 onLoad/onShow 设置、onHide 清除。
let 当前打开会话编号 = "";

// 兜底补拉的防抖：MQTT 消息可能成批到达，不能每条都打一次 HTTP，
// 但也不能用固定节流把窗口内最后一条新会话消息丢掉
let 补拉防抖定时器: ReturnType<typeof setTimeout> | null = null;
let 兜底刷新任务: Promise<void> | null = null;
// 兜底补拉期间收到消息的会话：拉回来的列表里它们至少要显示 1 条未读
const 待补未读编号 = new Set<string>();

// 微信链路混用了两套时钟：自己发的回复用服务器 Utc::now()，
// 对方来信用手机微信的秒级时间戳。直接比较「事件时间 <= 现有最近消息时间」
// 会把对方消息误判成旧事件（尤其自己刚发过回复时），所以微信会话改用事件编号去重。
const 已应用微信事件编号 = new Set<string>();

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

// ---------------- 本地 SQLite：先读本地渲染，接口回来再更新 ----------------
// 业务规则：页面首屏不等接口。先把这台设备上次的会话画出来，接口回来再覆盖并回写本地。
// 本地读写全部包在 try/catch 里：数据库不可用（平台不支持、引擎没加载好）时只记日志，
// 页面照常走接口，不能因为本地库出问题就白屏。

/** 把本地会话表的一行转成页面用的 消息会话 */
function 本地记录转会话(记录: 会话记录): 消息会话 {
  return {
    会话类型: 记录.会话类型 as 消息会话["会话类型"],
    会话编号: 记录.会话编号,
    关联编号: 记录.关联编号,
    任务编号: 记录.任务编号,
    会话名称: 记录.会话名称,
    联系人昵称: 记录.联系人昵称,
    会话说明: 记录.会话说明,
    最近消息: 记录.最近消息,
    最近消息时间: 记录.最近消息时间,
    会话状态: 记录.会话状态,
    成员数: 记录.成员数,
    邀请人编号: 记录.邀请人编号,
    过期时间: 记录.过期时间,
    申请人登录名: 记录.申请人登录名,
    申请附言: 记录.申请附言,
    新消息条数: 记录.未读数,
    MQTT主题: 记录.MQTT主题,
  };
}

/**
 * 读本地会话并直接渲染。
 * 引擎可能还在加载（页面挂载比启动初始化更早），所以先等数据库就绪再读；
 * 读失败只记日志，页面照常等接口。
 */
async function 读取并渲染本地会话(): Promise<void> {
  const 用户 = 读取当前用户();
  if (!获取令牌() || 用户 == null) return;
  await 等待数据库就绪();
  try {
    const 记录列表 = 查询本地会话列表(用户.用户编号);
    会话列表.value = 排序会话列表(记录列表.map(本地记录转会话));
    通知会话列表变化();
  } catch (原因) {
    console.error("读取本地会话列表失败", 原因);
  }
}

/** 把一条会话写进本地 SQLite */
function 落库单个会话(会话: 消息会话): void {
  const 用户 = 读取当前用户();
  if (用户 == null) return;
  try {
    保存会话(用户.用户编号, 会话);
  } catch (原因) {
    console.error("会话写入本地数据库失败", 原因);
  }
}

/** 从本地 SQLite 删掉一条会话 */
function 落库删除会话(会话编号: string): void {
  const 用户 = 读取当前用户();
  if (用户 == null) return;
  try {
    删除会话(用户.用户编号, 会话编号);
  } catch (原因) {
    console.error("会话从本地数据库删除失败", 原因);
  }
}

/** 用内存里的会话列表整表对齐本地 SQLite：逐条写入，再删掉服务端已经没有的会话 */
function 落库全部会话(): void {
  const 用户 = 读取当前用户();
  if (用户 == null) return;
  try {
    批量保存会话(用户.用户编号, 会话列表.value);
    删除多余会话(用户.用户编号, 会话列表.value.map((会话) => 会话.会话编号));
  } catch (原因) {
    console.error("会话列表写入本地数据库失败", 原因);
  }
}

/**
 * 查找会话。
 *
 * 给了会话编号就只按编号找，找不到就是找不到（返回 -1，由调用方去补拉列表）。
 * 不能再按 MQTT主题 兜底：微信中转的事件发在 w/{用户编号} 这种「按用户」的主题上，
 * 列表里每条微信会话的 MQTT主题 都是同一个 w/{用户编号}，
 * 编号没命中时按主题兜底会把新联系人的消息挂到列表里第一条微信会话上。
 * 好友验证/群邀请的 关联编号 是申请人/群组编号，同样不能拿来兜底。
 * 主题只在事件里根本没带会话编号时才用。
 */
function 查找会话索引(会话编号: string, MQTT主题: string = ""): number {
  if (会话编号 != "") {
    return 会话列表.value.findIndex((会话) => 会话.会话编号 == 会话编号);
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
  跳过时间比较: boolean = false,
  最近投递状态?: string | null,
): boolean {
  const 索引 = 查找会话索引(会话编号, MQTT主题);
  if (索引 < 0) return false;

  const 原会话 = 会话列表.value[索引];
  const 新时间 = 最近消息时间 != "" ? 最近消息时间 : new Date().toISOString();
  const 原时间值 = new Date(原会话.最近消息时间).getTime();
  const 新时间值 = new Date(新时间).getTime();
  // QoS 1 重投或乱序事件会带旧时间戳：不比现有时间新就不覆盖，避免未读数被重复累加。
  // 微信事件不走这条：两套时钟不可比，去重交给 已应用微信事件编号。
  if (!跳过时间比较 && !Number.isNaN(原时间值) && !Number.isNaN(新时间值) && 新时间值 <= 原时间值) return false;

  const 在会话页内 = 原会话.会话编号 == 当前打开会话编号;
  // 自己发的消息（同一账号在另一台设备上发的）只更新摘要，不计未读
  const 计入未读 = !在会话页内 && !是自己发的;
  // 微信手机时钟慢于服务器时，新消息时间可能小于现有时间；摘要照常更新，
  // 但排序时间取较大值，避免这条会话在列表里莫名往前/往后跳
  const 展示时间 = 跳过时间比较 && !Number.isNaN(原时间值) && !Number.isNaN(新时间值) && 新时间值 < 原时间值
    ? 原会话.最近消息时间
    : 新时间;
  const 新列表 = 会话列表.value.slice();
  const 新会话: 消息会话 = {
    ...原会话,
    最近消息,
    最近消息时间: 展示时间,
    新消息条数: 计入未读 ? (原会话.新消息条数 ?? 0) + 1 : (在会话页内 ? 0 : (原会话.新消息条数 ?? 0)),
    ...(最近投递状态 !== undefined ? { 最近投递状态 } : {}),
  };
  新列表[索引] = 新会话;
  会话列表.value = 排序会话列表(新列表);
  通知会话列表变化();
  // 实时消息也要落库：下次启动读本地才能看到最新一条和未读数
  落库单个会话(新会话);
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
  事件编号: string = "",
  跳过时间比较: boolean = false,
  最近投递状态?: string | null,
): void {
  // 微信事件按事件编号去重：QoS 1 重投会带同一个事件编号，但不能拿消息时间戳判重
  if (跳过时间比较) {
    if (事件编号 != "") {
      if (已应用微信事件编号.has(事件编号)) return;
      已应用微信事件编号.add(事件编号);
      if (已应用微信事件编号.size > 2000) 已应用微信事件编号.clear();
    }
  }
  // 先判存在性再更新：update 返回 false 有两种原因（会话不在列表、事件比现有更旧），
  // 只有前者才需要补拉；重投/乱序的老事件不能白白打一次 HTTP，还会吃掉防抖窗口。
  const 索引 = 查找会话索引(会话编号, MQTT主题);
  console.log("[会话列表] 实时消息", 会话编号, MQTT主题, "命中索引=", 索引, "列表长度=", 会话列表.value.length);
  if (索引 >= 0) {
    更新会话最近消息(会话编号, 消息正文, 创建时间, MQTT主题, 是自己发的, 跳过时间比较, 最近投递状态);
    return;
  }
  按需补拉会话列表(会话编号, 是自己发的);
}

/**
 * 微信回执状态补丁：只改会话的最新投递状态，不动摘要/时间/未读。
 * 由「微信回复状态已更新」事件驱动，让会话列表的发送中/失败标志与对话页同步收敛。
 */
export function 更新会话投递状态(会话编号: string, 投递状态: string): void {
  const 索引 = 查找会话索引(会话编号, "");
  if (索引 < 0 || 会话列表.value[索引].最近投递状态 === 投递状态) return;
  const 新列表 = 会话列表.value.slice();
  新列表[索引] = { ...新列表[索引], 最近投递状态: 投递状态 };
  会话列表.value = 新列表;
  通知会话列表变化();
  落库单个会话(新列表[索引]);
}

function 按需补拉会话列表(会话编号: string, 是自己发的: boolean = false): void {
  // 自己发的消息补拉回来也不能算未读
  if (!是自己发的 && 会话编号 != "" && 会话编号 != 当前打开会话编号 && !待补未读编号.has(会话编号)) {
    待补未读编号.add(会话编号);
  }
  if (兜底刷新任务 != null) return;
  // 防抖而非节流：300ms 内成批到达的多个新会话只拉一次，且最后一次绝不会被丢掉
  if (补拉防抖定时器 != null) clearTimeout(补拉防抖定时器);
  补拉防抖定时器 = setTimeout(() => {
    补拉防抖定时器 = null;
    if (正在加载的请求 != null) return;
    兜底刷新任务 = 刷新会话列表()
      .then(() => {})
      .catch((原因) => {
        console.error("会话列表兜底刷新失败", 原因);
      })
      .then(() => {
        兜底刷新任务 = null;
      });
  }, 300);
}

export function 清零会话新消息条数(会话编号: string): void {
  const 索引 = 查找会话索引(会话编号, `q/${会话编号}`);
  if (索引 < 0) return;
  if ((会话列表.value[索引].新消息条数 ?? 0) == 0) return;
  const 新列表 = 会话列表.value.slice();
  const 新会话: 消息会话 = { ...新列表[索引], 新消息条数: 0 };
  新列表[索引] = 新会话;
  会话列表.value = 新列表;
  通知会话列表变化();
  落库单个会话(新会话);
}

export function 全部清零会话新消息条数(): void {
  if (会话列表.value.length == 0) return;
  会话列表.value = 会话列表.value.map((会话) => ({ ...会话, 新消息条数: 0 }));
  通知会话列表变化();
  落库全部会话();
}

/**
 * 直接把一条会话的新消息条数设成指定值。
 * 消息页「标为未读」用：后端没有未读字段，未读条数只存在本地（含 SQLite），
 * 所以这里和 清零会话新消息条数 一样，改内存 + 落库 + 通知页面重建。
 */
export function 设置会话新消息条数(会话编号: string, 条数: number): void {
  const 索引 = 查找会话索引(会话编号, `q/${会话编号}`);
  if (索引 < 0) return;
  const 规范条数 = 条数 > 0 ? Math.floor(条数) : 0;
  if ((会话列表.value[索引].新消息条数 ?? 0) == 规范条数) return;
  const 新列表 = 会话列表.value.slice();
  const 新会话: 消息会话 = { ...新列表[索引], 新消息条数: 规范条数 };
  新列表[索引] = 新会话;
  会话列表.value = 新列表;
  通知会话列表变化();
  落库单个会话(新会话);
}

export function 新增或刷新会话(会话: 消息会话): void {
  const 键 = 会话键(会话);
  const 索引 = 会话列表.value.findIndex((项目) => 会话键(项目) == 键);
  if (索引 < 0) {
    会话列表.value = [会话, ...会话列表.value];
    通知会话列表变化();
    落库单个会话(会话);
    return;
  }
  const 新列表 = 会话列表.value.slice();
  const 合并后: 消息会话 = { ...新列表[索引], ...会话 };
  新列表[索引] = 合并后;
  会话列表.value = 新列表;
  通知会话列表变化();
  落库单个会话(合并后);
}

export function 移除会话(会话编号: string, 会话类型?: string): void {
  const 过滤后 = 会话列表.value.filter((会话) =>
    会话.会话编号 != 会话编号 ||
    (会话类型 != null && 会话.会话类型 != 会话类型),
  );
  if (过滤后.length == 会话列表.value.length) return;
  会话列表.value = 过滤后;
  通知会话列表变化();
  // 本地也要删：不然下次启动读本地会把已经移除的会话又画出来
  落库删除会话(会话编号);
}

/** 服务端确认隐藏后再更新本地列表，避免请求失败时误删会话 */
export async function 隐藏消息会话(会话类型: "好友" | "群聊", 会话编号: string): Promise<void> {
  if (会话编号 == "") throw new Error("会话编号不能为空");
  await 发送请求<unknown>(
    `/my/message-conversations/${encodeURIComponent(会话类型)}/${encodeURIComponent(会话编号)}`,
    { method: "DELETE" },
  );
  移除会话(会话编号, 会话类型);
}

/** 恢复过隐藏状态时补拉权威列表；普通进入不额外请求列表 */
export async function 恢复消息会话(会话类型: "好友" | "群聊", 会话编号: string): Promise<void> {
  if (会话编号 == "") throw new Error("会话编号不能为空");
  const 结果 = await 发送请求<消息会话恢复结果>(
    `/my/message-conversations/${encodeURIComponent(会话类型)}/${encodeURIComponent(会话编号)}/restore`,
    { method: "POST" },
  );
  if (!结果.是否已恢复) return;

  void 刷新会话列表().catch((原因) => {
    console.error("恢复会话后刷新会话列表失败", 原因);
  });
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
  // 验证卡片换成好友会话：本地删掉旧卡片、写入新会话，下次启动读本地才是对的
  落库删除会话(申请编号);
  落库单个会话(好友会话);
}

/**
 * 拉取真实会话列表。
 *
 * 走「本地优先」：内存里还没有会话时，先用本地 SQLite 里的会话把页面渲染出来，
 * 接口回来再覆盖并整表回写本地；接口失败也能看到上次的会话。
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
  // 本地先出、接口同时跟上：两路并行，接口不等本地读；
  // 合并与回写要等本地读完，避免本地数据晚到把接口结果盖掉
  const 本地读取: Promise<void> = 会话列表.value.length == 0 ? 读取并渲染本地会话() : Promise.resolve();
  const 接口请求: Promise<消息会话[]> = 发送请求<消息会话[]>("/my/message-conversations");
  const 两路: [Promise<void>, Promise<消息会话[]>] = [本地读取, 接口请求];
  正在加载的请求 = Promise.all(两路)
    .then((结果) => {
      const 列表 = 结果[1];
      会话列表.value = 合并本地未读(列表, 会话列表.value);
      会话列表加载错误.value = "";
      上次刷新成功时间 = Date.now();
      通知会话列表变化();
      // 接口回来的列表是权威数据：整表对齐本地，下次启动才能先渲染出正确内容
      落库全部会话();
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

  // 微信新消息：共生账号把本机微信的消息上报给后端，后端再发到主账号的 w/ 主题。
  // 会话不在列表里（第一次收到某个微信联系人的消息）时由 应用会话实时消息 兜底补拉一次列表，
  // 主题是按用户而不是按会话发的，所以新联系人出现时不需要换令牌重连。
  const 微信事件编号 = typeof 原始事件["事件编号"] == "string" ? 原始事件["事件编号"] : "";
  if (事件类型 == "微信消息已创建") {
    const 消息正文 = 读取事件值(事件数据, ["消息正文", "message_body"]);
    const 创建时间 = 读取事件值(事件数据, ["创建时间", "created_at", "发生时间"]);
    const 微信会话编号 = 读取事件值(事件数据, ["会话编号", "conversation_id"]) ?? 会话编号;
    if (typeof 微信会话编号 == "string" && typeof 消息正文 == "string") {
      应用会话实时消息(
        微信会话编号, 消息正文,
        typeof 创建时间 == "string" ? 创建时间 : new Date().toISOString(),
        主题, false, 微信事件编号, true, '已送达',
      );
    }
  }

  // 自己发给微信联系人的回复：后端 /replies 在 w/主账号 上补发消息实体事件，
  // 只更新摘要/排序、不计未读。缺这一支时会话列表收不到自己发的微信消息，
  // 而对话页 dui_hua.uvue 自己处理了同一事件，所以两边表现不一致。
  if (事件类型 == "微信回复已创建") {
    const 消息正文 = 读取事件值(事件数据, ["消息正文", "message_body"]);
    const 创建时间 = 读取事件值(事件数据, ["创建时间", "created_at", "发生时间"]);
    const 微信会话编号 = 读取事件值(事件数据, ["会话编号", "conversation_id"]) ?? 会话编号;
    const 投递状态 = 读取事件值(事件数据, ["投递状态", "delivery_status"]);
    if (typeof 微信会话编号 == "string" && typeof 消息正文 == "string") {
      应用会话实时消息(
        微信会话编号, 消息正文,
        typeof 创建时间 == "string" ? 创建时间 : new Date().toISOString(),
        主题, true, 微信事件编号, true,
        typeof 投递状态 == "string" ? 投递状态 : '待发送',
      );
    }
  }

  // 回执状态补丁：发送中(待发送) → 已发送 / 发送失败，只更新投递状态标志
  if (事件类型 == "微信回复状态已更新") {
    const 微信会话编号 = 读取事件值(事件数据, ["会话编号", "conversation_id"]) ?? 会话编号;
    const 投递状态 = 读取事件值(事件数据, ["投递状态", "delivery_status"]);
    if (typeof 微信会话编号 == "string" && typeof 投递状态 == "string") {
      更新会话投递状态(微信会话编号, 投递状态);
    }
  }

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
