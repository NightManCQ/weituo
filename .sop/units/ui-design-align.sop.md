---
sop_version: "0.3"
id: unit-ui-design-align
kind: sub
title: 设计稿到 uvue 的 1:1 样式对齐与差异收敛
summary: 以设计稿的浏览器渲染为真值，对同一 selector 做「Web 样式 / 内嵌 uvue 规范表 / 当前页面」三方静态差分，再用同视口 computed style 实测复核，按 uni-app x 框架差异逐项处置并留下可复验的差异表。
inputs:
  - align_scope
outputs:
  - align_report
gate: checkpoint
status: active
last_verified: "2026-12-19"
---

# 设计稿到 uvue 的 1:1 样式对齐与差异收敛

## 1. 数据契约
- **输入 `align_scope`**：设计稿路径 + 目标 uvue 路径 + 要核对的 class / 区块（例如"`shu_ru_hang_bao_zhuang` 及其子树"）。
- **输出 `align_report`**：差异表（属性 / 设计值 / 现测值 / 处置 / 依据），未覆盖项单列。

## 2. 不变量
- 真值只有一个：**设计稿在浏览器里的渲染结果**。设计稿内嵌的「uni-app x 规范样式表」是迁移建议，不是真值；两者冲突时按 Web 渲染值，并把冲突记入报告。
- 静态 CSS 相同 ≠ 渲染相同。`textarea` 的占位色、框架组件默认值、继承、`position` 换算都不在选择器里，MUST 用同视口 `getComputedStyle` 复核。
- uni-app x 的 `<image>` 不响应 `color`。图标配色 MUST 核对 SVG 的 `fill`，不得靠 `yan_se_*` 类假装着色。
- 不新建旧版副本，直接改目标文件；改完 MUST 复测同一批属性，不得以"编译通过"代替验收。
- 设计画布写死值（如 884px 高）不作为真值，保留自适应实现并在报告标注偏差。

## 3. 步骤
1. 解析三方样式表：设计稿 Web 样式、设计稿内嵌 uvue 规范表、目标 uvue 的 `<style>`；同一 selector 逐属性比对，先出一张静态差异表。
2. 把静态差异分成三类：真差异（漏迁/写错）、框架差异（字体替换、组件默认值、伪元素）、无关差异（画布写死值）——第三类不修。
3. 图标资产核对：列出子树用到的每个图标，比对 SVG `fill` 与设计稿对应 `color`。
4. 浏览器实测：同视口分别打开设计稿（静态服务）与 H5 页（HBuilderX dev server），对每个待核 class 取尺寸、背景、边框、圆角、字号、字色、占位色，逐项比对并记录数值。
5. 按差异表逐项修改；框架差异按 `@uniappx/AGENTS.md` 的既有结论处置（按钮改 `<view>`、内联传参改 `data-*`、`hover-class="none"`）。
6. 改完复测同一批属性，输出 `align_report`，写明未覆盖项与原因。

## Field Notes
- [verified: 2026-12] **`<button>` 自带 0.8px 边框**：uvue 下 `<button>` 渲染出 `::after{content:" ";border:0.8px solid}`，元素自身 `border-width:0` 也挡不住；全页按钮改 `<view>` 才能彻底消除。
- [verified: 2026-12] **内联传参在 uvue 失效**：`@click="方法(v-for循环变量)"` 不生效且无报错，改用 `:data-key` + 无参处理函数。
- [verified: 2026-12] **`button-hover` 会造出设计稿没有的颜色闪变**：按下的灰底不是设计的，按钮补 `hover-class="none"`。
- [verified: 2026-12] **大 uvue 文件 `lsp lint` 易超时**：以浏览器实测取值为主，编译只用于确认语法。
- [verified: 2026-12] **设计稿自带两份样式表**：同一 class 可能出现两次（Web 版 + uvue 规范版），只抓第一处会漏掉迁移建议。
- [verified: 2026-12] **按钮改 view 要补回默认内边距**: 设计稿依赖原生 button 默认 padding 1px 6px；uvue 改 view 后 padding 归零，语音条图标与文字整体偏移，必须显式补 padding: 1px 6px
- [verified: 2026-12] **uvue 的 text 只允许一个直接文本节点**: 混排「前缀+高亮子text+后缀」时外层 text 会带两个直接文本节点，编译报 A <text> element can only contain one text node；改成外层 flex row view + 同级三个 text（前缀/高亮/后缀）即可
- [verified: 2026-12] **App 端 CSS 的 min-height 不接受百分比**: min-height 只接受 number/pixel，写 min-height:100% 会让 app-uvue-css 报 property value 100% is not supported；铺满背景交给 pages.json 的 backgroundColorContent 或改用 flex:1，不要用百分比
- [verified: 2026-12] **蒸汽模式只吃 script setup**: 5.39 蒸汽模式下 defineComponent 选项式直接报 蒸汽模式仅支持使用script setup；改法是去掉 defineComponent 包裹、props 换 defineProps、emits 换 defineEmits、setup 的 return 全部转成顶层 const；组件注册不能再靠 components 映射，import 名要用 PascalCase 并把模板标签改成同名 PascalCase（中文导入名匹配不到 kebab 标签）
- [verified: 2026-12] **App 端 overflow:auto 不支持，改用 scroll-view**: app-uvue-css 只接受 overflow 的 visible/hidden（文档语法表列了 auto/scroll 但编译器版本不认）。view 上的 max-height + overflow:auto 必须改成 scroll-view + 固定 height 或 flex:1；scroll-view 高度若等于内容高度则无法滚动。全仓可用 grep overflow 取值先定位。
- [verified: 2026-12] **连续消息间距与圆角在 App 端的正确写法**: 项目约定 gap 只在 #ifdef WEB 块生效，App 端用 #ifndef WEB 的 margin-top 兜底（jj_t_* 或组合类），同一元素不要两头都加；max-width:100% 在 App 端编译报错（max/min 尺寸只接受 number|pixel），需移入 #ifdef WEB。连续气泡圆角用 8 个组合类（yuan_jiao_wo/dui_dan/shou/zhong/wei），四角 longhand 一次写全，选择器不能漏点号。
- [verified: 2026-12] **App 端动态圆角失效的两条真根因**: ① 规则 `yuan_jiao_* {` 漏写选择器点号，被当作类型选择器（7 个文件 56 处）；② 模板 v-for 的索引在 App 编译后变成 :key 字符串（`_for_key.value`），`索引 === 0 / 长度-1` 永不成立，多块全落兜底分支。修法：模板传当前块 `消息块` 给 JS 函数，由函数按块对象/编号判断首末并返回单个组合类名，不依赖 v-for 索引。adb 像素实测：首块右上 4px/右下 8px，中间 8/8，组内间距 6px。
- [verified: 2026-12] **H5 端 v-for 的 key 不变时新增子节点不刷新**: uni-app x H5 的 v-for 在 key 不变时不会刷新该条目内部新增的节点：往数组尾部 push 一条消息，气泡不出现；整表替换成新数组同样不刷新。只有内容签名变了换新 key（没变沿用旧对象）才会重新渲染条目。排查时先看 key 是否随内容变化。

