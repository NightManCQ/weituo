import { 初始化登录会话 } from "./common/登录初始化";
import { 准备数据库 } from "./common/数据库";
import { 获取API地址, 读取当前用户 } from "./common/网络";
import { 读取令牌 } from "./common/本地存储";

export async function 应用初始化() {
  // 全局登录检查：令牌和用户信息缺任何一个都视为未登录，
  // 直接切到登录页，避免未登录时请求会话、联系人或建立实时连接。
  const 已登录 = 读取令牌().length > 0 && 读取当前用户() != null;
  // 接口地址是必填项，本地没存（比如清过缓存）就没法发任何请求：
  // 这种情况按未登录处理，回登录页让用户补地址，而不是留在首页看一堆失败提示。
  if (!已登录 || 获取API地址().length == 0) {
    console.log("未登录或缺少接口地址，跳转登录页");
    uni.reLaunch({ url: "/pages/deng_lu/deng_lu" });
  } else {
    // 与登录页认证成功后共用同一套初始化（会话列表 -> 实时连接 -> 联系人列表）
    void 初始化登录会话();
  }

  // 本地数据库是增强能力：失败不能拖垮启动；未登录也提前就绪，登录后聊天页可直接使用
  try {
    const 数据库结果 = await 准备数据库();
    console.log("本地数据库已就绪", 数据库结果);
  } catch (原因) {
    console.error("本地数据库初始化失败", 原因);
  }
}
