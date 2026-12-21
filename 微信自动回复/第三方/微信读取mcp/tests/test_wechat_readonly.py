"""Synthetic unit tests for WeChat Readonly MCP (zero real user data)."""

from __future__ import annotations

import hashlib
import hmac
import io
import json
import os
import struct
import subprocess
import sys
import tempfile
import unittest
from unittest import mock
import zipfile
from pathlib import Path

SERVER_DIR = Path(__file__).resolve().parent.parent / "server"
if str(SERVER_DIR) not in sys.path:
    sys.path.insert(0, str(SERVER_DIR))

from Crypto.Cipher import AES  # noqa: E402
import crypto_engine as ce  # noqa: E402
import file_reader as fr  # noqa: E402
import mcp_server as ms  # noqa: E402
import voice_engine as ve  # noqa: E402
import wechat_store as ws  # noqa: E402


def _make_encrypted_sqlcipher4_page1(enc_key: bytes, salt: bytes, plain_body: bytes) -> bytes:
    """Build a valid SQLCipher 4 encrypted page 1 with HMAC-SHA512."""
    assert len(enc_key) == ce.KEY_SZ
    assert len(salt) == ce.SALT_SZ
    iv = b"\x11" * 16
    body_len = ce.PAGE_SZ - ce.SALT_SZ - ce.RESERVE_SZ
    plain_padded = plain_body.ljust(body_len, b"\x00")[:body_len]
    encrypted_body = AES.new(enc_key, AES.MODE_CBC, iv).encrypt(plain_padded)
    mac_salt = bytes(b ^ 0x3A for b in salt)
    mac_key = hashlib.pbkdf2_hmac("sha512", enc_key, mac_salt, 2, dklen=ce.KEY_SZ)
    hmac_data = encrypted_body + iv
    hm = hmac.new(mac_key, hmac_data, hashlib.sha512)
    hm.update(struct.pack("<I", 1))
    return salt + encrypted_body + iv + hm.digest()