## 4. App 端（Android 自定义基座）真机验证与 uni-app x CSS 限制

### 4.1 HBuilderX 调试安卓应用（自定义基座）的正确做法
- 不介入 HBuilderX 流程：不调用 CLI 的 launch / restart / run，不手动重启 App，不手动 adb push 产物（热更新由 HBuilderX 推送）；只改源码、看编译产物、检查手机。
- 改完源码先记源码 mtime，再等 `unpackage/dist/dev/app-android/` 产物更新（`app-service.js` 与 `bytes/Gen*.style.bytes` 的 mtime 不小于源码 mtime）；编译监听进程（`uniapp-cli-vite`）存活但产物未变时，再次保存文件触发一次编译。
- 确认推送：adb `run-as <包名> md5sum /data/data/<包名>/apps/__UNI__<appid>/www/<文件>` 对比本地 md5；只推 `.bytes` 不推 `app-service.js` 时 JS 逻辑不会更新。
- 检查画面：`adb exec-out screencap -p > 截图.png`，用像素/连通域测量圆角和间距；App 进程启动时间晚于推送时间，结果才可信。
- 列表滚动从内容区中部上滑（如 `input swipe 400 1320 400 420 600`），屏幕边缘会触发系统手势；adbd 路径与包名从 `ps -A | grep UNIF` 和 HBuilderX 运行日志获取（当前调试包名 `uni.app.UNIF1B5730`，appid `__UNI__F1B5730`）。

### 4.2 uni-app x（App 蒸汽模式 / HBuilderX 5.39）CSS 限制
- 选择器只支持单个 class；不支持关系选择器（后代 / `>` / `+` / `~`）、伪类、ID、属性选择器；ucss 规则不能漏写选择器的 `.`（`yuan_jiao_wo_dan {` 会被当作类型选择器）。
- `overflow` 只接受 `visible|hidden`；滚动改用 `<scroll-view>` 并给固定 `height` 或 `flex:1`。
- `max-width/min-width/max-height/min-height` 只接受 number|pixel，不支持百分比（`max-width: 100%` 直接编译报错）；百分比约束放 `#ifdef WEB`，App 端用 `min-width: 0` 与 flex 收缩兜底。
- `gap` 只在 `#ifdef WEB` 中维护；App 端用 `#ifndef WEB` 的 `margin-top`（`jj_t_*` 或组合类）兜底，不要同时启用。
- 动态 class 规则返回单个组合类名，不返回带空格的多类名字符串；模板 `v-for` 索引在 App 编译后会被替换成 `:key` 对应的值，不要依赖它判断首末项，改为传入当前项对象。
- App 端样式不继承；`flex-direction` 默认 `column`，`box-sizing` 默认 `border-box`，`overflow` 默认 `hidden`。

## 5. 验证清单
- [ ] 待核 class 的静态 `font-size` / `padding` / `border-radius` 的差异逐条确认；真差异已修，框架差异已标注依据。
- [ ] 图标 `fill` 与设计 `color` 逐项相等；不依赖 `color` 类给 `<image>` 着色。
- [ ] 同视口 computed 值（尺寸 / 背景 / 边框 / 圆角 / 字色 / 占位色）与设计稿一致，未覆盖项已在 `align_report` 注明。
