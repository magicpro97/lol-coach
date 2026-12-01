"""Vietnamese item names by item ID, from Riot Data Dragon vi_VN item.json.

Cache: ~/lol_coach_logs/items/ddragon_item_<ver>_vi_VN.json (same idea as draft_coach's championFull
cache). At first use the latest version is read from api/versions.json; a cache file for that version
is used as is, otherwise it is downloaded. Offline: the newest cached version is used.
Only an ID missing from vi_VN falls back to FALLBACK_VI below, and that is logged.
"""
from __future__ import annotations

import json
import re
import sys
import threading
import urllib.error
import urllib.request
from pathlib import Path

from logutil import log as _ulog

DDRAGON = "https://ddragon.leagueoflegends.com"
CACHE_DIR = Path.home() / "lol_coach_logs" / "items"

# Last-resort names (copied from Data Dragon 16.23.1 vi_VN), used only for an ID absent from vi_VN.
FALLBACK_VI = {
    2055: "Mắt Kiểm Soát", 3340: "Mắt Xanh", 3364: "Máy Quét Oracle",
    3865: "Bản Đồ Thế Giới", 3866: "La Bàn Cổ Ngữ", 3867: "Kho Báu Cửu Giới",
    3011: "Bình Thải Hóa Dược", 3107: "Dây Chuyền Chuộc Tội", 3222: "Chuông Bảo Hộ Mikael",
    3504: "Lư Hương Sôi Sục", 6617: "Bùa Nguyệt Thạch", 3050: "Tụ Bão Zeke", 3109: "Lời Thề Hiệp Sĩ",
    3190: "Dây Chuyền Iron Solari", 3002: "Hành Trang Thám Hiểm", 3157: "Đồng Hồ Cát Zhonya",
    4005: "Trát Lệnh Đế Vương", 6653: "Mặt Nạ Đọa Đày Liandry",
}

_lock = threading.Lock()
_names: dict[int, str] | None = None
_version: str | None = None
_logged: set[int] = set()


def _log(msg: str) -> None:
    _ulog(f"[item_names] {msg}", file=sys.stderr)


def _get_json(url: str, timeout: float = 8.0):
    with urllib.request.urlopen(urllib.request.Request(url, method="GET"), timeout=timeout) as resp:
        return json.loads(resp.read().decode("utf-8"))


def _ver_key(p: Path) -> tuple[int, ...]:
    m = re.search(r"_(\d+)\.(\d+)\.(\d+)_vi_VN", p.name)
    return tuple(int(x) for x in m.groups()) if m else (0, 0, 0)


def _parse(raw: dict) -> dict[int, str]:
    return {int(k): v["name"] for k, v in (raw.get("data") or {}).items() if k.isdigit() and v.get("name")}


def _load(folder: Path) -> tuple[dict[int, str], str | None]:
    ver = None
    try:
        ver = _get_json(f"{DDRAGON}/api/versions.json")[0]
    except (OSError, ValueError, IndexError, urllib.error.URLError) as e:
        _log(f"không đọc được versions.json ({e}), dùng cache cũ nếu có")
    if ver:
        path = folder / f"ddragon_item_{ver}_vi_VN.json"
        try:
            return _parse(json.loads(path.read_text(encoding="utf-8"))), ver
        except (OSError, ValueError):
            pass
        try:
            raw = _get_json(f"{DDRAGON}/cdn/{ver}/data/vi_VN/item.json", timeout=15.0)
            names = _parse(raw)
            if names:
                folder.mkdir(parents=True, exist_ok=True)
                path.write_text(json.dumps(raw, ensure_ascii=False), encoding="utf-8")
                _log(f"đã tải tên đồ vi_VN bản {ver} ({len(names)} món)")
                return names, ver
        except (OSError, ValueError, urllib.error.URLError) as e:
            _log(f"tải item.json vi_VN bản {ver} lỗi ({e}), dùng cache cũ nếu có")
    try:
        files = sorted(folder.glob("ddragon_item_*_vi_VN.json"), key=_ver_key, reverse=True)
    except OSError:
        files = []
    for p in files:
        try:
            names = _parse(json.loads(p.read_text(encoding="utf-8")))
        except (OSError, ValueError):
            continue
        if names:
            return names, ".".join(str(x) for x in _ver_key(p))
    _log("không có dữ liệu vi_VN item.json (mạng và cache đều không có), mọi tên đồ dùng bảng dự phòng")
    return {}, None


def ensure_loaded(folder: Path | None = None) -> str | None:
    """Load once; returns the Data Dragon version in use (None = no vi_VN data)."""
    global _names, _version
    with _lock:
        if _names is None:
            _names, _version = _load(folder or CACHE_DIR)
    return _version


def item_name(item_id: int) -> str:
    ensure_loaded()
    iid = int(item_id)
    name = (_names or {}).get(iid)
    if name:
        return name
    fb = FALLBACK_VI.get(iid, f"món #{iid}")
    if iid not in _logged:
        _logged.add(iid)
        _log(f"ID {iid} không có trong vi_VN item.json bản {_version}, dùng tên dự phòng '{fb}'")
    return fb
