"""Read-only SQLCipher 4 DB cache, Windows/macOS/Linux key extraction & PBKDF2 derivation, and .dat image decoder for WeChat 4.x."""

from __future__ import annotations

import ctypes
import ctypes.util
import errno
import hashlib
import hmac as hmac_mod
import json
import os
import platform
import re
import select
import shutil
import struct
import subprocess
import sys
import tempfile
import threading
import time
from datetime import datetime
from pathlib import Path
from typing import Any, Iterator

from Crypto.Cipher import AES

if os.name == "nt":
    import ctypes.wintypes as wt
else:
    wt = None  # type: ignore[assignment]

PAGE_SZ = 4096
KEY_SZ = 32
SALT_SZ = 16
RESERVE_SZ = 80  # IV(16) + HMAC-SHA512(64)
SQLITE_HDR = b"SQLite format 3\x00"
WAL_HEADER_SZ = 32
WAL_FRAME_HEADER_SZ = 24

# Windows 4.1+/4.2+ Config.Cipher scanner constants
WINDOWS_CONFIG_CIPHER_NAME = b"com.Tencent.WCDB.Config.Cipher"
WINDOWS_CONFIG_XOR_MASK = bytes.fromhex(
    "d2c7442458020000004889442450488b"
    "450048844c2448488944254048584c24"
)
WINDOWS_MAX_USER_ADDRESS = 0x0000_8000_0000_0000
WINDOWS_CONFIG_BLOB_MAX = 1024
WINDOWS_CONFIG_LITERAL_RE = re.compile(rb"[xX]'([0-9a-fA-F]{64,192})'")

V1_MAGIC = b"\x07\x08V1\x08\x07"
V2_MAGIC = b"\x07\x08V2\x08\x07"
V1_AES_KEY = b"cfcd208495d565ef"
WXGF_MAGIC = b"wxgf"
IMAGE_MAGICS = (
    (b"\xff\xd8\xff\xe0", ".jpg"),
    (b"\xff\xd8\xff\xe1", ".jpg"),
    (b"\xff\xd8\xff\xdb", ".jpg"),
    (b"\xff\xd8\xff\xee", ".jpg"),
    (b"\xff\xd8\xff\xfe", ".jpg"),
    (b"\x89PNG\r\n\x1a\n", ".png"),
    (b"GIF87a", ".gif"),
    (b"GIF89a", ".gif"),
    (b"RIFF", ".webp"),
    (WXGF_MAGIC, ".wxgf"),
)


def default_state_dir() -> Path:
    return Path.home() / ".wechat-readonly-mcp"


def _effective_user_home() -> Path:
    """Resolve invoking user's home directory even when executed under `sudo` on macOS/Linux."""
    sudo_user = os.environ.get("SUDO_USER", "").strip()
    if os.name != "nt" and sudo_user and sudo_user != "root":
        try:
            import pwd

            return Path(pwd.getpwnam(sudo_user).pw_dir)
        except Exception:
            pass
    return Path.home()


def _fix_posix_ownership_and_mode(path: Path, mode: int = 0o600) -> None:
    """Set strict file permissions on POSIX and restore ownership when invoked via `sudo`."""
    if os.name == "nt":
        return
    try:
        os.chmod(path, mode)
    except OSError:
        pass
    sudo_uid = os.environ.get("SUDO_UID", "").strip()
    sudo_gid = os.environ.get("SUDO_GID", "").strip()
    if sudo_uid.isdigit() and sudo_gid.isdigit():
        try:
            os.chown(path, int(sudo_uid), int(sudo_gid))
        except OSError:
            pass


def strip_key_metadata(keys: dict[str, Any]) -> dict[str, Any]:
    """Filter metadata entries (e.g. `_db_dir` from wcdb-key-tool) from a keys JSON dict."""
    return {
        k: v
        for k, v in (keys or {}).items()
        if isinstance(k, str) and not k.startswith("_") and isinstance(v, dict) and v.get("enc_key")
    }


def _linux_xdg_documents_dir(home: Path) -> Path | None:
    """Resolve XDG_DOCUMENTS_DIR on Linux (handles localized directories such as `~/文档`)."""
    env_docs = os.environ.get("XDG_DOCUMENTS_DIR", "").strip()
    if env_docs:
        expanded = env_docs.replace("$HOME", str(home)).replace("${HOME}", str(home))
        return Path(expanded).expanduser()
    cfg = home / ".config" / "user-dirs.dirs"
    if cfg.is_file():
        try:
            for raw_line in cfg.read_text(encoding="utf-8", errors="ignore").splitlines():
                line = raw_line.strip()
                if not line or line.startswith("#") or not line.startswith("XDG_DOCUMENTS_DIR="):
                    continue
                val = line.split("=", 1)[1].strip().strip('"').strip("'")
                if val:
                    val = val.replace("$HOME", str(home)).replace("${HOME}", str(home))
                    return Path(val).expanduser()
        except OSError:
            pass
    return None


def _candidate_xwechat_roots() -> list[Path]:
    """Return platform-ordered candidate roots that contain WeChat 4.x `<wxid>/db_storage` folders."""
    home = _effective_user_home()
    candidates_root: list[Path] = []
    if sys.platform == "darwin":
        candidates_root.extend(
            [
                home / "Library" / "Containers" / "com.tencent.xinWeChat" / "Data" / "Documents" / "xwechat_files",
                home
                / "Library"
                / "Containers"
                / "com.tencent.xinWeChat"
                / "Data"
                / "Library"
                / "Application Support"
                / "com.tencent.xinWeChat"
                / "xwechat_files",
                home / "Documents" / "xwechat_files",
            ]
        )
    elif sys.platform.startswith("linux"):
        xdg_docs = _linux_xdg_documents_dir(home)
        if xdg_docs is not None:
            candidates_root.append(xdg_docs / "xwechat_files")
        candidates_root.extend(
            [
                home / "Documents" / "xwechat_files",
                home / "文档" / "xwechat_files",
                home / "xwechat_files",
                home / ".local" / "share" / "xwechat_files",
                # Flatpak com.tencent.WeChat
                home / ".var" / "app" / "com.tencent.WeChat" / "xwechat_files",
                home / ".var" / "app" / "com.tencent.WeChat" / "Documents" / "xwechat_files",
                home / ".var" / "app" / "com.tencent.WeChat" / "文档" / "xwechat_files",
                home / ".var" / "app" / "com.tencent.WeChat" / "data" / "xwechat_files",
                # Snap wechat
                home / "snap" / "wechat" / "current" / "Documents" / "xwechat_files",
                home / "snap" / "wechat" / "common" / "xwechat_files",
            ]
        )
    else:
        candidates_root.append(home / "Documents" / "xwechat_files")
        # Also check Windows shell MyDocuments if redirected (e.g., OneDrive)
        if os.name == "nt":
            try:
                buf = ctypes.create_unicode_buffer(260)
                ctypes.windll.shell32.SHGetFolderPathW(None, 5, None, 0, buf)
                if buf.value:
                    sh_docs = Path(buf.value) / "xwechat_files"
                    if sh_docs not in candidates_root:
                        candidates_root.append(sh_docs)
            except Exception:
                pass

    deduped: list[Path] = []
    seen: set[Path] = set()
    for r in candidates_root:
        if r not in seen:
            seen.add(r)
            deduped.append(r)
    return deduped


def infer_account_username(account_dir_name: str) -> str:
    """Strip trailing WeChat 4.x random hex suffix (e.g. `wxid_abc_1234` -> `wxid_abc`)."""
    m = re.fullmatch(r"(.+)_([0-9a-fA-F]{4,})", account_dir_name or "")
    return m.group(1) if m else (account_dir_name or "")


def discover_all_wechat_account_dirs() -> list[dict[str, Any]]:
    """Discover all local WeChat 4.x account folders sorted by most recent activity descending."""
    found: list[dict[str, Any]] = []
    seen_paths: set[str] = set()
    for root in _candidate_xwechat_roots():
        if not root.is_dir():
            continue
        try:
            children = list(root.iterdir())
        except OSError:
            continue
        for child in children:
            if not child.is_dir():
                continue
            if child.name.lower() in {"all_users", "backup", "applet", "wxid_anonymous"}:
                continue
            db_storage = child / "db_storage"
            if not db_storage.is_dir():
                continue
            try:
                resolved_key = str(child.resolve(strict=False)).lower() if os.name == "nt" else str(child.resolve(strict=False))
            except OSError:
                resolved_key = str(child)
            if resolved_key in seen_paths:
                continue
            seen_paths.add(resolved_key)
            try:
                mtime = (db_storage / "session" / "session.db").stat().st_mtime
            except OSError:
                try:
                    mtime = db_storage.stat().st_mtime
                except OSError:
                    mtime = 0.0
            db_count = 0
            try:
                for _r, _ds, fs in os.walk(db_storage):
                    db_count += sum(
                        1 for f in fs if f.endswith(".db") and not f.endswith("-wal") and not f.endswith("-shm")
                    )
            except OSError:
                pass
            found.append(
                {
                    "account_id": child.name,
                    "username": infer_account_username(child.name),
                    "account_dir": str(child),
                    "db_count": db_count,
                    "last_active": datetime.fromtimestamp(mtime).strftime("%Y-%m-%d %H:%M:%S") if mtime > 0 else "",
                    "mtime": mtime,
                }
            )
    found.sort(key=lambda item: item["mtime"], reverse=True)
    return found


def discover_wechat_account_dir(configured_dir: str = "", account: str = "") -> Path | None:
    """Auto-discover the active or explicitly selected WeChat 4.x account folder on Windows, macOS, or Linux."""
    if configured_dir:
        p = Path(configured_dir).expanduser()
        if (p / "db_storage").is_dir():
            return p
        if p.name == "db_storage" and p.is_dir():
            return p.parent
        if p.is_dir():
            return p

    accounts = discover_all_wechat_account_dirs()
    if not accounts:
        return None

    acct_filter = (account or "").strip()
    if acct_filter:
        al = acct_filter.lower()
        # Priority 1: exact match on folder name or stripped username
        for item in accounts:
            if item["account_id"].lower() == al or item["username"].lower() == al:
                return Path(item["account_dir"])
        # Priority 2: substring match (most recently active first)
        for item in accounts:
            if al in item["account_id"].lower() or al in item["username"].lower():
                return Path(item["account_dir"])
        return None

    return Path(accounts[0]["account_dir"])


def verify_enc_key(enc_key: bytes, db_page1: bytes) -> bool:
    """Verify SQLCipher 4 (HMAC-SHA512) or 3.9+ (HMAC-SHA1) page 1 MAC."""
    salt = db_page1[:SALT_SZ]
    mac_salt = bytes(b ^ 0x3A for b in salt)
    # SQLCipher 4 (HMAC-SHA512, WeChat 4.x)
    try:
        mac_key = hashlib.pbkdf2_hmac("sha512", enc_key, mac_salt, 2, dklen=KEY_SZ)
        hmac_data = db_page1[SALT_SZ: PAGE_SZ - RESERVE_SZ + 16]
        stored_hmac = db_page1[PAGE_SZ - 64: PAGE_SZ]
        hm = hmac_mod.new(mac_key, hmac_data, hashlib.sha512)
        hm.update(struct.pack("<I", 1))
        if hm.digest() == stored_hmac:
            return True
    except Exception:
        pass
    # Fallback HMAC-SHA1
    try:
        mac_key = hashlib.pbkdf2_hmac("sha1", enc_key, mac_salt, 64000, dklen=KEY_SZ)
        hmac_data = db_page1[SALT_SZ: PAGE_SZ - 32]
        stored_hmac = db_page1[PAGE_SZ - 32: PAGE_SZ - 12]
        hm = hmac_mod.new(mac_key, hmac_data, hashlib.sha1)
        hm.update(struct.pack("<I", 1))
        return hm.digest()[:20] == stored_hmac
    except Exception:
        return False


