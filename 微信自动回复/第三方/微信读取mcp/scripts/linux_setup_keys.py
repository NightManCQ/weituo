#!/usr/bin/env python3
"""One-time Linux key setup helper for WeChat Readonly MCP (WeChat 4.x).

Supports:
  1. Environment check (`--check`) — zero privilege required
  2. Live read-only `/proc/<pid>/maps` + `process_vm_readv` scan (WeChat 4.0.x & WCDB contexts)
  3. One-time GDB/LLDB `PKCS5_PBKDF2_HMAC` passphrase capture (WeChat 4.1+ — future reads & new
     `message_*.db` shards unlock automatically offline via PBKDF2-HMAC-SHA512 with zero sudo!)
  4. Offline import of existing `all_keys.json` or passphrase JSON (`--import-keys`, `--import-passphrase-file`)
  5. Multi-account / multi-instance pinning (`--account`, `--account-dir`, `--pid`)

Security guarantees:
  - Strictly read-only: zero DLL/SO injection, zero binary patching, zero message sending.
  - Never prints raw keys or passphrases to stdout/stderr.
  - Restores file ownership to `$SUDO_USER` and sets `0600` permissions on all key files.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import sys
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
SERVER_DIR = REPO_ROOT / "server"
if str(SERVER_DIR) not in sys.path:
    sys.path.insert(0, str(SERVER_DIR))

from crypto_engine import (  # noqa: E402
    _effective_user_home,
    _fix_posix_ownership_and_mode,
    check_linux_environment,
    collect_db_files,
    derive_keys_from_passphrase,
    discover_wechat_account_dir,
    extract_linux_db_keys,
    save_linux_passphrase,
    strip_key_metadata,
    verify_enc_key,
    _write_keys_file,
)


def _safe_slug(name: str) -> str:
    slug = re.sub(r"[^0-9A-Za-z._-]+", "_", (name or "").strip()).strip("._-")
    return slug or "default"


def _target_state_dirs(account: str, account_folder_name: str, extra_state_dir: str = "") -> list[Path]:
    if extra_state_dir.strip():
        r = Path(extra_state_dir).expanduser()
        target = (r / "accounts" / _safe_slug(account_folder_name)) if account.strip() else r
        return [target]

    home = _effective_user_home()
    roots = [
        home / ".wechat-readonly-mcp",
        home / ".gemini" / "config" / "plugins" / "wechat-readonly" / "data",
    ]
    dirs: list[Path] = []
    seen: set[Path] = set()
    for r in roots:
        target = (r / "accounts" / _safe_slug(account_folder_name)) if account.strip() else r
        if target not in seen:
            seen.add(target)
            dirs.append(target)
    return dirs


def _sync_keys_to_targets(source_keys: Path, targets: list[Path], passphrase_src: Path | None = None) -> None:
    raw_keys = source_keys.read_bytes()
    raw_ph = passphrase_src.read_bytes() if (passphrase_src and passphrase_src.is_file()) else None
    for d in targets:
        d.mkdir(parents=True, exist_ok=True)
        _fix_posix_ownership_and_mode(d, 0o700)
        dst_keys = d / "all_keys.json"
        if dst_keys.resolve(strict=False) != source_keys.resolve(strict=False):
            tmp = Path(str(dst_keys) + f".tmp.{os.getpid()}")
            tmp.write_bytes(raw_keys)
            _fix_posix_ownership_and_mode(tmp, 0o600)
            os.replace(tmp, dst_keys)
            _fix_posix_ownership_and_mode(dst_keys, 0o600)
        if raw_ph is not None:
            dst_ph = d / "linux_passphrase.json"
            if passphrase_src is None or dst_ph.resolve(strict=False) != passphrase_src.resolve(strict=False):
                tmp_p = Path(str(dst_ph) + f".tmp.{os.getpid()}")
                tmp_p.write_bytes(raw_ph)
                _fix_posix_ownership_and_mode(tmp_p, 0o600)
                os.replace(tmp_p, dst_ph)
                _fix_posix_ownership_and_mode(dst_ph, 0o600)


def main() -> int:
    parser = argparse.ArgumentParser(description="WeChat 4.x Linux Read-Only Key Setup Helper")
    parser.add_argument("--check", action="store_true", help="Inspect Linux environment and exit (no sudo needed)")
    parser.add_argument("--account", default="", help="Pin setup to a specific WeChat account folder or wxid")
    parser.add_argument("--account-dir", default="", help="Explicit path to xwechat_files/<wxid>")
    parser.add_argument("--state-dir", default="", help="Optional custom state directory")
    parser.add_argument("--pid", type=int, default=0, help="Target a specific running WeChat PID (multi-instance)")
    parser.add_argument("--timeout", type=int, default=180, help="Debugger capture timeout in seconds (default: 180)")
    parser.add_argument("--import-keys", default="", help="Import an existing all_keys.json offline (no sudo needed)")
    parser.add_argument("--import-passphrase-file", default="", help="Import a JSON file containing {\"passphrase\": \"<64hex>\"} offline")
    args = parser.parse_args()

    if args.check:
        info = check_linux_environment(
            state_dir=Path(args.state_dir).expanduser() if args.state_dir.strip() else None,
            account=args.account.strip(),
            account_dir=args.account_dir.strip(),
        )
        print(json.dumps(info, ensure_ascii=False, indent=2))
        return 0

    acct = discover_wechat_account_dir(
        args.account_dir.strip() or os.environ.get("WECHAT_ACCOUNT_DIR", ""),
        account=args.account.strip() or os.environ.get("WECHAT_ACCOUNT", ""),
    )
    if not acct:
        print("[error] Could not locate Linux WeChat 4.x xwechat_files/<wxid>/db_storage directory.", file=sys.stderr)
        print("        Pass --account-dir /path/to/xwechat_files/<wxid> or run --check first.", file=sys.stderr)
        return 1

    db_dir = str(acct / "db_storage")
    targets = _target_state_dirs(args.account, acct.name, args.state_dir)
    primary_state = targets[0]
    primary_state.mkdir(parents=True, exist_ok=True)
    _fix_posix_ownership_and_mode(primary_state, 0o700)
    keys_out = primary_state / "all_keys.json"

    # Mode A: Offline import of existing all_keys.json
    if args.import_keys:
        src = Path(args.import_keys).expanduser()
        if not src.is_file():
            print(f"[error] Keys file not found: {src}", file=sys.stderr)
            return 1
        loaded = strip_key_metadata(json.loads(src.read_text(encoding="utf-8")))
        db_files, _ = collect_db_files(db_dir)
        verified_map: dict[str, str] = {}
        for rel, _fp, _sz, salt_hex, page1 in db_files:
            info = loaded.get(rel) or loaded.get(rel.replace("/", "\\"))
            if not info:
                continue
            khex = str(info.get("enc_key", "")).strip().lower()
            if re.fullmatch(r"[0-9a-f]{64}", khex) and verify_enc_key(bytes.fromhex(khex), page1):
                verified_map[salt_hex] = khex
        if not verified_map:
            print("[error] None of the imported keys verified against local WeChat 4.x databases.", file=sys.stderr)
            return 1
        result = _write_keys_file(db_files, verified_map, keys_out)
        _sync_keys_to_targets(keys_out, targets)
        print(f"[ok] Imported & verified {len(result)}/{len(db_files)} database keys into {keys_out} (0600).")
        return 0

    # Mode B: Offline import of 32-byte passphrase JSON
    if args.import_passphrase_file:
        src = Path(args.import_passphrase_file).expanduser()
        if not src.is_file():
            print(f"[error] Passphrase file not found: {src}", file=sys.stderr)
            return 1
        data = json.loads(src.read_text(encoding="utf-8"))
        ph = str(data.get("passphrase") or "").strip().lower()
        if not re.fullmatch(r"[0-9a-f]{64}", ph):
            print("[error] Passphrase JSON must contain a 64-char hex `passphrase` field.", file=sys.stderr)
            return 1
        db_files, salt_to_dbs = collect_db_files(db_dir)
        key_map = derive_keys_from_passphrase(ph, db_files, salt_to_dbs)
        if not key_map:
            print("[error] Imported passphrase did not verify against any local WeChat 4.x database.", file=sys.stderr)
            return 1
        ph_path = save_linux_passphrase(ph, primary_state)
        result = _write_keys_file(db_files, key_map, keys_out)
        _sync_keys_to_targets(keys_out, targets, passphrase_src=ph_path)
        print(f"[ok] Derived & verified {len(result)}/{len(db_files)} database keys offline via PBKDF2 (0600).")
        return 0

    # Mode C: Full 4-tier Linux read-only key pipeline (cached -> PBKDF2 -> /proc live scan -> GDB/LLDB capture)
    print(f"[info] Account directory: {acct}")
    print("[info] Attempting read-only key extraction (cache -> PBKDF2 -> /proc memory scan -> GDB/LLDB PBKDF2)...")
    print("[info] If WeChat 4.1+ triggers debugger capture, sign out and log back in to WeChat once while waiting.")
    try:
        res = extract_linux_db_keys(
            db_dir,
            keys_out,
            allow_interactive_debugger=True,
            timeout=max(10, int(args.timeout)),
            target_pid=args.pid if args.pid > 0 else None,
        )
    except Exception as exc:
        print(f"[error] {exc}", file=sys.stderr)
        return 1

    ph_path = primary_state / "linux_passphrase.json"
    _sync_keys_to_targets(keys_out, targets, passphrase_src=ph_path if ph_path.is_file() else None)
    print(
        f"[ok] Unlocked {res['matched']}/{res['total']} databases in {res['elapsed_sec']}s "
        f"(source={res['source']}). Saved with 0600 permissions."
    )
    print("[ok] Daily MCP queries now run 100% non-root without sudo.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
