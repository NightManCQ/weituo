import { 获取令牌, 读取当前用户, 发送请求 } from "./网络";
import { 存储令牌 } from "./本地存储";
import { 会话列表, 处理实时业务事件 } from "../状态/会话列表";
import { MQTT地址, 使用全局变量, 用户信息 } from "../状态/全局.ts";
import type { 消息凭据, 用户 } from "./类型";
import type { MQTT事件数据, 实时事件, 实时监听器 } from "./实时.类型";

export type { MQTT事件, MQTT事件数据, MQTT回调, MQTT连接参数, MQTT遗嘱消息, 实时事件, 实时监听器 } from "./实时.类型";

import * as emqxMqtt from "@/uni_modules/changbi-mqtt";

const 实时监听器集合 = new Set<实时监听器>();

let 当前用户: 用户 | null = null;
let 当前授权主题用户编号 = "";
let 当前授权订阅主题: string[] = [];
let 当前身份键 = "";
let 连接中 = false;
let 连接代次 = 0;
let 正在连接: Promise<void> | null = null;
let 重连定时器: number | null = null;
let 重连次数 = 0;

function 读取记录值(记录: Record<string, unknown>, 名称列表: string[]): unknown {
  for (const 名称 of 名称列表) {
    const 值 = 记录[名称];
    if (值 !== undefined && 值 !== null) return 值;
  }
  return undefined;
}

function ArrayBuffer转文本(数据: ArrayBuffer): string {
  const 字节 = new Uint8Array(数据);
  let 文本 = "";
  const 分段长度 = 8192;
  for (let 偏移 = 0; 偏移 < 字节.length; 偏移 += 分段长度) {
    文本 += String.fromCharCode(...字节.slice(偏移, 偏移 + 分段长度));
  }
  return decodeURIComponent(escape(文本));
}

function 解析MQTT载荷(载荷: string | ArrayBuffer | undefined): Record<string, unknown> | null {
  if (载荷 == null) return null;
  const 文本 = typeof 载荷 == "string" ? 载荷 : ArrayBuffer转文本(载荷);
  const 内容 = JSON.parse(文本) as unknown;
  if (typeof 内容 != "object" || 内容 == null || Array.isArray(内容)) return null;
  return 内容 as Record<string, unknown>;
}

// 微信小程序在 Android 真机上 getSystemInfoSync().platform 同样是 "android"，
// 不能用 platform 区分，必须用条件编译。这里只用于决定断线重连策略：
// 原生插件自己管理重连，Web/小程序由本模块兜底重连；连接地址三端统一走全局.ts。
function 是安卓应用(): boolean {
  let 结果 = false;
  // #ifdef APP-ANDROID
  结果 = true;
  // #endif
  return 结果;
}

/**
 * 把配置里的 MQTT 地址规范成插件可用的完整 URL。
 * Web 与 App（Android/iOS）统一使用 状态/全局.ts 定义的地址，都经反代入口：
 *   - 开发环境：本机反代 wss://192.168.1.105:5175/mqtt
 *   - 生产环境：宝塔 nginx wss://域名/mqtt
 * Web 插件走 WebSocket 连接，App 插件走原生 MQTT over WSS，地址完全一致。
 * 兼容旧的 `://host` 片段写法，自动补成 wss://host:5175/mqtt。
 */
