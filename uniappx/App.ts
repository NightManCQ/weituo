import { 刷新会话列表 } from "./状态/会话列表";
import { 连接实时消息 } from "./common/实时";
import { 刷新联系人列表 } from "./pages/lianxiren/联系人列表";
import { 准备数据库 } from "./common/数据库";

export async function 应用初始化() {
  // 启动编排：先拉取会话列表，再建立实时连接（原 初始化会话列表和实时消息 的展开，行为不变）
  void 刷新会话列表()
    .then(() => 连接实时消息())
    .catch((原因) => console.error("会话列表与实时连接初始化失败", 原因));

  void 刷新联系人列表();

  // 本地数据库是增强能力：失败不能拖垮启动
  try {
    const 数据库结果 = await 准备数据库();
    console.log("本地数据库已就绪", 数据库结果);
  } catch (原因) {
    console.error("本地数据库初始化失败", 原因);
  }
}
