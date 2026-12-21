编写样式需要遵守: https://doc.dcloud.net.cn/uni-app-x/css/

# 任务：uni-app x 迁移页“按钮自带样式污染”排查与修复（可批量复用）

## 症状
1. 设计稿没有边框的按钮（典型：class="tu_biao_an_niu" 40x40 图标按钮），在 uvue 页面出现 1px 左右细边框。
2. 按钮内文字/表情字号、内边距、圆角与设计稿不一致。
3. 按下按钮出现灰底/圆角闪变（设计稿无此效果）。

## 根因（Web 实测，均有 computed 证据）
1. `<button>` 在 uvue 下渲染为 uni-button，自带 `::after` 伪元素：
   `content:" "`、`border: 0.8px solid`，即使元素自身 `border-width: 0` 仍然显示细边框。
   设计稿为原生 `<button>`，`::after` 的 `content: none`。
2. uni-button 内置默认值覆盖设计稿依赖的浏览器默认值：
   `font-size: 18px`（设计稿 13.3333px）、`padding: 0 14px`（设计稿 1px 6px）、`border-radius: 5px`（设计稿 0）。
3. 按下时框架会追加 `button-hover` 类，产生设计稿没有的背景变化。

## 自检脚本（浏览器 console 或 playwright page.evaluate 直接跑）
```js
// 1) 找出所有仍在用 uni-button 的元素
document.querySelectorAll('uni-button').length
// 2) 找出被 ::after 画出边框的元素（重点查顶栏/状态栏/底栏/弹层子树）
[...document.querySelectorAll('.ying_yong_gen *')].filter(e => {
  const a = getComputedStyle(e, '::after')
  return a.content !== 'none' && parseFloat(a.borderTopWidth) > 0
}).map(e => e.className)
// 3) 关键 class 与设计稿逐项比 computed：尺寸/背景/圆角/内边距/字号
const e = document.querySelector('.tu_biao_an_niu')
const c = getComputedStyle(e)
({ tag: e.tagName, border: c.border, fs: c.fontSize, pad: c.paddingTop + ' ' + c.paddingLeft,
   r: c.borderTopLeftRadius, bg: c.backgroundColor,
   size: [e.getBoundingClientRect().width, e.getBoundingClientRect().height] })
```

# uni-app x 样式与模板限制（App 蒸汽模式 / HBuilderX 5.39）

写 uvue / ucss 前先对照本节，违反的写法在 App 端会静默失效或编译告警。

## 1. 选择器

- 只支持单 class 选择器（`[A-Za-z0-9_-]`），规则前必须带点号 `.`。
- 禁止 tag、`#id`、`[attr]`、伪类、伪元素、后代、`>`、`+`、`~`。
- 动态 `:class` 只能返回单个类名。

## 2. 布局

- 只支持 Flex 与定位。uni-app x 编译到 Web 和小程序时默认布局已重置为 flex 且默认方向为竖向，**flex 容器必须显式声明 `flex-direction: column`**，横向才写 `row`。
- `display` 只支持 `flex` | `none`，禁止 `block` / `inline-block` 等。
- 禁止 `gap` / `row-gap`，间距改用 `jj_t_*` / `jj_l_*` 外边距类。
- `position` 只支持 `relative` | `absolute` | `fixed`，**严禁 `position: sticky`**；吸顶改 `fixed` + 等高空占位。

## 3. 样式继承、文本与单位

- 样式不继承：字号 / 颜色 / 字重 / 行高直接写在文本元素自身的 class 上。
- 框架 `text` 默认 `flex-shrink: 0` 且不加 `display: block`；需要换行或省略号截断的长文本必须显式写 `flex-shrink: 1; min-width: 0;`。
- **ucss 不支持 `font-variant-numeric`，严禁书写 `tabular-nums`**，不能依赖等宽数字对齐。
- `letter-spacing` 只支持 number | pixel，禁止 em / rem。

## 4. 禁用属性与 overflow

- 禁用 `scrollbar-width`、`-ms-overflow-style`、`touch-action`、`outline`、`cursor`、`user-select`、`font-variant-numeric`，以及模板中的 `aria-label`。
- `overflow` 默认 `hidden`，只支持 `visible` | `hidden`。子元素有阴影、聚焦上浮或放大等越界动效时，必须显式声明 `overflow: visible` 防止被裁切。
- 局部滚动用 `scroll-view` 并给固定 `height` 或 `flex: 1`；整页滚动保持 `min-height: 100%` 不封顶。

## 5. 尺寸单位

- `max/min-width`、`max/min-height` 只接受像素或数值，不支持百分比。
- 禁止 `vh` / `dvh` / `vw` 等视口单位（画布预览器会改写并注入 `data-stitch-css-vh`，移动端地址栏还会抖动）；满屏高度统一用固定像素或 `100%`。

## 6. 标签

- 禁用 `div` / `header` / `main` / `footer` / `button` / `span` 等 HTML 标签。
- 布局容器与按钮统一 `<view>`；包裹文字必须用 `<text>` 代替 `<view>`，并在 Vue 中把 `view` 与 `text` 注册为自定义元素。

## 7. 图标与字体

- 允许引入外部在线 `.ttf` 字体图标库外链；外链文件（外部脚本与 `.ttf`）必须在 `<head>` 顶部先行引入与声明，不能等到业务 CSS 用到时才在样式表中间引入。
- `@font-face` 只支持 `font-family` 与 `src`，禁用 `font-weight`、`font-style` 等其他属性。
- 禁用内联 `<svg>` 图标。图标字体统一 `.ttf`，字体名建议特殊命名（如 `imZhuShouZiTi`），引入后只能用 `<text>` 配合 Unicode 字符直显，禁止 `::before` / `::after` + `content`。
- 正文文字使用系统默认无衬线字体。