class CryptoEngineTests(unittest.TestCase):
    def test_sqlcipher4_verify_and_decrypt_page1(self) -> None:
        key = bytes(range(32))
        salt = b"0123456789abcdef"
        marker = b"synthetic-sqlite-header-payload"
        page1 = _make_encrypted_sqlcipher4_page1(key, salt, marker)
        self.assertEqual(len(page1), ce.PAGE_SZ)
        self.assertTrue(ce.verify_enc_key(key, page1))
        self.assertFalse(ce.verify_enc_key(bytes(reversed(key)), page1))

        decrypted = ce.decrypt_page(key, page1, 1)
        self.assertEqual(len(decrypted), ce.PAGE_SZ)
        self.assertTrue(decrypted.startswith(ce.SQLITE_HDR + marker))

    def test_legacy_xor_and_v1_dat_image_decoding(self) -> None:
        # Minimal valid 1x1 PNG generated via Pillow if available, else valid header + test skip
        try:
            from PIL import Image

            buf = io.BytesIO()
            Image.new("RGB", (2, 2), (10, 200, 100)).save(buf, format="PNG")
            png_bytes = buf.getvalue()
        except ImportError:
            self.skipTest("Pillow not installed")

        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            cache_dir = root / "cache"
            media_keys = root / "media_keys.json"

            # Legacy XOR .dat
            xor_k = 0x5A
            dat_xor = root / "legacy.dat"
            dat_xor.write_bytes(bytes(b ^ xor_k for b in png_bytes))
            res_xor = ce.decode_wechat_dat_image(dat_xor, cache_dir, media_keys)
            self.assertTrue(res_xor["ok"])
            self.assertEqual(res_xor["format"], ".png")
            self.assertTrue(Path(res_xor["path"]).is_file())

            # V1 AES+XOR .dat
            pad_len = 16 - (len(png_bytes) % 16)
            padded = png_bytes + bytes([pad_len]) * pad_len
            enc_aes = AES.new(ce.V1_AES_KEY, AES.MODE_ECB).encrypt(padded)
            hdr = ce.V1_MAGIC + struct.pack("<II", len(png_bytes), 0) + b"\x00"
            dat_v1 = root / "v1_img.dat"
            dat_v1.write_bytes(hdr + enc_aes)
            res_v1 = ce.decode_wechat_dat_image(dat_v1, cache_dir, media_keys)
            self.assertTrue(res_v1["ok"])
            self.assertEqual(res_v1["format"], ".png")
            self.assertEqual(res_v1["width"], 2)
            self.assertEqual(res_v1["height"], 2)
            self.assertEqual(res_v1["resolution_tier"], "standard")

            # Missing WXGF decoder should return explicit diagnostic mode/hint
            fake_wxgf = root / "bad_hd.dat"
            fake_wxgf.write_bytes(ce.WXGF_MAGIC + b"\x00\x00\x00\x00not_hevc")
            res_wxgf = ce.decode_wechat_dat_image(fake_wxgf, cache_dir, media_keys)
            self.assertFalse(res_wxgf["ok"])
            self.assertEqual(res_wxgf["mode"], "wxgf_decoder_missing")
            self.assertIn("PyAV", res_wxgf["hint"])

    def test_hd_image_variant_priority_and_chat_grouping(self) -> None:
        try:
            from PIL import Image
        except ImportError:
            self.skipTest("Pillow not installed")

        def _make_png(w: int, h: int) -> bytes:
            b = io.BytesIO()
            Image.new("RGB", (w, h), (40, 120, 220)).save(b, format="PNG")
            return b.getvalue()

        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            acct = root / "wxid_demo_abcd"
            chat_id = "wxid_friend"
            chash = hashlib.md5(chat_id.encode("utf-8")).hexdigest()
            img_dir = acct / "msg" / "attach" / chash / "2026-11" / "Img"
            img_dir.mkdir(parents=True)
            (acct / "db_storage").mkdir(parents=True)

            # Group 1: has _t (120x80), plain (640x480), and _h (1920x1080) -> MUST pick _h!
            (img_dir / "img1_t.dat").write_bytes(_make_png(120, 80))
            (img_dir / "img1.dat").write_bytes(_make_png(640, 480))
            (img_dir / "img1_h.dat").write_bytes(_make_png(1920, 1080))
            # Group 2: has ONLY _h (2000x1200) and _t (100x60) -> MUST pick _h!
            (img_dir / "img2_t.dat").write_bytes(_make_png(100, 60))
            (img_dir / "img2_h.dat").write_bytes(_make_png(2000, 1200))
            # Group 3: has ONLY _t (160x90) -> falls back to _t with thumbnail note!
            (img_dir / "img3_t.dat").write_bytes(_make_png(160, 90))

            # Explicit staggered mtimes: img3 newest, img2 middle, img1 oldest
            os.utime(img_dir / "img1_h.dat", (1700000100, 1700000100))
            os.utime(img_dir / "img1.dat", (1700000100, 1700000100))
            os.utime(img_dir / "img1_t.dat", (1700000100, 1700000100))
            os.utime(img_dir / "img2_h.dat", (1700000200, 1700000200))
            os.utime(img_dir / "img2_t.dat", (1700000200, 1700000200))
            os.utime(img_dir / "img3_t.dat", (1700000300, 1700000300))

            store = ws.WeChatReadonlyStore(data_dir=root / "state", account_dir=str(acct))
            # 1) Passing _t.dat path directly auto-upgrades to _h.dat!
            res_single = store.get_image(dat_path=str(img_dir / "img1_t.dat"))
            self.assertEqual(res_single["count"], 1)
            img_info = res_single["images"][0]
            self.assertTrue(img_info["ok"])
            self.assertEqual(img_info["resolution_tier"], "original_hd")
            self.assertEqual((img_info["width"], img_info["height"]), (1920, 1080))
            self.assertEqual(img_info["available_tiers"], ["original_hd", "standard", "thumbnail"])

            # 2) Querying by chat groups duplicates & includes _h.dat and _t-only fallback in mtime order
            res_chat = store.get_image(chat=chat_id, limit=5)
            self.assertEqual(res_chat["count"], 3)
            imgs = res_chat["images"]
            self.assertEqual((imgs[0]["resolution_tier"], imgs[0]["width"]), ("thumbnail", 160))
            self.assertIn("thumbnail", imgs[0]["note"])
            self.assertEqual((imgs[1]["resolution_tier"], imgs[1]["width"]), ("original_hd", 2000))
            self.assertEqual((imgs[2]["resolution_tier"], imgs[2]["width"]), ("original_hd", 1920))


