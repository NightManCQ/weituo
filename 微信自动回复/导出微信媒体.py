#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""把本机微信里的图片与视频消息导出成可以直接上传的 jpg / mp4 文件。

只读，并且不改上游代码：直接 import 微信读取 MCP 的模块，用它的解密缓存读
message_0.db 的消息体，再复用上游的 hardlink 定位与 .dat 解密能力。

- 图片：消息体里只有原图 md5，磁盘上是加密封装的 .dat，要用上游的
  decode_wechat_dat_image 解密（需要微信在运行，否则拿不到 V2 图片密钥）。
- 视频：磁盘上是已经落好的 mp4，只是文件名是哈希，拷出来即可，不转码不压缩。

由中转程序（微信自动回复）调用，成功与否都写进 --out-json 指定的文件：

    python 导出微信媒体.py --mcp-dir 微信读取mcp --data-dir <MCP 数据目录> \
        --out-dir <输出目录> --out-json <结果 JSON 路径> \
        --chat wxid_xxx --local-ids 12,13

结果 JSON：
    {"media": [{"local_id": 12, "kind": "image", "path": "x.jpg", "duration": 0.0}],
     "errors": [{"local_id": 13, "error": "原因", "permanent": true}],
     "fatal": ""}

permanent=true 表示本机确实没有这份媒体（未下载或已清理），再重试也不会有结果，
中转应降级为占位文本上报并推进游标；其余错误可留待下一轮重试。
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import sys
import xml.etree.ElementTree as ET
from contextlib import closing
from pathlib import Path


def 写结果(路径: Path, 报文: dict) -> None:
    """结果一律写文件，避免和上游模块的杂散输出混在一起。"""
    路径.parent.mkdir(parents=True, exist_ok=True)
    路径.write_text(json.dumps(报文, ensure_ascii=False), encoding="utf-8")


def 建文件名索引(目录: Path) -> dict[str, str]:
    """返回「小写文件名 -> 绝对路径」，作为 hardlink 目录映射失效时的后备。"""
    索引: dict[str, str] = {}
    if not 目录.is_dir():
        return 索引
    for 根, _, 文件列表 in os.walk(目录):
        for 文件名 in 文件列表:
            索引.setdefault(文件名.lower(), str(Path(根) / 文件名))
    return 索引


