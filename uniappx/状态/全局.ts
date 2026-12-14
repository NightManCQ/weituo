import { defineStore } from "pinia";
import { ref } from "vue";
import { 读取用户信息 } from "../common/本地存储";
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
