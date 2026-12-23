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

// ---------------- 服务地址（登录页必填，开发/生产一致） ----------------

/**
 * 默认接口地址：只用作用户没填过时的预填值，用户可以在登录页改。
 * 职责分得清楚一点：接口在 192.168.1.105 的 8080，MQTT 在 192.168.1.106 的 8083，
 * 两台不是同一个地址，所以分成两个常量，不要合并成「服务器主机」。
 */
export const 默认API地址 = "http://192.168.1.105:8080/api/v1";

/**
 * 默认 MQTT 地址：同样只是预填值。
 * 后端已不再下发 MQTT 地址（MQTT_PUBLIC_URL 那条链路已删），
 * 前端只认这里和用户在登录页填的地址。
 */
export const 默认MQTT地址 = "ws://192.168.1.106:8083/mqtt";

/** 输入框占位符用的示例，和默认值保持一致，避免两处写不同地址 */
export const 接口地址示例 = 默认API地址;
export const MQTT地址示例 = 默认MQTT地址;

/** 当前生效的接口前缀地址，网络请求每次都从这里取 */
export const API地址 = ref(读取API地址().trim() || 默认API地址);

/** 当前生效的 MQTT 地址，实时连接从这里取 */
export const MQTT地址 = ref(读取MQTT地址().trim() || 默认MQTT地址);

/**
 * 保存用户填写的接口前缀和 MQTT 地址，两项都必填。
 * 这是前端唯一的服务地址入口：不接受后端下发或默认值覆盖。
 * 返回空串表示保存成功；否则返回错误提示，由页面直接展示给用户。
 */
export function 保存服务地址(接口输入: string, MQTT输入: string): string {
  const 接口 = 接口输入.trim().replace(/\/+$/, "");
  if (接口.length == 0) {
    // 用户把预填的默认值删掉了也算没填；提示只报短句，避免 toast 被地址串撑爆
    return "请填写接口地址";
  }
  if (!接口.startsWith("http://") && !接口.startsWith("https://")) {
    return "接口地址必须以 http:// 或 https:// 开头";
  }
  const MQTT值 = MQTT输入.trim();
  if (MQTT值.length == 0) {
    return "请填写 MQTT 地址";
  }
  if (!/^(ws|wss|mqtt|mqtts):\/\//i.test(MQTT值)) {
    return "MQTT 地址必须以 ws://、wss://、mqtt:// 或 mqtts:// 开头";
  }
  API地址.value = 接口;
  存储API地址(接口);
  MQTT地址.value = MQTT值;
  存储MQTT地址(MQTT值);
  return "";
}
