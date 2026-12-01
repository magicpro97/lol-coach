"""ARAM: Mayhem augment advisor for lol_coach.py (stdlib only, Windows 10).

What it does
  Reads the augment cards on offer (Windows built-in OCR of the owner's own screen, or typed names),
  ranks them for the champion being played and the augments already picked this game, and says the
  ranking as information. It never clicks, never reads game memory, never injects anything.

Data (cached in ~/lol_coach_logs/mayhem/, read from disk at start-up, refreshed in the background)
  store/          mayhem_store.py: augments from CommunityDragon cherry-augments en_US + vi_VN (id, names,
                  rarity) limited to the KIWI pool, real Mayhem win/pick rates per champion and per augment on
                  each champion from ARAMKit (aramkit.com, credited), tiers S+/S/A/B computed from those numbers
                  (mayhem_store.TIER_*), Data Dragon item stats. Re-downloaded only when the Data Dragon patch or
                  the ARAMKit data build changes (ETag / If-None-Match); a network error keeps the cache.
  augments.json   LEGACY (`--update-data-legacy`, 85 MB): built from CommunityDragon game files:
                  game/maps/modespecificdata/kiwi.bin.json (AugmentData: id, rarity, ability flag, tags),
                  plugins/rcp-be-lol-game-data/global/default/v1/augment-lists.json (modeName KIWI = Mayhem pool),
                  game/{en_us,vi_vn}/data/menu/en_us/lol.stringtable.json (names + descriptions).
                  "KIWI" is the internal name of ARAM: Mayhem. cdragon/arena/en_us.json is Arena (CHERRY) only.
  champion_<ver>_en_US.json, champs/<Id>.json   Data Dragon (class tags, attack range, spell texts).
  tierlist.json   OPTIONAL, you drop it in. Format:
                  {"source": "where the numbers come from",
                   "augments": {"<augment id or English/Vietnamese name>":
                                {"tier": "S|A|B|C|D", "winrate": 0.531,
                                 "champions": {"Jinx": 0.56}}}}
                  Any field may be missing. If present it adds a bonus and the advice says so.
  current_game.json  picks and offers of the running game (reset on a new game).
  last_advice.txt    the last advice text.

Scoring is a transparent heuristic from augment text against a champion profile, plus a bonus from the
real per-champion tier when ARAMKit numbers are cached. Confirmed augments (overlay cmd "pick" 1-3, key 1-4,
--chose) drive combos and the build advice (mayhem_build.py: enemy real items, boots, elixir).

CLI
  python aram_mayhem.py --update-data            check + download the store now (small files, ETag)
  python aram_mayhem.py --update-data-legacy     old full build of augments.json from kiwi.bin (about 85 MB)
  python aram_mayhem.py --dump                   save one Live Client allgamedata JSON to the mayhem dir
  python aram_mayhem.py --calibrate              screenshot with the OCR region and read lines drawn
  python aram_mayhem.py --ocr                    read the cards on screen now and advise
  python aram_mayhem.py --pick "a; b; c" [--champ Jinx]   advise on typed card names
  python aram_mayhem.py --chose 2 | --chose "name"        record which card you took
  python aram_mayhem.py --status | --reset | --interactive | --demo
"""
from __future__ import annotations

import difflib
import json
import os
import re
import ssl
import subprocess
import sys
import tempfile
import threading
import time
import unicodedata
import urllib.request
from pathlib import Path

from logutil import log
import mayhem_build as mb
import mayhem_store as ms
from tip_selector import TipSelector

MAYHEM_DIR = Path.home() / "lol_coach_logs" / "mayhem"
AUG_DB_NAME, TIER_NAME = "augments.json", "tierlist.json"
STATE_NAME, ADVICE_NAME = "current_game.json", "last_advice.txt"
CDRAGON = "https://raw.communitydragon.org/latest"
DDRAGON = "https://ddragon.leagueoflegends.com"
API_URL = "https://127.0.0.1:2999/liveclientdata/allgamedata"

ARAM_MAP = 12
# "ARAM" for classic ARAM; Mayhem is "KIWI" in game files. No public source documents the Live Client value
# (Mayhem Oracle and aramgg_client detect Mayhem through the LCU queue id 2400 / gameflow instead).
# Seen with --dump in one live game on 2026-11-30 (patch 16.23): gameData.gameMode "KIWI", mapNumber 12, no
# augment field anywhere in allgamedata. Riot may rename the rotating mode: if --dump shows another value,
# add it WITHOUT editing code:
#   env  LOL_COACH_MAYHEM_MODES=KIWI,OTHER     or   ~/lol_coach_logs/mayhem/config.json {"mayhem_modes": [...]}
MODES_ENV = "LOL_COACH_MAYHEM_MODES"
CONFIG_NAME = "config.json"


def _load_mayhem_modes(base: Path = MAYHEM_DIR) -> set[str]:
    modes = {"KIWI"}
    env = os.environ.get(MODES_ENV, "")
    if env.strip():
        modes = {m.strip().upper() for m in env.split(",") if m.strip()}
    else:
        try:
            cfg = json.loads((base / CONFIG_NAME).read_text(encoding="utf-8"))
            extra = cfg.get("mayhem_modes") if isinstance(cfg, dict) else None
            if isinstance(extra, list) and extra:
                modes = {str(m).strip().upper() for m in extra if str(m).strip()}
        except (OSError, ValueError):
            pass
    return modes - {"ARAM", "CLASSIC"}  # classic ARAM / SR can never turn on auto OCR


ARAM_MODES = {"ARAM", "KIWI"}
# Riot support page / guides: first pick at game start (champions start at level 3), then levels 7, 11, 15.
# Some sources read it as start + 3/7/11/15. UNVERIFIED in a live game; tune here.
AUG_LEVELS = (3, 7, 11, 15)
# ---- OCR trigger rule (owner): OCR runs ONLY when
#   (a) the player presses the overlay OCR button (read_screen), or
#   (b) the game is ARAM Mayhem AND the player's level equals an AUG_LEVELS milestone not read yet.
# Never in SR, never in classic ARAM, never between milestones, never again after a milestone is done.
# (b) is a short burst per milestone, then nothing until the next milestone.
MAYHEM_MODES = _load_mayhem_modes()  # gameData.gameMode values that mean Mayhem (default {"KIWI"}, seen live)
ARAM_MODES |= MAYHEM_MODES
AUTO_OCR_MAX_TRIES = 6  # OCR runs per milestone burst
AUTO_OCR_GAP_SEC = 1.5  # min seconds between the starts of two runs in a burst
AUTO_OCR_WINDOW_SEC = 25.0  # stop the burst this long after the milestone level was reached
AUTO_OCR_MIN_CARDS = 3  # cards that must be read to call a milestone done
OCR_TIMEOUT_SEC = 10.0  # hard limit for one OCR run (the PowerShell child is killed after this)
# OCR region, fractions of the primary screen (x0, y0, x1, y1). Covers the card row incl. titles.
# Default is a GUESS for 16:9; run --calibrate on the owner's screen and adjust.
OCR_REGION = (0.10, 0.30, 0.90, 0.50)  # title band (hexsight): titles sit ~33-52% of game height
OCR_SCALE = 2.0  # upscale crop before OCR; small fonts read much better
OCR_LANG = "vi"  # preferred OCR language; falls back to the user profile language, then en-US
OCR_MATCH_MIN = ms.MATCH_MIN  # similarity needed to accept an OCR line as an augment title (mayhem_store.MATCH_*)
TYPED_MATCH_MIN = 0.80  # typed names (--pick, 't' key): a little looser than OCR
TIER_BONUS = {"S+": 3.0, "S": 2.0, "A": 0.5, "B": -1.0}  # score bonus from the real per-champion tier
BUILD_EVAL_SEC = 5.0  # min game seconds between two build-advice evaluations
PICK_MAX = 3  # overlay "pick" command: card index 1..PICK_MAX
OCR_LOG_MAX_CHARS, OCR_LOG_MAX_LINES = 40, 8  # unmatched title-like lines logged per failed read
OCR_COLUMN_GAP = 0.07  # two titles closer than this (fraction of width) are the same card
SPEAK_LANG = "vi"  # name language in speech when the read language is unknown

_SSL = ssl.create_default_context()
_SSL.check_hostname = False
_SSL.verify_mode = ssl.CERT_NONE

# ---------------------------------------------------------------------------
# text helpers
# ---------------------------------------------------------------------------


def fold(s: str) -> str:
    """lowercase, strip diacritics (Vietnamese too), keep letters/digits/spaces."""
    s = (s or "").replace("đ", "d").replace("Đ", "D")
    s = unicodedata.normalize("NFKD", s)
    s = "".join(ch for ch in s if not unicodedata.combining(ch))
    s = re.sub(r"[^a-z0-9]+", " ", s.lower())
    return " ".join(s.split())


def _levenshtein(a: str, b: str) -> int:
    if a == b:
        return 0
    if not a:
        return len(b)
    if not b:
        return len(a)
    prev = list(range(len(b) + 1))
    for i, ca in enumerate(a, 1):
        cur = [i]
        for j, cb in enumerate(b, 1):
            cost = 0 if ca == cb else 1
            cur.append(min(prev[j] + 1, cur[j - 1] + 1, prev[j - 1] + cost))
        prev = cur
    return prev[-1]


def shape(s: str) -> str:
    """fold plus OCR confusion mapping (hexsight): l/1/j/!->i, m->n, q->c, 0->o, 5->s."""
    s = (s or "").replace("€", "c").replace("¢", "c").replace("$", "s").replace("#", "s")
    f = fold(s).replace(" ", "")
    return "".join({"l": "i", "1": "i", "j": "i", "!": "i", "|": "i",
                    "m": "n", "q": "c", "0": "o", "5": "s"}.get(c, c) for c in f)


def clean_desc(s: str) -> str:
    s = s or ""
    s = re.sub(r"\{\{\s*Item_Keyword_OnHit\s*\}\}", "On-Hit", s, flags=re.I)
    s = re.sub(r"\{\{\s*SpellName\s*\}\}", "the chosen ability", s, flags=re.I)
    s = re.sub(r"\{\{[^}]*\}\}", "", s)
    s = re.sub(r"<br\s*/?>", " ", s, flags=re.I)
    s = re.sub(r"<[^>]+>", "", s)
    s = re.sub(r"%i:[^%]*%", "", s)
    s = re.sub(r"@[^@]*@", "X", s)
    return " ".join(s.split())


def _get(url: str, timeout: float = 60.0) -> bytes:
    req = urllib.request.Request(url, headers={"User-Agent": "lol-coach-mayhem/1.0"})
    with urllib.request.urlopen(req, timeout=timeout) as r:
        return r.read()


def _load_json(path: Path) -> object | None:
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return None


def _save_json(path: Path, obj: object) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_suffix(path.suffix + ".tmp")
    tmp.write_text(json.dumps(obj, ensure_ascii=False, indent=1), encoding="utf-8")
    os.replace(tmp, path)


# ---------------------------------------------------------------------------
# augment data
# ---------------------------------------------------------------------------

# Riot's own mAugmentTags bitmask in kiwi.bin. Only bits whose meaning is clear from the augments carrying
# them are used (inferred, not documented by Riot). 2/4/8 look like AP/AD/mana but are inconsistent: ignored.
RIOT_TAG_BITS = {16: "req_cc", 32: "req_dash", 64: "summoner", 1024: "ult", 2048: "healshield", 4096: "ally"}

