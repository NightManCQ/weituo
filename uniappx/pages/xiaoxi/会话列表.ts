import { ref } from "vue";
import { 获取令牌, 读取当前用户, 发送请求 } from "../../common/wangluo";
import { 连接实时消息 } from "../../common/实时";
import type { 消息会话 } from "../../common/leixing";

// 会话列表只保存后端 GET /my/message-conversations 的真实数据。
// 之前这里内联了一批设计稿假会话（含写死的 u/、q/ 主题），会混进 MQTT 订阅列表，
// 新账号订阅别人的主题会被 EMQX 按 ACL 拒绝，整批订阅可能一起失败。
export const 会话列表 = ref<消息会话[]>([]);
export const 会话列表正在加载 = ref(false);
export const 会话列表加载错误 = ref("");

let 正在加载的请求: Promise<消息会话[]> | null = null;

// 当前正停留在哪个会话页：在页内的消息直接渲染，不计未读。
// 由聊天页 onLoad/onShow 设置、onHide 清除。
let 当前打开会话编号 = "";

export function 设置当前打开会话(会话编号: string): void {
  当前打开会话编号 = 会话编号;
}

export function 清除当前打开会话(会话编号?: string): void {
  if (会话编号 == null || 当前打开会话编号 == 会话编号) 当前打开会话编号 = "";
}

export function 更新会话最近消息(
  会话编号: string,
  最近消息: string,
  最近消息时间: string,
  MQTT主题?: string,
): boolean {
  const 会话 = 会话列表.value.find((项目) =>
    项目.会话编号 == 会话编号 ||
    项目.MQTT主题 == MQTT主题 ||
    项目.关联编号 == 会话编号,
  );
  if (!会话) return false;

  // QoS 1 重投或乱序事件会带旧时间戳：比会话现有时间更旧就不覆盖，避免未读数被重复累加
  const 新时间 = 最近消息时间 || new Date().toISOString();
  if (会话.最近消息时间 != "") {
    if (new Date(新时间).getTime() <= new Date(会话.最近消息时间).getTime()) return false;
  }

  会话.最近消息 = 最近消息;
  会话.最近消息时间 = 新时间;
  会话.新消息条数 = 会话.会话编号 == 当前打开会话编号 ? 0 : (会话.新消息条数 || 0) + 1;
  会话列表.value = [...会话列表.value].sort((左侧, 右侧) =>
    (new Date(右侧.最近消息时间).getTime() || 0) - (new Date(左侧.最近消息时间).getTime() || 0),
  );
  return true;
}

export function 清零会话新消息条数(会话编号: string): void {
  const 会话 = 会话列表.value.find((项目) =>
    项目.会话编号 == 会话编号 ||
    项目.关联编号 == 会话编号 ||
    项目.MQTT主题 == `q/${会话编号}`,
  );
  if (会话) 会话.新消息条数 = 0;
}

export function 新增或刷新会话(会话: 消息会话): void {
  const 索引 = 会话列表.value.findIndex((项目) =>
    项目.会话编号 == 会话.会话编号 &&
    项目.会话类型 == 会话.会话类型,
  );
  if (索引 < 0) {
    会话列表.value = [会话, ...会话列表.value];
    return;
  }
  会话列表.value[索引] = { ...会话列表.value[索引], ...会话 };
}

export function 移除会话(会话编号: string, 会话类型?: string): void {
  会话列表.value = 会话列表.value.filter((会话) =>
    会话.会话编号 != 会话编号 ||
    (会话类型 != null && 会话.会话类型 != 会话类型),
  );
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
}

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
      会话列表.value = 列表;
      会话列表加载错误.value = "";
      return 列表;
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

export async function 初始化会话列表和实时消息(): Promise<void> {
  await 刷新会话列表();
  await 连接实时消息();
}
