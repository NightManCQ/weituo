# 生产包 API 请求失败排查结论

**项目**：委托协作 `__UNI__F1B5730`（uni-app x / HBuilderX 5.39）
**现象**：开发调试可访问接口，云打包生产包 `__UNI__F1B5730_1222230413.apk` 登录报 `request system error`，页面提示请求服务器失败。
**结论**：API 地址与后端均正常，请求被 Android 明文流量策略在客户端拦截，根本未到达服务端。

---

## 一、证据链

| # | 检查项 | 结果 |
|---|---|---|
| 1 | 手机 `curl` → `http://192.168.1.105:8080/api/v1/auth/login` | 立即返回 `401 {"状态码":401,"消息":"登录名或密码错误"}` |
| 2 | 手机 `curl` → `http://192.168.1.106:8083/mqtt` | 返回 `400`（Cowboy），MQTT 服务正常 |
| 3 | 后端 `renwu-houduan.exe` 监听 | `0.0.0.0:8080`，无异常 |
| 4 | App 真机日志 | `D JSConsole: -----------网路请求---http://192.168.1.105:8080/api/v1/auth/login`，随后 15s 超时 |
| 5 | 后端连接监测（手机 IP `192.168.1.104`） | 请求期间**无任何来自 .104 的 TCP 连接** |
| 6 | `aapt` 对比 APK 清单 | 开发基座 `android_debug_vapor.apk` 有 `usesCleartextTraffic=0xffffffff`；生产包 `targetSdkVersion=36`，**无此属性** |

`uni.request` 的 `fail` 回调报 `request system error`，是底层网络被拒，不是后端业务错误。

## 二、根因

Android 9（API 28）起，当 `targetSdkVersion ≥ 28` 时默认禁止明文 HTTP / `ws://`。DCloud 预制调试基座自带 `usesCleartextTraffic=true`，所以真机调试畅通；生产云打包不自动注入该属性，明文请求被系统直接掐断。

**一次失败尝试**：仅在项目根目录 `nativeResources/android/AndroidManifest.xml` 写入 `usesCleartextTraffic="true"` 后重新打包，新包清单仍无该属性——自定义清单未被云打包合并，不能依赖单一路径。

## 三、当前修复（临时测试生产包）

| 文件 | 改动 |
|---|---|
| `manifest.json` | `app-android.distribute.targetSdkVersion` → `27`（系统级默认放行明文，不依赖清单合并） |
| `nativeResources/android/AndroidManifest.xml` | 标准格式，补 `networkSecurityConfig` 引用与探针 `CLEARTEXT_PROBE` |
| `nativeResources/android/res/xml/network_security_config.xml` | 新增，`base-config cleartextTrafficPermitted="true"` |

两条独立机制互为兜底；`CLEARTEXT_PROBE` 用于判定自定义清单是否参与合并。另外 `状态/全局.ts` 已改为 `.105/.106`，`common/本地存储.ts` 服务地址版本升至 4，避免旧 IP 覆盖默认值。

**重新云打包后验证**：

```bash
AAPT="/c/Users/cq/AppData/Local/Android/Sdk/build-tools/34.0.0/aapt.exe"
"$AAPT" dump badging 新包.apk | grep targetSdkVersion
"$AAPT" dump xmltree 新包.apk AndroidManifest.xml | grep -iE "cleartext|networkSecurityConfig|CLEARTEXT_PROBE"
```

看到 `targetSdkVersion='27'` 或 `usesCleartextTraffic=0xffffffff` 任一条即生效。

## 四、风险与长期方案

`targetSdkVersion: 27` **仅用于内网测试**，不可上架：应用市场普遍要求 targetSdk ≥ 34/35，且会改变分区存储、后台定位、权限模型等行为。正式发布前必须：后端启用 HTTPS/WSS → 前端默认地址改 `https://`/`wss://` → targetSdk 改回 35+ → 移除明文配置与网络配置文件。

## 五、技术要点

- **明文判定按 targetSdk 而非系统版本**：`targetSdk ≤ 27` 默认放行，`≥ 28` 默认禁止。同一台 Android 11 手机，targetSdk 27 能通、36 不能通。
- **优先级**：`networkSecurityConfig` 高于 `usesCleartextTraffic`，两者共存时以网络配置为准。
- **清单合并验证法**：注入一个唯一 `<meta-data>` 探针，打包后 `aapt` 搜不到即说明整份自定义清单被丢弃，应改走其他路径而非继续调属性。
- **同一开关管两种协议**：Android 把 `http://` 与 `ws://` 都视为明文流量，一个配置同时影响 API 与 MQTT。