# Keyword table: tag -> regexes on the English name + cleaned description (case-insensitive).
# This is the whole "augment profile"; edit freely.
KEYWORDS: dict[str, tuple[str, ...]] = {
    "ap": (r"ability power", r"\bAP\b", r"deathcap", r"zhonya", r"stormsurge", r"needlessly large rod"),
    "ad": (r"attack damage", r"lethality", r"infinity edge", r"collector", r"hydra", r"sundered sky", r"sheen"),
    "adaptive": (r"adaptive force",),
    "as": (r"attack speed", r"lethal tempo"),
    "crit": (r"critical strike", r"crit chance", r"critically strike", r"\bcrit\b"),
    "onhit": (r"on-hit", r"on hit"),
    "auto": (r"your attacks", r"basic attack", r"\battacks? (?:deal|fire|shoot|grant|apply|stack|bounce)", r"every (?:third|4th)"),
    "ability": (r"your abilities", r"ability damage", r"abilities that damage", r"spell hits", r"casting an ability",
                r"after casting", r"the chosen ability", r"damaging ability"),
    "ah": (r"ability haste", r"cooldown reduction", r"refund", r"reduce the cooldown", r"resets? the cooldown"),
    "ult": (r"ultimate",),
    "mana": (r"\bmana\b",),
    "tank": (r"max health", r"\bhealth\b", r"armor", r"magic resist", r"damage reduction", r"heartsteel", r"sunfire",
             r"hollow radiance", r"critically defend", r"aftershock", r"glacial"),
    "healshield": (r"heal and shield power", r"heals? and shields?", r"healing and shielding", r"\bshield(?:s|ing)?\b", r"\bheal(?:s|ing|ed)?\b"),
    "heal_self": (r"omnivamp", r"life ?steal", r"heals? you", r"restores? health", r"regenerat"),
    "ally": (r"\ball(?:y|ies|ied)\b",),
    "cc": (r"\bslow", r"stun", r"knock", r"immobiliz", r"fear", r"taunt", r"charm", r"polymorph", r"root"),
    "mobility": (r"movement speed", r"move speed", r"\bghost\b", r"\bdash\b", r"slow resist"),
    "range": (r"attack range",),
    "pen": (r"penetration", r"lethality", r"shred"),
    "burn": (r"\bburn", r"damage over time"),
    "true": (r"true damage",),
    "economy": (r"\bgold\b", r"stat anvil"),
    "stacking": (r"permanently", r"infinitely stacking", r"\bstacks?\b", r"quest"),
    "snowball": (r"takedown", r"on kill", r"executing"),
    "summoner": (r"summoner spell", r"\bflash\b", r"snowball"),
    "pets": (r"summons?\b",),
    "random": (r"\brandom\b", r"transmute"),
    "poke": (r"snipe", r"max range", r"max attack range", r"distance traveled"),
    "lessdmg": (r"less damage", r"cannot use your ultimate", r"reduce max health"),
}
# requirements: tag -> champion trait that must be present (else a penalty)
REQUIREMENTS: dict[str, tuple[str, tuple[str, ...]]] = {
    "req_dash": ("dash", (r"dash, (?:leap, )?blink", r"after (?:using )?a dash", r"dash or blink", r"dash, blink, or teleport")),
    "req_cc": ("cc", (r"immobiliz(?:e|ing) or ground", r"when you immobilize", r"immobilizing an enemy")),
    "req_pets": ("pets", (r"your summons",)),
    "req_spin": ("spin", (r"spin abilities",)),
    "req_mana": ("mana", (r"your mana costs", r"of the mana you spend", r"mana from your items", r"half of your mana",
                          r"based on your max mana")),
    "req_ally": ("ally_support", (r"heal(?:ing|s)? (?:or|and) shield(?:ing)? (?:your |allied |an )?all", r"buffing, healing",
                                  r"shielding an ally", r"used on an ally")),
    "req_channel": ("channel", (r"channeling",)),
    "req_stealth": ("stealth", (r"exiting stealth",)),
}

TAG_VI = {
    "ap": "tăng sức mạnh phép", "ad": "tăng sức mạnh công kích", "adaptive": "tăng sức mạnh thích ứng",
    "as": "tăng tốc đánh", "crit": "tăng chí mạng", "onhit": "cộng hưởng hiệu ứng đòn đánh",
    "auto": "dựa vào đòn đánh thường", "ability": "dựa vào kỹ năng", "ah": "giảm hồi chiêu",
    "ult": "dựa vào chiêu cuối", "mana": "liên quan năng lượng", "tank": "tăng chống chịu",
    "healshield": "tăng hồi máu và lá chắn", "heal_self": "hút máu, tự hồi máu", "ally": "buff đồng minh",
    "cc": "thêm khống chế", "mobility": "tăng cơ động", "range": "tăng tầm đánh", "pen": "xuyên kháng",
    "burn": "gây đốt theo thời gian", "true": "sát thương chuẩn", "economy": "thêm vàng hoặc chỉ số",
    "stacking": "cộng dồn về cuối trận", "snowball": "mạnh lên khi hạ gục", "summoner": "là phép bổ trợ",
    "pets": "tăng sức mạnh linh thú", "random": "ngẫu nhiên", "poke": "cấu rỉa tầm xa",
    "lessdmg": "đổi lấy giảm sát thương",
}
REQ_VI = {"dash": "kỹ năng lướt", "cc": "kỹ năng khống chế", "pets": "linh thú", "spin": "kỹ năng xoay",
          "mana": "năng lượng mana", "ally_support": "kỹ năng hồi máu hoặc khiên cho đồng minh",
          "channel": "kỹ năng vận sức", "stealth": "tàng hình"}
RARITY_VI = {0: "Bạc", 1: "Vàng", 2: "Kim Cương"}  # Silver / Gold / Prismatic
# very short Vietnamese labels for the overlay / log (2-3 per augment, most telling first)
TAG_SHORT_VI = {
    "ap": "phép", "ad": "công", "adaptive": "thích ứng", "as": "tốc đánh", "crit": "chí mạng", "onhit": "on-hit",
    "ability": "kỹ năng", "ah": "hồi chiêu", "ult": "chiêu cuối", "tank": "chống chịu", "healshield": "hồi/khiên",
    "heal_self": "hút máu", "ally": "buff đồng đội", "cc": "khống chế", "mobility": "cơ động", "range": "tầm đánh",
    "pen": "xuyên kháng", "burn": "đốt", "true": "chuẩn", "economy": "vàng", "stacking": "cộng dồn",
    "snowball": "hạ gục", "summoner": "phép bổ trợ", "pets": "linh thú", "random": "ngẫu nhiên", "poke": "cấu rỉa",
    "auto": "đánh thường", "mana": "năng lượng", "lessdmg": "giảm sát thương",
}
TAG_SHORT_ORDER = ("tank", "ap", "ad", "crit", "onhit", "as", "healshield", "ally", "heal_self", "ah", "ult", "pen",
                   "burn", "true", "cc", "mobility", "poke", "pets", "stacking", "snowball", "economy", "summoner",
                   "adaptive", "ability", "auto", "range", "mana", "random", "lessdmg")


def short_tags_vi(aug: dict, n: int = 3) -> str:
    tags = aug.get("tags") or set()
    return ", ".join([TAG_SHORT_VI[t] for t in TAG_SHORT_ORDER if t in tags][:n])

DB_CACHE: dict[str, object] = {}


def tag_augment(name_en: str, desc_en: str, riot_mask: int = 0, ability_aug: bool = False) -> tuple[set[str], set[str]]:
    """-> (tags, requirement tags). Pure function of the text, documented by KEYWORDS/REQUIREMENTS."""
    text = f"{name_en}. {desc_en}"
    tags = {t for t, pats in KEYWORDS.items() if any(re.search(p, text, re.I) for p in pats)}
    reqs = {r for r, (_, pats) in REQUIREMENTS.items() if any(re.search(p, text, re.I) for p in pats)}
    for bit, t in RIOT_TAG_BITS.items():
        if riot_mask & bit:
            (reqs if t.startswith("req_") else tags).add(t)
    if ability_aug:
        tags.add("ability")
    if "ap" in tags and re.search(r"convert ability power to", text, re.I):
        tags.discard("ap")  # escAPADe: AP -> AD
    if "ad" in tags and re.search(r"convert bonus attack damage to ability power", text, re.I):
        tags.discard("ad")
    if "req_ally" in reqs:
        tags.add("ally")
    if "heal_self" in tags and "healshield" in tags and not re.search(r"heal and shield power|heals? and shields?", text, re.I):
        tags.discard("healshield")  # "heals you" alone is sustain, not heal/shield power
    return tags, reqs


def build_augment_db(raw_dir: Path) -> dict:
    """Build the compact augment DB from the four raw CommunityDragon files in raw_dir."""
    kiwi = json.loads((raw_dir / "kiwi.bin.json").read_text(encoding="utf-8"))
    lists = json.loads((raw_dir / "augment-lists.json").read_text(encoding="utf-8"))
    en = json.loads((raw_dir / "st_en_us.json").read_text(encoding="utf-8"))["entries"]
    vi = json.loads((raw_dir / "st_vi_vn.json").read_text(encoding="utf-8"))["entries"]
    modes: dict[str, list[str]] = {}
    for lst in lists:
        if str(lst.get("modeName", "")).startswith("KIWI"):
            for path in lst.get("augmentList", []):
                modes.setdefault(path, []).append(lst["modeName"])
    out = []
    for path, mlist in modes.items():
        a = kiwi.get(path)
        if not isinstance(a, dict) or a.get("__type") != "AugmentData":
            continue
        name_en = en.get(a.get("NameTra", "").lower())
        if not name_en:
            continue
        dkey = a.get("DescriptionTra", "").lower()
        out.append({
            "id": a.get("AugmentNameId"),
            "name_en": name_en,
            "name_vi": vi.get(a.get("NameTra", "").lower()) or name_en,
            "desc_en": clean_desc(en.get(dkey, "")),
            "desc_vi": clean_desc(vi.get(dkey, "")),
            "rarity": int(a.get("rarity", 0)),
            "ability": bool(a.get("IsAbilityAugment")),
            "riot_tags": int(a.get("mAugmentTags") or 0),
            "display_tags": a.get("AugmentDisplayTags") or [],
            "modes": mlist,
        })
    meta = _load_json(raw_dir / "content-metadata.json") or {}
    return {"source": "CommunityDragon latest: kiwi.bin.json + augment-lists.json (KIWI) + lol.stringtable en_us/vi_vn",
            "patch": meta.get("version", "?") if isinstance(meta, dict) else "?",
            "built": time.strftime("%Y-%m-%d"), "augments": out}


def update_data(base: Path = MAYHEM_DIR, keep_raw: bool = False) -> Path:
    raw = base / "raw"
    raw.mkdir(parents=True, exist_ok=True)
    files = {
        "kiwi.bin.json": f"{CDRAGON}/game/maps/modespecificdata/kiwi.bin.json",
        "augment-lists.json": f"{CDRAGON}/plugins/rcp-be-lol-game-data/global/default/v1/augment-lists.json",
        "st_en_us.json": f"{CDRAGON}/game/en_us/data/menu/en_us/lol.stringtable.json",
        "st_vi_vn.json": f"{CDRAGON}/game/vi_vn/data/menu/en_us/lol.stringtable.json",
        "content-metadata.json": f"{CDRAGON}/content-metadata.json",
    }
    for name, url in files.items():
        log(f"Tải {url} ...")
        (raw / name).write_bytes(_get(url, timeout=300))
    db = build_augment_db(raw)
    path = base / AUG_DB_NAME
    _save_json(path, db)
    log(f"Đã lưu {len(db['augments'])} lõi vào {path} (bản {db['patch']}).")
    if not keep_raw:
        for name in files:
            (raw / name).unlink(missing_ok=True)
    try:
        ensure_champions(base, online=True)
    except OSError as e:
        log(f"Không tải được Data Dragon: {e}")
    return path


# Tiny built-in sample so --demo and tests run with no cache and no network (real texts, trimmed).
SAMPLE_AUGMENTS = [
    ("Witchful Thinking", "Ngập Tràn Phép Thuật", "Gain X Ability Power.", 0),
    ("Blunt Force", "Đòn Đánh Vũ Bão", "Gain X% Attack Damage.", 0),
    ("Deft", "Khéo Léo", "Gain X% Attack Speed.", 0),
    ("Leg Day", "Ngày Tập Chân", "Gain X Movement Speed and X% Slow Resist.", 0),
    ("Light 'Em Up!", "Chiếu Sáng", "Every 4th Attack shoots 4 missiles dealing magic damage On-Hit.", 0),
    ("Mind to Matter", "Tâm Thành Vật", "Increase max Health by half of your Mana.", 0),
    ("Goredrink", "Uống Máu", "Gain X% Omnivamp.", 0),
    ("Typhoon", "Bão Tố", "Your Attacks shoot a missile at an additional target, dealing reduced damage and applying On-Hit effects.", 0),
    ("Big Brain", "Não To", "Gain X Shield for every X Ability Power. Resets on death or 70 seconds after depletion.", 1),
    ("It's Critical", "Chí Mạng Thôi", "Gain X% Crit chance.", 1),
    ("Recursion", "Đệ Quy", "Gain X Ability Haste.", 1),
    ("Firebrand", "Hỏa Ấn", "Your Attacks apply an infinitely stacking Burn On-Hit, dealing damage over time.", 1),
    ("Outlaw's Grit", "Bản Lĩnh Kẻ Ngoài Vòng", "After using a Dash, Blink, or Teleport Ability you gain X Armor and Magic Resist up to X stacks.", 1),
    ("Celestial Body", "Thân Thể Thiên Thể", "Gain X Health, but you deal X% less damage.", 1),
    ("Eureka", "Eureka", "Gain Ability Haste equal to X% Ability Power.", 2),
    ("Jeweled Gauntlet", "Găng Tay Nạm Ngọc", "Your Abilities can Critically Strike. Gain X Crit Chance.", 2),
    ("Dual Wield", "Song Kiếm", "Attacks fire a bolt that applies On-Hit effects at reduced strength. Gain X% total Attack Speed.", 2),
    ("Protein Shake", "Sữa Đạm", "Gain X% Heal and Shield Power based on bonus Armor and Magic Resist.", 2),
    ("Dashing", "Lướt Lướt", "Your dash, leap, blink, or teleport Abilities gain X Ability Haste.", 2),
    ("Courage of the Colossus", "Can Đảm Của Người Khổng Lồ", "Gain X Shield after Immobilizing or Grounding an enemy champion.", 2),
    ("Sonic Boom", "Bùng Nổ Âm Thanh", "Buffing, Healing, or Shielding your ally deals damage and Slows enemies surrounding them.", 0),
    ("First-Aid Kit", "Hộp Sơ Cứu", "Gain X% Heal and Shield Power.", 0),
]


def sample_db() -> dict:
    augs = [{"id": re.sub(r"\W", "", en), "name_en": en, "name_vi": vi, "desc_en": d, "desc_vi": "", "rarity": r,
             "ability": False, "riot_tags": 0, "display_tags": [], "modes": ["KIWI"]} for en, vi, d, r in SAMPLE_AUGMENTS]
    return {"source": "built-in sample (no cache)", "patch": "sample", "built": "", "augments": augs}