def decrypt_page(enc_key: bytes, page_data: bytes, pgno: int) -> bytes:
    iv = page_data[PAGE_SZ - RESERVE_SZ: PAGE_SZ - RESERVE_SZ + 16]
    cipher = AES.new(enc_key, AES.MODE_CBC, iv)
    if pgno == 1:
        decrypted = cipher.decrypt(page_data[SALT_SZ: PAGE_SZ - RESERVE_SZ])
        return SQLITE_HDR + decrypted + b"\x00" * RESERVE_SZ
    decrypted = cipher.decrypt(page_data[: PAGE_SZ - RESERVE_SZ])
    return decrypted + b"\x00" * RESERVE_SZ


def full_decrypt(db_path: str, out_path: str, enc_key: bytes) -> int:
    """Decrypt entire SQLCipher 4 database in buffered chunks to an atomic target file."""
    file_size = os.path.getsize(db_path)
    total_pages = file_size // PAGE_SZ
    os.makedirs(os.path.dirname(out_path), exist_ok=True)
    tmp_out = out_path + f".tmp.{os.getpid()}"
    chunk_pages = 256  # 1 MiB read/write buffer
    zero_res = b"\x00" * RESERVE_SZ
    try:
        with open(db_path, "rb") as fin, open(tmp_out, "wb") as fout:
            pgno = 1
            while pgno <= total_pages:
                n_pages = min(chunk_pages, total_pages - pgno + 1)
                raw = fin.read(n_pages * PAGE_SZ)
                if not raw:
                    break
                out_parts = []
                actual = len(raw) // PAGE_SZ
                for i in range(actual):
                    off = i * PAGE_SZ
                    page = raw[off: off + PAGE_SZ]
                    iv = page[PAGE_SZ - RESERVE_SZ: PAGE_SZ - RESERVE_SZ + 16]
                    cipher = AES.new(enc_key, AES.MODE_CBC, iv)
                    if pgno == 1:
                        dec = cipher.decrypt(page[SALT_SZ: PAGE_SZ - RESERVE_SZ])
                        out_parts.append(SQLITE_HDR + dec + zero_res)
                    else:
                        dec = cipher.decrypt(page[: PAGE_SZ - RESERVE_SZ])
                        out_parts.append(dec + zero_res)
                    pgno += 1
                fout.write(b"".join(out_parts))
        os.replace(tmp_out, out_path)
    except Exception:
        try:
            os.remove(tmp_out)
        except OSError:
            pass
        raise
    return total_pages


def read_wal_salts(wal_path: str) -> tuple[int, int, int]:
    """Return (salt1, salt2, wal_size) for a SQLite WAL file."""
    if not os.path.exists(wal_path):
        return (0, 0, 0)
    try:
        sz = os.path.getsize(wal_path)
        if sz < WAL_HEADER_SZ:
            return (0, 0, sz)
        with open(wal_path, "rb") as f:
            hdr = f.read(WAL_HEADER_SZ)
        if len(hdr) < WAL_HEADER_SZ:
            return (0, 0, sz)
        s1, s2 = struct.unpack(">II", hdr[16:24])
        return (s1, s2, sz)
    except OSError:
        return (0, 0, 0)


def decrypt_wal(wal_path: str, out_path: str, enc_key: bytes, start_offset: int = WAL_HEADER_SZ) -> tuple[int, int]:
    """Patch decrypted WAL frames onto out_path. Returns (patched_frames, end_offset)."""
    if not os.path.exists(wal_path):
        return (0, 0)
    wal_size = os.path.getsize(wal_path)
    if wal_size <= WAL_HEADER_SZ:
        return (0, WAL_HEADER_SZ)
    patched = 0
    end_off = start_offset
    with open(wal_path, "rb") as wf, open(out_path, "r+b") as df:
        wal_hdr = wf.read(WAL_HEADER_SZ)
        if len(wal_hdr) < WAL_HEADER_SZ:
            return (0, 0)
        wal_salt1, wal_salt2 = struct.unpack(">II", wal_hdr[16:24])
        frame_size = WAL_FRAME_HEADER_SZ + PAGE_SZ
        pos = max(WAL_HEADER_SZ, start_offset)
        wf.seek(pos)
        while pos + frame_size <= wal_size:
            fh = wf.read(WAL_FRAME_HEADER_SZ)
            if len(fh) < WAL_FRAME_HEADER_SZ:
                break
            pgno = struct.unpack(">I", fh[0:4])[0]
            frame_salt1, frame_salt2 = struct.unpack(">II", fh[8:16])
            ep = wf.read(PAGE_SZ)
            if len(ep) < PAGE_SZ:
                break
            pos += frame_size
            end_off = pos
            if pgno == 0 or pgno > 2_000_000:
                continue
            if frame_salt1 != wal_salt1 or frame_salt2 != wal_salt2:
                continue
            dec = decrypt_page(enc_key, ep, pgno)
            df.seek((pgno - 1) * PAGE_SZ)
            df.write(dec)
            patched += 1
    return (patched, end_off)


def normalize_key_lookup(all_keys: dict[str, Any], rel_key: str) -> dict[str, Any] | None:
    """Match key entry regardless of slash direction."""
    variants = (
        rel_key,
        rel_key.replace("/", "\\"),
        rel_key.replace("\\", "/"),
    )
    for v in variants:
        if v in all_keys:
            return all_keys[v]
    return None


class FastDBCache:
    """Thread-safe mtime + incremental-WAL decrypted SQLite cache."""

    def __init__(self, all_keys: dict[str, Any], db_dir: str, cache_dir: Path) -> None:
        self._all_keys = all_keys
        self._db_dir = db_dir
        self._cache_dir = cache_dir
        self._meta_file = cache_dir / "_mtimes.json"
        self._lock = threading.RLock()
        self._meta: dict[str, dict[str, Any]] = {}
        cache_dir.mkdir(parents=True, exist_ok=True)
        self._load_meta()

    def update_keys(self, all_keys: dict[str, Any]) -> None:
        with self._lock:
            self._all_keys = all_keys

    def _cache_path(self, rel_key: str) -> str:
        norm = rel_key.replace("\\", "/")
        h = hashlib.md5(norm.encode("utf-8")).hexdigest()[:12]
        stem = Path(norm).stem
        return str(self._cache_dir / f"{stem}_{h}.db")

    def _load_meta(self) -> None:
        if not self._meta_file.exists():
            return
        try:
            self._meta = json.loads(self._meta_file.read_text(encoding="utf-8"))
        except Exception:
            self._meta = {}

    def _save_meta(self) -> None:
        try:
            tmp = str(self._meta_file) + ".tmp"
            Path(tmp).write_text(json.dumps(self._meta, indent=2), encoding="utf-8")
            os.replace(tmp, self._meta_file)
        except OSError:
            pass

    def get(self, rel_key: str) -> str | None:
        with self._lock:
            key_info = normalize_key_lookup(self._all_keys, rel_key)
            if not key_info:
                return None
            norm_key = rel_key.replace("\\", "/")
            db_path = os.path.join(self._db_dir, *norm_key.split("/"))
            wal_path = db_path + "-wal"
            if not os.path.exists(db_path):
                return None

            try:
                db_st = os.stat(db_path)
                db_mt, db_sz = db_st.st_mtime, db_st.st_size
                wal_mt = os.path.getmtime(wal_path) if os.path.exists(wal_path) else 0.0
            except OSError:
                return None

            wal_s1, wal_s2, wal_sz = read_wal_salts(wal_path)
            out_path = self._cache_path(norm_key)
            prev = self._meta.get(norm_key)

            # Fast path 1: completely unchanged
            if (
                prev
                and os.path.exists(out_path)
                and prev.get("db_mt") == db_mt
                and prev.get("db_sz") == db_sz
                and prev.get("wal_mt") == wal_mt
                and prev.get("wal_sz") == wal_sz
            ):
                return out_path

            enc_key = bytes.fromhex(key_info["enc_key"])

            # Fast path 2: base DB unchanged, WAL grew monotonically with same salt -> incremental patch!
            if (
                prev
                and os.path.exists(out_path)
                and prev.get("db_mt") == db_mt
                and prev.get("db_sz") == db_sz
                and wal_s1 != 0
                and prev.get("wal_s1") == wal_s1
                and prev.get("wal_s2") == wal_s2
                and wal_sz >= int(prev.get("wal_end", WAL_HEADER_SZ))
            ):
                _, end_off = decrypt_wal(
                    wal_path,
                    out_path,
                    enc_key,
                    start_offset=int(prev.get("wal_end", WAL_HEADER_SZ)),
                )
                self._meta[norm_key] = {
                    "db_mt": db_mt,
                    "db_sz": db_sz,
                    "wal_mt": wal_mt,
                    "wal_sz": wal_sz,
                    "wal_s1": wal_s1,
                    "wal_s2": wal_s2,
                    "wal_end": end_off,
                    "path": out_path,
                }
                self._save_meta()
                return out_path

            # Full decrypt base DB + apply WAL
            full_decrypt(db_path, out_path, enc_key)
            end_off = WAL_HEADER_SZ
            if os.path.exists(wal_path) and wal_sz > WAL_HEADER_SZ:
                _, end_off = decrypt_wal(wal_path, out_path, enc_key, start_offset=WAL_HEADER_SZ)
            self._meta[norm_key] = {
                "db_mt": db_mt,
                "db_sz": db_sz,
                "wal_mt": wal_mt,
                "wal_sz": wal_sz,
                "wal_s1": wal_s1,
                "wal_s2": wal_s2,
                "wal_end": end_off,
                "path": out_path,
            }
            self._save_meta()
            return out_path


# ============================================================
# Windows Read-Only Config.Cipher DB Key Scanner (WeChat 4.1+/4.2+)
# ============================================================

if os.name == "nt":
    _kernel32 = ctypes.windll.kernel32

    class _MBI(ctypes.Structure):
        _fields_ = [
            ("BaseAddress", ctypes.c_uint64),
            ("AllocationBase", ctypes.c_uint64),
            ("AllocationProtect", wt.DWORD),
            ("_pad1", wt.DWORD),
            ("RegionSize", ctypes.c_uint64),
            ("State", wt.DWORD),
            ("Protect", wt.DWORD),
            ("Type", wt.DWORD),
            ("_pad2", wt.DWORD),
        ]


