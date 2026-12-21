"""从微信读取 MCP 的明文缓存库导出全量联系人。

上游 MCP 没有「列出全部联系人」工具，但缓存库是解密后的明文 SQLite，
直接读取即可拿到昵称、备注、微信号、内部 ID 与头像地址。

这是独立工具，不参与微信自动回复的收发流程。
用系统 Python 运行：python 导出联系人.py
"""

import csv
import json
import sqlite3
from datetime import datetime
from pathlib import Path

# 脚本所在目录，产物也放这里
根目录 = Path(__file__).resolve().parent
缓存目录 = 根目录 / "微信读取mcp" / ".mcp_data" / "db_cache"
输出目录 = 根目录 / "联系人导出"


def 找联系人库() -> Path:
    """缓存目录下只有一个 contact*.db，取最新的那个。"""
    候选 = sorted(
        缓存目录.glob("contact*.db"),
        key=lambda p: p.stat().st_mtime,
        reverse=True,
    )
    if not 候选:
        raise SystemExit(f"找不到联系人缓存库：{缓存目录}")
    return 候选[0]


def 判断类型(用户名: str) -> str:
    """按微信号格式区分个人、群聊、公众号与系统号。"""
    if 用户名.endswith("@chatroom"):
        return "群聊"
    if 用户名.startswith("gh_"):
        return "公众号"
    if 用户名.startswith("@") or 用户名 in ("notifymessage",):
        return "系统号"
    return "个人"


def 读取联系人(库路径: Path) -> list[dict]:
    """按用处排序读取：真人优先，有备注的优先。"""
    连接 = sqlite3.connect(f"file:{库路径}?mode=ro", uri=True)
    连接.row_factory = sqlite3.Row
    字段 = (
        "username, nick_name, remark, alias, "
        "big_head_url, small_head_url, head_img_md5, local_type"
    )
    原始 = 连接.execute(
        f"SELECT {字段} FROM contact WHERE delete_flag = 0"
    ).fetchall()
    连接.close()

    结果 = []
    for 行 in 原始:
        用户名 = 行["username"]
        类型 = 判断类型(用户名)
        昵称 = 行["nick_name"] or ""
        备注 = 行["remark"] or ""
        结果.append({
            "id": 用户名,
            "微信号": 行["alias"] or "",
            "昵称": 昵称,
            "备注": 备注,
            "显示名": 备注 or 昵称 or 用户名,
            "类型": 类型,
            "头像大图": 行["big_head_url"] or "",
            "头像小图": 行["small_head_url"] or "",
            "头像MD5": 行["head_img_md5"] or "",
        })

    def 排序键(项: dict):
        # 个人在前，有备注的在前，然后按显示名排
        return (
            0 if 项["类型"] == "个人" else 1,
            0 if 项["备注"] else 1,
            项["显示名"].lower(),
        )

    结果.sort(key=排序键)
    return 结果


def 写文件(联系人: list[dict], 库路径: Path) -> None:
    """导出完整 JSON 与给人看的 CSV。"""
    输出目录.mkdir(exist_ok=True)
    快照时间 = datetime.fromtimestamp(库路径.stat().st_mtime).strftime(
        "%Y-%m-%d %H:%M:%S"
    )

    json路径 = 输出目录 / "联系人完整.json"
    json路径.write_text(
        json.dumps({
            "快照时间": 快照时间,
            "来源": str(库路径),
            "总数": len(联系人),
            "联系人": 联系人,
        }, ensure_ascii=False, indent=2),
        encoding="utf-8",
    )

    csv路径 = 输出目录 / "联系人-个人.csv"
    with csv路径.open("w", newline="", encoding="utf-8-sig") as 文件:
        写手 = csv.DictWriter(文件, fieldnames=list(联系人[0].keys()))
        写手.writeheader()
        for 项 in 联系人:
            if 项["类型"] == "个人":
                写手.writerow(项)

    print(f"缓存库：{库路径}")
    print(f"快照时间：{快照时间}")
    print(f"导出总数：{len(联系人)}")
    for 类型 in ("个人", "群聊", "公众号", "系统号"):
        数量 = sum(1 for 项 in 联系人 if 项["类型"] == 类型)
        print(f"  {类型}：{数量}")
    print(f"JSON：{json路径}")
    print(f"CSV ：{csv路径}")


def main() -> None:
    库路径 = 找联系人库()
    联系人 = 读取联系人(库路径)
    if not 联系人:
        raise SystemExit("联系人库为空")
    写文件(联系人, 库路径)


if __name__ == "__main__":
    main()