class AugmentDB:
    def __init__(self, db: dict, tiers: dict | None = None, store: "ms.MayhemStore | None" = None) -> None:
        self.source = db.get("source", "?")
        self.patch = db.get("patch", "?")
        self.store = store
        self.generation = store.generation if store else 0
        self.augs: list[dict] = []
        self.by_id: dict[str, dict] = {}
        names: list[tuple[str, object, str]] = []
        for a in db.get("augments", []):
            a = dict(a)
            tags, reqs = tag_augment(a["name_en"], a.get("desc_en", ""), int(a.get("riot_tags") or 0), bool(a.get("ability")))
            a["tags"], a["reqs"] = tags, reqs
            self.augs.append(a)
            self.by_id[a["id"]] = a
            for lang in ("en", "vi"):
                if a.get(f"name_{lang}"):
                    names.append((a[f"name_{lang}"], a, lang))
            if not str(a["id"]).isdigit():
                names.append((str(a["id"]), a, "en"))  # sample/legacy ids are readable names
        self.names = ms.NameIndex(names)
        self.tiers: dict[str, dict] = {}
        self.tier_source = ""
        if tiers:
            self.tier_source = str(tiers.get("source", TIER_NAME))
            for key, val in (tiers.get("augments") or {}).items():
                a = self.by_id.get(key) or (self.match(key)[0] if self.match(key)[1] >= 0.9 else None)
                if a and isinstance(val, dict):
                    self.tiers[a["id"]] = val

    @classmethod
    def load(cls, base: Path = MAYHEM_DIR, store: "ms.MayhemStore | None" = None) -> "AugmentDB":
        """Store (CommunityDragon + ARAMKit cache) first, then the legacy augments.json, then the sample."""
        if store is None:
            store = ms.get_store(base / "store") if base == MAYHEM_DIR else ms.MayhemStore(base / "store")
        key = f"{base}|{id(store)}|{store.generation}"
        if key in DB_CACHE:
            return DB_CACHE[key]  # type: ignore[return-value]
        legacy = _load_json(base / AUG_DB_NAME)
        legacy = legacy if isinstance(legacy, dict) and legacy.get("augments") else None
        if store.augments:
            old = {a.get("id"): a for a in (legacy or {}).get("augments", [])}
            augs = []
            for a in store.augments:
                a = dict(a)
                la = old.get(a.get("key"))
                if la:  # legacy kiwi.bin build has Riot tag bits and descriptions for augments ARAMKit lacks
                    a["desc_en"] = a.get("desc_en") or la.get("desc_en", "")
                    a["desc_vi"] = la.get("desc_vi", "")
                    a["riot_tags"], a["ability"] = la.get("riot_tags", 0), la.get("ability", False)
                augs.append(a)
            src = "CommunityDragon cherry-augments (vi/en) + " + (f"số liệu {ms.ARAMKIT_CREDIT}" if store.has_stats else "chưa có số liệu")
            db = {"source": src, "patch": store.patch, "augments": augs}
        else:
            db = legacy or sample_db()
        tiers = _load_json(base / TIER_NAME)
        inst = cls(db, tiers if isinstance(tiers, dict) else None, store=store)
        DB_CACHE[key] = inst
        return inst

    def match(self, text: str) -> tuple[dict | None, float, str]:
        """Fuzzy match one name (OCR line or typed) in English or Vietnamese -> (aug, score 0..1, lang).
        NFC + Jaro-Winkler, then an accent-free layer (mayhem_store.NameIndex / MATCH_*)."""
        a, s, lang, _ = self.names.lookup(text)
        return a, s, lang  # type: ignore[return-value]

    def by_id_folded(self) -> dict[str, dict]:
        if not hasattr(self, "_idf"):
            self._idf = {fold(k): v for k, v in self.by_id.items()}
        return self._idf

    def has_data(self) -> bool:
        """True when scores include real numbers (drop-in tierlist or ARAMKit cache)."""
        return bool(self.tiers) or bool(self.store and self.store.has_stats)

    def data_source(self) -> str:
        if self.tiers:
            return f"{TIER_NAME} ({self.tier_source})"
        if self.store and self.store.has_stats:
            m = self.store.meta
            return f"{ms.ARAMKIT_CREDIT}, bản {m.get('ak_version')}, dữ liệu {m.get('ak_dataDate')}, {m.get('ak_matches')} trận"
        return ""

    def real_tier(self, aug: dict, champ: str) -> tuple[str, dict | None, bool]:
        """-> (tier, stats, per_champion) from the ARAMKit cache; ('', None, False) when unknown."""
        if not self.store:
            return "", None, False
        per = self.store.champion_augments(champ) if champ else None
        rec = (per or {}).get(str(aug["id"]))
        if rec and rec.get("tier"):
            return rec["tier"], rec, True
        rec = self.store.aug_global.get(str(aug["id"]))
        if rec and rec.get("tier"):
            return rec["tier"], rec, False
        return "", None, False

    def tier_bonus(self, aug: dict, champ: str) -> tuple[float, str]:
        t = self.tiers.get(aug["id"])
        if not t:
            tier, rec, per = self.real_tier(aug, champ)
            if not tier or not rec:
                return 0.0, ""
            bonus = TIER_BONUS.get(tier, 0.0) * (1.0 if per else 0.5)
            scope = "trên tướng này" if per else "chung"
            return bonus, f"bậc {tier} {scope}, thắng {rec['wr'] * 100:.1f}%"
        bonus, why = 0.0, []
        tier = str(t.get("tier", "")).upper()[:1]
        if tier in "SABCD" and tier:
            bonus += {"S": 2.0, "A": 1.0, "B": 0.0, "C": -1.0, "D": -2.0}[tier]
            why.append(f"hạng {tier}")
        wr = (t.get("champions") or {}).get(champ, t.get("winrate"))
        if isinstance(wr, (int, float)) and 0 < wr < 1:
            bonus += max(-2.0, min(2.0, (wr - 0.5) * 40))
            why.append(f"tỉ lệ thắng {wr * 100:.1f}%")
        return bonus, ("dữ liệu ngoài: " + ", ".join(why)) if why else ""


# ---------------------------------------------------------------------------
# champion profile
# ---------------------------------------------------------------------------


def _O(dmg: str, rng: str, role: str, scale: str, traits: str = "") -> dict:
    return {"dmg": dmg, "ranged": rng == "ranged", "role": role, "scaling": set(scale.split(",")),
            "traits": set(t for t in traits.split(",") if t)}


# Hand-written overrides where Data Dragon tags mislead or miss the ARAM build. Edit freely.
# dmg: AP/AD/hybrid/tank; scaling: auto, ability, onhit, healshield; traits: cc, engage, poke, dash, pets, spin,
# stealth, ally_support, heal_self, stacking, channel, mana (added automatically from partype).
CHAMP_OVERRIDES: dict[str, dict] = {
    "Karthus": _O("AP", "ranged", "mage", "ability", "poke,channel"),
    "Kayle": _O("hybrid", "ranged", "marksman", "auto,onhit", "ally_support"),
    "Ornn": _O("tank", "melee", "tank", "ability", "cc,engage"),
    "Yasuo": _O("AD", "melee", "fighter", "auto", "dash,cc"),
    "Yone": _O("AD", "melee", "fighter", "auto", "dash,cc"),
    "Blitzcrank": _O("tank", "melee", "tank", "ability,auto", "cc,engage,mana,ally_support"),
    "MasterYi": _O("AD", "melee", "fighter", "auto,onhit", "dash,heal_self"),
    "KogMaw": _O("hybrid", "ranged", "marksman", "auto,onhit", "poke"),
    "Varus": _O("AD", "ranged", "marksman", "ability,onhit", "poke,cc,channel"),
    "Ezreal": _O("AD", "ranged", "marksman", "ability", "poke,dash"),
    "Jax": _O("hybrid", "melee", "fighter", "auto,onhit", "dash,cc"),
    "Teemo": _O("AP", "ranged", "marksman", "onhit,ability", "poke,stealth"),
    "Katarina": _O("hybrid", "melee", "assassin", "ability,onhit", "dash,spin,channel"),
    "Gwen": _O("AP", "melee", "fighter", "onhit,ability", "heal_self"),
    "Shyvana": _O("hybrid", "melee", "fighter", "auto,onhit", "engage"),
    "Corki": _O("hybrid", "ranged", "marksman", "ability", "poke,dash"),
    "Nidalee": _O("AP", "ranged", "assassin", "ability", "poke,dash,heal_self"),
    "Ziggs": _O("AP", "ranged", "mage", "ability", "poke"),
    "Xerath": _O("AP", "ranged", "mage", "ability", "poke,cc,channel"),
    "Lux": _O("AP", "ranged", "mage", "ability", "poke,cc,ally_support"),
    "Velkoz": _O("AP", "ranged", "mage", "ability", "poke,cc,channel"),
    "Jhin": _O("AD", "ranged", "marksman", "auto,ability", "poke,cc"),
    "Sona": _O("AP", "ranged", "support", "healshield,ability", "ally_support,poke"),
    "Soraka": _O("AP", "ranged", "support", "healshield", "ally_support,cc"),
    "Seraphine": _O("AP", "ranged", "support", "ability,healshield", "ally_support,cc,poke"),
    "Malphite": _O("tank", "melee", "tank", "ability", "cc,engage,dash"),
    "Amumu": _O("tank", "melee", "tank", "ability", "cc,engage,dash"),
    "Sion": _O("tank", "melee", "tank", "ability", "cc,engage,stacking,channel"),
    "Chogath": _O("tank", "melee", "tank", "ability", "cc,stacking"),
    "Nasus": _O("AD", "melee", "fighter", "ability", "stacking,heal_self,cc"),
    "Veigar": _O("AP", "ranged", "mage", "ability", "stacking,cc"),
    "Senna": _O("AD", "ranged", "support", "auto,healshield", "ally_support,stacking,poke"),
    "Garen": _O("AD", "melee", "fighter", "ability", "spin"),
    "Mordekaiser": _O("AP", "melee", "fighter", "ability", "cc,heal_self"),
    "Vladimir": _O("AP", "ranged", "mage", "ability", "heal_self"),
    "Swain": _O("AP", "ranged", "mage", "ability", "heal_self,cc"),
    "Sylas": _O("AP", "melee", "fighter", "ability", "dash,heal_self,cc"),
    "Brand": _O("AP", "ranged", "mage", "ability", "poke,cc"),
    "Zyra": _O("AP", "ranged", "mage", "ability", "pets,cc,poke"),
    "Annie": _O("AP", "ranged", "mage", "ability", "pets,cc,ally_support"),
    "Heimerdinger": _O("AP", "ranged", "mage", "ability", "pets,poke,cc"),
    "Yorick": _O("AD", "melee", "fighter", "ability", "pets"),
    "Twitch": _O("AD", "ranged", "marksman", "auto,onhit", "stealth"),
    "Vayne": _O("AD", "ranged", "marksman", "auto,onhit", "dash,stealth"),
    "Kaisa": _O("hybrid", "ranged", "marksman", "auto,onhit,ability", "dash"),
    "MissFortune": _O("AD", "ranged", "marksman", "ability,auto", "poke,channel"),
    "Ashe": _O("AD", "ranged", "marksman", "auto", "cc,poke"),
    "Galio": _O("tank", "melee", "tank", "ability", "cc,engage,ally_support,channel"),
    "Rell": _O("tank", "melee", "tank", "ability", "cc,engage,ally_support"),
    "Taric": _O("tank", "melee", "support", "healshield", "cc,ally_support"),
    "Janna": _O("AP", "ranged", "support", "healshield", "cc,ally_support"),
    "Lulu": _O("AP", "ranged", "support", "healshield", "cc,ally_support,poke"),
    "Nami": _O("AP", "ranged", "support", "healshield", "cc,ally_support"),
    "Yuumi": _O("AP", "ranged", "support", "healshield", "ally_support"),
    "Milio": _O("AP", "ranged", "support", "healshield", "ally_support"),
}

CLASS_DEFAULTS = {
    "Mage": ("AP", "mage", {"ability"}), "Assassin": ("AD", "assassin", {"ability"}),
    "Marksman": ("AD", "marksman", {"auto"}), "Fighter": ("AD", "fighter", {"auto", "ability"}),
    "Tank": ("tank", "tank", {"ability"}), "Support": ("AP", "support", {"healshield"}),
}
SPELL_TRAITS = {
    "dash": (r"\bdash", r"\bleap", r"\bblink", r"\blunges?\b", r"\bjumps?\b", r"teleports?\b"),
    "cc": (r"\bstun", r"\broot", r"knock", r"charm", r"\bfear", r"taunt", r"suppress", r"airborne", r"\bsleep", r"polymorph", r"\bpull"),
    "heal_self": (r"heals? (?:himself|herself|itself|for)", r"life steal", r"omnivamp", r"restores? health"),
    "ally_support": (r"(?:heal|shield)s? (?:an )?all", r"allied champion", r"to an ally"),
    "pets": (r"\bsummons?\b", r"turret", r"\bclone\b"),
    "spin": (r"\bspin",),
    "stealth": (r"invisib", r"camouflag", r"stealth"),
    "channel": (r"\bchannel",),
}