def _get_weixin_pids(target_pid: int | None = None) -> list[tuple[int, int]]:
    r = subprocess.run(
        ["tasklist", "/FI", "IMAGENAME eq Weixin.exe", "/FO", "CSV", "/NH"],
        capture_output=True,
        text=True,
        creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
    )
    pids: list[tuple[int, int]] = []
    for line in r.stdout.strip().splitlines():
        if not line.strip():
            continue
        parts = line.strip('"').split('","')
        if len(parts) >= 5 and parts[1].strip().isdigit():
            pid = int(parts[1])
            mem = int(parts[4].replace(",", "").replace(" K", "").strip() or "0")
            pids.append((pid, mem))
    pids.sort(key=lambda x: x[1], reverse=True)
    if target_pid is not None and target_pid > 0:
        filtered = [item for item in pids if item[0] == target_pid]
        return filtered if filtered else [(target_pid, 0)]
    return pids


def _read_proc_mem(h: int, addr: int, sz: int) -> bytes | None:
    buf = ctypes.create_string_buffer(sz)
    n = ctypes.c_size_t(0)
    if _kernel32.ReadProcessMemory(h, ctypes.c_uint64(addr), buf, sz, ctypes.byref(n)):
        return buf.raw[: n.value]
    return None


def _enum_proc_regions(h: int) -> list[tuple[int, int]]:
    regs: list[tuple[int, int]] = []
    addr = 0
    mbi = _MBI()
    readable = {0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x80}
    while addr < 0x7FFFFFFFFFFF:
        if _kernel32.VirtualQueryEx(h, ctypes.c_uint64(addr), ctypes.byref(mbi), ctypes.sizeof(mbi)) == 0:
            break
        if mbi.State == 0x1000 and mbi.Protect in readable and 0 < mbi.RegionSize < 500 * 1024 * 1024:
            regs.append((mbi.BaseAddress, mbi.RegionSize))
        nxt = mbi.BaseAddress + mbi.RegionSize
        if nxt <= addr:
            break
        addr = nxt
    return regs


def _xor_repeat(data: bytes, mask: bytes) -> bytes:
    mlen = len(mask)
    return bytes(b ^ mask[i % mlen] for i, b in enumerate(data))


def _u64(data: bytes, off: int) -> int:
    if off < 0 or off + 8 > len(data):
        return 0
    return struct.unpack_from("<Q", data, off)[0]


def _probable_key(data: bytes) -> bool:
    return len(data) == KEY_SZ and len(set(data)) >= 15 and data not in {b"\x00" * KEY_SZ, b"\xff" * KEY_SZ}


def collect_db_files(db_dir: str) -> tuple[list[tuple[str, str, int, str, bytes]], dict[str, list[str]]]:
    """Walk WeChat 4.x db_storage and collect all SQLCipher `.db` files with page 1 and salt."""
    db_files: list[tuple[str, str, int, str, bytes]] = []
    salt_to_dbs: dict[str, list[str]] = {}
    for root, _, files in os.walk(db_dir):
        for name in files:
            if not name.endswith(".db") or name.endswith("-wal") or name.endswith("-shm"):
                continue
            fp = os.path.join(root, name)
            try:
                sz = os.path.getsize(fp)
            except OSError:
                continue
            if sz < PAGE_SZ:
                continue
            try:
                with open(fp, "rb") as f:
                    page1 = f.read(PAGE_SZ)
            except OSError:
                continue
            if len(page1) < PAGE_SZ:
                continue
            rel = os.path.relpath(fp, db_dir).replace("\\", "/")
            salt_hex = page1[:SALT_SZ].hex()
            db_files.append((rel, fp, sz, salt_hex, page1))
            salt_to_dbs.setdefault(salt_hex, []).append(rel)
    return db_files, salt_to_dbs


def derive_keys_from_passphrase(
    passphrase_hex: str,
    db_files: list[tuple[str, str, int, str, bytes]],
    salt_to_dbs: dict[str, list[str]],
) -> dict[str, str]:
    """Derive per-salt SQLCipher 4 keys (PBKDF2-HMAC-SHA512, 256000 iters) and HMAC-verify page 1."""
    clean = (passphrase_hex or "").strip().lower()
    if not re.fullmatch(r"[0-9a-f]{64}", clean):
        raise ValueError("Passphrase must be a 64-character hex string (32 bytes)")
    passphrase_bytes = bytes.fromhex(clean)
    key_map: dict[str, str] = {}
    for salt_hex in salt_to_dbs:
        salt = bytes.fromhex(salt_hex)
        enc_key = hashlib.pbkdf2_hmac("sha512", passphrase_bytes, salt, 256000, dklen=KEY_SZ)
        for _rel, _fp, _sz, s, page1 in db_files:
            if s == salt_hex and verify_enc_key(enc_key, page1):
                key_map[salt_hex] = enc_key.hex()
                break
    return key_map


def _write_keys_file(
    db_files: list[tuple[str, str, int, str, bytes]],
    key_map: dict[str, str],
    output_path: Path,
) -> dict[str, Any]:
    result: dict[str, Any] = {}
    for rel, _fp, sz, salt_hex, _p1 in db_files:
        if salt_hex in key_map:
            result[rel] = {
                "enc_key": key_map[salt_hex],
                "salt": salt_hex,
                "size_mb": round(sz / 1024 / 1024, 1),
            }
    if not result:
        raise RuntimeError("No database keys could be verified against WeChat 4.x databases")
    output_path.parent.mkdir(parents=True, exist_ok=True)
    _fix_posix_ownership_and_mode(output_path.parent, 0o700)
    tmp = Path(str(output_path) + f".tmp.{os.getpid()}")
    tmp.write_text(json.dumps(result, indent=2, ensure_ascii=False), encoding="utf-8")
    _fix_posix_ownership_and_mode(tmp, 0o600)
    os.replace(tmp, output_path)
    _fix_posix_ownership_and_mode(output_path, 0o600)
    return result


# ============================================================
# macOS Read-Only DB Key Pipeline (4.0.x Mach VM + 4.1.10+ LLDB/PBKDF2)
# ============================================================

MACOS_RAW_KEY_RE = re.compile(rb"[xX]'([0-9a-fA-F]{96})'")
MACOS_DEFAULT_APP_PATH = "/Applications/WeChat.app"


def default_macos_passphrase_paths(state_dir: Path | None = None) -> list[Path]:
    home = _effective_user_home()
    paths: list[Path] = []
    if state_dir is not None:
        paths.append(state_dir / "macos_passphrase.json")
    default_dir = home / ".wechat-readonly-mcp"
    p_def = default_dir / "macos_passphrase.json"
    if p_def not in paths:
        paths.append(p_def)
    # Also interoperate seamlessly with wcdb-key-tool's saved passphrase if present
    paths.append(home / ".wcdb-key-tool" / "wechat-passphrase.json")
    return paths


def load_macos_passphrase(state_dir: Path | None = None) -> str | None:
    for p in default_macos_passphrase_paths(state_dir):
        if not p.is_file():
            continue
        try:
            data = json.loads(p.read_text(encoding="utf-8"))
            ph = str(data.get("passphrase") or "").strip().lower()
            if re.fullmatch(r"[0-9a-f]{64}", ph):
                return ph
        except Exception:
            continue
    return None


def save_macos_passphrase(passphrase_hex: str, state_dir: Path | None = None) -> Path:
    clean = (passphrase_hex or "").strip().lower()
    if not re.fullmatch(r"[0-9a-f]{64}", clean):
        raise ValueError("Invalid passphrase format; expected 64 hex chars (32 bytes)")
    target_dir = state_dir or (_effective_user_home() / ".wechat-readonly-mcp")
    target_dir.mkdir(parents=True, exist_ok=True)
    _fix_posix_ownership_and_mode(target_dir, 0o700)
    path = target_dir / "macos_passphrase.json"
    tmp = Path(str(path) + f".tmp.{os.getpid()}")
    tmp.write_text(json.dumps({"passphrase": clean}, indent=2), encoding="utf-8")
    _fix_posix_ownership_and_mode(tmp, 0o600)
    os.replace(tmp, path)
    _fix_posix_ownership_and_mode(path, 0o600)
    return path


def parse_lldb_passphrase(lldb_output: str) -> str | None:
    """Parse 32-byte hex passphrase from `lldb` `memory read --size 1 --count 32 --format x` output."""
    hex_bytes: list[str] = []
    for line in (lldb_output or "").splitlines():
        m = re.match(r"\s*0x[0-9a-fA-F]+:\s+((?:0x[0-9a-fA-F]{2}\s*)+)$", line)
        if m:
            hex_bytes.extend(re.findall(r"0x([0-9a-fA-F]{2})", m.group(1)))
    if len(hex_bytes) >= KEY_SZ:
        return "".join(hex_bytes[:KEY_SZ]).lower()
    return None


def check_macos_environment(app_path: str = MACOS_DEFAULT_APP_PATH, state_dir: Path | None = None) -> dict[str, Any]:
    """Inspect macOS prerequisites without modifying files or printing secrets."""
    acct = discover_wechat_account_dir(os.environ.get("WECHAT_ACCOUNT_DIR", ""))
    app_exists = Path(app_path).exists()
    lldb_path = shutil.which("lldb") or ""
    hardened_runtime = None
    codesign_note = ""
    if sys.platform == "darwin" and app_exists and shutil.which("codesign"):
        try:
            proc = subprocess.run(
                ["codesign", "-dv", "--verbose=2", app_path],
                capture_output=True,
                text=True,
                timeout=10,
            )
            combined = (proc.stderr or "") + "\n" + (proc.stdout or "")
            hardened_runtime = "flags=" in combined and "(runtime)" in combined
            codesign_note = "Hardened Runtime active (run --resign once before LLDB capture)" if hardened_runtime else "Ad-hoc / debuggable signature ready"
        except Exception as exc:
            codesign_note = f"codesign check failed: {exc}"

    pids: list[int] = []
    if sys.platform == "darwin" and shutil.which("pgrep"):
        try:
            r = subprocess.run(["pgrep", "-x", "WeChat"], capture_output=True, text=True, timeout=5)
            pids = [int(x) for x in r.stdout.split() if x.strip().isdigit()]
        except Exception:
            pass

    return {
        "platform": sys.platform,
        "arch": platform.machine(),
        "wechat_app_exists": app_exists,
        "wechat_running": bool(pids),
        "wechat_pids": pids,
        "account_dir": str(acct) if acct else "",
        "lldb_available": bool(lldb_path),
        "lldb_path": lldb_path,
        "hardened_runtime": hardened_runtime,
        "codesign_note": codesign_note,
        "passphrase_cached": load_macos_passphrase(state_dir) is not None,
    }


def _macos_find_wechat_pids() -> list[int]:
    try:
        r = subprocess.run(["pgrep", "-x", "WeChat"], capture_output=True, text=True, timeout=5)
        return [int(p) for p in r.stdout.split() if p.strip().isdigit()]
    except Exception:
        return []