function 构造MQTT地址(原始地址: string): string {
  let 地址 = 原始地址.trim();
  if (地址.startsWith("://")) 地址 = "wss://" + 地址.slice(3);
  if (/^wss?:\/\//i.test(地址)) return 地址;
  const 主机 = 地址.replace(/^[a-z][a-z0-9+.-]*:\/\//i, "").replace(/\/.*$/, "").split(":")[0];
  return "wss://" + 主机 + ":5175/mqtt";
}

function 通知关闭时重连() {
  if (重连定时器 != null || 当前用户 == null || !获取令牌()) return;
  const 延迟 = Math.min(30000, 1000 * 2 ** Math.min(重连次数, 5));
  重连次数++;
  重连定时器 = setTimeout(() => {
    重连定时器 = null;
    void 连接();
  }, 延迟);
}

export function 订阅实时事件(回调: 实时监听器): () => void {
  实时监听器集合.add(回调);
  return () => 实时监听器集合.delete(回调);
}

// MQTT 事件在这里统一解析后，同时更新会话列表并通知聊天页面。
emqxMqtt.注册事件监听("message", (数据: MQTT事件数据) => {
  if (typeof 数据.主题 != "string") return;
  try {
    const 原始事件 = 解析MQTT载荷(数据.载荷 ?? 数据.二进制载荷);
    console.log("---------------mqtt事件",数据, 原始事件);

    if (原始事件 == null) return;
    const 事件类型值 = 读取记录值(原始事件, ["事件类型", "event_type"]);
    const 事件类型 = typeof 事件类型值 == "string" ? 事件类型值 : "notification.unknown";
    const 数据值 = 读取记录值(原始事件, ["数据", "data"]);
    const 事件数据 = typeof 数据值 == "object" && 数据值 != null && !Array.isArray(数据值) ? (数据值 as Record<string, unknown>) : {};
    const 会话编号值 = 读取记录值(原始事件, ["会话编号", "conversation_id"]) ?? 读取记录值(事件数据, ["会话编号", "conversation_id"]);
    const 会话编号 = typeof 会话编号值 == "string" ? 会话编号值 : undefined;
    const 实时事件对象: 实时事件 = {
      主题: 数据.主题,
      事件类型,
      会话编号,
      数据: 事件数据,
      原始事件,
    };
    实时监听器集合.forEach((回调) => {
      try {
        回调(实时事件对象);
      } catch (原因) {
        console.error("实时消息监听处理失败", 原因);
      }
    });

    const 当前用户编号 = 当前用户?.用户编号 || 用户信息.value?.用户编号;
    处理实时业务事件(事件类型, 事件数据, 原始事件, 会话编号, 数据.主题, 当前用户编号);
  } catch (原因) {
    console.error("无法解析 MQTT 实时消息", 原因);
  }
});

emqxMqtt.注册事件监听("close", () => {
  if (!是安卓应用()) 通知关闭时重连();
});

export async function 连接实时消息(用户: 用户 | null = 读取当前用户()) {
  当前用户 = 用户;
  if (!用户 || !获取令牌()) {
    await 断开实时消息();
    return;
  }

  const 新身份键 = `${用户.用户编号}:${获取令牌()}`;
  if (新身份键 != 当前身份键) {
    await 断开实时消息();
    当前用户 = 用户;
    当前身份键 = 新身份键;
  }
  if (emqxMqtt.是否已连接()) return;
  if (正在连接 != null) return await 正在连接;
  await 连接();
}

async function 连接() {
  const 用户信息 = 当前用户;
  if (!用户信息 || !获取令牌() || 连接中) return;
  连接中 = true;
  const 本次连接代次 = 连接代次;
  const 连接任务 = (async () => {
    if (本次连接代次 != 连接代次 || 当前用户?.用户编号 != 用户信息.用户编号) return;

    try {
      // 本地存的访问令牌可能是旧快照：它的 acl 声明里没有后来新增的会话/群主题，
      // 直接拿去连 EMQX 会被拒绝订阅（SUBACK 0x80）。连接前先向服务端换一份按当前关系重算的令牌。
      const 新令牌 = await 刷新访问令牌();
      if (本次连接代次 != 连接代次 || 当前用户?.用户编号 != 用户信息.用户编号) return;
      const 令牌 = 新令牌 ?? 获取令牌();
      if (令牌 == "") return;
      当前身份键 = `${用户信息.用户编号}:${令牌}`;

      // 地址来自全局变量（登录页必填）；没填就不连，避免拼出空主机地址
      const 原始MQTT地址 = MQTT地址.value.trim();
      if (原始MQTT地址.length == 0) return;
      // Web 走 WebSocket，App 走原生 MQTT over WSS，都从 状态/全局.ts 的地址经反代连接
      const 地址 = 构造MQTT地址(原始MQTT地址);

      await emqxMqtt.连接({
        地址,
        客户端编号: (使用全局变量.系统信息.系统名 + "-" + 当前用户.用户编号).replace(/\s+/g, "") + "-" + Math.random(),
        用户名: 当前用户.用户编号,
        密码: 令牌,
        清理会话: true,
        连接超时: 10000,
        心跳间隔: 60,
        自动重连: true,
        重连间隔: 3000,
        最大重连次数: 10,
      });
      if (本次连接代次 != 连接代次) {
        await emqxMqtt.断开连接();
        return;
      }
      重连次数 = 0;
      // w/{用户编号} 必须无条件订阅：微信中转的事件按用户发，而不是按会话发。
      // 等列表里出现微信会话再订阅的话，第一条微信消息永远收不到。
      const 已授权主题 =
        当前授权主题用户编号 == 用户信息.用户编号 ? 当前授权订阅主题 : [];
      const 旧服务端兜底主题 = 已授权主题.length == 0
        ? [`u/${用户信息.用户编号}`, `w/${用户信息.用户编号}`]
        : [];
      const 主题列表 = [...new Set([
        ...已授权主题,
        ...旧服务端兜底主题,
        ...会话列表.value.flatMap((会话) => (会话.MQTT主题 ? [会话.MQTT主题] : [])),
      ])];
      console.log("订阅的主题列表", 主题列表);

      await emqxMqtt.订阅(主题列表, 1);
    } catch (原因) {
      console.error("无法连接 MQTT 实时消息服务", 原因);
      // 订阅被拒/半开连接时插件仍占着连接对象，不清理的话后续重连全卡在「Web MQTT 连接正在使用中」。
      try {
        await emqxMqtt.断开连接();
      } catch (断开原因) {
        console.error("清理失败的 MQTT 连接时出错", 断开原因);
      }
      if (本次连接代次 == 连接代次) 通知关闭时重连();
    }
  })();
  正在连接 = 连接任务;
  try {
    await 连接任务;
  } finally {
    if (正在连接 == 连接任务) {
      正在连接 = null;
      连接中 = false;
    }
  }
}

export async function 断开实时消息() {
  连接代次++;
  连接中 = false;
  当前用户 = null;
  当前身份键 = "";
  重连次数 = 0;
  if (重连定时器 != null) {
    clearTimeout(重连定时器);
    重连定时器 = null;
  }
  const 旧连接任务 = 正在连接;
  正在连接 = null;
  if (旧连接任务 != null) await 旧连接任务;
  try {
    await emqxMqtt.断开连接();
  } catch (原因) {
    console.error("断开 MQTT 实时连接失败", 原因);
  }
}

/**
 * 向服务端换取一份按当前好友会话/群组重算过 acl 的访问令牌，并写入本地存储。
 * 失败时返回 null，由调用方决定是沿用旧令牌还是中止。
 */
async function 刷新访问令牌(): Promise<string | null> {
  try {
    const 凭据 = await 发送请求<消息凭据>("/auth/mqtt-token", { method: "POST" });
    if (typeof 凭据.访问令牌 != "string" || 凭据.访问令牌 == "") return null;
    const 用户编号 = 当前用户?.用户编号 ?? 读取当前用户()?.用户编号 ?? "";
    if (用户编号 != "") {
      当前授权主题用户编号 = 用户编号;
      当前授权订阅主题 = [];
      if (Array.isArray(凭据.订阅主题)) {
        for (const 主题 of 凭据.订阅主题) {
          if (typeof 主题 == "string" && 主题 != "") 当前授权订阅主题.push(主题);
        }
      }
    }
    存储令牌(凭据.访问令牌);
    return 凭据.访问令牌;
  } catch (原因) {
    console.error("刷新消息订阅凭据失败", 原因);
    return null;
  }
}

/**
 * 换取一份带最新订阅权限的访问令牌并重连。
 *
 * EMQX 的订阅权限来自 JWT 的 acl 声明，登录时只签发一次快照：
 * 刚同意好友申请（新 c/会话编号）或刚加入群组（新 q/群组编号）时，
 * 旧令牌里没有新主题，直接订阅会被 Broker 拒绝。
 * 因此新增会话后必须换令牌重连，重连时会按最新会话列表重新订阅。
 */
export async function 刷新消息访问权限(): Promise<boolean> {
  const 用户 = 当前用户 ?? 读取当前用户();
  if (用户 == null || !获取令牌()) return false;
  const 令牌 = await 刷新访问令牌();
  if (令牌 == null) return false;
  await 连接实时消息(用户);
  return true;
}
