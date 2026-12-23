#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""把本机微信里的语音消息（SILK v3）导出成 WAV 文件。

只读，并且不改上游代码：直接 import 微信读取 MCP 的模块，用它的解密缓存读
message/media_0.db 的 VoiceInfo.voice_data，再用它自带的 SILK 解码器转成
16 kHz 单声道 PCM。只需要 pysilk 与 numpy，不需要语音识别模型。

由中转程序（微信自动回复）调用，成功与否都写进 --out-json 指定的文件：

    python 导出微信语音.py --mcp-dir 微信读取mcp --data-dir <MCP 数据目录> \
        --out-dir <WAV 输出目录> --out-json <结果 JSON 路径> \
        --chat wxid_xxx --local-ids 12,13

结果 JSON：
    {"voices": [{"local_id": 12, "path": "x.wav", "duration": 3.2}],
     "errors": [{"local_id": 13, "error": "原因"}],
     "fatal": ""}
"""

from __future__ import annotations

import argparse
import json
import sys
import wave
from contextlib import closing
from pathlib import Path


def 写结果(路径: Path, 报文: dict) -> None:
    """结果一律写文件，避免和上游模块的杂散输出混在一起。"""
    路径.parent.mkdir(parents=True, exist_ok=True)
    路径.write_text(json.dumps(报文, ensure_ascii=False), encoding="utf-8")


def 主流程() -> int:
    解析器 = argparse.ArgumentParser(description="导出微信语音为 WAV（只读）")
    解析器.add_argument("--mcp-dir", required=True, help="微信读取 MCP 目录")
    解析器.add_argument("--data-dir", default="", help="MCP 数据目录，缺省用上游默认值")
    解析器.add_argument("--account-dir", default="", help="指定 xwechat_files/<wxid> 目录")
    解析器.add_argument("--account", default="", help="指定微信账号")
    解析器.add_argument("--pid", type=int, default=0, help="指定微信进程编号")
    解析器.add_argument("--out-dir", required=True, help="WAV 输出目录")
    解析器.add_argument("--out-json", required=True, help="结果 JSON 路径")
    解析器.add_argument("--chat", required=True, help="微信会话标识（wxid）")
    解析器.add_argument("--local-ids", required=True, help="逗号分隔的微信消息序号")
    参数 = 解析器.parse_args()

    结果路径 = Path(参数.out_json)
    输出目录 = Path(参数.out_dir)
    输出目录.mkdir(parents=True, exist_ok=True)

    序号列表 = [int(值) for 值 in 参数.local_ids.split(",") if 值.strip().isdigit()]
    报文: dict = {"voices": [], "errors": [], "fatal": ""}
    if not 序号列表:
        报文["fatal"] = "没有有效的消息序号"
        写结果(结果路径, 报文)
        return 1

    # 上游模块都在 server 目录下，插进搜索路径才能 import
    服务端目录 = Path(参数.mcp_dir).resolve() / "server"
    sys.path.insert(0, str(服务端目录))
    # numpy 与 silk-python（模块名 pysilk）装在程序目录的 语音依赖 里，
    # 系统 Python 的 site-packages 可能不可写，所以单独放一份跟着程序走
    依赖目录 = Path(__file__).resolve().parent / "语音依赖"
    if 依赖目录.is_dir():
        sys.path.append(str(依赖目录))
    try:
        import numpy as np

        from voice_engine import LocalVoiceTranscriber
        from wechat_store import WeChatReadonlyStore, _ro_connect
    except Exception as 错误:  # noqa: BLE001
        报文["fatal"] = f"加载上游模块失败（需要 numpy 与 silk-python）: {错误}"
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
        媒体库 = 仓库.cache.get("message/media_0.db")
    except Exception as 错误:  # noqa: BLE001
        报文["fatal"] = f"打开微信数据失败: {错误}"
        写结果(结果路径, 报文)
        return 1

    if not 媒体库:
        报文["fatal"] = "无法访问 message/media_0.db（微信密钥可能失效，先让中转刷新一次）"
        写结果(结果路径, 报文)
        return 1

    try:
        with closing(_ro_connect(媒体库)) as 连接:
            行 = 连接.execute(
                "SELECT rowid FROM Name2Id WHERE user_name=?", (参数.chat,)
            ).fetchone()
            if not 行:
                报文["fatal"] = f"媒体库里没有会话 {参数.chat}"
                写结果(结果路径, 报文)
                return 1
            会话行号 = 行[0]
            占位符 = ",".join("?" * len(序号列表))
            记录集 = 连接.execute(
                f"SELECT local_id, voice_data FROM VoiceInfo "
                f"WHERE chat_name_id=? AND local_id IN ({占位符})",
                (会话行号, *序号列表),
            ).fetchall()
    except Exception as 错误:  # noqa: BLE001
        报文["fatal"] = f"读取语音数据失败: {错误}"
        写结果(结果路径, 报文)
        return 1

    已导出 = {int(记录[0]) for 记录 in 记录集 if 记录[1]}
    for 序号 in 序号列表:
        if 序号 not in 已导出:
            报文["errors"].append(
                {"local_id": 序号, "error": "本机媒体库里没有这条语音（可能未下载或已过期）"}
            )

    for 记录 in 记录集:
        序号 = int(记录[0])
        原始数据 = 记录[1]
        if not 原始数据:
            continue
        try:
            采样, 时长 = LocalVoiceTranscriber.decode_silk_to_samples(bytes(原始数据), 16000)
            if len(采样) == 0:
                报文["errors"].append({"local_id": 序号, "error": "解码结果为空"})
                continue
            波形 = (np.clip(采样, -1.0, 1.0) * 32767.0).astype("<i2").tobytes()
            输出路径 = 输出目录 / f"{参数.chat}_{序号}.wav"
            with wave.open(str(输出路径), "wb") as 音频:
                音频.setnchannels(1)
                音频.setsampwidth(2)
                音频.setframerate(16000)
                音频.writeframes(波形)
            报文["voices"].append(
                {"local_id": 序号, "path": str(输出路径), "duration": float(时长)}
            )
        except Exception as 错误:  # noqa: BLE001
            报文["errors"].append({"local_id": 序号, "error": f"解码失败: {错误}"})

    写结果(结果路径, 报文)
    return 0


if __name__ == "__main__":
    sys.exit(主流程())