def scan_macos_memory_raw_keys(
    db_files: list[tuple[str, str, int, str, bytes]],
    salt_to_dbs: dict[str, list[str]],
) -> dict[str, str]:
    """Read-only Mach VM memory scan for WeChat 4.0.x on macOS (requires root & ad-hoc signed WeChat)."""
    if sys.platform != "darwin":
        raise RuntimeError("macOS Mach VM scanner requires macOS")

    lib_path = ctypes.util.find_library("System")
    if not lib_path:
        raise RuntimeError("Could not locate macOS libSystem")
    lib = ctypes.CDLL(lib_path)

    class _VMRegionBasicInfo64(ctypes.Structure):
        _fields_ = [
            ("protection", ctypes.c_int32),
            ("max_protection", ctypes.c_int32),
            ("inheritance", ctypes.c_uint32),
            ("shared", ctypes.c_uint32),
            ("reserved", ctypes.c_uint32),
            ("offset", ctypes.c_uint64),
            ("behavior", ctypes.c_int32),
            ("user_wired_count", ctypes.c_uint16),
        ]

    pids = _macos_find_wechat_pids()
    if not pids:
        raise RuntimeError("WeChat is not running on macOS; open WeChat first.")

    key_map: dict[str, str] = {}
    remaining = set(salt_to_dbs.keys())
    attached_any = False

    for pid in pids:
        if not remaining:
            break
        task = ctypes.c_uint32(0)
        kr = lib.task_for_pid(lib.mach_task_self(), ctypes.c_int(pid), ctypes.byref(task))
        if kr != 0:
            continue
        attached_any = True

        address = ctypes.c_uint64(0)
        size = ctypes.c_uint64(0)
        info = _VMRegionBasicInfo64()
        info_count = ctypes.c_uint32(9)
        obj_name = ctypes.c_uint32(0)

        while remaining:
            kr = lib.mach_vm_region(
                ctypes.c_uint32(task.value),
                ctypes.byref(address),
                ctypes.byref(size),
                ctypes.c_int(9),
                ctypes.byref(info),
                ctypes.byref(info_count),
                ctypes.byref(obj_name),
            )
            if kr != 0:
                break
            reg_size = size.value
            if (info.protection & 0x01) and 0 < reg_size < 500 * 1024 * 1024:
                data_ptr = ctypes.c_uint64(0)
                data_size = ctypes.c_uint64(0)
                rk = lib.mach_vm_read(
                    ctypes.c_uint32(task.value),
                    ctypes.c_uint64(address.value),
                    ctypes.c_uint64(reg_size),
                    ctypes.byref(data_ptr),
                    ctypes.byref(data_size),
                )
                if rk == 0:
                    try:
                        chunk = ctypes.string_at(data_ptr.value, data_size.value)
                    finally:
                        lib.mach_vm_deallocate(lib.mach_task_self(), data_ptr, data_size)
                    for m in MACOS_RAW_KEY_RE.finditer(chunk):
                        run = m.group(1).decode("ascii").lower()
                        khex, shex = run[:64], run[64:96]
                        if shex not in remaining:
                            continue
                        kbytes = bytes.fromhex(khex)
                        if not _probable_key(kbytes):
                            continue
                        for _rel, _fp, _sz, s, p1 in db_files:
                            if s == shex and verify_enc_key(kbytes, p1):
                                key_map[shex] = khex
                                remaining.discard(shex)
                                break
            nxt = address.value + reg_size
            if nxt <= address.value:
                break
            address.value = nxt

    if not attached_any:
        raise PermissionError(
            "task_for_pid denied on macOS. Re-sign WeChat (`sudo codesign --force --deep --sign - /Applications/WeChat.app`), "
            "restart WeChat, and run `sudo python3 scripts/macos_setup_keys.py`."
        )
    return key_map


def capture_macos_passphrase_lldb(timeout: int = 180) -> str:
    """Attach LLDB to macOS WeChat on CCKeyDerivationPBKDF to capture 32-byte SQLCipher 4 passphrase (4.1.10+)."""
    if sys.platform != "darwin":
        raise RuntimeError("LLDB passphrase capture requires macOS")
    if not shutil.which("lldb"):
        raise RuntimeError("lldb not found. Install Xcode Command Line Tools via `xcode-select --install`.")
    pids = _macos_find_wechat_pids()
    if not pids:
        raise RuntimeError("WeChat is not running. Launch WeChat before starting LLDB capture.")

    pid = pids[0]
    is_arm = platform.machine().lower() in ("arm64", "aarch64")
    pw_reg, len_reg = ("x1", "x2") if is_arm else ("rsi", "rdx")

    script = (
        "settings set target.preload-symbols false\n"
        f"process attach -p {pid}\n"
        f"breakpoint set -n CCKeyDerivationPBKDF -c '${len_reg} == 32'\n"
        "breakpoint command add 1\n"
        f"memory read --size 1 --count 32 --format x ${pw_reg}\n"
        "detach\n"
        "quit\n"
        "DONE\n"
        "process continue\n"
    )
    fd, sp = tempfile.mkstemp(suffix=".lldb", prefix="wxro_cap_")
    with os.fdopen(fd, "w", encoding="utf-8") as f:
        f.write(script)

    proc = subprocess.Popen(
        ["bash", "-c", f"( cat '{sp}'; sleep {int(timeout)} ) | TERM=dumb lldb"],
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
    )
    buf = ""
    deadline = time.time() + max(10, int(timeout))
    try:
        while time.time() < deadline:
            if proc.stdout is None:
                break
            r, _, _ = select.select([proc.stdout], [], [], 2.0)
            if r:
                line = proc.stdout.readline()
                if not line:
                    if proc.poll() is not None:
                        break
                    continue
                buf += line
                if parse_lldb_passphrase(buf):
                    break
    finally:
        try:
            proc.terminate()
            proc.wait(timeout=3)
        except Exception:
            try:
                proc.kill()
            except Exception:
                pass
        try:
            os.unlink(sp)
        except OSError:
            pass

    ph = parse_lldb_passphrase(buf)
    if ph:
        return ph
    raise RuntimeError(
        "Timed out waiting for CCKeyDerivationPBKDF breakpoint. "
        "Confirm WeChat was ad-hoc re-signed, restarted, and that you signed out & signed back in during capture."
    )


def extract_macos_db_keys(
    db_dir: str,
    output_path: Path,
    *,
    allow_interactive_lldb: bool = False,
    timeout: int = 180,
    passphrase_hex: str = "",
) -> dict[str, Any]:
    """4-tier macOS WeChat 4.x read-only key derivation & extraction pipeline."""
    t0 = time.time()
    db_files, salt_to_dbs = collect_db_files(db_dir)
    if not db_files:
        raise RuntimeError(f"No WeChat SQLCipher .db files found under: {db_dir}")

    state_dir = output_path.parent

    # Tier 1: Verify existing cached all_keys.json (no root or LLDB required!)
    if output_path.is_file() and not passphrase_hex:
        try:
            existing = strip_key_metadata(json.loads(output_path.read_text(encoding="utf-8")))
            if existing and all(
                (info := normalize_key_lookup(existing, rel)) is not None
                and verify_enc_key(bytes.fromhex(info["enc_key"]), page1)
                for rel, _fp, _sz, _salt, page1 in db_files
            ):
                return {
                    "matched": len(db_files),
                    "total": len(db_files),
                    "elapsed_sec": round(time.time() - t0, 2),
                    "source": "cached_keys",
                    "keys": existing,
                }
        except Exception:
            pass

    # Tier 2: Offline PBKDF2 derivation from provided or saved passphrase (works non-root forever after initial capture!)
    ph = (passphrase_hex or "").strip().lower() or (load_macos_passphrase(state_dir) or "")
    if ph:
        key_map = derive_keys_from_passphrase(ph, db_files, salt_to_dbs)
        if key_map:
            if passphrase_hex:
                save_macos_passphrase(ph, state_dir)
            result = _write_keys_file(db_files, key_map, output_path)
            return {
                "matched": len(result),
                "total": len(db_files),
                "elapsed_sec": round(time.time() - t0, 2),
                "source": "pbkdf2_passphrase",
                "keys": result,
            }

    # Tier 3: Read-only Mach VM scan for WeChat 4.0.x (only when running as root on macOS)
    is_root = hasattr(os, "geteuid") and os.geteuid() == 0
    if sys.platform == "darwin" and is_root:
        try:
            key_map = scan_macos_memory_raw_keys(db_files, salt_to_dbs)
            if key_map:
                result = _write_keys_file(db_files, key_map, output_path)
                return {
                    "matched": len(result),
                    "total": len(db_files),
                    "elapsed_sec": round(time.time() - t0, 2),
                    "source": "macos_memory_scan",
                    "keys": result,
                }
        except PermissionError:
            if not allow_interactive_lldb:
                raise
        except Exception:
            pass

    # Tier 4: Interactive LLDB CCKeyDerivationPBKDF capture (WeChat 4.1.10+; CLI helper only)
    if sys.platform == "darwin" and allow_interactive_lldb:
        if not is_root:
            raise PermissionError("LLDB capture on macOS requires sudo. Run: sudo python3 scripts/macos_setup_keys.py")
        captured = capture_macos_passphrase_lldb(timeout=timeout)
        save_macos_passphrase(captured, state_dir)
        key_map = derive_keys_from_passphrase(captured, db_files, salt_to_dbs)
        if not key_map:
            raise RuntimeError("Captured passphrase did not verify against any local WeChat 4.x database.")
        result = _write_keys_file(db_files, key_map, output_path)
        return {
            "matched": len(result),
            "total": len(db_files),
            "elapsed_sec": round(time.time() - t0, 2),
            "source": "macos_lldb_pbkdf2",
            "keys": result,
        }

    raise RuntimeError(
        "macOS WeChat 4.x database keys are not initialized yet (or passphrase expired). "
        "Run once in Terminal: `sudo python3 scripts/macos_setup_keys.py` "
        "(after that, all future reads & new message shards unlock automatically without sudo)."
    )


# ============================================================
# Linux Read-Only DB Key Pipeline (/proc + process_vm_readv + PBKDF2/GDB)
# ============================================================

LINUX_RAW_KEY_RE = re.compile(rb"[xX]'([0-9a-fA-F]{64,192})'")
_LINUX_SKIP_CMDLINE_TOKENS = (
    "--type=",
    "wechatappex",
    "crashpad",
    "zygote",
    "gpu-process",
    "renderer",
    "utility",
    "wechat-readonly",
    "mcp_server",
    "linux_setup_keys",
)
_LINUX_WECHAT_COMM_NAMES = {"wechat", "weixin", "wechat-universa"}
_LINUX_WECHAT_BIN_SUFFIXES = ("/wechat", "/weixin", "/opt/wechat/wechat", "/app/bin/wechat", "/usr/bin/wechat")


class _LinuxIOVec(ctypes.Structure):
    _fields_ = [
        ("iov_base", ctypes.c_void_p),
        ("iov_len", ctypes.c_size_t),
    ]


def _linux_read_ptrace_scope() -> int | None:
    p = Path("/proc/sys/kernel/yama/ptrace_scope")
    if not p.is_file():
        return None
    try:
        return int(p.read_text(encoding="ascii").strip())
    except Exception:
        return None


def _linux_read_vm_rss_kb(pid: int) -> int:
    try:
        for line in Path(f"/proc/{pid}/status").read_text(encoding="utf-8", errors="ignore").splitlines():
            if line.startswith("VmRSS:"):
                parts = line.split()
                if len(parts) >= 2 and parts[1].isdigit():
                    return int(parts[1])
    except OSError:
        pass
    return 0


