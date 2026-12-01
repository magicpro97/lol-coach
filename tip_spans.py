"""Split a tip into display parts so the overlay can highlight the things a tip talks about.

parts(text) -> [[segment, kind_or_None], ...]; concatenating the segments gives back `text`
exactly (the spoken text is never changed). kind: "item" | "champion" | "objective" | "spell".

Lexicon: Data Dragon vi_VN item names (item_names cache), champion names en+vi from the
draft_coach championFull cache, champions seen in the current game (add_game), objectives and
summoner spells (fixed lists below), and abilities of the champions in the current game.
Matching is case-sensitive, longest name first, on word boundaries. No network here: only
caches already on disk are read (item_names may fetch once, as it already does for the coach).
"""
from __future__ import annotations

import json
import re
import threading
from pathlib import Path

CHAMP_DIR = Path.home() / "lol_coach_logs" / "draft"

OBJECTIVES = [
    "Rồng Ngàn Tuổi", "Linh Hồn Rồng", "Rồng Lửa", "Rồng Nước", "Rồng Đất", "Rồng Gió", "Rồng Công Nghệ",
    "Rồng Hóa Kỹ", "Rồng", "Baron Nashor", "Baron", "Sứ Giả Khe Nứt", "Sứ Giả", "Bọ Hư Không",
    "Nhà Chính", "nhà chính", "Nhà Lính", "nhà lính", "trụ", "Trụ", "Bùa Xanh", "Bùa Đỏ", "bùa xanh", "bùa đỏ",
    "Cua Kỳ Cục",
]
SUMMONER_SPELLS = [
    "Tốc Biến", "Trừng Phạt", "Thiêu Đốt", "Hồi Máu", "Kiệt Sức", "Dịch Chuyển", "Lá Chắn", "Thanh Tẩy",
    "Tốc Hành", "Ném Tuyết", "Flash", "Smite", "Ignite", "Exhaust", "Teleport", "Cleanse", "Ghost",
]
KINDS = ("item", "champion", "objective", "spell")

_lock = threading.Lock()
_lex: dict[str, str] = {}          # name -> kind
_champ_spells: dict[str, list[str]] = {}  # champion name (en or vi) -> ability names (vi)
_rx: re.Pattern | None = None
_loaded = False


def _add(name: str, kind: str) -> None:
    name = (name or "").strip()
    if len(name) < 3 or name in _lex:
        return
    _lex[name] = kind


def _load() -> None:
    global _loaded
    if _loaded:
        return
    _loaded = True
    for n in OBJECTIVES:
        _add(n, "objective")
    for n in SUMMONER_SPELLS:
        _add(n, "spell")
    try:
        import item_names
        item_names.ensure_loaded()
        for n in set((item_names._names or {}).values()) | set(item_names.FALLBACK_VI.values()):
            if len(n) >= 4:
                _add(n, "item")
    except Exception:
        pass
    try:
        files = sorted(CHAMP_DIR.glob("ddragon_championFull_*.json"), key=lambda p: p.name, reverse=True)
        en = next((p for p in files if "_vi_VN" not in p.name), None)
        vi = next((p for p in files if "_vi_VN" in p.name), None)
        vi_data = json.loads(vi.read_text(encoding="utf-8")).get("data", {}) if vi else {}
        en_data = json.loads(en.read_text(encoding="utf-8")).get("data", {}) if en else {}
        for key in set(vi_data) | set(en_data):
            v, e = vi_data.get(key, {}), en_data.get(key, {})
            spells = [s.get("name", "") for s in v.get("spells", [])] + [v.get("passive", {}).get("name", "")]
            # "Sóng Âm / Vô Ảnh Cước": each half is its own name
            spells = [p.strip() for s in spells for p in s.split("/") if len(p.strip()) >= 4]
            for name in {v.get("name"), e.get("name"), key}:
                if name:
                    _champ_spells[name] = spells
                    _champ_spells[name.lower()] = spells
                    _add(name, "champion")
    except Exception:
        pass


def _compile() -> re.Pattern:
    global _rx
    if _rx is None:
        names = sorted(_lex, key=len, reverse=True)
        _rx = re.compile(r"(?<!\w)(" + "|".join(re.escape(n) for n in names) + r")(?!\w)") if names else re.compile(r"(?!x)x")
    return _rx


def add_game(data: dict) -> None:
    """Add the current game's champion names and their abilities (call once per game)."""
    global _rx
    with _lock:
        _load()
        for p in (data or {}).get("allPlayers") or []:
            name = p.get("championName") or ""
            _add(name, "champion")
            for s in _champ_spells.get(name) or _champ_spells.get(name.lower()) or []:
                _add(s, "spell")
        _rx = None


def parts(text: str) -> list[list]:
    with _lock:
        _load()
        rx = _compile()
        out: list[list] = []
        pos = 0
        for m in rx.finditer(text):
            if m.start() > pos:
                out.append([text[pos:m.start()], None])
            out.append([m.group(0), _lex.get(m.group(0))])
            pos = m.end()
        if pos < len(text) or not out:
            out.append([text[pos:], None])
        return out