def 主流程() -> int:
    解析器 = argparse.ArgumentParser(description="导出微信图片与视频（只读）")
    解析器.add_argument("--mcp-dir", required=True, help="微信读取 MCP 目录")
    解析器.add_argument("--data-dir", default="", help="MCP 数据目录，缺省用上游默认值")
    解析器.add_argument("--account-dir", default="", help="指定 xwechat_files/<wxid> 目录")
    解析器.add_argument("--account", default="", help="指定微信账号")
    解析器.add_argument("--pid", type=int, default=0, help="指定微信进程编号")
    解析器.add_argument("--out-dir", required=True, help="输出目录")
    解析器.add_argument("--out-json", required=True, help="结果 JSON 路径")
    解析器.add_argument("--chat", required=True, help="微信会话标识（wxid）")
    解析器.add_argument("--local-ids", required=True, help="逗号分隔的微信消息序号")
    参数 = 解析器.parse_args()

    结果路径 = Path(参数.out_json)
    输出目录 = Path(参数.out_dir)
    输出目录.mkdir(parents=True, exist_ok=True)

    序号列表 = [int(值) for 值 in 参数.local_ids.split(",") if 值.strip().isdigit()]
    报文: dict = {"media": [], "errors": [], "fatal": ""}

    def 记错(序号: int, 原因: str, 永久: bool = True) -> None:
        报文["errors"].append(
            {"local_id": 序号, "error": 原因, "permanent": 永久}
        )

    if not 序号列表:
        报文["fatal"] = "没有有效的消息序号"
        写结果(结果路径, 报文)
        return 1

    # 上游模块都在 server 目录下，插进搜索路径才能 import
    服务端目录 = Path(参数.mcp_dir).resolve() / "server"
    sys.path.insert(0, str(服务端目录))
    # zstandard、pycryptodome 等装在程序目录的 语音依赖 里，跟着程序走
    依赖目录 = Path(__file__).resolve().parent / "语音依赖"
    if 依赖目录.is_dir():
        sys.path.append(str(依赖目录))
    try:
        from crypto_engine import decode_wechat_dat_image
        from wechat_store import WeChatReadonlyStore, _decompress, _ro_connect
    except Exception as 错误:  # noqa: BLE001
        报文["fatal"] = f"加载上游模块失败: {错误}"
        写结果(结果路径, 报文)
        return 1

    try:
        数据目录 = Path(参数.data_dir) if 参数.data_dir.strip() else None
        仓库 = WeChatReadonlyStore(
            data_dir=数据目录,
            account_dir=参数.account_dir.strip(),
            account=参数.account.strip(),
            target_pid=参数.pid if 参数.pid > 0 else None,
        )
    except Exception as 错误:  # noqa: BLE001
        报文["fatal"] = f"打开微信数据失败: {错误}"
        写结果(结果路径, 报文)
        return 1

    # 找出这个会话的消息表：表名是 Msg_ 加上会话标识的 md5
    表列表 = 仓库._find_tables_for_chat(参数.chat)
    if not 表列表:
        报文["fatal"] = f"消息库里没有会话 {参数.chat}"
        写结果(结果路径, 报文)
        return 1

    原始消息: dict[int, tuple[int, object, object]] = {}
    占位符 = ",".join("?" * len(序号列表))
    for 库路径, 表名 in 表列表:
        with closing(_ro_connect(库路径)) as 连接:
            记录集 = 连接.execute(
                f"SELECT local_id, local_type, message_content, WCDB_CT_message_content "
                f'FROM "{表名}" WHERE local_id IN ({占位符})',
                tuple(序号列表),
            ).fetchall()
        for 记录 in 记录集:
            原始消息[int(记录[0])] = (int(记录[1]), 记录[2], 记录[3])

    # 视频的 hardlink 表记录「md5 -> 磁盘文件名 + dir1/dir2」，没有它定位不到文件
    硬链接库 = 仓库.cache.get("hardlink/hardlink.db")
    视频文件名: dict[str, list[tuple[str, int, int]]] = {}
    目录映射: dict[int, str] = {}
    if 硬链接库:
        with closing(_ro_connect(硬链接库)) as 连接:
            目录映射 = 仓库._load_dir2id(连接)
            for md5值, 文件名, 目录一, 目录二 in 连接.execute(
                "SELECT md5, file_name, dir1, dir2 FROM video_hardlink_info_v4"
            ):
                if md5值 and 文件名:
                    视频文件名.setdefault(str(md5值).lower(), []).append(
                        (str(文件名), int(目录一 or 0), int(目录二 or 0))
                    )
    视频索引 = 建文件名索引(仓库.video_dir)

    def 找视频文件(候选md5: list[str]) -> Path | None:
        for 候选 in 候选md5:
            for 文件名, 目录一, 目录二 in 视频文件名.get(候选.lower(), []):
                if not 文件名.lower().endswith(".mp4"):
                    continue
                目录一名称 = 目录映射.get(目录一, "")
                目录二名称 = 目录映射.get(目录二, "")
                if 目录一名称 and 目录二名称:
                    精确路径 = 仓库.video_dir / 目录一名称 / 目录二名称 / 文件名
                    if 精确路径.is_file():
                        return 精确路径
                后备 = 视频索引.get(文件名.lower())
                if 后备:
                    return Path(后备)
        return None

    for 序号 in 序号列表:
        if 序号 not in 原始消息:
            记错(序号, "消息库里没有这条消息（可能已被清理）")
            continue

        消息类型, 原始内容, 压缩标志 = 原始消息[序号]
        try:
            内容 = _decompress(原始内容, 压缩标志)
        except Exception as 错误:  # noqa: BLE001
            记错(序号, f"解压消息体失败: {错误}")
            continue
        if not isinstance(内容, str) or "<msg" not in 内容:
            记错(序号, "消息体不是可识别的 XML")
            continue
        try:
            根节点 = ET.fromstring(内容)
        except Exception as 错误:  # noqa: BLE001
            记错(序号, f"解析消息体失败: {错误}")
            continue

        # 微信 4.x 的图片是 3，视频是 43
        if 消息类型 & 0xFFFFFFFF == 3:
            节点 = 根节点.find(".//img")
            if 节点 is None or not 节点.attrib.get("md5"):
                记错(序号, "图片消息里没有 md5")
                continue
            md5值 = 节点.attrib["md5"].lower()
            try:
                # 复用上游定位：按 dir1/dir2 精确拼路径，并在 _t/.dat/_h 变体间选最清晰的
                源路径 = 仓库._lookup_hardlink_image(md5值)
            except Exception as 错误:  # noqa: BLE001
                记错(序号, f"查找图片文件失败: {错误}", 永久=False)
                continue
            if 源路径 is None or not 源路径.is_file():
                记错(序号, "本机没有这张图片（未下载或已清理）")
                continue
            try:
                解密结果 = decode_wechat_dat_image(
                    Path(源路径),
                    仓库.cache_dir,
                    仓库.media_keys_path,
                    self_wxid=仓库._self_username,
                    account_dir=仓库.account_dir,
                    target_pid=仓库.target_pid,
                )
            except Exception as 错误:  # noqa: BLE001
                记错(序号, f"解密图片失败: {错误}", 永久=False)
                continue
            if not 解密结果.get("ok") or not 解密结果.get("path"):
                提示 = 解密结果.get("hint") or 解密结果.get("mode") or "未知原因"
                记错(序号, f"解密图片失败: {提示}", 永久=False)
                continue
            输出路径 = 输出目录 / f"{参数.chat}_{序号}.jpg"
            try:
                shutil.copyfile(解密结果["path"], 输出路径)
            except Exception as 错误:  # noqa: BLE001
                记错(序号, f"写出图片失败: {错误}", 永久=False)
                continue
            报文["media"].append(
                {"local_id": 序号, "kind": "image", "path": str(输出路径), "duration": 0.0}
            )
            continue

        if 消息类型 & 0xFFFFFFFF == 43:
            节点 = 根节点.find(".//videomsg")
            if 节点 is None:
                记错(序号, "视频消息里没有 videomsg")
                continue
            候选md5 = [
                (节点.attrib.get(键) or "").lower()
                for 键 in ("md5", "newmd5", "rawmd5", "originsourcemd5")
            ]
            源路径 = 找视频文件([值 for 值 in 候选md5 if 值])
            if 源路径 is None:
                记错(序号, "本机没有这个视频（未下载或已清理）")
                continue
            输出路径 = 输出目录 / f"{参数.chat}_{序号}.mp4"
            try:
                shutil.copyfile(源路径, 输出路径)
            except Exception as 错误:  # noqa: BLE001
                记错(序号, f"写出视频失败: {错误}", 永久=False)
                continue
            try:
                时长 = float(节点.attrib.get("playlength") or 0)
            except ValueError:
                时长 = 0.0
            报文["media"].append(
                {"local_id": 序号, "kind": "video", "path": str(输出路径), "duration": 时长}
            )
            continue

        记错(序号, f"不是图片或视频消息（类型 {消息类型 & 0xFFFFFFFF}）")

    写结果(结果路径, 报文)
    return 0


if __name__ == "__main__":
    sys.exit(主流程())