def _linux_find_wechat_pids(target_pid: int | None = None) -> list[tuple[int, int]]:
    """Find running native Linux WeChat 4.x main processes sorted by VmRSS descending."""
    if target_pid is not None and target_pid > 0:
        if Path(f"/proc/{target_pid}").is_dir():
            return [(target_pid, _linux_read_vm_rss_kb(target_pid))]
        return []

    proc_root = Path("/proc")
    if not proc_root.is_dir():
        return []

    my_pid = os.getpid()
    found: list[tuple[int, int]] = []
    for entry in proc_root.iterdir():
        if not entry.name.isdigit():
            continue
        pid = int(entry.name)
        if pid == my_pid:
            continue
        try:
            comm = (entry / "comm").read_text(encoding="utf-8", errors="ignore").strip().lower()
            raw_cmd = (entry / "cmdline").read_bytes()
        except OSError:
            continue
        if not raw_cmd:
            continue
        argv = [part.decode("utf-8", errors="ignore") for part in raw_cmd.split(b"\x00") if part]
        if not argv:
            continue
        exe0 = argv[0].strip().lower()
        joined = " ".join(argv).lower()
        if any(tok in joined for tok in _LINUX_SKIP_CMDLINE_TOKENS):
            continue
        is_match = comm in _LINUX_WECHAT_COMM_NAMES or exe0.endswith(_LINUX_WECHAT_BIN_SUFFIXES)
        if not is_match:
            continue
        found.append((pid, _linux_read_vm_rss_kb(pid)))

    found.sort(key=lambda item: item[1], reverse=True)
    return found


def list_running_wechat_pids() -> list[int]:
    """Return running WeChat 4.x main process PIDs on the current OS."""
    if os.name == "nt":
        return [pid for pid, _ in _get_weixin_pids()]
    if sys.platform == "darwin":
        return _macos_find_wechat_pids()
    if sys.platform.startswith("linux"):
        return [pid for pid, _ in _linux_find_wechat_pids()]
    return []


def _parse_proc_maps(
    maps_text: str,
    *,
    max_region_size: int = 500 * 1024 * 1024,
) -> list[tuple[int, int, str, str]]:
    """Parse `/proc/<pid>/maps` into readable private candidate memory regions `(start, end, perms, path)`."""
    regions: list[tuple[int, int, str, str]] = []
    for line in (maps_text or "").splitlines():
        parts = line.split(None, 5)
        if len(parts) < 5:
            continue
        addr_range, perms = parts[0], parts[1]
        pathname = parts[5].strip() if len(parts) >= 6 else ""
        if "-" not in addr_range or len(perms) < 4:
            continue
        if perms[0] != "r" or perms[3] != "p":
            continue
        if pathname in {"[vvar]", "[vdso]", "[vsyscall]"} or pathname.startswith("/dev/"):
            continue
        try:
            s_hex, e_hex = addr_range.split("-", 1)
            start, end = int(s_hex, 16), int(e_hex, 16)
        except ValueError:
            continue
        size = end - start
        if size <= 0 or size > max_region_size:
            continue
        # Scan all private writable regions plus anonymous / heap / wechat read-only data pages
        is_writable = perms[1] == "w"
        is_interesting_ro = (not pathname) or pathname in {"[heap]", "[stack]"} or "wechat" in pathname.lower()
        if not (is_writable or is_interesting_ro):
            continue
        regions.append((start, end, perms, pathname))
    return regions


def _linux_iter_mem_chunks(
    pid: int,
    regions: list[tuple[int, int, str, str]],
    *,
    chunk_size: int = 8 * 1024 * 1024,
    overlap: int = 256,
) -> Iterator[tuple[int, bytes]]:
    """Read-only memory iterator using `process_vm_readv` with `/proc/<pid>/mem` fallback."""
    libc = ctypes.CDLL(None, use_errno=True)
    vm_readv = getattr(libc, "process_vm_readv", None)
    use_vm_readv = vm_readv is not None
    if use_vm_readv:
        vm_readv.argtypes = [
            ctypes.c_int,
            ctypes.POINTER(_LinuxIOVec),
            ctypes.c_ulong,
            ctypes.POINTER(_LinuxIOVec),
            ctypes.c_ulong,
            ctypes.c_ulong,
        ]
        vm_readv.restype = ctypes.c_ssize_t

    read_any = False
    perm_denied = False
    mem_fd: int | None = None

    def _open_mem_fallback() -> int | None:
        nonlocal mem_fd, perm_denied
        if mem_fd is not None:
            return mem_fd
        try:
            mem_fd = os.open(f"/proc/{pid}/mem", os.O_RDONLY)
            return mem_fd
        except PermissionError:
            perm_denied = True
            return None
        except OSError as exc:
            if exc.errno in (errno.EPERM, errno.EACCES):
                perm_denied = True
            return None

    try:
        for start, end, _perms, _path in regions:
            addr = start
            tail = b""
            while addr < end:
                to_read = min(chunk_size, end - addr)
                data: bytes | None = None
                if use_vm_readv:
                    buf = ctypes.create_string_buffer(to_read)
                    local_iov = _LinuxIOVec(ctypes.cast(buf, ctypes.c_void_p), to_read)
                    remote_iov = _LinuxIOVec(ctypes.c_void_p(addr), to_read)
                    ctypes.set_errno(0)
                    nread = vm_readv(
                        int(pid),
                        ctypes.byref(local_iov),
                        1,
                        ctypes.byref(remote_iov),
                        1,
                        0,
                    )
                    if nread > 0:
                        data = buf.raw[: int(nread)]
                        read_any = True
                    else:
                        err = ctypes.get_errno()
                        if err == errno.ENOSYS:
                            use_vm_readv = False
                        elif err in (errno.EPERM, errno.EACCES):
                            perm_denied = True
                            break
                        else:
                            addr += to_read
                            tail = b""
                            continue

                if not use_vm_readv:
                    fd = _open_mem_fallback()
                    if fd is None:
                        break
                    try:
                        chunk = os.pread(fd, to_read, addr)
                        if chunk:
                            data = chunk
                            read_any = True
                    except PermissionError:
                        perm_denied = True
                        break
                    except OSError:
                        addr += to_read
                        tail = b""
                        continue

                if not data:
                    addr += to_read
                    tail = b""
                    continue

                window = tail + data
                base_addr = addr - len(tail)
                yield base_addr, window
                tail = data[-overlap:] if overlap > 0 and len(data) >= overlap else data
                addr += len(data)
            if perm_denied and not read_any:
                break
    finally:
        if mem_fd is not None:
            try:
                os.close(mem_fd)
            except OSError:
                pass

    if perm_denied and not read_any:
        scope = _linux_read_ptrace_scope()
        raise PermissionError(
            f"Permission denied reading memory of Linux PID {pid} (ptrace_scope={scope}). "
            "Run one-time setup with `sudo python3 scripts/linux_setup_keys.py` "
            "(or set kernel.yama.ptrace_scope=0 / grant CAP_SYS_PTRACE)."
        )


def scan_linux_memory_keys(
    db_files: list[tuple[str, str, int, str, bytes]],
    salt_to_dbs: dict[str, list[str]],
    *,
    target_pid: int | None = None,
    pids_override: list[int] | None = None,
) -> dict[str, str]:
    """Read-only Linux `/proc/<pid>/maps` + `process_vm_readv` scanner for WeChat 4.x SQLCipher 4 keys."""
    if not sys.platform.startswith("linux"):
        raise RuntimeError("Linux memory scanner requires Linux")

    if pids_override is not None:
        pids = [int(p) for p in pids_override]
    else:
        pids = [pid for pid, _ in _linux_find_wechat_pids(target_pid=target_pid)]
    if not pids:
        raise RuntimeError("Linux WeChat 4.x process is not running; open WeChat first.")

    key_map: dict[str, str] = {}
    remaining = set(salt_to_dbs.keys())
    salt_bytes_map = {sh: bytes.fromhex(sh) for sh in remaining}
    seen_cands: set[tuple[str, str | None]] = set()
    last_perm_err: PermissionError | None = None

    for pid in pids:
        if not remaining:
            break
        maps_path = Path(f"/proc/{pid}/maps")
        try:
            maps_text = maps_path.read_text(encoding="utf-8", errors="ignore")
        except PermissionError as exc:
            last_perm_err = PermissionError(
                f"Permission denied reading /proc/{pid}/maps. Run `sudo python3 scripts/linux_setup_keys.py` once."
            )
            continue
        except OSError:
            continue

        regions = _parse_proc_maps(maps_text)
        if not regions:
            continue

        try:
            for _addr, chunk in _linux_iter_mem_chunks(pid, regions):
                if not remaining:
                    break

                # Strategy 1: SQLCipher raw hex literals x'<64hex>[<32hex_salt>]'
                for m in LINUX_RAW_KEY_RE.finditer(chunk):
                    run = m.group(1).decode("ascii").lower()
                    if len(run) < 64:
                        continue
                    khex = run[:64]
                    esalt = run[64:96] if len(run) >= 96 else None
                    cand = (khex, esalt)
                    if cand in seen_cands:
                        continue
                    seen_cands.add(cand)
                    kbytes = bytes.fromhex(khex)
                    if not _probable_key(kbytes):
                        continue
                    targets = [esalt] if esalt in remaining else list(remaining)
                    for sh in targets:
                        for _rel, _fp, _sz, s, p1 in db_files:
                            if s == sh and verify_enc_key(kbytes, p1):
                                key_map[sh] = khex
                                remaining.discard(sh)
                                break

                # Strategy 2: Salt-anchored raw 32-byte key structs in WCDB/SQLCipher heap contexts
                if remaining:
                    for sh in list(remaining):
                        sb = salt_bytes_map[sh]
                        pos = chunk.find(sb)
                        while pos >= 0 and sh in remaining:
                            w_start = max(0, (pos - 128) & ~7)
                            w_end = min(len(chunk) - KEY_SZ, pos + 128)
                            cand_offsets = list(range(w_start, w_end + 1, 8))
                            for rel_off in (-32, -48, -64, 16, 24, 32):
                                off = pos + rel_off
                                if 0 <= off <= len(chunk) - KEY_SZ and off not in cand_offsets:
                                    cand_offsets.append(off)
                            for off in cand_offsets:
                                kbytes = chunk[off : off + KEY_SZ]
                                if not _probable_key(kbytes):
                                    continue
                                khex = kbytes.hex()
                                cand = (khex, sh)
                                if cand in seen_cands:
                                    continue
                                seen_cands.add(cand)
                                for _rel, _fp, _sz, s, p1 in db_files:
                                    if s == sh and verify_enc_key(kbytes, p1):
                                        key_map[sh] = khex
                                        remaining.discard(sh)
                                        break
                                if sh not in remaining:
                                    break
                            pos = chunk.find(sb, pos + 16)
        except PermissionError as exc:
            last_perm_err = exc
            continue

    if not key_map and last_perm_err is not None:
        raise last_perm_err
    return key_map


def default_linux_passphrase_paths(state_dir: Path | None = None) -> list[Path]:
    home = _effective_user_home()
    paths: list[Path] = []
    if state_dir is not None:
        paths.append(state_dir / "linux_passphrase.json")
    default_dir = home / ".wechat-readonly-mcp"
    p_def = default_dir / "linux_passphrase.json"
    if p_def not in paths:
        paths.append(p_def)
    paths.append(home / ".wcdb-key-tool" / "wechat-passphrase.json")
    return paths