class FileReaderTests(unittest.TestCase):
    def test_text_html_zip_and_path_confinement(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            allowed = root / "wechat_acct"
            outside = root / "outside"
            allowed.mkdir()
            outside.mkdir()

            # Allowed UTF-8 text file
            txt = allowed / "notes.md"
            txt.write_text("# Hello\n测试中文内容", encoding="utf-8")
            checked = fr.validate_allowed_path(txt, [allowed])
            out = fr.read_local_file(checked)
            self.assertTrue(out["ok"])
            self.assertIn("测试中文内容", out["text"])

            # Path traversal outside allowed roots MUST fail
            secret = outside / "secret.txt"
            secret.write_text("nope", encoding="utf-8")
            with self.assertRaises(ValueError):
                fr.validate_allowed_path(secret, [allowed])

            # HTML script stripping
            html_file = allowed / "page.html"
            html_file.write_text("<html><script>bad()</script><body><p>Clean Text</p></body></html>", encoding="utf-8")
            html_out = fr.read_local_file(html_file)
            self.assertEqual(html_out["text"], "Clean Text")

            # ZIP listing and member extraction
            zp = allowed / "bundle.zip"
            with zipfile.ZipFile(zp, "w") as zf:
                zf.writestr("sub/readme.txt", "Inside zip content")
            zip_list = fr.read_local_file(zp)
            self.assertIn("sub/readme.txt", zip_list["text"])
            zip_member = fr.read_local_file(zp, zip_member="sub/readme.txt")
            self.assertEqual(zip_member["text"], "Inside zip content")


class VoiceAndStoreTests(unittest.TestCase):
    def test_voice_cache_roundtrip(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            tr = ve.LocalVoiceTranscriber(Path(td))
            self.assertEqual(tr.cached_entry_count(), 0)
            tr._save_chat_cache("wxid_demo", {"101": {"text": "你好测试", "duration_sec": 2.5}})
            tr._mem_cache.clear()
            entry = tr.get_cached_entry("wxid_demo", 101)
            self.assertIsNotNone(entry)
            self.assertEqual(entry["text"], "你好测试")
            self.assertEqual(tr.cached_entry_count(), 1)

    def test_store_helpers_and_xxe_guard(self) -> None:
        self.assertEqual(ws._split_type(1), (1, 0))
        self.assertEqual(ws._split_type((6 << 32) | 49), (49, 6))
        self.assertIsNone(ws._parse_xml("<!DOCTYPE foo [<!ENTITY xxe SYSTEM 'file:///etc/passwd'>]><a/>"))
        start_ts, end_ts = ws.parse_period_or_range(period="2026-11-25")
        self.assertIsNotNone(start_ts)
        self.assertIsNotNone(end_ts)
        self.assertGreater(end_ts, start_ts)


class MCPProtocolTests(unittest.TestCase):
    def test_initialize_and_16_readonly_tools(self) -> None:
        srv = ms.WeChatMCPServer()
        init_resp = srv.handle_request({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}})
        self.assertEqual(init_resp["result"]["serverInfo"]["name"], "wechat-readonly")
        self.assertEqual(init_resp["result"]["serverInfo"]["version"], "1.3.0")

        tools_resp = srv.handle_request({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}})
        tools = tools_resp["result"]["tools"]
        self.assertEqual(len(tools), 16)
        names = {t["name"] for t in tools}
        self.assertIn("wechat_list_accounts", names)
        self.assertIn("wechat_get_image", names)
        self.assertIn("wechat_get_voice", names)
        self.assertIn("wechat_read_file", names)
        for t in tools:
            self.assertTrue(t["annotations"]["readOnlyHint"])
            self.assertFalse(t["annotations"]["destructiveHint"])

    def test_stdio_framing_lsp_and_newline(self) -> None:
        payload = {"jsonrpc": "2.0", "id": 9, "method": "ping"}
        buf = io.BytesIO()
        ms._write_stdio_message(buf, payload, "lsp")
        buf.seek(0)
        msg, framing = ms._read_stdio_message(buf)
        self.assertEqual(framing, "lsp")
        self.assertEqual(msg, payload)

        buf2 = io.BytesIO()
        ms._write_stdio_message(buf2, payload, "newline")
        buf2.seek(0)
        msg2, framing2 = ms._read_stdio_message(buf2)
        self.assertEqual(framing2, "newline")
        self.assertEqual(msg2, payload)