def ensure_champions(base: Path = MAYHEM_DIR, online: bool = True) -> dict:
    files = sorted(base.glob("champion_*_en_US.json"))
    if files:
        data = _load_json(files[-1])
        if isinstance(data, dict):
            return data.get("data", {})
    if not online:
        return {}
    ver = json.loads(_get(f"{DDRAGON}/api/versions.json"))[0]
    raw = _get(f"{DDRAGON}/cdn/{ver}/data/en_US/champion.json")
    base.mkdir(parents=True, exist_ok=True)
    (base / f"champion_{ver}_en_US.json").write_bytes(raw)
    return json.loads(raw).get("data", {})


def champion_spell_text(champ_id: str, base: Path = MAYHEM_DIR, online: bool = True) -> str:
    path = base / "champs" / f"{champ_id}.json"
    data = _load_json(path)
    if data is None and online:
        try:
            files = sorted(base.glob("champion_*_en_US.json"))
            ver = files[-1].stem.split("_")[1] if files else json.loads(_get(f"{DDRAGON}/api/versions.json"))[0]
            raw = _get(f"{DDRAGON}/cdn/{ver}/data/en_US/champion/{champ_id}.json", timeout=10)
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(raw)
            data = json.loads(raw)
        except (OSError, ValueError, IndexError):
            data = None
    if not isinstance(data, dict):
        return ""
    c = next(iter(data.get("data", {}).values()), {})
    parts = [c.get("passive", {}).get("description", "")] + [s.get("description", "") for s in c.get("spells", [])]
    return clean_desc(" ".join(parts))


def _champ_key(name: str, champs: dict) -> str | None:
    if name in champs:
        return name
    f = fold(name).replace(" ", "")
    for cid, c in champs.items():
        if fold(cid).replace(" ", "") == f or fold(c.get("name", "")).replace(" ", "") == f:
            return cid
    return None


CHAMP_TIERS = {
    'Kayle': 'S+',
    'Fiora': 'S+',
    'Xin Zhao': 'S+',
    "Bel'Veth": 'S+',
    'Sona': 'S+',
    'Gwen': 'S+',
    'Shyvana': 'S',
    'Yasuo': 'S',
    'Twisted Fate': 'S',
    'Rell': 'S',
    'Master Yi': 'S',
    'Zaahen': 'S',
    'Tahm Kench': 'S',
    'Ekko': 'S',
    'Lillia': 'S',
    'Janna': 'S',
    'Poppy': 'S',
    'Galio': 'S',
    'Morgana': 'S',
    'Taric': 'S',
    'Sett': 'S',
    'Ryze': 'S',
    'Alistar': 'S',
    'Hwei': 'S',
    'Teemo': 'S',
    'Ahri': 'S',
    'Viego': 'S',
    'Nilah': 'S',
    'Ambessa': 'S',
    'Ivern': 'S',
    'Trundle': 'S',
    'Aurelion Sol': 'S',
    'Viktor': 'S',
    'Dr. Mundo': 'S',
    'Kassadin': 'S',
    'Yuumi': 'A',
    'Kled': 'A',
    'Volibear': 'A',
    'Milio': 'A',
    'Tryndamere': 'A',
    'Draven': 'A',
    'Shen': 'A',
    'Aurora': 'A',
    'Leona': 'A',
    'Singed': 'A',
    'Nasus': 'A',
    'Thresh': 'A',
    'Yunara': 'A',
    'Annie': 'A',
    'Seraphine': 'A',
    'Kayn': 'A',
    'Graves': 'A',
    'Smolder': 'A',
    'Rengar': 'A',
    'Zilean': 'A',
    'Vayne': 'A',
    'Corki': 'A',
    'Gangplank': 'A',
    'Heimerdinger': 'A',
    'Lucian': 'A',
    'Pantheon': 'A',
    'Renata Glasc': 'A',
    'Malzahar': 'A',
    'Zyra': 'A',
    "Vel'Koz": 'A',
    'Nami': 'A',
    'Syndra': 'A',
    'Zed': 'A',
    'Aphelios': 'A',
    'Nautilus': 'A',
    'Kalista': 'A',
    'Jax': 'A',
    'Sion': 'A',
    'Sivir': 'A',
    'Maokai': 'A',
    'Wukong': 'A',
    'Yone': 'A',
    'Caitlyn': 'A',
    'Rumble': 'A',
    'Miss Fortune': 'A',
    'Talon': 'A',
    'Soraka': 'B',
    'Ziggs': 'B',
    'Fizz': 'B',
    'Vex': 'B',
    'Mel': 'B',
    'Azir': 'B',
    'Jhin': 'B',
    "Rek'Sai": 'B',
    'Amumu': 'B',
    'Veigar': 'B',
    'Xerath': 'B',
    'Nocturne': 'B',
    'Swain': 'B',
    'Orianna': 'B',
    "Kog'Maw": 'B',
    'Xayah': 'B',
    'Olaf': 'B',
    'Briar': 'B',
    'Sylas': 'B',
    'Warwick': 'B',
    'Gragas': 'B',
    'Twitch': 'B',
    'Brand': 'B',
    'Taliyah': 'B',
    'Darius': 'B',
    'Vladimir': 'B',
    'Jinx': 'B',
    'Irelia': 'B',
    'Lux': 'B',
    'Senna': 'B',
    'Bard': 'B',
    'Lissandra': 'B',
    'Evelynn': 'B',
    'Sejuani': 'B',
    'Karma': 'B',
    'Samira': 'B',
    'Zeri': 'B',
    'Tristana': 'B',
    'Vi': 'B',
    'Skarner': 'B',
    'Malphite': 'B',
    'Illaoi': 'B',
    'Varus': 'B',
    'Katarina': 'B',
    'Ornn': 'B',
    'Elise': 'B',
    "Kai'Sa": 'B',
    'Zoe': 'B',
    'Ezreal': 'B',
    "Kha'Zix": 'C',
    'Jayce': 'C',
    'Lulu': 'C',
    'Nidalee': 'C',
    'Udyr': 'C',
    'Hecarim': 'C',
    'Rammus': 'C',
    'Braum': 'C',
    'Rakan': 'C',
    'Riven': 'C',
    'Camille': 'C',
    'Pyke': 'C',
    'Diana': 'C',
    'Kindred': 'C',
    'Mordekaiser': 'C',
    'Quinn': 'C',
    "Cho'Gath": 'C',
    'Zac': 'C',
    'Fiddlesticks': 'C',
    'Aatrox': 'C',
    'Karthus': 'C',
    'Shaco': 'C',
    'Urgot': 'C',
    'Renekton': 'C',
    'Cassiopeia': 'C',
    'Gnar': 'C',
    'Blitzcrank': 'C',
    'Jarvan IV': 'C',
    'Yorick': 'C',
    'Qiyana': 'C',
    'Locke': 'C',
    'Neeko': 'D',
    'Akshan': 'D',
    'Naafiri': 'D',
    'Garen': 'D',
    'Nunu & Willump': 'D',
    'Anivia': 'D',
    'Lee Sin': 'D',
    'Akali': 'D',
    'Kennen': 'D',
    "K'Sante": 'D',
    'LeBlanc': 'D',
    'Ashe': 'D',
}


def champ_tier(name: str) -> str:
    return CHAMP_TIERS.get(name, "")


def champion_profile(name: str, champs: dict | None = None, spell_text: str | None = None) -> dict:
    """Profile of the owner's champion. champs = Data Dragon champion.json 'data'; spell_text optional."""
    champs = champs or {}
    cid = _champ_key(name, champs) or _champ_key(name, {k: {} for k in CHAMP_OVERRIDES}) or name
    c = champs.get(cid, {})
    prof: dict = {"name": c.get("name", name), "id": cid, "notes": [], "tier": champ_tier(cid) or champ_tier(name)}
    tags = c.get("tags") or []
    if cid in CHAMP_OVERRIDES:
        o = CHAMP_OVERRIDES[cid]
        prof.update({"dmg": o["dmg"], "ranged": o["ranged"], "role": o["role"], "scaling": set(o["scaling"]),
                     "traits": set(o["traits"]), "source": "bảng tay"})
    elif tags:
        dmg, role, scaling = CLASS_DEFAULTS.get(tags[0], ("hybrid", "fighter", {"auto", "ability"}))
        info = c.get("info", {})
        atk, mag, dfn = info.get("attack", 5), info.get("magic", 5), info.get("defense", 5)
        if tags[0] == "Tank" or ("Tank" in tags and dfn >= 8):
            dmg = "tank"
        elif mag >= atk + 3:
            dmg = "AP"
        elif atk >= mag + 3:
            dmg = "AD"
        elif tags[0] not in ("Marksman",):
            dmg = "hybrid" if abs(mag - atk) <= 1 else ("AP" if mag > atk else "AD")
        prof.update({"dmg": dmg, "role": role, "scaling": set(scaling), "traits": set(), "source": "Data Dragon",
                     "ranged": float(c.get("stats", {}).get("attackrange", 175)) >= 300})
        if "Support" in tags:
            prof["traits"].add("ally_support")
    else:
        prof.update({"dmg": "hybrid", "ranged": False, "role": "fighter", "scaling": {"auto", "ability"},
                     "traits": set(), "source": "mặc định"})
        prof["notes"].append(f"Không có dữ liệu tướng {name}, dùng hồ sơ mặc định.")
    if spell_text:
        for t, pats in SPELL_TRAITS.items():
            if any(re.search(p, spell_text, re.I) for p in pats):
                prof["traits"].add(t)
        if prof["role"] == "support" and re.search(r"\b(?:heal|shield)", spell_text, re.I):
            prof["scaling"].add("healshield")
    partype = (c.get("partype") or "").lower()
    if partype == "mana" or (not partype and prof["dmg"] == "AP"):
        prof["traits"].add("mana")
    if prof["role"] in ("tank",) or prof["dmg"] == "tank":
        prof["traits"].update({"engage"} if "cc" in prof["traits"] else set())
    return prof


def profile_vi(p: dict) -> str:
    dmg = {"AP": "phép", "AD": "vật lý", "hybrid": "lai", "tank": "đỡ đòn"}[p["dmg"]]
    role = {"mage": "pháp sư", "assassin": "sát thủ", "marksman": "xạ thủ", "fighter": "đấu sĩ", "tank": "đỡ đòn",
            "support": "hỗ trợ"}.get(p["role"], p["role"])
    return f"{p['name']}: {role} {dmg}, {'đánh xa' if p['ranged'] else 'cận chiến'}"


# ---------------------------------------------------------------------------
# scoring
# ---------------------------------------------------------------------------

# synergy pairs between a card tag and a tag of an earlier pick (symmetric), weight
COMBOS = {
    ("as", "onhit"): 2.0, ("as", "crit"): 1.5, ("crit", "ad"): 1.5, ("onhit", "onhit"): 1.5, ("crit", "crit"): 1.0,
    ("ap", "ah"): 1.5, ("ah", "mana"): 1.0, ("ap", "mana"): 0.5, ("ah", "ult"): 1.0, ("ult", "ult"): 1.0,
    ("ah", "ability"): 1.0, ("ability", "ability"): 0.5, ("burn", "ability"): 0.5, ("burn", "burn"): 1.0,
    ("tank", "healshield"): 1.0, ("tank", "heal_self"): 1.0, ("tank", "cc"): 1.0, ("tank", "tank"): 1.0,
    ("healshield", "ally"): 2.0, ("healshield", "healshield"): 1.0, ("ally", "ally"): 1.0,
    ("as", "auto"): 1.0, ("auto", "onhit"): 1.0, ("range", "as"): 0.5, ("pen", "ap"): 0.5, ("pen", "ad"): 0.5,
    ("snowball", "snowball"): 0.5, ("stacking", "stacking"): 0.5, ("mobility", "req_dash"): 0.5,
    ("adaptive", "ap"): 0.5, ("adaptive", "ad"): 0.5,
}
# a second augment of these kinds adds less (diminishing / same slot)
DIMINISHING = {"mobility": 1.0, "summoner": 1.5, "economy": 1.0, "random": 0.5, "range": 0.5}

ARCHETYPES = {
    "onhit": ("on-hit", ("as", "onhit", "auto"), "ưu tiên tốc đánh, hiệu ứng đòn đánh, chí mạng"),
    "crit": ("chí mạng", ("crit", "as", "ad"), "ưu tiên chí mạng, tốc đánh, sức mạnh công kích"),
    "apburst": ("phép dồn", ("ap", "pen", "ability"), "ưu tiên sức mạnh phép, xuyên kháng"),
    "apspam": ("spam kỹ năng", ("ah", "mana", "ability", "ult"), "ưu tiên giảm hồi chiêu, năng lượng, chiêu cuối"),
    "tank": ("đỡ đòn", ("tank", "cc", "heal_self"), "ưu tiên máu, giáp, khống chế, hồi máu"),
    "bruiser": ("đấu sĩ", ("heal_self", "ad", "tank", "adaptive"), "ưu tiên hút máu, sát thương, chống chịu"),
    "enchanter": ("hỗ trợ buff", ("ally", "healshield", "ah"), "ưu tiên sức mạnh hồi máu, lá chắn, buff đồng minh"),
    "assassin": ("sát thủ dồn", ("pen", "snowball", "ad"), "ưu tiên xuyên giáp, sát thương, mạnh lên khi hạ gục"),
    "poke": ("cấu rỉa", ("poke", "ah", "range", "ap"), "ưu tiên tầm xa, giảm hồi chiêu"),
}