def load_linux_passphrase(state_dir: Path | None = None) -> str | None:
    for p in default_linux_passphrase_paths(state_dir):
        if not p.is_file():
            continue
        try:
            data = json.loads(p.read_text(encoding="utf-8"))
            ph = str(data.get("passphrase") or "").strip().lower()
            if re.fullmatch(r"[0-9a-f]{64}", ph):
                return ph
        except Exception:
            continue
    return None


def save_linux_passphrase(passphrase_hex: str, state_dir: Path | None = None) -> Path:
    clean = (passphrase_hex or "").strip().lower()
    if not re.fullmatch(r"[0-9a-f]{64}", clean):
        raise ValueError("Invalid passphrase format; expected 64 hex chars (32 bytes)")
    target_dir = state_dir or (_effective_user_home() / ".wechat-readonly-mcp")
    target_dir.mkdir(parents=True, exist_ok=True)
    _fix_posix_ownership_and_mode(target_dir, 0o700)
    path = target_dir / "linux_passphrase.json"
    tmp = Path(str(path) + f".tmp.{os.getpid()}")
    tmp.write_text(json.dumps({"passphrase": clean}, indent=2), encoding="utf-8")
    _fix_posix_ownership_and_mode(tmp, 0o600)
    os.replace(tmp, path)
    _fix_posix_ownership_and_mode(path, 0o600)
    return path


def parse_gdb_passphrase(output: str) -> str | None:
    """Parse 32-byte hex passphrase from GDB (`x/32bx`) or LLDB (`memory read`) output."""
    parsed = parse_lldb_passphrase(output)
    if parsed:
        return parsed
    hex_bytes: list[str] = []
    for line in (output or "").splitlines():
        m = re.match(r"\s*0x[0-9a-fA-F]+[^:]*:\s+((?:0x[0-9a-fA-F]{2}\s*)+)$", line)
        if m:
            hex_bytes.extend(re.findall(r"0x([0-9a-fA-F]{2})", m.group(1)))
    if len(hex_bytes) >= KEY_SZ:
        return "".join(hex_bytes[:KEY_SZ]).lower()
    return None


def check_linux_environment(
    state_dir: Path | None = None,
    account: str = "",
    account_dir: str = "",
) -> dict[str, Any]:
    """Inspect Linux prerequisites without modifying files or printing secrets."""
    accounts = discover_all_wechat_account_dirs()
    acct = discover_wechat_account_dir(
        account_dir or os.environ.get("WECHAT_ACCOUNT_DIR", ""),
        account=account or os.environ.get("WECHAT_ACCOUNT", ""),
    )
    pids = [pid for pid, _ in _linux_find_wechat_pids()]
    ptrace_scope = _linux_read_ptrace_scope()
    gdb_path = shutil.which("gdb") or ""
    lldb_path = shutil.which("lldb") or ""
    effective_state = state_dir or (_effective_user_home() / ".wechat-readonly-mcp")
    notes: list[str] = []
    if ptrace_scope is not None and ptrace_scope != 0:
        notes.append(
            f"kernel.yama.ptrace_scope={ptrace_scope}: run `sudo python3 scripts/linux_setup_keys.py` once "
            "(future MCP reads run non-root)."
        )
    elif ptrace_scope == 0:
        notes.append("ptrace_scope=0: non-root read-only /proc memory scan is permitted.")
    if not gdb_path and not lldb_path:
        notes.append("Neither gdb nor lldb found (optional: only needed if WeChat 4.1+ requires PBKDF2 passphrase capture).")

    return {
        "platform": sys.platform,
        "arch": platform.machine(),
        "wechat_running": bool(pids),
        "wechat_pids": pids,
        "account_dir": str(acct) if acct else "",
        "available_accounts": accounts,
        "ptrace_scope": ptrace_scope,
        "gdb_available": bool(gdb_path),
        "gdb_path": gdb_path,
        "lldb_available": bool(lldb_path),
        "lldb_path": lldb_path,
        "passphrase_cached": load_linux_passphrase(effective_state) is not None,
        "all_keys_cached": (effective_state / "all_keys.json").is_file(),
        "notes": notes,
    }


def capture_linux_passphrase_debugger(
    timeout: int = 180,
    *,
    target_pid: int | None = None,
) -> str:
    """Attach GDB (or LLDB fallback) read-only to PKCS5_PBKDF2_HMAC on Linux to capture 32-byte SQLCipher passphrase."""
    if not sys.platform.startswith("linux"):
        raise RuntimeError("Linux debugger passphrase capture requires Linux")
    gdb_bin = shutil.which("gdb")
    lldb_bin = shutil.which("lldb")
    if not gdb_bin and not lldb_bin:
        raise RuntimeError("Neither `gdb` nor `lldb` found. Install gdb (`sudo apt install gdb`) and retry.")

    pids = [pid for pid, _ in _linux_find_wechat_pids(target_pid=target_pid)]
    if not pids:
        raise RuntimeError("Linux WeChat 4.x is not running. Launch WeChat before starting capture.")
    pid = pids[0]
    is_arm = platform.machine().lower() in ("arm64", "aarch64")

    if gdb_bin:
        # OpenSSL PKCS5_PBKDF2_HMAC(const char *pass, int passlen, ...)
        # System V AMD64 ABI: rdi=pass, esi=passlen | AArch64 ABI: x0=pass, w1=passlen
        pw_reg, len_reg = ("$x0", "$w1") if is_arm else ("$rdi", "$esi")
        script = (
            "set pagination off\n"
            "set confirm off\n"
            "set breakpoint pending on\n"
            f"attach {pid}\n"
            f"break PKCS5_PBKDF2_HMAC if {len_reg} == 32\n"
            "commands 1\n"
            "silent\n"
            f"x/32bx {pw_reg}\n"
            "detach\n"
            "quit\n"
            "end\n"
            "continue\n"
        )
        fd, sp = tempfile.mkstemp(suffix=".gdb", prefix="wxro_cap_")
        with os.fdopen(fd, "w", encoding="utf-8") as f:
            f.write(script)
        cmd = [gdb_bin, "-q", "-batch", "-x", sp]
    else:
        pw_reg, len_reg = ("x0", "x1") if is_arm else ("rdi", "rsi")
        script = (
            "settings set target.preload-symbols false\n"
            f"process attach -p {pid}\n"
            f"breakpoint set -n PKCS5_PBKDF2_HMAC -c '${len_reg} == 32'\n"
            "breakpoint command add 1\n"
            f"memory read --size 1 --count 32 --format x ${pw_reg}\n"
            "detach\n"
            "quit\n"
            "DONE\n"
            "process continue\n"
        )
        fd, sp = tempfile.mkstemp(suffix=".lldb", prefix="wxro_cap_")
        with os.fdopen(fd, "w", encoding="utf-8") as f:
            f.write(script)
        cmd = ["bash", "-c", f"( cat '{sp}'; sleep {int(timeout)} ) | TERM=dumb {lldb_bin}"]

    proc = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    buf = ""
    deadline = time.time() + max(10, int(timeout))
    try:
        while time.time() < deadline:
            if proc.stdout is None:
                break
            r, _, _ = select.select([proc.stdout], [], [], 2.0)
            if r:
                line = proc.stdout.readline()
                if not line:
                    if proc.poll() is not None:
                        break
                    continue
                buf += line
                if parse_gdb_passphrase(buf):
                    break
    finally:
        try:
            proc.terminate()
            proc.wait(timeout=3)
        except Exception:
            try:
                proc.kill()
            except Exception:
                pass
        try:
            os.unlink(sp)
        except OSError:
            pass

    ph = parse_gdb_passphrase(buf)
    if ph:
        return ph
    raise RuntimeError(
        "Timed out waiting for PKCS5_PBKDF2_HMAC breakpoint on Linux. "
        "Sign out and log back in to WeChat while capture is running, or import keys via `--import-keys`."
    )


def extract_linux_db_keys(
    db_dir: str,
    output_path: Path,
    *,
    allow_interactive_debugger: bool = False,
    timeout: int = 180,
    passphrase_hex: str = "",
    target_pid: int | None = None,
) -> dict[str, Any]:
    """4-tier Linux WeChat 4.x read-only key derivation & extraction pipeline."""
    t0 = time.time()
    db_files, salt_to_dbs = collect_db_files(db_dir)
    if not db_files:
        raise RuntimeError(f"No WeChat SQLCipher .db files found under: {db_dir}")

    state_dir = output_path.parent

    # Tier 1: Verify existing cached all_keys.json (zero privileges required)
    if output_path.is_file() and not passphrase_hex:
        try:
            existing = strip_key_metadata(json.loads(output_path.read_text(encoding="utf-8")))
            if existing and all(
                (info := normalize_key_lookup(existing, rel)) is not None
                and verify_enc_key(bytes.fromhex(info["enc_key"]), page1)
                for rel, _fp, _sz, _salt, page1 in db_files
            ):
                return {
                    "matched": len(db_files),
                    "total": len(db_files),
                    "elapsed_sec": round(time.time() - t0, 2),
                    "source": "cached_keys",
                    "keys": existing,
                }
        except Exception:
            pass

    # Tier 2: Offline PBKDF2-HMAC-SHA512 derivation from provided or saved passphrase (non-root forever!)
    ph = (passphrase_hex or "").strip().lower() or (load_linux_passphrase(state_dir) or "")
    if ph:
        key_map = derive_keys_from_passphrase(ph, db_files, salt_to_dbs)
        if key_map:
            if passphrase_hex:
                save_linux_passphrase(ph, state_dir)
            result = _write_keys_file(db_files, key_map, output_path)
            return {
                "matched": len(result),
                "total": len(db_files),
                "elapsed_sec": round(time.time() - t0, 2),
                "source": "pbkdf2_passphrase",
                "keys": result,
            }

    # Tier 3: Live read-only `/proc/<pid>/maps` + `process_vm_readv` scan (works non-root if ptrace_scope==0, or under sudo)
    if sys.platform.startswith("linux"):
        try:
            key_map = scan_linux_memory_keys(db_files, salt_to_dbs, target_pid=target_pid)
            if key_map:
                result = _write_keys_file(db_files, key_map, output_path)
                return {
                    "matched": len(result),
                    "total": len(db_files),
                    "elapsed_sec": round(time.time() - t0, 2),
                    "source": "linux_memory_scan",
                    "keys": result,
                }
        except PermissionError:
            if not allow_interactive_debugger:
                raise
        except Exception:
            pass

    # Tier 4: Interactive GDB/LLDB PKCS5_PBKDF2_HMAC capture (WeChat 4.1+; CLI helper only)
    if sys.platform.startswith("linux") and allow_interactive_debugger:
        captured = capture_linux_passphrase_debugger(timeout=timeout, target_pid=target_pid)
        save_linux_passphrase(captured, state_dir)
        key_map = derive_keys_from_passphrase(captured, db_files, salt_to_dbs)
        if not key_map:
            raise RuntimeError("Captured passphrase did not verify against any local Linux WeChat 4.x database.")
        result = _write_keys_file(db_files, key_map, output_path)
        return {
            "matched": len(result),
            "total": len(db_files),
            "elapsed_sec": round(time.time() - t0, 2),
            "source": "linux_debugger_pbkdf2",
            "keys": result,
        }

    raise RuntimeError(
        "Linux WeChat 4.x database keys are not initialized yet (or ptrace is restricted). "
        "Run once in Terminal: `sudo python3 scripts/linux_setup_keys.py` "
        "(or import keys offline via `--import-keys`)."
    )


