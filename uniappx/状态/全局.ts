import { defineStore } from "pinia";
import { ref } from "vue";
import {
  读取API地址,
  读取MQTT地址,
  读取用户信息,
  存储API地址,
  存储MQTT地址,
} from "../common/本地存储";
import type { 用户 } from "../common/类型";
import type { 系统信息类型 } from "./类型";

export const 使用全局变量 = defineStore("全局变量", () => {
  const 系统信息 = ref<系统信息类型>({});
  return {
    系统信息,
  };
});

/** 当前登录用户。类型来自 类型.ts，不再使用 any */
export const 用户信息 = ref<用户 | null>(读取用户信息() as 用户 | null);

// ---------------- 服务地址（登录前在登录页填写，开发/生产一致） ----------------

/** 接口前缀默认值（含 /api/v1）：用户没填写过时使用 */
export const 默认API地址 = "http://192.168.1.106:8080/api/v1";

/** MQTT 地址默认值：用户没填写、登录响应也没带 消息地址 时兜底 */
export const 默认MQTT地址 = "ws://192.168.1.105:8083/mqtt";

/** 当前生效的接口前缀地址，网络请求每次都从这里取，改完立即生效 */
export const API地址 = ref(读取API地址().trim() || 默认API地址);

/** 当前生效的 MQTT 地址，实时连接从这里取，改完立即生效 */
export const MQTT地址 = ref(读取MQTT地址().trim() || 默认MQTT地址);

/**
 * 保存用户填写的接口前缀和 MQTT 地址。
 * 返回空串表示保存成功；否则返回错误提示，由页面直接展示给用户。
 */
export function 保存服务地址(接口输入: string, MQTT输入: string): string {
  const 接口 = 接口输入.trim().replace(/\/+$/, "");
  if (!接口.startsWith("http://") && !接口.startsWith("https://")) {
    return "接口地址必须以 http:// 或 https:// 开头";
  }
  const MQTT值 = MQTT输入.trim();
  if (MQTT值.length > 0 && !/^(ws|wss|mqtt|mqtts):\/\//i.test(MQTT值)) {
    return "MQTT 地址必须以 ws://、wss://、mqtt:// 或 mqtts:// 开头";
  }
  API地址.value = 接口;
  存储API地址(接口);
  MQTT地址.value = MQTT值.length > 0 ? MQTT值 : 默认MQTT地址;
  存储MQTT地址(MQTT地址.value);
  return "";
}

/** 单独更新 MQTT 地址（例如用户没手填时，用登录接口返回的 消息地址） */
export function 保存MQTT地址(地址: string): void {
  const 值 = 地址.trim();
  MQTT地址.value = 值.length > 0 ? 值 : 默认MQTT地址;
  存储MQTT地址(MQTT地址.value);
}