def champ_weights(p: dict) -> dict[str, float]:
    w: dict[str, float] = {t: 0.0 for t in TAG_VI}
    sc, dmg, role = p["scaling"], p["dmg"], p["role"]
    onhit, auto = "onhit" in sc, "auto" in sc
    if dmg == "AP":
        w.update(ap=3.0, ad=-3.0, adaptive=1.5, ah=2.0, ability=1.5, pen=1.0, burn=1.0, crit=-2.5,
                 auto=-0.5, onhit=-1.0, ult=0.5)
    elif dmg == "AD":
        w.update(ad=3.0, ap=-3.0, adaptive=1.5, pen=1.5, ah=1.0, ability=0.5, crit=0.5, ult=0.3)
    elif dmg == "hybrid":
        w.update(ap=1.5, ad=1.5, adaptive=2.5, ah=1.0, ability=0.5, pen=1.0)
    else:  # tank
        w.update(tank=3.0, cc=1.5, healshield=1.0, heal_self=1.0, ap=-0.5, ad=-1.0, crit=-2.5, adaptive=0.5,
                 ah=1.5, ult=1.0, burn=0.5, ability=0.5)
    if auto:
        w["as"] = w.get("as", 0) + 2.0
        w["auto"] = w.get("auto", 0) + 1.5
        w["range"] = w.get("range", 0) + (1.5 if p["ranged"] else 0.5)
        if dmg in ("AD", "hybrid"):
            w["crit"] = w.get("crit", 0) + 1.5
    else:
        w["as"] = w.get("as", 0) - (1.5 if dmg == "AP" else 0.5)
        w["range"] = w.get("range", 0) - 0.5
    if onhit:
        w["onhit"] = max(w.get("onhit", 0), 0) + 2.5
        w["as"] = max(w.get("as", 0), 1.0) + 1.0
    if "ability" in sc:
        w["ah"] = w.get("ah", 0) + 0.5
        w["ability"] = w.get("ability", 0) + 0.5
    if "healshield" in sc or role == "support":
        w["healshield"] = w.get("healshield", 0) + 2.5
        w["ally"] = w.get("ally", 0) + 2.5
    elif "ally_support" in p["traits"]:  # one ally shield/heal spell (Lux W, Kayle W): small bonus only
        w["healshield"] = w.get("healshield", 0) + 0.5
        w["ally"] = w.get("ally", 0) + 0.3
    else:
        w["ally"] = w.get("ally", 0) - 0.5
    role_add = {
        "marksman": {"range": 1.0, "as": 0.5, "pen": 0.3},
        "assassin": {"snowball": 1.5, "mobility": 1.0, "pen": 1.5, "true": 1.0},
        "mage": {"ah": 0.5, "poke": 1.0, "burn": 0.5},
        "fighter": {"heal_self": 1.5, "tank": 1.0, "mobility": 0.5},
        "tank": {"mobility": 0.5},
        "support": {"ah": 0.5, "cc": 0.5, "mobility": 0.5},
    }
    for t, v in role_add.get(role, {}).items():
        w[t] = w.get(t, 0) + v
    if not p["ranged"]:
        w["tank"] = w.get("tank", 0) + 0.5
        w["heal_self"] = w.get("heal_self", 0) + 0.5
    if "poke" in p["traits"]:
        w["poke"] = w.get("poke", 0) + 1.5
    if "stacking" in p["traits"]:
        w["stacking"] = w.get("stacking", 0) + 0.5
    if "mana" in p["traits"]:
        w["mana"] = w.get("mana", 0) + 0.5
    else:
        w["mana"] = w.get("mana", 0) - 1.0
    if "pets" in p["traits"]:
        w["pets"] = w.get("pets", 0) + 2.0
    w["snowball"] = w.get("snowball", 0) + 0.3
    w["economy"] = w.get("economy", 0) + 0.3
    w["cc"] = w.get("cc", 0) + 0.3
    w["mobility"] = w.get("mobility", 0) + 0.3
    w["true"] = w.get("true", 0) + 0.3
    w["lessdmg"] = -0.5 if dmg == "tank" else -2.5
    return w


def score_card(aug: dict, prof: dict, picks: list[dict], db: AugmentDB | None = None, level: int = 0) -> dict:
    w = champ_weights(prof)
    tags = aug["tags"]
    contrib = sorted(((w.get(t, 0.0), t) for t in tags), reverse=True)
    pos = [c for c in contrib if c[0] > 0]
    neg = [c for c in contrib if c[0] < 0]
    fit = sum(v for v, _ in pos[:3]) + 0.3 * sum(v for v, _ in pos[3:]) + sum(v for v, _ in neg)
    reasons_pos: list[tuple[float, str]] = [(v, TAG_VI.get(t, t)) for v, t in pos[:2]]
    reasons_neg: list[tuple[float, str]] = [(v, f"{TAG_VI.get(t, t)} không hợp tướng") for v, t in neg[:1]]
    # requirements
    for r in aug["reqs"]:
        trait = REQUIREMENTS[r][0]
        if trait not in prof["traits"] and not (trait == "ally_support" and prof["role"] == "support"):
            fit -= 4.0
            reasons_neg.append((-4.0, f"cần {REQ_VI.get(trait, trait)} mà tướng không có"))
        else:
            fit += 1.0
            reasons_pos.append((1.0, f"tướng có {REQ_VI.get(trait, trait)}"))
    # synergy with earlier picks
    syn, syn_why = 0.0, ""
    for p in picks:
        ptags = p["tags"] | p.get("reqs", set())
        s = 0.0
        for (a, b), v in COMBOS.items():
            if (a in tags and b in ptags) or (b in tags and a in ptags and a != b):
                s += v
        s = min(s, 3.0)
        if s > syn:
            syn_why = f"hợp combo với {p['name_en']}"
        syn += s
    syn = min(syn, 5.0)
    if syn > 0:
        reasons_pos.append((syn, syn_why))
    # redundancy / anti-synergy
    red = 0.0
    for t, v in DIMINISHING.items():
        if t in tags and any(t in p["tags"] for p in picks):
            red += v
    ap_picks = sum(1 for p in picks if "ap" in p["tags"])
    ad_picks = sum(1 for p in picks if "ad" in p["tags"] or "crit" in p["tags"])
    if prof["dmg"] == "hybrid":
        if "ad" in tags and ap_picks > ad_picks:
            red += 1.5
        if "ap" in tags and ad_picks > ap_picks:
            red += 1.5
    if red:
        reasons_neg.append((-red, "trùng loại với lõi đã chọn"))
    # timing: stacking/quests are worth more early, less at the last pick
    timing = 0.0
    if "stacking" in tags and level:
        timing = 1.0 if level <= 3 else (-1.0 if level >= 15 else 0.0)
    tier, tier_why = (db.tier_bonus(aug, prof["id"]) if db else (0.0, ""))
    if tier_why:
        reasons_pos.append((abs(tier), tier_why)) if tier >= 0 else reasons_neg.append((tier, tier_why))
    total = fit + syn - red + timing + tier
    reasons = [r for _, r in sorted(reasons_pos, reverse=True)[:2]]
    cons = [r for _, r in sorted(reasons_neg)[:1]]
    return {"aug": aug, "score": round(total, 1), "fit": round(fit, 1), "syn": round(syn, 1), "red": round(red, 1),
            "tier": round(tier, 1), "pros": reasons, "cons": cons}


def combo_hint(prof: dict, picks: list[dict]) -> str:
    w = champ_weights(prof)
    best = None
    for key, (label, tags, prio) in ARCHETYPES.items():
        s = sum(w.get(t, 0) for t in tags[:3]) / 3 + 1.5 * sum(1 for p in picks for t in tags[:2] if t in p["tags"])
        if best is None or s > best[0]:
            best = (s, label, prio)
    assert best
    if picks:
        return f"Đang đi hướng {best[1]}: {best[2]}."
    return f"Hướng nên nhắm cho {prof['name']}: {best[1]}, {best[2]}."


def position_names(n: int) -> list[str]:
    return {1: ["thẻ duy nhất"], 2: ["thẻ trái", "thẻ phải"], 3: ["thẻ trái", "thẻ giữa", "thẻ phải"]}.get(
        n, [f"thẻ {i + 1}" for i in range(n)])


def aug_name(aug: dict, lang: str) -> str:
    return aug.get(f"name_{lang}") or aug["name_en"]


def advise(offers: list[dict], prof: dict, picks: list[dict], db: AugmentDB | None = None, level: int = 0,
           lang: str = SPEAK_LANG, first: bool = True) -> tuple[str, str]:
    """-> (short speech, full text). offers = augs in screen order (left to right)."""
    pos = position_names(len(offers))
    scored = [dict(score_card(a, prof, picks, db, level), pos=pos[i]) for i, a in enumerate(offers)]
    ranked = sorted(scored, key=lambda s: -s["score"])
    parts = []
    for i, s in enumerate(ranked):
        nm = aug_name(s["aug"], lang)
        if i == 0:
            why = ", ".join(s["pros"]) or "ít điểm trừ nhất"
            parts.append(f"{s['pos'].capitalize()}, {nm}, hợp tướng nhất vì {why}")
        elif i == len(ranked) - 1 and len(ranked) > 2 or (i > 0 and s["score"] < ranked[0]["score"] - 3):
            why = ", ".join(s["cons"]) or "ít điểm cộng hơn"
            parts.append(f"{s['pos']}, {nm}, thấp hơn vì {why}")
        else:
            why = ", ".join(s["pros"][:1]) or "trung bình"
            parts.append(f"{s['pos']}, {nm}, xếp sau vì {why}")
    if len(ranked) > 1 and ranked[0]["score"] - ranked[1]["score"] < 0.6:
        parts[0] += f"; ngang với {ranked[1]['pos']}"
    hint = combo_hint(prof, picks)
    note = "" if (db and db.has_data()) else " Điểm theo heuristic, không phải tỉ lệ thắng."
    lv = f"Lõi cấp {level}: " if level else "Lõi: "
    speech = lv + "; ".join(parts) + ". " + hint + (note if first else "")
    lines = [f"[{time.strftime('%H:%M:%S')}] {profile_vi(prof)} (nguồn hồ sơ: {prof.get('source')})"]
    lines += prof.get("notes", [])
    if picks:
        lines.append("Đã chọn: " + ", ".join(f"{p['name_en']} / {p['name_vi']}" for p in picks))
    for s in ranked:
        a = s["aug"]
        tier, rec, per = db.real_tier(a, prof.get("id", "")) if db else ("", None, False)
        real = (f" bậc {tier}{'' if per else ' (chung)'}, thắng {rec['wr'] * 100:.1f}%, chọn "
                f"{(rec.get('pr') or 0) * 100:.1f}%, {rec['n']} trận;" if tier and rec else "")
        lines.append(f"- {s['pos']}: {a['name_en']} / {a['name_vi']} [{RARITY_VI.get(a['rarity'], '?')}]{real} điểm {s['score']} "
                     f"(hợp tướng {s['fit']}, combo +{s['syn']}, trùng -{s['red']}, dữ liệu {s['tier']}) "
                     f"tag: {short_tags_vi(a) or '-'} cần={','.join(sorted(a['reqs'])) or '-'}"
                     f" | + {'; '.join(s['pros']) or '-'} | - {'; '.join(s['cons']) or '-'}")
    lines.append(hint)
    lines.append("Điểm theo heuristic từ mô tả lõi và hồ sơ tướng, không phải tỉ lệ thắng."
                 if not (db and db.has_data()) else f"Có cộng dữ liệu thật: {db.data_source()}.")
    lines.append("Thông tin để tham khảo: bạn tự chọn thẻ, công cụ không bấm hộ.")
    lines.append("Lời đọc: " + speech)
    return speech, "\n".join(lines)


# ---------------------------------------------------------------------------
# OCR (Windows.Media.Ocr through PowerShell; screen capture of the owner's own screen only)
# ---------------------------------------------------------------------------

