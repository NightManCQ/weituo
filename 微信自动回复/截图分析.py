# -*- coding: utf-8 -*-
"""分析微信窗口截图的像素特征，用于区分登录态/未登录态（纯 PIL，无 numpy）"""
import sys
from PIL import Image

def analyze(path):
    im = Image.open(path).convert('RGB')
    w, h = im.size
    px = im.load()
    total = green = white = dark = 0
    edge = 0          # 相邻像素灰度跳变计数
    edge_hits = 0

    def gray(r, g, b):
        return (r * 299 + g * 587 + b * 114) // 1000

    # 采样：每 2 像素取一个点，加速
    prev_row = None
    for y in range(0, h, 2):
        row_gray = []
        for x in range(0, w, 2):
            r, g, b = px[x, y]
            total += 1
            if g > 170 and (g - r) > 40 and (g - b) > 40:
                green += 1
            if r > 230 and g > 230 and b > 230:
                white += 1
            if r < 60 and g < 60 and b < 60:
                dark += 1
            gr = gray(r, g, b)
            row_gray.append(gr)
            if prev_row is not None:
                idx = len(row_gray) - 1
                if idx < len(prev_row):
                    edge_hits += 1
                    if abs(gr - prev_row[idx]) > 100:
                        edge += 1
            # 水平跳变
            if len(row_gray) >= 2:
                edge_hits += 1
                if abs(gr - row_gray[-2]) > 100:
                    edge += 1
        prev_row = row_gray

    print('=== %s  %dx%d ===' % (path, w, h))
    print('  微信绿占比 : %.3f%%' % (green * 100.0 / total))
    print('  近白占比   : %.3f%%' % (white * 100.0 / total))
    print('  深色占比   : %.3f%%' % (dark * 100.0 / total))
    print('  黑白跳变率 : %.3f%%' % (edge * 100.0 / max(edge_hits, 1)))

if __name__ == '__main__':
    for p in sys.argv[1:]:
        analyze(p)
