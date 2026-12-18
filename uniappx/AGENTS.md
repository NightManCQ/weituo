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
 