OCR_PS1 = r'''
param([string]$Mode = "ocr", [double]$X0 = 0.15, [double]$Y0 = 0.18, [double]$X1 = 0.85, [double]$Y1 = 0.62, [double]$Scale = 2.0, [string]$Lang = "", [string]$Out = "", [string]$ImagePath = "")
$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Runtime.WindowsRuntime
Add-Type -Namespace Mh -Name Dpi -MemberDefinition '[DllImport("user32.dll")] public static extern bool SetProcessDPIAware();'
[void][Mh.Dpi]::SetProcessDPIAware()
if ($ImagePath) { $full = [System.Drawing.Bitmap]::FromFile($ImagePath) }
else {
  $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
  $full = New-Object System.Drawing.Bitmap $b.Width, $b.Height
  $g = [System.Drawing.Graphics]::FromImage($full); $g.CopyFromScreen($b.X, $b.Y, 0, 0, $full.Size); $g.Dispose()
}
$W = $full.Width; $H = $full.Height
$rx = [int]($X0 * $W); $ry = [int]($Y0 * $H); $rw = [int](($X1 - $X0) * $W); $rh = [int](($Y1 - $Y0) * $H)
$crop = New-Object System.Drawing.Bitmap ([int]($rw * $Scale)), ([int]($rh * $Scale))
$g = [System.Drawing.Graphics]::FromImage($crop)
$g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
$g.DrawImage($full, (New-Object System.Drawing.Rectangle 0, 0, $crop.Width, $crop.Height), (New-Object System.Drawing.Rectangle $rx, $ry, $rw, $rh), [System.Drawing.GraphicsUnit]::Pixel)
$g.Dispose()
$tmp = [System.IO.Path]::Combine([System.IO.Path]::GetTempPath(), "mh_ocr_" + [guid]::NewGuid().ToString() + ".png")
$crop.Save($tmp, [System.Drawing.Imaging.ImageFormat]::Png)
$null = [Windows.Storage.StorageFile, Windows.Storage, ContentType = WindowsRuntime]
$null = [Windows.Media.Ocr.OcrEngine, Windows.Foundation, ContentType = WindowsRuntime]
$null = [Windows.Graphics.Imaging.BitmapDecoder, Windows.Graphics, ContentType = WindowsRuntime]
$asTaskG = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object { $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' })[0]
function Await($op, [Type]$t) { $task = $asTaskG.MakeGenericMethod($t).Invoke($null, @($op)); $task.Wait(-1) | Out-Null; $task.Result }
$engine = $null
if ($Lang) { try { $engine = [Windows.Media.Ocr.OcrEngine]::TryCreateFromLanguage((New-Object Windows.Globalization.Language $Lang)) } catch { $engine = $null } }
if (-not $engine) { $engine = [Windows.Media.Ocr.OcrEngine]::TryCreateFromUserProfileLanguages() }
if (-not $engine) { $engine = [Windows.Media.Ocr.OcrEngine]::TryCreateFromLanguage((New-Object Windows.Globalization.Language "en-US")) }
$file = Await ([Windows.Storage.StorageFile]::GetFileFromPathAsync($tmp)) ([Windows.Storage.StorageFile])
$stream = Await ($file.OpenAsync([Windows.Storage.FileAccessMode]::Read)) ([Windows.Storage.Streams.IRandomAccessStream])
$dec = Await ([Windows.Graphics.Imaging.BitmapDecoder]::CreateAsync($stream)) ([Windows.Graphics.Imaging.BitmapDecoder])
$sb = Await ($dec.GetSoftwareBitmapAsync()) ([Windows.Graphics.Imaging.SoftwareBitmap])
$res = Await ($engine.RecognizeAsync($sb)) ([Windows.Media.Ocr.OcrResult])
$stream.Dispose()
$lines = @()
foreach ($ln in $res.Lines) {
  $xs = @(); $ys = @(); $xe = @(); $ye = @()
  foreach ($wd in $ln.Words) { $r = $wd.BoundingRect; $xs += $r.X; $ys += $r.Y; $xe += ($r.X + $r.Width); $ye += ($r.Y + $r.Height) }
  $lx = ($xs | Measure-Object -Minimum).Minimum; $ly = ($ys | Measure-Object -Minimum).Minimum
  $lx2 = ($xe | Measure-Object -Maximum).Maximum; $ly2 = ($ye | Measure-Object -Maximum).Maximum
  $lines += [pscustomobject]@{ text = $ln.Text; x = ($rx + $lx / $Scale) / $W; y = ($ry + $ly / $Scale) / $H; x2 = ($rx + $lx2 / $Scale) / $W; y2 = ($ry + $ly2 / $Scale) / $H }
}
if ($Mode -eq "calibrate" -and $Out) {
  $g = [System.Drawing.Graphics]::FromImage($full)
  $pen = New-Object System.Drawing.Pen ([System.Drawing.Color]::Lime), 4
  $g.DrawRectangle($pen, $rx, $ry, $rw, $rh)
  $pen2 = New-Object System.Drawing.Pen ([System.Drawing.Color]::Magenta), 2
  foreach ($l in $lines) { $g.DrawRectangle($pen2, [int]($l.x * $W), [int]($l.y * $H), [int](($l.x2 - $l.x) * $W), [int](($l.y2 - $l.y) * $H)) }
  $g.Dispose(); $full.Save($Out, [System.Drawing.Imaging.ImageFormat]::Png)
}
$crop.Dispose(); $full.Dispose(); Remove-Item $tmp -ErrorAction SilentlyContinue
$o = [pscustomobject]@{ lang = $engine.RecognizerLanguage.LanguageTag; width = $W; height = $H; lines = @($lines) }
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
Write-Output (ConvertTo-Json $o -Depth 4 -Compress)
'''


def windows_ocr(region: tuple[float, float, float, float] = OCR_REGION, calibrate_out: Path | None = None,
                image_path: Path | None = None, timeout: float = OCR_TIMEOUT_SEC) -> dict | None:
    """Capture the primary screen (or read image_path), OCR the region. -> {"lang", "lines": [{text,x,y,x2,y2}]}"""
    if os.name != "nt":
        return None
    ps1 = Path(tempfile.gettempdir()) / "lol_coach_mayhem_ocr.ps1"
    try:
        if not ps1.exists() or ps1.read_text(encoding="utf-8-sig") != OCR_PS1:
            ps1.write_text(OCR_PS1, encoding="utf-8-sig")
        args = ["powershell", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", str(ps1),
                "-X0", str(region[0]), "-Y0", str(region[1]), "-X1", str(region[2]), "-Y1", str(region[3]),
                "-Scale", str(OCR_SCALE), "-Lang", OCR_LANG]
        if calibrate_out:
            args += ["-Mode", "calibrate", "-Out", str(calibrate_out)]
        if image_path:
            args += ["-ImagePath", str(image_path)]
        # below-normal priority child so OCR never competes with the game for CPU
        flags = getattr(subprocess, "CREATE_NO_WINDOW", 0) | getattr(subprocess, "BELOW_NORMAL_PRIORITY_CLASS", 0)
        r = subprocess.run(args, capture_output=True, timeout=timeout, creationflags=flags)
        out = r.stdout.decode("utf-8", "replace").strip()
        if r.returncode != 0 or not out:
            err = r.stderr.decode("utf-8", "replace").strip().splitlines()
            log(f"[MAYHEM] OCR lỗi: {err[0] if err else r.returncode}")
            return None
        res = json.loads(out.splitlines()[-1])
        lines = res.get("lines") or []
        res["lines"] = [lines] if isinstance(lines, dict) else lines
        return res
    except (OSError, ValueError, subprocess.TimeoutExpired) as e:
        log(f"[MAYHEM] OCR lỗi: {e}")
        return None


def offers_from_ocr(res: dict | None, db: AugmentDB) -> tuple[list[dict], str]:
    """OCR lines -> augment cards left to right (max 4) + the name language they were read in."""
    if not res:
        return [], ""
    lines = [l for l in res.get("lines", []) if isinstance(l, dict) and l.get("text")]
    cands = []
    missed: list[str] = []
    for i, l in enumerate(lines):
        texts = [l["text"]]
        # two-line titles: join with the next line if it sits right under it in the same column
        for m in lines[i + 1:i + 3]:
            if abs((m["x"] + m["x2"]) / 2 - (l["x"] + l["x2"]) / 2) < 0.04 and 0 < m["y"] - l["y2"] < 0.03:
                texts.append(l["text"] + " " + m["text"])
        for t in texts:
            if len(fold(t)) < 3:
                continue
            a, s, lang = db.match(t)
            if a and s >= OCR_MATCH_MIN and len(fold(t)) <= 1.6 * len(fold(aug_name(a, lang))) + 3:
                cands.append((s, (l["x"] + l["x2"]) / 2, l["y"], a, lang))
            elif t is texts[0] and len(fold(t)) <= OCR_LOG_MAX_CHARS:
                missed.append(t)
    cands.sort(key=lambda c: -c[0])
    chosen: list[tuple[float, float, float, dict, str]] = []
    for c in cands:
        if any(abs(c[1] - k[1]) < OCR_COLUMN_GAP or c[3]["id"] == k[3]["id"] for k in chosen):
            continue
        chosen.append(c)
        if len(chosen) == 4:
            break
    chosen.sort(key=lambda c: c[1])
    if missed and len(chosen) < AUTO_OCR_MIN_CARDS:
        log(f"[MAYHEM] OCR không khớp tên lõi ({len(chosen)} thẻ nhận ra): "
            + " | ".join(repr(unicodedata.normalize("NFC", t)) for t in missed[:OCR_LOG_MAX_LINES]))
    langs = [c[4] for c in chosen]
    lang = max(set(langs), key=langs.count) if langs else ""
    return [c[3] for c in chosen], lang


# ---------------------------------------------------------------------------
# live API helpers
# ---------------------------------------------------------------------------


def fetch_live(timeout: float = 2.0) -> dict | None:
    try:
        with urllib.request.urlopen(API_URL, context=_SSL, timeout=timeout) as r:
            return json.loads(r.read().decode("utf-8"))
    except (OSError, ValueError):
        return None


def is_aram(data: dict) -> bool:
    gd = data.get("gameData", {}) or {}
    try:
        map_no = int(gd.get("mapNumber") or 0)
    except (TypeError, ValueError):
        map_no = 0
    return map_no == ARAM_MAP or str(gd.get("gameMode", "")).upper() in ARAM_MODES


def is_mayhem(data: dict) -> bool:
    """ARAM Mayhem only (classic ARAM is False): the only mode where auto OCR may run."""
    gd = data.get("gameData", {}) or {}
    return is_aram(data) and str(gd.get("gameMode", "")).upper() in MAYHEM_MODES


def _low_thread_priority() -> None:
    """Drop the calling thread to THREAD_PRIORITY_LOWEST (Windows); best effort."""
    if os.name != "nt":
        return
    try:
        import ctypes
        k32 = ctypes.windll.kernel32
        k32.SetThreadPriority(k32.GetCurrentThread(), -2)
    except Exception:
        pass


def _me(data: dict) -> dict | None:
    act = data.get("activePlayer", {}) or {}
    me_id = act.get("riotId") or act.get("summonerName")
    return next((p for p in data.get("allPlayers", []) if (p.get("riotId") or p.get("summonerName")) == me_id), None)


def find_augment_fields(obj: object, path: str = "") -> list[tuple[str, object]]:
    """Every key containing 'augment' anywhere in the payload (the API shape for Mayhem is unverified)."""
    out: list[tuple[str, object]] = []
    if isinstance(obj, dict):
        for k, v in obj.items():
            p = f"{path}.{k}" if path else str(k)
            if "augment" in str(k).lower():
                out.append((p, v))
            out += find_augment_fields(v, p)
    elif isinstance(obj, list):
        for i, v in enumerate(obj[:50]):
            out += find_augment_fields(v, f"{path}[{i}]")
    return out


def api_picks(data: dict, db: AugmentDB) -> list[dict]:
    """Chosen augments if the Live Client API exposes them for the active player (unverified; none known)."""
    found: list[dict] = []
    act = data.get("activePlayer", {}) or {}
    me = _me(data) or {}
    for _, v in find_augment_fields(act) + find_augment_fields(me):
        vals = v if isinstance(v, list) else [v]
        for item in vals:
            names = []
            if isinstance(item, str):
                names = [item]
            elif isinstance(item, dict):
                names = [str(item.get(k)) for k in ("displayName", "name", "rawDisplayName", "id", "apiName") if item.get(k)]
            for n in names:
                a, s, _ = db.match(n.split("/")[-1])
                if a and s >= 0.85 and a not in found:
                    found.append(a)
    return found


# ---------------------------------------------------------------------------
# advisor (the part lol_coach.py calls)
# ---------------------------------------------------------------------------