def extract_all_db_keys(
    db_dir: str,
    output_path: Path,
    *,
    target_pid: int | None = None,
) -> dict[str, Any]:
    """Cross-platform read-only DB key extraction: Windows Config.Cipher, macOS PBKDF2/Mach VM, or Linux /proc + PBKDF2."""
    if sys.platform == "darwin":
        return extract_macos_db_keys(db_dir, output_path, allow_interactive_lldb=False)
    if sys.platform.startswith("linux"):
        return extract_linux_db_keys(db_dir, output_path, allow_interactive_debugger=False, target_pid=target_pid)
    if os.name != "nt":
        raise RuntimeError(f"Unsupported platform for automatic key extraction: {sys.platform}")

    db_files, salt_to_dbs = collect_db_files(db_dir)

    pids = _get_weixin_pids(target_pid=target_pid)
    if not pids:
        raise RuntimeError("Weixin.exe is not running; open WeChat first to refresh keys")

    key_map: dict[str, str] = {}
    remaining = set(salt_to_dbs.keys())
    t0 = time.time()

    for pid, _ in pids:
        if not remaining:
            break
        h = _kernel32.OpenProcess(0x0410, False, pid)
        if not h:
            continue
        try:
            regs = _enum_proc_regions(h)
            needle_addrs: set[int] = set()
            for base, size in regs:
                data = _read_proc_mem(h, base, size)
                if not data:
                    continue
                pos = data.find(WINDOWS_CONFIG_CIPHER_NAME)
                while pos >= 0:
                    needle_addrs.add(base + pos)
                    pos = data.find(WINDOWS_CONFIG_CIPHER_NAME, pos + 1)

            if not needle_addrs:
                continue

            patterns = [
                struct.pack("<Q", a) + struct.pack("<Q", len(WINDOWS_CONFIG_CIPHER_NAME))
                for a in needle_addrs
            ]
            seen_cands: set[tuple[str, str | None]] = set()
            for base, size in regs:
                if not remaining:
                    break
                data = _read_proc_mem(h, base, size)
                if not data:
                    continue
                for pat in patterns:
                    pos = data.find(pat)
                    while pos >= 0:
                        node = _read_proc_mem(h, base + pos - 0x10, 0x50)
                        if node and len(node) >= 0x40:
                            if _u64(node, 0x10) in needle_addrs and _u64(node, 0x18) == len(WINDOWS_CONFIG_CIPHER_NAME):
                                cfg_ptr = _u64(node, 0x28)
                                if 0x10000 <= cfg_ptr < WINDOWS_MAX_USER_ADDRESS:
                                    obj = _read_proc_mem(h, cfg_ptr + 0x88, 0x28)
                                    if obj and len(obj) >= 0x18:
                                        dptr = _u64(obj, 0x8)
                                        dlen = _u64(obj, 0x10)
                                        if 0 < dlen <= WINDOWS_CONFIG_BLOB_MAX and 0x10000 <= dptr < WINDOWS_MAX_USER_ADDRESS:
                                            blob = _read_proc_mem(h, dptr, int(dlen))
                                            if blob and len(blob) == dlen:
                                                decoded = _xor_repeat(blob, WINDOWS_CONFIG_XOR_MASK)
                                                for m in WINDOWS_CONFIG_LITERAL_RE.finditer(decoded):
                                                    run = m.group(1).decode("ascii").lower()
                                                    if len(run) < 64:
                                                        continue
                                                    khex = run[:64]
                                                    esalt = run[64:96] if len(run) >= 96 else None
                                                    cand = (khex, esalt)
                                                    if cand in seen_cands:
                                                        continue
                                                    seen_cands.add(cand)
                                                    kbytes = bytes.fromhex(khex)
                                                    if not _probable_key(kbytes):
                                                        continue
                                                    targets = [esalt] if esalt in remaining else list(remaining)
                                                    for sh in targets:
                                                        for _rel, _fp, _sz, s, p1 in db_files:
                                                            if s == sh and verify_enc_key(kbytes, p1):
                                                                key_map[sh] = khex
                                                                remaining.discard(sh)
                                                                break
                        pos = data.find(pat, pos + 1)
        finally:
            _kernel32.CloseHandle(h)

    result = _write_keys_file(db_files, key_map, output_path)
    return {
        "matched": len(result),
        "total": len(db_files),
        "elapsed_sec": round(time.time() - t0, 2),
        "source": "windows_config_cipher",
        "keys": result,
    }


# ============================================================
# WeChat .dat Image Decoder (Legacy XOR, V1 AES+XOR, V2 AES+XOR)
# ============================================================

def _detect_image_ext(data: bytes) -> str | None:
    for magic, ext in IMAGE_MAGICS:
        if data.startswith(magic):
            if ext == ".webp" and (len(data) < 12 or data[8:12] != b"WEBP"):
                continue
            return ext
    return None


def _unpad_pkcs7(data: bytes) -> bytes:
    if not data:
        return data
    pad = data[-1]
    if 1 <= pad <= 16 and data[-pad:] == bytes([pad]) * pad:
        return data[:-pad]
    return data


def _decode_wxgf_to_jpeg(data: bytes) -> bytes | None:
    """Decode WeChat WXGF (HEVC Annex-B container) into standard JPEG bytes."""
    import io

    idx = data.find(b"\x00\x00\x00\x01\x40\x01")
    if idx < 0:
        idx = data.find(b"\x00\x00\x00\x01\x42\x01")
    if idx < 0:
        idx = data.find(b"\x00\x00\x00\x01")
    if idx < 0:
        return None
    hevc = data[idx:]
    try:
        import av

        container = av.open(io.BytesIO(hevc), format="hevc")
        try:
            for frame in container.decode(video=0):
                img = frame.to_image()
                if img.mode not in ("RGB", "L"):
                    img = img.convert("RGB")
                buf = io.BytesIO()
                img.save(buf, format="JPEG", quality=95)
                return buf.getvalue()
        finally:
            container.close()
    except Exception:
        pass
    # Fallback to system ffmpeg if available
    ffmpeg_bin = shutil.which("ffmpeg")
    if ffmpeg_bin:
        try:
            proc = subprocess.run(
                [ffmpeg_bin, "-hide_banner", "-loglevel", "error", "-f", "hevc", "-i", "pipe:0", "-frames:v", "1", "-f", "image2pipe", "-vcodec", "mjpeg", "pipe:1"],
                input=hevc,
                capture_output=True,
                timeout=15,
            )
            if proc.returncode == 0 and proc.stdout.startswith(b"\xff\xd8\xff"):
                return proc.stdout
        except Exception:
            pass
    return None


def _finalize_image_bytes(img: bytes, ext: str) -> tuple[bytes, str] | None:
    """Convert WXGF -> JPEG and validate standard image integrity via Pillow when available."""
    import io

    if ext == ".wxgf":
        jpg = _decode_wxgf_to_jpeg(img)
        if not jpg:
            return None
        img, ext = jpg, ".jpg"
    try:
        from PIL import Image

        with Image.open(io.BytesIO(img)) as im:
            im.verify()
    except ImportError:
        pass
    except Exception:
        return None
    return img, ext