## 8. 图片

- 禁用 `<img>` 与外部 / 本地图片资源，头像与图片展示统一用纯色块 `<view>` 占位。

## 9. v-for 索引不可信

- `v-for` 数字索引在真机不可信，循环项事件改用 `:data-key` + 无参 handler（或稳定数据键），在 handler 里读 `事件.currentTarget.dataset.key`。

# 编码要求（强制）

## 命名

- CSS 类名统一小写拼音加下划线，如 `.ying_yong_gen`。
- JS 的属性名、响应式变量、计算属性、方法名、组件 props 传参统一中文命名（如 `当前聊天类型`、`切换模式`、`发送消息`），禁止拼音命名。

## 开发调试组件隔离与 F12 触控防穿透

- 开发调试面板须独立封装为 `<kai-fa-tiao-shi>`（可拖动悬浮按钮 + 弹窗），零侵入正式页面。
- 调试组件 CSS 单独用独立 `<style>` 标签包裹；调试 JS 逻辑与选项配置完整封装在组件内部，禁止混入正式页面逻辑。
- 悬浮球禁止用 `@touchstart.prevent`，须在 `@touchmove` 位移超过 6px 后再阻止默认滚动。
- 打开动作统一走 `打开弹窗()`（记录 `弹窗打开时间 = Date.now()`）；遮罩层用 `点击遮罩()` 做 400ms 防幽灵点击保护，避免 F12 移动端模拟下 `touchend` 后浏览器补发的兼容 click 瞬间关掉刚打开的弹窗。
- 监听 resize 校准浮球位置，`onUnmounted` 全量回收。

## 一键删除

移除开发调试功能时按注释整块删除三处即可，正式页面零残留：① 独立的调试 `<style>` 块；② 模板中的 `<kai-fa-tiao-shi>` 标签；③ 脚本中的 `const 开发调试 = ...` 组件定义及注册。

# 最高交互与设计 KPI（强制）

## 1. 性能与抗重绘

- 输入 / 拖拽按帧合并（rAF）并缓存命中矩形。
- 列表用稳定 `:key` 复用节点；动画只作用于 `transform` / `opacity`。
- 尽可能减少页面大面积重绘。局部改动若易引发大面积跳动或闪烁，须从设计与交互锚点上优化（顶部锚定、共享节点复用），消除闪烁感。
- 定时器与事件监听全量回收。

## 2. 全交互动效全覆盖

- 所有可交互元素（按钮按压、输入框聚焦、模式切换、勾选弹入、轻提示与弹窗显隐）都要有流畅且克制的微动效反馈。
- 动效只作用于 `transform` / `opacity`（及必要的背景 / 边框色过渡）；禁用 CSS 伪类，用单类名 + 事件状态驱动，兼顾零重排与跟手。

## 3. 布局对称与右手单手触达

- 主结构、卡片栅格、分段选择器与主导航底栏保持中正对称。
- 高频操作收拢在中下部及右侧，最靠左的可点击操作尽量控制在从右向左 3/4 单手热区内。
- 仅一级主 Tab 页保留居中底部悬浮胶囊底栏，深层子页可配右下角悬浮返回胶囊。

## 4. 全龄友好与适老化视觉层级

- 延续「简约明亮科技风」浅色体系。
- 标题、核心数值 / 积分、状态徽章与主操作按钮字号适当放大并加粗，拉开主次对比；避免用过小字号或低对比度承载关键信息。

## 5. 单一特征从简与边界兜底

- 识别特征明确的元素只保留单一核心视觉特征，剔除冗余图标与装饰。
- 定时器去重与防重入保护，永不卡死。

# 数据读取流程：本地优先（强制）

1. **先本地、后接口**：页面首屏先用本地 SQLite 里的数据渲染，接口同时跟上，回来后更新页面并回写本地。
   不允许为了等接口让首屏空着，也不允许只读本地不刷接口（本地会过期）。
2. **读写本地统一走 `common/数据库.ts`**（全中文 API），业务层不直接写 SQL、不自己拼表名。
3. **本地 SQLite 能力来自 `uni_modules/cq-mqtt`**，它对 App(Android) 与 Web 导出**同一套中文 API**：
   平台差异（WASM 要异步加载、模块地址、行对象形态等）必须在插件内部对齐，业务层**禁止写条件编译**。
   插件查询返回的每一行是「列名 -> 值」的普通对象，用 `行['列名']` 取值，不要用 `行.get()`。
4. **启动顺序固定**：准备数据库 → 刷新会话列表 → 连接实时消息，统一在 `common/登录初始化.ts`，
   App.ts 与登录页两条链路共用，不各自准备。
5. **本地读写一律 try/catch**：数据库不可用（平台不支持、引擎没加载好）时只记日志，
   页面照常走接口，不能白屏、不能卡死。
6. **接口回来的列表是权威数据**：整表回写本地，并删掉服务端已经没有的记录，
   否则下次启动读本地会把已经消失的数据又渲染出来。
7. **纯本地状态不能被接口覆盖**：置顶 / 免打扰 / 草稿 / 未读数 写库时保留本地值，
   接口每刷一次就清零的话，本地优先就失去意义。
8. **已落地**：会话列表（状态层 `状态/会话列表.ts` 负责读本地与回写，页面 `pages/shou_ye/hui_hua_lie_biao.uvue` 只消费状态层）。
   新页面接本地优先时照这个模式做：状态层管本地读写，页面不碰数据库。

 