class MayhemAdvisor:
    def __init__(self, base: Path = MAYHEM_DIR, db: AugmentDB | None = None, champs: dict | None = None,
                  ocr=None, online: bool = True, clock=time.time, write_files: bool = True,
                  ocr_enabled: bool = True, auto_ocr: bool = True, ocr_async: bool = True,
                  store: "ms.MayhemStore | None" = None, items: dict | None = None, item_name=None,
                  builds: bool = True) -> None:
        self.base = base
        if store is None:
            store = (db.store if db is not None and db.store is not None else
                     ms.get_store(base / "store") if base == MAYHEM_DIR else ms.MayhemStore(base / "store"))
        self.store = store
        self._db_injected = db is not None
        self.db = db or AugmentDB.load(base, store)
        self.online = online
        if online:
            store.refresh_async()  # cache already loaded; this only checks for a new patch in the background
        self._items = items  # Data Dragon item table override (tests); default: the store's
        self._item_name = item_name
        self.builds = builds  # build advice from enemy items (needs the item table)
        self.selector = TipSelector()  # build lines: one per turn, priority by kind (tip_selector.KINDS)
        self._build_t = -1e9
        self._champs = champs
        self.ocr = ocr if ocr is not None else (lambda: windows_ocr())
        self.ocr_enabled = ocr_enabled  # legacy, no effect: the button always reads, auto follows the rule above
        self.auto_ocr = auto_ocr  # (b) auto read at Mayhem milestones; False = button only
        self.ocr_async = ocr_async  # auto runs in a low-priority worker thread (False: inline, for tests)
        self.clock = clock
        self.write_files = write_files
        self.state = self._load_state()
        self.prof: dict | None = None
        self.intro_done = False
        self.last_level = 0
        self.flash = False
        self.burst: dict | None = None  # active milestone burst {level, start, tries, last, best}
        self._job: dict | None = None  # in-flight auto OCR run
        self._last_skip = ""
        self.ocr_runs: list[tuple[str, int]] = []  # (reason, level) of every OCR run, for tests/diagnostics

    # ---- state ----
    def _state_path(self) -> Path:
        return self.base / STATE_NAME

    def _load_state(self) -> dict:
        s = _load_json(self._state_path()) if self.write_files else None
        return s if isinstance(s, dict) else self._empty("", "", 0.0)

    @staticmethod
    def _empty(key: str, champ: str, start: float) -> dict:
        return {"game_key": key, "champion": champ, "start_epoch": start, "picks": [], "offers": [],
                "pending": None, "levels_done": [], "advised": 0}

    def save(self) -> None:
        if self.write_files:
            _save_json(self._state_path(), self.state)

    def reset(self, key: str = "", champ: str = "", start: float = 0.0) -> None:
        self.cancel_ocr()
        self.state = self._empty(key, champ, start)
        self.save()

    def picks(self) -> list[dict]:
        return [self.db.by_id[i] for i in self.state["picks"] if i in self.db.by_id]

    def champs(self) -> dict:
        if self._champs is None:
            try:
                self._champs = ensure_champions(self.base, online=self.online)
            except (OSError, ValueError):
                self._champs = {}
        return self._champs

    def set_champion(self, name: str) -> dict:
        cid = _champ_key(name, self.champs()) or name
        text = champion_spell_text(cid, self.base, online=self.online) if self.champs() else ""
        self.prof = champion_profile(name, self.champs(), text)
        if self.flash:
            self.prof["traits"].add("flash")
        real = self.store.champion(cid) or self.store.champion(name)
        if real and real.get("tier"):  # real Mayhem tier beats the hand table
            self.prof.update(tier=real["tier"], wr=real["wr"], pr=real.get("pr"), tier_source=ms.ARAMKIT_CREDIT)
        self.store.champion_augments(cid, fetch_missing=self.online)  # per-champion augment tiers, background
        return self.prof

    def items_db(self) -> dict:
        return self._items if self._items is not None else self.store.items

    def item_name(self, iid: int) -> str:
        if self._item_name is None:
            try:
                from item_names import item_name as _n  # noqa: PLC0415
                self._item_name = _n
            except Exception:  # noqa: BLE001
                self._item_name = lambda i: (self.items_db().get(str(i)) or {}).get("name") or f"món {i}"
        return self._item_name(iid)

    def _maybe_reload_db(self) -> None:
        """New game only: pick up augments the background refresh stored (never mid-offer)."""
        if not self._db_injected and self.store.generation != self.db.generation and not self.state.get("pending"):
            self.db = AugmentDB.load(self.base, self.store)
            log(f"[MAYHEM] Dữ liệu lõi mới: {self.db.source}, bản {self.db.patch}, {len(self.db.augs)} lõi")

    # ---- game tracking ----
    def _sync_game(self, data: dict) -> list[str]:
        me = _me(data) or {}
        champ = me.get("championName") or ""
        key = f"{me.get('riotId') or me.get('summonerName') or '?'}|{champ}"
        t = float((data.get("gameData") or {}).get("gameTime", 0.0))
        start = self.clock() - t
        st = self.state
        if st.get("game_key") != key or abs(float(st.get("start_epoch", 0)) - start) > 120:
            self.reset(key, champ, start)
            self.intro_done = False
            self.last_level = 0
            self.selector = TipSelector()
            self._build_t = -1e9
            if self.online:
                self.store.refresh_async()
            self._maybe_reload_db()
        if champ and (self.prof is None or self.prof.get("champ_name") != champ):
            spells = me.get("summonerSpells") or {}
            self.flash = any("flash" in fold(str(s.get("displayName", "")) + " " + str(s.get("rawDisplayName", "")))
                             or "toc bien" in fold(str(s.get("displayName", ""))) for s in spells.values() if isinstance(s, dict))
            self.set_champion(champ)
            self.prof["champ_name"] = champ
        return []

    def step(self, data: dict) -> list[str]:
        out = self._sync_game(data)
        if self.prof is None:
            return out
        if not self.intro_done:
            self.intro_done = True
            tier = self.prof.get("tier", "")
            out.append(f"ARAM Hỗn Loạn với {self.prof['name']}" + (f" (bậc {tier})" if tier else "") +
                        f". Tôi sẽ đọc thẻ lõi ở các cấp {', '.join(map(str, AUG_LEVELS))}; bấm OCR hoặc gõ tên thẻ.")
        # chosen augments from the API, if it ever exposes them
        from_api = api_picks(data, self.db)
        if from_api:
            ids = [a["id"] for a in from_api]
            if ids != self.state["picks"]:
                self.state["picks"] = ids
                self.state["pending"] = None
                self.save()
                if self.burst is not None:
                    out += self._end_burst("người chơi đã chọn lõi")
        me = _me(data) or {}
        level = int(me.get("level") or (data.get("activePlayer") or {}).get("level") or 0)
        self.last_level = max(self.last_level, level)
        out += self._auto_ocr(data, level)
        out += self._build_tips(data, me)
        return out

    # ---- build advice (mayhem_build.py) ----
    def _build_tips(self, data: dict, me: dict) -> list[str]:
        """Enemy-item counters, augment-required items, boots, elixir: through the TipSelector, one per turn."""
        items = self.items_db()
        if not self.builds or self.prof is None or not items or not me:
            return []
        t = float((data.get("gameData") or {}).get("gameTime", 0.0))
        if t - self._build_t < BUILD_EVAL_SEC:
            return self.selector.select([], t)
        self._build_t = t
        cands: list[str] = []
        kinds: dict[str, str] = {}
        lst = mb.buy_list(data, me, self.prof, self.picks(), items)
        line = mb.buy_line(lst, self.item_name)
        if line and line != self.state.get("buy_line"):
            self.state["buy_line"] = line
            cands.append(line)
            kinds[line] = "mayhem_item" if any(why.startswith("lõi") for _, why in lst) else "mayhem_counter"
        said = self.state.setdefault("said", [])
        if "boots" not in said:
            b = mb.boots_tip(data, me, items)
            if b:
                said.append("boots")
                cands.append(b)
                kinds[b] = "mayhem_boots"
        if "elixir" not in said:
            e = mb.elixir_tip(data, me, self.prof, items, self.champs(), self.item_name)
            if e:
                said.append("elixir")
                cands.append(e)
                kinds[e] = "mayhem_elixir"
        if cands:
            self.save()
        return self.selector.select(cands, t, kinds)

    # ---- OCR trigger (owner rule, see MAYHEM_MODES / AUTO_OCR_* above) ----
    @property
    def want_level(self) -> int:
        """Milestone level being read right now (0 = none)."""
        return int(self.burst["level"]) if self.burst else 0

    def _skip(self, why: str) -> None:
        if why != self._last_skip:  # log each skip reason once, not every poll
            self._last_skip = why
            log(f"[MAYHEM] OCR bỏ qua: {why}")

    def _auto_gate(self, data: dict, level: int) -> str:
        """'' if an auto burst may start now, else the reason it may not."""
        if not self.auto_ocr:
            return "auto OCR tắt (chỉ nút bấm)"
        if not is_aram(data):
            return "không phải ARAM (SR/chế độ khác)"
        if not is_mayhem(data):
            return "ARAM thường, không phải Mayhem"
        if level not in AUG_LEVELS:
            return f"cấp {level} không phải mốc chọn lõi {AUG_LEVELS}"
        if level in self.state.get("levels_done", []):
            return f"mốc cấp {level} đã đọc xong"
        return ""

    def cancel_ocr(self) -> None:
        """Drop the in-flight auto run (its result is ignored) and the active burst (milestone not marked)."""
        if self._job is not None:
            self._job["cancelled"] = True
            self._job = None
        self.burst = None

    def _run_ocr(self) -> dict | None:
        try:
            return self.ocr()
        except Exception as e:
            log(f"[MAYHEM] OCR lỗi: {e}")
            return None

    def _start_job(self, level: int) -> None:
        job = {"level": level, "t": self.clock(), "res": None, "done": False, "cancelled": False}
        self._job = job
        self.ocr_runs.append(("auto-level", level))

        def work() -> None:
            _low_thread_priority()
            job["res"] = self._run_ocr()
            job["done"] = True

        if self.ocr_async:
            threading.Thread(target=work, daemon=True, name="mayhem-ocr").start()
        else:
            work()

    def _collect(self, now: float) -> list[str]:
        job = self._job
        if job is None:
            return []
        if not job["done"]:
            if now - job["t"] > OCR_TIMEOUT_SEC + 2.0:  # stuck run: abandon it, the burst may go on
                job["cancelled"] = True
                self._job = None
                log(f"[MAYHEM] OCR quá {OCR_TIMEOUT_SEC:.0f}s, bỏ lần đọc này")
            return []
        self._job = None
        b = self.burst
        if job["cancelled"] or b is None or job["level"] != b["level"]:
            return []
        offers, lang = offers_from_ocr(job["res"], self.db)
        if len(offers) >= AUTO_OCR_MIN_CARDS:
            out = self.offer(offers, level=b["level"], lang=lang or SPEAK_LANG)
            return out + self._end_burst(f"đọc được {len(offers)} thẻ")
        if len(offers) >= 2 and (b["best"] is None or len(offers) > len(b["best"][0])):
            b["best"] = (offers, lang)
        return []

    def _end_burst(self, why: str, advise_partial: bool = False) -> list[str]:
        b = self.burst
        if b is None:
            return []
        self.cancel_ocr()
        if b["level"] not in self.state.setdefault("levels_done", []):
            self.state["levels_done"].append(b["level"])
        self.save()
        log(f"[MAYHEM] OCR auto dừng ở mốc cấp {b['level']}: {why} ({b['tries']} lần), ngủ tới mốc kế")
        if advise_partial and b["best"] is not None:
            offers, lang = b["best"]
            return self.offer(offers, level=b["level"], lang=lang or SPEAK_LANG)
        return []

    def _auto_ocr(self, data: dict, level: int) -> list[str]:
        now = self.clock()
        out = self._collect(now)
        b = self.burst
        if b is not None:
            if not is_mayhem(data):
                self.cancel_ocr()
            elif level > b["level"]:
                out += self._end_burst("người chơi đã lên cấp tiếp")
            elif now - b["start"] > AUTO_OCR_WINDOW_SEC:
                out += self._end_burst(f"quá hạn {AUTO_OCR_WINDOW_SEC:.0f}s", advise_partial=True)
            elif b["tries"] >= AUTO_OCR_MAX_TRIES and self._job is None:
                out += self._end_burst("hết lượt đọc", advise_partial=True)
        if self.burst is None:
            why = self._auto_gate(data, level)
            if why:
                self._skip(why)
                return out
            self._last_skip = ""
            self.burst = {"level": level, "start": now, "tries": 0, "last": -999.0, "best": None}
        b = self.burst
        if self._job is None and b["tries"] < AUTO_OCR_MAX_TRIES and now - b["last"] >= AUTO_OCR_GAP_SEC:
            b["tries"] += 1
            b["last"] = now
            log(f"[MAYHEM] OCR chạy (auto-level): mốc cấp {b['level']}, lần {b['tries']}/{AUTO_OCR_MAX_TRIES}")
            self._start_job(b["level"])
            out += self._collect(now)  # inline mode finishes at once
        return out

    # ---- offers / picks ----
    def read_screen(self, level: int = 0, quiet: bool = False) -> list[str] | None:
        """Button / manual read: always runs now, cancels any in-flight auto run and resets the burst."""
        b = self.burst
        if self._job is not None:
            self._job["cancelled"] = True
            self._job = None
        level = level or (b["level"] if b else 0)
        log("[MAYHEM] OCR chạy (button)" + (f": mốc cấp {level}" if level else ""))
        self.ocr_runs.append(("button", level))
        res = self._run_ocr()
        offers, lang = offers_from_ocr(res, self.db)
        if b is not None and self.burst is b:
            if len(offers) >= AUTO_OCR_MIN_CARDS:
                self._end_burst("đã đọc bằng nút")
            else:  # reset the burst: fresh tries and window from now
                b.update(start=self.clock(), tries=0, last=self.clock())
        if len(offers) < 2:
            if quiet:
                return None
            return ["Không đọc được thẻ lõi trên màn hình. Mở màn hình chọn lõi rồi bấm OCR, hoặc gõ tên."]
        return self.offer(offers, level=level, lang=lang or SPEAK_LANG)

    def offer(self, offers: list[dict], level: int = 0, lang: str = SPEAK_LANG) -> list[str]:
        if self.prof is None:
            self.set_champion(self.state.get("champion") or "")
        out: list[str] = []
        pend = self.state.get("pending")
        ids = [a["id"] for a in offers]
        if pend and pend.get("ids") == ids:
            return []  # same screen already advised
        same_screen = bool(pend) and len(set(pend.get("ids", [])) & set(ids)) >= 1  # a reroll keeps the others
        if pend and not same_screen:
            out.append("Chưa biết bạn chọn thẻ nào ở lần trước; gõ tên lõi đó khi tiện để tôi tính combo đúng.")
            self.state["offers"].append({"ids": pend["ids"], "chosen": None, "level": pend.get("level", 0)})
        if same_screen and not level:
            level = pend.get("level", 0)
        speech, full = advise(offers, self.prof, self.picks(), self.db, level, lang, first=self.state.get("advised", 0) == 0)
        self.state["pending"] = {"ids": ids, "level": level, "lang": lang, "t": self.clock()}
        self.state["advised"] = int(self.state.get("advised", 0)) + 1
        self.save()
        self._write_advice(full)
        log("[MAYHEM]\n" + full)
        return out + [speech]

    def offer_names(self, names: list[str], level: int = 0) -> list[str]:
        offers, bad, langs = [], [], []
        for n in names:
            a, s, lang = self.db.match(n)
            if a and s >= 0.6:
                offers.append(a)
                langs.append(lang)
            else:
                bad.append(n)
        msg = [f"Không nhận ra: {', '.join(bad)}."] if bad else []
        if not offers:
            return msg
        lang = max(set(langs), key=langs.count)
        return msg + self.offer(offers, level=level, lang=lang)

    def choose(self, which: str) -> list[str]:
        pend = self.state.get("pending")
        aug = None
        if which.strip().isdigit() and pend:
            i = int(which.strip()) - 1
            if 0 <= i < len(pend["ids"]):
                aug = self.db.by_id.get(pend["ids"][i])
        elif which.strip():
            a, s, _ = self.db.match(which)
            aug = a if a and s >= 0.6 else None
        if not aug:
            return ["Không xác định được thẻ đã chọn."]
        if aug["id"] not in self.state["picks"]:
            self.state["picks"].append(aug["id"])
        if self.burst is not None:
            self._end_burst("người chơi đã chọn lõi")
        if pend:
            self.state["offers"].append({"ids": pend["ids"], "chosen": aug["id"], "level": pend.get("level", 0)})
            self.state["pending"] = None
        self.save()
        lang = (pend or {}).get("lang", SPEAK_LANG)
        hint = combo_hint(self.prof, self.picks()) if self.prof else ""
        return [f"Đã ghi nhận {aug_name(aug, lang)}. {hint}".strip()]

    def pick(self, idx: object) -> list[str]:
        """Player confirms the card taken (overlay badge/button, cmd "pick", 1..PICK_MAX). Riot exposes no
        chosen augment, so this is the only source besides typing; it is saved in current_game.json."""
        try:
            i = int(str(idx).strip())
        except ValueError:
            return ["Số thẻ không hợp lệ."]
        pend = self.state.get("pending")
        if not pend or not pend.get("ids"):
            return ["Chưa có thẻ lõi nào đang chờ chọn. Bấm OCR khi màn chọn lõi hiện ra."]
        n = min(PICK_MAX, len(pend["ids"]))
        if not 1 <= i <= n:
            return [f"Chỉ chọn thẻ từ 1 đến {n}."]
        aug = self.db.by_id.get(pend["ids"][i - 1])
        out = self.choose(str(i))
        log(f"[MAYHEM] Xác nhận lõi thẻ {i}: {aug['name_en'] if aug else '?'}; đang có: "
            + ", ".join(a["name_en"] for a in self.picks()))
        items = self.items_db()
        need = mb.augment_items([aug], items) if aug and items else []
        if need:
            out.append(f"Lõi này cần {self.item_name(need[0][0])}: mua món đó trước.")
            self._build_t = -1e9  # re-evaluate the buy list on the next poll
        return out

    def on_key(self, ch: str) -> list[str]:
        ch = (ch or "").lower()
        if ch == "g":
            return self.read_screen(level=self.want_level or 0)
        if ch in "1234" and ch and self.state.get("pending"):
            return self.choose(ch)
        if ch == "t":
            try:
                txt = input("Tên các thẻ (cách nhau bởi ;), hoặc 'chon <tên>': ").strip()
            except (EOFError, OSError):
                return []
            if txt.lower().startswith(("chon ", "chọn ", "chose ")):
                return self.choose(txt.split(" ", 1)[1])
            return self.offer_names([x for x in re.split(r"[;,\n]", txt) if x.strip()])
        return []

    def _write_advice(self, text: str) -> None:
        if self.write_files:
            self.base.mkdir(parents=True, exist_ok=True)
            (self.base / ADVICE_NAME).write_text(text + "\n", encoding="utf-8")