def _decrypt_v4_dat(raw: bytes, aes_key: bytes, xor_key: int) -> tuple[bytes, str] | None:
    if len(raw) < 15:
        return None
    aes_size, xor_size = struct.unpack("<II", raw[6:14])
    # Header is 15 bytes (6 magic + 4 aes_size + 4 xor_size + 1 byte)
    aes_padded = ((aes_size // 16) + 1) * 16 if aes_size > 0 else 0
    off = 15
    if off + aes_padded > len(raw):
        return None

    out = bytearray()
    if aes_padded > 0:
        dec = AES.new(aes_key, AES.MODE_ECB).decrypt(raw[off: off + aes_padded])
        out.extend(_unpad_pkcs7(dec))
        off += aes_padded

    mid_end = len(raw) - xor_size
    if mid_end > off:
        out.extend(raw[off:mid_end])
        off = mid_end

    if xor_size > 0 and off < len(raw):
        tail = raw[off:]
        out.extend(bytes(b ^ xor_key for b in tail))

    img = bytes(out)
    ext = _detect_image_ext(img)
    if ext:
        return img, ext
    return None


def _guess_xor_key_from_dat(raw: bytes) -> int:
    if len(raw) >= 2:
        k1 = raw[-2] ^ 0xFF
        k2 = raw[-1] ^ 0xD9
        if k1 == k2:
            return k1
    return 0x1C


def _kvcomm_search_roots(account_dir: Path | None = None) -> list[Path]:
    """Return platform-appropriate directories containing WeChat 4.x kvcomm `key_*_*.statistic` files."""
    roots: list[Path] = []
    if account_dir is not None:
        roots.extend([account_dir, account_dir.parent])
    home = _effective_user_home()
    if sys.platform == "darwin":
        container = home / "Library" / "Containers" / "com.tencent.xinWeChat" / "Data"
        roots.extend(
            [
                container / "Documents" / "xwechat_files",
                container / "Library" / "Application Support" / "com.tencent.xinWeChat",
                container / "Library" / "Caches" / "com.tencent.xinWeChat",
            ]
        )
    elif sys.platform.startswith("linux"):
        roots.extend(
            [
                home / ".xwechat",
                home / ".local" / "share" / "xwechat",
                home / ".config" / "xwechat",
                home / ".var" / "app" / "com.tencent.WeChat" / ".xwechat",
                home / ".var" / "app" / "com.tencent.WeChat" / "config" / "xwechat",
                home / ".var" / "app" / "com.tencent.WeChat" / "data" / "xwechat",
                home / "snap" / "wechat" / "current" / ".xwechat",
            ]
        )
    else:
        appdata = os.environ.get("APPDATA", "")
        if appdata:
            roots.append(Path(appdata) / "Tencent" / "xwechat")
        roots.append(Path.home() / "AppData" / "Roaming" / "Tencent" / "xwechat")

    deduped: list[Path] = []
    seen: set[Path] = set()
    for r in roots:
        if r not in seen:
            seen.add(r)
            deduped.append(r)
    return deduped


def derive_v2_image_keys_from_kvcomm(
    self_wxid: str,
    sample_dat_bytes: bytes,
    *,
    account_dir: Path | None = None,
    extra_roots: list[Path] | None = None,
) -> tuple[str, int] | None:
    """Offline read-only V2 image key derivation from WeChat 4.x kvcomm statistic filenames (Windows & macOS)."""
    if not self_wxid or not sample_dat_bytes.startswith(V2_MAGIC) or len(sample_dat_bytes) < 31:
        return None
    roots = list(extra_roots) if extra_roots is not None else _kvcomm_search_roots(account_dir)
    codes: list[int] = []
    seen_codes: set[int] = set()
    for root in roots:
        if not root or not root.is_dir():
            continue
        try:
            for p in root.rglob("key_*_*.statistic"):
                m = re.match(r"key_(\d+)_", p.name)
                if m:
                    c = int(m.group(1))
                    if c > 0 and c not in seen_codes:
                        seen_codes.add(c)
                        codes.append(c)
        except OSError:
            continue
    if not codes:
        return None

    wxid_clean = re.sub(r"_[0-9a-fA-F]{4,}$", "", self_wxid)
    wxid_cands = list(dict.fromkeys([wxid_clean, self_wxid]))
    blk0 = sample_dat_bytes[15:31]
    for code in codes:
        xk = code & 0xFF
        for w in wxid_cands:
            k_str = hashlib.md5(f"{code}{w}".encode("utf-8")).hexdigest()[:16]
            k16 = k_str.encode("ascii")
            dec0 = AES.new(k16, AES.MODE_ECB).decrypt(blk0)
            if _detect_image_ext(dec0):
                res = _decrypt_v4_dat(sample_dat_bytes, k16, xk)
                if res and _finalize_image_bytes(res[0], res[1]):
                    return k_str, xk
    return None


def scan_v2_image_key_from_weixin(
    sample_dat_bytes: bytes,
    *,
    target_pid: int | None = None,
) -> tuple[str, int] | None:
    """Best-effort read-only scan of Weixin.exe for 16-byte V2 image AES key."""
    if os.name != "nt" or not sample_dat_bytes.startswith(V2_MAGIC) or len(sample_dat_bytes) < 31:
        return None
    blk0 = sample_dat_bytes[15:31]
    xor_k = _guess_xor_key_from_dat(sample_dat_bytes)
    pat = re.compile(rb"(?<![0-9a-zA-Z])[0-9a-f]{16,32}(?![0-9a-zA-Z])")
    seen: set[bytes] = set()
    for pid, _ in _get_weixin_pids(target_pid=target_pid)[:2]:
        h = _kernel32.OpenProcess(0x0410, False, pid)
        if not h:
            continue
        try:
            for base, size in _enum_proc_regions(h):
                if size > 150 * 1024 * 1024:
                    continue
                data = _read_proc_mem(h, base, size)
                if not data:
                    continue
                for m in pat.finditer(data):
                    k16 = m.group(0)[:16]
                    if k16 in seen:
                        continue
                    seen.add(k16)
                    dec = AES.new(k16, AES.MODE_ECB).decrypt(blk0)
                    if _detect_image_ext(dec):
                        res = _decrypt_v4_dat(sample_dat_bytes, k16, xor_k)
                        if res and _finalize_image_bytes(res[0], res[1]):
                            return k16.decode("ascii"), xor_k
        finally:
            _kernel32.CloseHandle(h)
    return None


def scan_v2_image_key_from_linux(
    sample_dat_bytes: bytes,
    *,
    target_pid: int | None = None,
    pids_override: list[int] | None = None,
) -> tuple[str, int] | None:
    """Best-effort read-only Linux `/proc` scan for 16-byte V2 image AES key (fallback when kvcomm is unavailable)."""
    if not sys.platform.startswith("linux") or not sample_dat_bytes.startswith(V2_MAGIC) or len(sample_dat_bytes) < 31:
        return None
    blk0 = sample_dat_bytes[15:31]
    xor_k = _guess_xor_key_from_dat(sample_dat_bytes)
    pat = re.compile(rb"(?<![0-9a-zA-Z])[0-9a-f]{16,32}(?![0-9a-zA-Z])")
    seen: set[bytes] = set()
    pids = (
        [int(p) for p in pids_override]
        if pids_override is not None
        else [pid for pid, _ in _linux_find_wechat_pids(target_pid=target_pid)[:2]]
    )
    for pid in pids:
        try:
            maps_text = Path(f"/proc/{pid}/maps").read_text(encoding="utf-8", errors="ignore")
        except OSError:
            continue
        regions = _parse_proc_maps(maps_text, max_region_size=150 * 1024 * 1024)
        try:
            for _addr, data in _linux_iter_mem_chunks(pid, regions):
                for m in pat.finditer(data):
                    k16 = m.group(0)[:16]
                    if k16 in seen:
                        continue
                    seen.add(k16)
                    dec = AES.new(k16, AES.MODE_ECB).decrypt(blk0)
                    if _detect_image_ext(dec):
                        res = _decrypt_v4_dat(sample_dat_bytes, k16, xor_k)
                        if res and _finalize_image_bytes(res[0], res[1]):
                            return k16.decode("ascii"), xor_k
        except PermissionError:
            continue
    return None


def _image_resolution_tier(dat_path: Path) -> str:
    stem = dat_path.stem.lower()
    if stem.endswith("_h"):
        return "original_hd"
    if stem.endswith("_t"):
        return "thumbnail"
    return "standard"


def _probe_image_dimensions(path: Path) -> tuple[int, int] | None:
    try:
        from PIL import Image

        with Image.open(path) as im:
            return int(im.width), int(im.height)
    except Exception:
        return None


def _attach_decoded_image_meta(res: dict[str, Any], dat_path: Path, out_path: Path) -> dict[str, Any]:
    tier = _image_resolution_tier(dat_path)
    res["resolution_tier"] = tier
    try:
        res["size_bytes"] = out_path.stat().st_size
    except OSError:
        pass
    dims = _probe_image_dimensions(out_path)
    if dims:
        res["width"], res["height"] = dims
    if tier == "thumbnail":
        res["note"] = (
            "Decoded from WeChat local thumbnail (_t.dat). WeChat PC only downloads standard/HD "
            "images after you click to preview or click 'View Original' in WeChat."
        )
    return res


def decode_wechat_dat_image(
    dat_path: Path,
    cache_dir: Path,
    media_keys_path: Path,
    self_wxid: str = "",
    account_dir: Path | None = None,
    target_pid: int | None = None,
) -> dict[str, Any]:
    """Decode a WeChat .dat image (Legacy XOR, V1, V2, including WXGF/HEVC) into a cached readable image."""
    raw = dat_path.read_bytes()
    h = hashlib.md5(str(dat_path).encode("utf-8")).hexdigest()[:16]
    img_cache_dir = cache_dir / "decoded_images"
    img_cache_dir.mkdir(parents=True, exist_ok=True)
    tier = _image_resolution_tier(dat_path)

    # Check if already decoded
    for ext in (".jpg", ".png", ".gif", ".webp"):
        cached = img_cache_dir / f"{h}{ext}"
        if cached.exists() and cached.stat().st_size > 0:
            return _attach_decoded_image_meta(
                {"ok": True, "path": str(cached), "format": ext, "cached": True},
                dat_path,
                cached,
            )

    wxgf_failed = False

    def _save_final(img_bytes: bytes, raw_ext: str, mode: str) -> dict[str, Any] | None:
        nonlocal wxgf_failed
        fin = _finalize_image_bytes(img_bytes, raw_ext)
        if not fin:
            if raw_ext == ".wxgf":
                wxgf_failed = True
            return None
        final_bytes, final_ext = fin
        out = img_cache_dir / f"{h}{final_ext}"
        out.write_bytes(final_bytes)
        res: dict[str, Any] = {"ok": True, "path": str(out), "format": final_ext, "mode": mode}
        if raw_ext == ".wxgf":
            res["original_container"] = "wxgf"
        return _attach_decoded_image_meta(res, dat_path, out)

    # Already a plaintext image (or plaintext WXGF)?
    plain_ext = _detect_image_ext(raw)
    if plain_ext:
        saved = _save_final(raw, plain_ext, "plaintext")
        if saved:
            return saved

    # V1 format (fixed key)
    if raw.startswith(V1_MAGIC):
        xk = _guess_xor_key_from_dat(raw)
        for try_xk in (xk, 0x37, 0x1C):
            res = _decrypt_v4_dat(raw, V1_AES_KEY, try_xk)
            if res:
                saved = _save_final(res[0], res[1], "v1_aes")
                if saved:
                    return saved

    # V2 format (per-account AES key + XOR)
    if raw.startswith(V2_MAGIC):
        saved_key = ""
        saved_xor = _guess_xor_key_from_dat(raw)
        if media_keys_path.exists():
            try:
                mk = json.loads(media_keys_path.read_text(encoding="utf-8"))
                saved_key = mk.get("v2_aes_key", "")
                saved_xor = int(mk.get("v2_xor_key", saved_xor))
            except Exception:
                pass
        if saved_key:
            res = _decrypt_v4_dat(raw, saved_key.encode("ascii"), saved_xor)
            if res:
                saved = _save_final(res[0], res[1], "v2_aes")
                if saved:
                    return saved
        # Step 1: Offline kvcomm derivation (fast, zero memory scan — Windows, macOS & Linux)
        derived = derive_v2_image_keys_from_kvcomm(self_wxid, raw, account_dir=account_dir)
        if derived:
            aes_k, xk = derived
            media_keys_path.parent.mkdir(parents=True, exist_ok=True)
            media_keys_path.write_text(
                json.dumps({"v2_aes_key": aes_k, "v2_xor_key": xk, "source": "kvcomm"}, indent=2),
                encoding="utf-8",
            )
            res = _decrypt_v4_dat(raw, aes_k.encode("ascii"), xk)
            if res:
                saved = _save_final(res[0], res[1], "v2_aes_kvcomm")
                if saved:
                    return saved
        # Step 2: Fallback live read-only memory scan (Windows Weixin.exe or Linux WeChat)
        scanned = (
            scan_v2_image_key_from_weixin(raw, target_pid=target_pid)
            if os.name == "nt"
            else (scan_v2_image_key_from_linux(raw, target_pid=target_pid) if sys.platform.startswith("linux") else None)
        )
        if scanned:
            aes_k, xk = scanned
            media_keys_path.parent.mkdir(parents=True, exist_ok=True)
            media_keys_path.write_text(
                json.dumps({"v2_aes_key": aes_k, "v2_xor_key": xk, "source": "memory"}, indent=2),
                encoding="utf-8",
            )
            res = _decrypt_v4_dat(raw, aes_k.encode("ascii"), xk)
            if res:
                saved = _save_final(res[0], res[1], "v2_aes_live")
                if saved:
                    return saved
        if wxgf_failed:
            return {
                "ok": False,
                "mode": "wxgf_decoder_missing",
                "original_container": "wxgf",
                "resolution_tier": tier,
                "source_dat": str(dat_path),
                "hint": (
                    "WeChat 4.x HD images use Tencent's WXGF (HEVC) container. "
                    "Install PyAV (`pip install av pillow`) or ensure `ffmpeg` is on PATH to decode HD images."
                ),
            }
        return {
            "ok": False,
            "mode": "v2_aes_key_missing",
            "resolution_tier": tier,
            "source_dat": str(dat_path),
            "hint": "Could not derive WeChat 4.2 V2 image AES key from kvcomm or running WeChat process memory.",
        }

    # Legacy single-byte XOR format
    if len(raw) >= 4:
        for magic, ext in IMAGE_MAGICS:
            k = raw[0] ^ magic[0]
            if all((raw[i] ^ k) == magic[i] for i in range(len(magic))):
                img = bytes(b ^ k for b in raw)
                saved = _save_final(img, ext, "legacy_xor")
                if saved:
                    return saved

    if wxgf_failed:
        return {
            "ok": False,
            "mode": "wxgf_decoder_missing",
            "original_container": "wxgf",
            "resolution_tier": tier,
            "source_dat": str(dat_path),
            "hint": (
                "WeChat 4.x HD images use Tencent's WXGF (HEVC) container. "
                "Install PyAV (`pip install av pillow`) or ensure `ffmpeg` is on PATH to decode HD images."
            ),
        }

    return {"ok": False, "mode": "unknown", "resolution_tier": tier, "source_dat": str(dat_path)}