class MacOSSupportTests(unittest.TestCase):
    def test_macos_sandbox_account_discovery(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            fake_home = Path(td)
            xroot = (
                fake_home
                / "Library"
                / "Containers"
                / "com.tencent.xinWeChat"
                / "Data"
                / "Documents"
                / "xwechat_files"
            )
            older = xroot / "wxid_old_1111" / "db_storage" / "session"
            newer = xroot / "wxid_new_2222" / "db_storage" / "session"
            older.mkdir(parents=True)
            newer.mkdir(parents=True)
            (older / "session.db").write_bytes(b"\x00" * 64)
            (newer / "session.db").write_bytes(b"\x00" * 64)
            os.utime(older / "session.db", (1700000100, 1700000100))
            os.utime(newer / "session.db", (1700000500, 1700000500))

            with (
                mock.patch.object(ce.sys, "platform", "darwin"),
                mock.patch.object(ce, "_effective_user_home", return_value=fake_home),
            ):
                found = ce.discover_wechat_account_dir()
                self.assertEqual(found, xroot / "wxid_new_2222")

    def test_macos_lldb_passphrase_parser(self) -> None:
        sample = (
            "Process 1234 stopped\n"
            "0x00010a200: 0x01 0x02 0x03 0x04 0x05 0x06 0x07 0x08 0x09 0x0a 0x0b 0x0c 0x0d 0x0e 0x0f 0x10\n"
            "0x00010a210: 0x11 0x12 0x13 0x14 0x15 0x16 0x17 0x18 0x19 0x1a 0x1b 0x1c 0x1d 0x1e 0x1f 0x20\n"
        )
        parsed = ce.parse_lldb_passphrase(sample)
        self.assertEqual(
            parsed,
            "0102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f20",
        )
        self.assertIsNone(ce.parse_lldb_passphrase("Process detached\n0x000100: 0xaa 0xbb\n"))

    def test_macos_pbkdf2_passphrase_derivation_and_metadata_strip(self) -> None:
        passphrase_bytes = bytes(range(10, 42))
        passphrase_hex = passphrase_bytes.hex()
        salt = b"mac-salt-0123456"
        derived_enc_key = hashlib.pbkdf2_hmac("sha512", passphrase_bytes, salt, 256000, dklen=ce.KEY_SZ)
        page1 = _make_encrypted_sqlcipher4_page1(derived_enc_key, salt, b"mac-sqlite-payload")

        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            db_dir = root / "db_storage"
            (db_dir / "session").mkdir(parents=True)
            (db_dir / "session" / "session.db").write_bytes(page1)
            state_dir = root / "state"
            keys_out = state_dir / "all_keys.json"

            # Step 1: Derive from passphrase & persist both passphrase and all_keys.json
            res1 = ce.extract_macos_db_keys(str(db_dir), keys_out, passphrase_hex=passphrase_hex)
            self.assertEqual(res1["source"], "pbkdf2_passphrase")
            self.assertEqual(res1["matched"], 1)
            self.assertEqual(res1["keys"]["session/session.db"]["enc_key"], derived_enc_key.hex())

            # Step 2: Second call hits cached_keys without needing root or PBKDF2
            res2 = ce.extract_macos_db_keys(str(db_dir), keys_out)
            self.assertEqual(res2["source"], "cached_keys")
            self.assertEqual(res2["matched"], 1)

            # Step 3: Add a new message shard -> automatically unlocks via saved passphrase (no sudo!)
            salt2 = b"mac-salt-7890abc"
            key2 = hashlib.pbkdf2_hmac("sha512", passphrase_bytes, salt2, 256000, dklen=ce.KEY_SZ)
            (db_dir / "message").mkdir(parents=True)
            (db_dir / "message" / "message_0.db").write_bytes(
                _make_encrypted_sqlcipher4_page1(key2, salt2, b"shard-0")
            )
            res3 = ce.extract_macos_db_keys(str(db_dir), keys_out)
            self.assertEqual(res3["source"], "pbkdf2_passphrase")
            self.assertEqual(res3["matched"], 2)

            # Metadata keys like `_db_dir` from wcdb-key-tool are cleanly stripped
            stripped = ce.strip_key_metadata({"_db_dir": "/tmp/foo", "session/session.db": {"enc_key": derived_enc_key.hex()}})
            self.assertNotIn("_db_dir", stripped)
            self.assertIn("session/session.db", stripped)

    def test_macos_kvcomm_v2_image_key_derivation(self) -> None:
        try:
            from PIL import Image

            buf = io.BytesIO()
            Image.new("RGB", (4, 4), (20, 180, 90)).save(buf, format="PNG")
            png_bytes = buf.getvalue()
        except ImportError:
            self.skipTest("Pillow not installed")

        code = 20261205
        wxid = "wxid_macdemo"
        aes_key = hashlib.md5(f"{code}{wxid}".encode("utf-8")).hexdigest()[:16].encode("ascii")
        xor_k = code & 0xFF
        pad_len = 16 - (len(png_bytes) % 16)
        enc_aes = AES.new(aes_key, AES.MODE_ECB).encrypt(png_bytes + bytes([pad_len]) * pad_len)
        v2_bytes = ce.V2_MAGIC + struct.pack("<II", len(png_bytes), 0) + b"\x00" + enc_aes

        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            acct = root / f"{wxid}_abcd"
            kv_dir = root / "kvcomm"
            acct.mkdir(parents=True)
            kv_dir.mkdir(parents=True)
            (kv_dir / f"key_{code}_net.statistic").write_bytes(b"")

            derived = ce.derive_v2_image_keys_from_kvcomm(wxid, v2_bytes, account_dir=acct)
            self.assertIsNotNone(derived)
            self.assertEqual(derived[0], aes_key.decode("ascii"))
            self.assertEqual(derived[1], xor_k)


class LinuxAndMultiAccountTests(unittest.TestCase):
    def test_linux_xdg_flatpak_and_multi_account_discovery(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            fake_home = Path(td)
            # Localized Chinese XDG_DOCUMENTS_DIR + Flatpak WeChat account
            cfg_dir = fake_home / ".config"
            cfg_dir.mkdir(parents=True)
            (cfg_dir / "user-dirs.dirs").write_text('XDG_DOCUMENTS_DIR="$HOME/文档"\n', encoding="utf-8")

            acct_work = fake_home / "文档" / "xwechat_files" / "wxid_work_1111"
            acct_personal = (
                fake_home / ".var" / "app" / "com.tencent.WeChat" / "xwechat_files" / "wxid_personal_2222"
            )
            (acct_work / "db_storage" / "session").mkdir(parents=True)
            (acct_personal / "db_storage" / "session").mkdir(parents=True)
            (acct_work / "db_storage" / "session" / "session.db").write_bytes(b"\x00" * 64)
            (acct_personal / "db_storage" / "session" / "session.db").write_bytes(b"\x00" * 64)
            os.utime(acct_work / "db_storage" / "session" / "session.db", (1700000100, 1700000100))
            os.utime(acct_personal / "db_storage" / "session" / "session.db", (1700000500, 1700000500))

            with (
                mock.patch.object(ce.sys, "platform", "linux"),
                mock.patch.object(ce, "_effective_user_home", return_value=fake_home),
                mock.patch.dict(os.environ, {"XDG_DOCUMENTS_DIR": ""}, clear=False),
            ):
                all_accts = ce.discover_all_wechat_account_dirs()
                self.assertEqual(len(all_accts), 2)
                self.assertEqual(all_accts[0]["account_id"], "wxid_personal_2222")
                self.assertEqual(all_accts[1]["account_id"], "wxid_work_1111")

                # Default picks newest
                self.assertEqual(ce.discover_wechat_account_dir(), acct_personal)
                # Explicit account pinning picks ONLY the requested account
                self.assertEqual(ce.discover_wechat_account_dir(account="wxid_work"), acct_work)
                self.assertEqual(ce.discover_wechat_account_dir(account="wxid_work_1111"), acct_work)
                self.assertIsNone(ce.discover_wechat_account_dir(account="wxid_nonexistent"))

    def test_multi_account_store_state_isolation_and_mcp_list_accounts(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            fake_home = Path(td)
            xroot = fake_home / "Documents" / "xwechat_files"
            acct1 = xroot / "wxid_alpha_aaaa"
            acct2 = xroot / "wxid_beta_bbbb"
            (acct1 / "db_storage" / "session").mkdir(parents=True)
            (acct2 / "db_storage" / "session").mkdir(parents=True)
            (acct1 / "db_storage" / "session" / "session.db").write_bytes(b"\x00" * 64)
            (acct2 / "db_storage" / "session" / "session.db").write_bytes(b"\x00" * 64)
            os.utime(acct1 / "db_storage" / "session" / "session.db", (1700000100, 1700000100))
            os.utime(acct2 / "db_storage" / "session" / "session.db", (1700000500, 1700000500))
            state_root = fake_home / "state"

            with (
                mock.patch.object(ce, "_candidate_xwechat_roots", return_value=[xroot]),
                mock.patch.object(ws, "extract_all_db_keys", side_effect=RuntimeError("offline")),
            ):
                store_alpha = ws.WeChatReadonlyStore(data_dir=state_root, account="wxid_alpha")
                store_beta = ws.WeChatReadonlyStore(data_dir=state_root, account="wxid_beta")
                self.assertEqual(store_alpha.account_dir, acct1)
                self.assertEqual(store_beta.account_dir, acct2)
                self.assertNotEqual(store_alpha.state_dir, store_beta.state_dir)
                self.assertTrue(str(store_alpha.state_dir).endswith("wxid_alpha_aaaa"))

                # Path confinement prevents reading files from account B when pinned to account A
                b_secret = acct2 / "secret.txt"
                b_secret.write_text("beta only", encoding="utf-8")
                with self.assertRaises(ValueError):
                    fr.validate_allowed_path(b_secret, store_alpha.allowed_file_roots())

                # MCP wechat_list_accounts works cleanly and marks active account
                srv = ms.WeChatMCPServer(data_dir=state_root, account="wxid_alpha")
                resp = srv.handle_request(
                    {"jsonrpc": "2.0", "id": 11, "method": "tools/call", "params": {"name": "wechat_list_accounts", "arguments": {}}}
                )
                body = json.loads(resp["result"]["content"][0]["text"])
                data = body["data"]
                self.assertEqual(data["active_account"], "wxid_alpha_aaaa")
                self.assertEqual(data["count"], 2)
                active_flags = {a["account_id"]: a["is_active"] for a in data["accounts"]}
                self.assertTrue(active_flags["wxid_alpha_aaaa"])
                self.assertFalse(active_flags["wxid_beta_bbbb"])

    def test_linux_proc_maps_and_gdb_passphrase_parser(self) -> None:
        sample_maps = "\n".join(
            [
                "55f000000000-55f000004000 r--p 00000000 08:01 123 /opt/wechat/wechat",
                "55f000004000-55f000100000 rw-p 00004000 08:01 123 [heap]",
                "7f0000000000-7f0000200000 r--p 00000000 08:01 456 /usr/share/fonts/noto.ttf",
                "7f0000200000-7f0000300000 rw-p 00000000 00:00 0",
                "7f0000300000-7f0000301000 rw-s 00000000 00:05 789 /dev/shm/foo",
                "7fff00000000-7fff00002000 r-xp 00000000 00:00 0 [vdso]",
            ]
        )
        regions = ce._parse_proc_maps(sample_maps)
        paths = [r[3] for r in regions]
        self.assertEqual(len(regions), 3)
        self.assertIn("/opt/wechat/wechat", paths)
        self.assertIn("[heap]", paths)
        self.assertIn("", paths)
        self.assertNotIn("/usr/share/fonts/noto.ttf", paths)
        self.assertNotIn("[vdso]", paths)

        gdb_out = (
            "0x7f1234560000:\t0x0a\t0x0b\t0x0c\t0x0d\t0x0e\t0x0f\t0x10\t0x11\n"
            "0x7f1234560008:\t0x12\t0x13\t0x14\t0x15\t0x16\t0x17\t0x18\t0x19\n"
            "0x7f1234560010:\t0x1a\t0x1b\t0x1c\t0x1d\t0x1e\t0x1f\t0x20\t0x21\n"
            "0x7f1234560018:\t0x22\t0x23\t0x24\t0x25\t0x26\t0x27\t0x28\t0x29\n"
        )
        parsed = ce.parse_gdb_passphrase(gdb_out)
        self.assertEqual(
            parsed,
            "0a0b0c0d0e0f101112131415161718191a1b1c1d1e1f20212223242526272829",
        )

    def test_linux_pbkdf2_passphrase_derivation_and_new_shard_unlock(self) -> None:
        passphrase_bytes = bytes(range(20, 52))
        passphrase_hex = passphrase_bytes.hex()
        salt1 = b"lin-salt-0123456"
        key1 = hashlib.pbkdf2_hmac("sha512", passphrase_bytes, salt1, 256000, dklen=ce.KEY_SZ)
        page1 = _make_encrypted_sqlcipher4_page1(key1, salt1, b"linux-sqlite-payload")

        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            db_dir = root / "db_storage"
            (db_dir / "session").mkdir(parents=True)
            (db_dir / "session" / "session.db").write_bytes(page1)
            keys_out = root / "state" / "all_keys.json"

            res1 = ce.extract_linux_db_keys(str(db_dir), keys_out, passphrase_hex=passphrase_hex)
            self.assertEqual(res1["source"], "pbkdf2_passphrase")
            self.assertEqual(res1["matched"], 1)
            self.assertEqual(res1["keys"]["session/session.db"]["enc_key"], key1.hex())

            res2 = ce.extract_linux_db_keys(str(db_dir), keys_out)
            self.assertEqual(res2["source"], "cached_keys")

            # Add new message shard -> unlocks offline automatically via saved linux_passphrase.json!
            salt2 = b"lin-salt-7890abc"
            key2 = hashlib.pbkdf2_hmac("sha512", passphrase_bytes, salt2, 256000, dklen=ce.KEY_SZ)
            (db_dir / "message").mkdir(parents=True)
            (db_dir / "message" / "message_0.db").write_bytes(
                _make_encrypted_sqlcipher4_page1(key2, salt2, b"linux-shard-0")
            )
            res3 = ce.extract_linux_db_keys(str(db_dir), keys_out)
            self.assertEqual(res3["source"], "pbkdf2_passphrase")
            self.assertEqual(res3["matched"], 2)

    @unittest.skipUnless(sys.platform.startswith("linux"), "Live /proc + process_vm_readv scan runs on Linux")
    def test_linux_live_proc_memory_scan_both_strategies(self) -> None:
        # Strategy 1: x'<64hex><32salt>' literal in live Linux child process memory
        key_lit = bytes(range(30, 62))
        salt_lit = b"live-lit-salt-01"
        page_lit = _make_encrypted_sqlcipher4_page1(key_lit, salt_lit, b"live-lit-db")

        # Strategy 2: raw 32-byte key adjacent to 16-byte salt in child heap
        key_raw = bytes(range(70, 102))
        salt_raw = b"live-raw-salt-02"
        page_raw = _make_encrypted_sqlcipher4_page1(key_raw, salt_raw, b"live-raw-db")

        child_code = (
            "import sys, time\n"
            f"lit = b\"PRAGMA key = \\\"x'{key_lit.hex()}{salt_lit.hex()}'\\\";\"\n"
            f"raw_struct = bytes.fromhex('{key_raw.hex()}') + b'\\x00'*16 + bytes.fromhex('{salt_raw.hex()}')\n"
            "print('READY', flush=True)\n"
            "time.sleep(15)\n"
            "print(len(lit), len(raw_struct))\n"
        )

        with tempfile.TemporaryDirectory() as td:
            db_dir = Path(td) / "db_storage"
            (db_dir / "session").mkdir(parents=True)
            (db_dir / "contact").mkdir(parents=True)
            (db_dir / "session" / "session.db").write_bytes(page_lit)
            (db_dir / "contact" / "contact.db").write_bytes(page_raw)
            db_files, salt_to_dbs = ce.collect_db_files(str(db_dir))

            proc = subprocess.Popen(
                [sys.executable, "-c", child_code],
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                text=True,
            )
            try:
                assert proc.stdout is not None
                ready = proc.stdout.readline().strip()
                self.assertEqual(ready, "READY")
                found = ce.scan_linux_memory_keys(db_files, salt_to_dbs, pids_override=[proc.pid])
                self.assertEqual(found.get(salt_lit.hex()), key_lit.hex())
                self.assertEqual(found.get(salt_raw.hex()), key_raw.hex())
            finally:
                proc.terminate()
                try:
                    proc.wait(timeout=3)
                except Exception:
                    proc.kill()
                if proc.stdout is not None:
                    proc.stdout.close()
                if proc.stderr is not None:
                    proc.stderr.close()

    @unittest.skipUnless(sys.platform.startswith("linux"), "POSIX 0600 & Linux setup CLI test runs on Linux")
    def test_linux_setup_keys_cli_import_and_0600_permissions(self) -> None:
        passphrase_bytes = bytes(range(40, 72))
        salt = b"cli-lin-salt-001"
        enc_key = hashlib.pbkdf2_hmac("sha512", passphrase_bytes, salt, 256000, dklen=ce.KEY_SZ)
        page1 = _make_encrypted_sqlcipher4_page1(enc_key, salt, b"cli-linux-db")

        script = Path(__file__).resolve().parent.parent / "scripts" / "linux_setup_keys.py"
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            acct = root / "xwechat_files" / "wxid_cli_abcd"
            (acct / "db_storage" / "session").mkdir(parents=True)
            (acct / "db_storage" / "session" / "session.db").write_bytes(page1)
            ph_file = root / "in_passphrase.json"
            ph_file.write_text(json.dumps({"passphrase": passphrase_bytes.hex()}), encoding="utf-8")
            state_dir = root / "state"

            r = subprocess.run(
                [
                    sys.executable,
                    str(script),
                    "--account-dir",
                    str(acct),
                    "--state-dir",
                    str(state_dir),
                    "--import-passphrase-file",
                    str(ph_file),
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(r.returncode, 0, msg=r.stderr + r.stdout)
            # Never print raw keys or passphrase!
            self.assertNotIn(passphrase_bytes.hex(), r.stdout + r.stderr)
            self.assertNotIn(enc_key.hex(), r.stdout + r.stderr)

            keys_file = state_dir / "all_keys.json"
            saved_ph = state_dir / "linux_passphrase.json"
            self.assertTrue(keys_file.is_file())
            self.assertTrue(saved_ph.is_file())
            self.assertEqual(keys_file.stat().st_mode & 0o777, 0o600)
            self.assertEqual(saved_ph.stat().st_mode & 0o777, 0o600)


if __name__ == "__main__":
    unittest.main()