# ---------------------------------------------------------------------------
# CLI
# ---------------------------------------------------------------------------


def _speak(lines: list[str], voice: bool) -> None:
    for l in lines:
        log(l)
    if voice and lines:
        try:
            from lol_coach import speak  # noqa: PLC0415  (lazy: lol_coach imports this module)
            for l in lines:
                speak(l)
            time.sleep(1.0)
        except Exception:  # noqa: BLE001
            pass


def _advisor_from_live(champ: str | None) -> MayhemAdvisor:
    adv = MayhemAdvisor()
    data = fetch_live()
    if data and not champ:
        adv._sync_game(data)
    if champ:
        adv.state["champion"] = champ
        adv.set_champion(champ)
        adv.save()
    elif adv.prof is None and adv.state.get("champion"):
        adv.set_champion(adv.state["champion"])
    if adv.prof is None:
        print("Không có trận đang chạy và chưa biết tướng: thêm --champ <Tên>.", flush=True)
        sys.exit(2)
    return adv


def run_demo() -> None:
    """Offline end-to-end fake game: ARAM payloads, stubbed OCR, picks, persistence in a temp dir."""
    base = Path(tempfile.mkdtemp(prefix="mayhem_demo_"))
    db = AugmentDB(sample_db())
    screens = [
        [("Witchful Thinking", 0.33), ("Blunt Force", 0.5), ("Leg Day", 0.67)],
        [("Deft", 0.33), ("Big Brain", 0.5), ("Recursion", 0.67)],
        [("Jeweled Gauntlet", 0.33), ("Eureka", 0.5), ("Dual Wield", 0.67)],
    ]
    cur = {"i": -1}

    def fake_ocr() -> dict:
        if cur["i"] < 0:
            return {"lines": []}
        return {"lang": "en-US", "lines": [{"text": n, "x": x - 0.04, "x2": x + 0.04, "y": 0.4, "y2": 0.43}
                                           for n, x in screens[cur["i"]]]}

    t0 = [1000.0]
    adv = MayhemAdvisor(base=base, db=db, champs={}, ocr=fake_ocr, online=False, clock=lambda: t0[0], ocr_async=False)

    def game(t: float, level: int) -> dict:
        return {"gameData": {"gameTime": t, "gameMode": "KIWI", "mapNumber": 12},
                "activePlayer": {"riotId": "Me#VN2", "level": level},
                "allPlayers": [{"riotId": "Me#VN2", "championName": "Lux", "level": level, "team": "ORDER"}]}

    print(f"Demo, thư mục tạm {base}\n", flush=True)
    plan = [(10, 3, 0, "2"), (420, 7, 1, "2"), (900, 11, 2, None)]
    for t, lv, scr, pick in plan:
        t0[0] = 1000.0 + t
        cur["i"] = scr
        for line in adv.step(game(t, lv)):
            print("[NÓI] " + line, flush=True)
        if pick:
            for line in adv.on_key(pick):
                print("[NÓI] " + line, flush=True)
        print()
    print("current_game.json:", (base / STATE_NAME).read_text(encoding="utf-8")[:400], flush=True)


def main(argv: list[str]) -> None:
    def arg(flag: str) -> str | None:
        return argv[argv.index(flag) + 1] if flag in argv and argv.index(flag) + 1 < len(argv) else None

    voice = "--say" in argv
    if "--update-data-legacy" in argv:
        update_data(keep_raw="--keep-raw" in argv)
    elif "--update-data" in argv:
        st = ms.get_store(MAYHEM_DIR / "store")
        st.refresh(force="--force" in argv)
        print(f"Kho lõi: {len(st.augments)} lõi, Data Dragon {st.meta.get('dd_version')}, ARAMKit "
              f"{st.meta.get('ak_version')} ({st.meta.get('ak_dataDate')}), {len(st.champions)} tướng, "
              f"{len(st.items)} món đồ. Thư mục {st.folder}")
    elif "--dump" in argv:
        data = fetch_live(timeout=5)
        if not data:
            print("Không có trận đang chạy (127.0.0.1:2999 không trả lời).")
            sys.exit(1)
        MAYHEM_DIR.mkdir(parents=True, exist_ok=True)
        path = MAYHEM_DIR / f"dump_{time.strftime('%Y%m%d_%H%M%S')}.json"
        path.write_text(json.dumps(data, ensure_ascii=False, indent=1), encoding="utf-8")
        gd = data.get("gameData", {})
        print(f"Đã lưu {path}\ngameMode={gd.get('gameMode')} mapNumber={gd.get('mapNumber')}")
        mode = str(gd.get("gameMode", "")).upper()
        print(f"MAYHEM_MODES hiện tại: {sorted(MAYHEM_MODES)}" + ("" if mode in MAYHEM_MODES or mode in ("ARAM", "CLASSIC") else
              f"  -> nếu đây là trận Mayhem, thêm '{mode}' vào {MODES_ENV} hoặc {MAYHEM_DIR / CONFIG_NAME}"))
        fields = find_augment_fields(data)
        print("Trường có chữ 'augment':", [p for p, _ in fields] or "không có")
        evs = {e.get("EventName") for e in (data.get("events") or {}).get("Events", [])}
        print("Các loại sự kiện:", sorted(evs))
    elif "--calibrate" in argv:
        db = AugmentDB.load()
        out = MAYHEM_DIR / "calibrate.png"
        MAYHEM_DIR.mkdir(parents=True, exist_ok=True)
        res = windows_ocr(calibrate_out=out, timeout=20.0)
        if res:
            print(f"Ảnh: {out}  ({res.get('width')}x{res.get('height')}, OCR {res.get('lang')})")
            print(f"Khung OCR_REGION={OCR_REGION} (xanh lá), dòng đọc được (hồng):")
            for l in res["lines"]:
                a, s, lang = db.match(l["text"])
                hit = f" -> {aug_name(a, lang)} ({s:.2f})" if a and s >= OCR_MATCH_MIN else ""
                print(f"  x={l['x']:.3f}-{l['x2']:.3f} y={l['y']:.3f}  {l['text']}{hit}")
            offers, _ = offers_from_ocr(res, db)
            print("Thẻ nhận ra:", [a["name_en"] for a in offers] or "không")
    elif "--ocr" in argv:
        adv = _advisor_from_live(arg("--champ"))
        _speak(adv.read_screen(), voice)
    elif "--pick" in argv:
        adv = _advisor_from_live(arg("--champ"))
        names = [x for x in re.split(r"[;\n]", arg("--pick") or "") if x.strip()]
        _speak(adv.offer_names(names, level=int(arg("--level") or 0)), voice)
    elif "--chose" in argv:
        adv = _advisor_from_live(arg("--champ"))
        _speak(adv.choose(arg("--chose") or ""), voice)
    elif "--status" in argv:
        adv = MayhemAdvisor(online=False)
        print(json.dumps(adv.state, ensure_ascii=False, indent=1))
        print("Đã chọn:", [a["name_en"] for a in adv.picks()])
        print(f"Dữ liệu lõi: {adv.db.source}, bản {adv.db.patch}, {len(adv.db.augs)} lõi; "
              f"tierlist: {adv.db.tier_source or 'không có'}; số liệu thật: {adv.db.data_source() or 'chưa có'}")
        print(f"MAYHEM_MODES: {sorted(MAYHEM_MODES)}")
    elif "--reset" in argv:
        MayhemAdvisor(online=False).reset()
        print("Đã xoá trạng thái trận.")
    elif "--interactive" in argv:
        adv = _advisor_from_live(arg("--champ"))
        print("Gõ: tên thẻ cách nhau bởi ;  |  1/2/3 = thẻ đã chọn  |  chon <tên>  |  g = đọc màn hình  |  "
              "champ <tên>  |  reset  |  q")
        while True:
            try:
                txt = input("> ").strip()
            except (EOFError, KeyboardInterrupt):
                break
            if txt in ("q", "quit", "exit"):
                break
            if not txt:
                continue
            if txt in ("1", "2", "3", "4"):
                lines = adv.choose(txt)
            elif txt.lower() == "g":
                lines = adv.read_screen()
            elif txt.lower().startswith("champ "):
                adv.state["champion"] = txt[6:].strip()
                lines = [profile_vi(adv.set_champion(txt[6:].strip()))]
                adv.save()
            elif txt.lower() == "reset":
                champ = adv.state.get("champion", "")
                adv.reset(champ=champ)
                adv.state["champion"] = champ
                lines = ["Đã xoá các lõi đã chọn."]
            elif txt.lower().startswith(("chon ", "chọn ")):
                lines = adv.choose(txt.split(" ", 1)[1])
            else:
                lines = adv.offer_names([x for x in re.split(r"[;\n]", txt) if x.strip()])
            _speak(lines, voice)
    elif "--demo" in argv:
        run_demo()
    else:
        print(__doc__)


if __name__ == "__main__":
    main(sys.argv[1:])
