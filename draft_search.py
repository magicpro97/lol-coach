"""draft_search.py - local searchable knowledge base for the champion-select coach.

Layer 1 (always, stdlib only): SQLite + FTS5 full-text search over champion docs
         (falls back to an in-process inverted index + BM25 if FTS5 is missing).
Layer 2 (optional, on by default with the zero-install backend): "semantic-ish"
         vectors stored as BLOBs in the same SQLite file, brute-force cosine.
         Backends:
           hash  - built-in hashed character n-gram TF-IDF (default, pure Python,
                   uses numpy only if present). Good for typos / partial words.
           st    - sentence_transformers with a model ALREADY in the local
                   Hugging Face cache (HF_HUB_OFFLINE=1 is forced, so nothing is
                   downloaded or sent anywhere). Opt-in:
                   DRAFT_SEARCH_VECTORS=st  (model: DRAFT_SEARCH_ST_MODEL)
           off   - no vectors.
         A remote embedding API is NEVER called. To plug one in yourself, call
         register_embedder("myapi", fn) where fn(list_of_texts) -> list of
         float lists, then build_index(force=True, vectors="myapi"). Left off.

Sources (offline after first fetch):
  * Riot Data Dragon championFull.json (vi_VN + en_US) for the latest version:
    names, titles, tags, enemytips, allytips, passive, spells (cooldown/range).
    championFull.json is the same per-champion data as /champion/<Id>.json,
    bundled into one file (2 requests instead of ~350).
  * draft_coach.py top-level dict/list literals whose names contain COUNTER,
    COMBO, SYNERG, TIER or MATCHUP - read with ast.literal_eval, never imported
    (no side effects, never fails if absent or malformed).
    Convention assumed: COUNTERS[enemy] = [counter picks | (pick, note) | {...}].
  * ~/lol_coach_logs/draft/meta_tiers.json (any reasonable shape).
  * matchups.json (~/lol_coach_logs/draft/ or next to this file):
      {"matchups":[{"champion":"Yone","vs":"Malphite","role":"TOP",
                    "winrate":0.46,"games":1234,"patch":"26.23"}]}
    winrate is the winrate of "champion" when facing "vs".
  * ~/lol_coach_logs/draft/notes.md, one note per line:
      Champion: text                  -> note about Champion
      Champion [TOP]: text            -> note limited to a role
      Champion > Enemy: text          -> Champion counters Enemy (counter_note)
    Lines starting with # are ignored.

CLI:
  python draft_search.py --build [--force] [--vectors hash|st|off]
  python draft_search.py --q "địch hồi máu nhiều" [--role TOP] [-k 5]
  python draft_search.py --counters Soraka --role TOP
  python draft_search.py --explain "Lee Sin"
  python draft_search.py --stats
"""
from __future__ import annotations

import argparse
import ast
import difflib
import hashlib
import json
import math
import os
import re
import sqlite3
import sys
import threading
import time
import unicodedata
import urllib.request
import zlib
from array import array
from collections import Counter, defaultdict

try:  # optional speed-up only
    import numpy as _np
except Exception:  # pragma: no cover
    _np = None

SCHEMA_VERSION = "3"
DDRAGON = "https://ddragon.leagueoflegends.com"
VERSION_CHECK_EVERY = 12 * 3600
ROLES = ("TOP", "JUNGLE", "MIDDLE", "BOTTOM", "UTILITY")  # same codes as draft_coach.py
ROLE_ALIASES = {
    "top": "TOP", "duong tren": "TOP", "jungle": "JUNGLE", "jg": "JUNGLE", "jng": "JUNGLE",
    "rung": "JUNGLE", "di rung": "JUNGLE", "mid": "MIDDLE", "middle": "MIDDLE", "duong giua": "MIDDLE",
    "bot": "BOTTOM", "bottom": "BOTTOM", "adc": "BOTTOM", "ad": "BOTTOM", "xa thu": "BOTTOM",
    "duong duoi": "BOTTOM", "support": "UTILITY", "sup": "UTILITY", "utility": "UTILITY", "ho tro": "UTILITY",
}
KIND_WEIGHT = {"note": 1.6, "counter_note": 1.5, "matchup": 1.4, "enemytip": 1.2, "combo": 1.0,
               "spell": 1.0, "passive": 1.0, "allytip": 0.9, "meta_tier": 0.8, "profile": 0.9}


def _home(*p):
    return os.path.join(os.path.expanduser("~"), "lol_coach_logs", *p)


class Config:
    def __init__(self):
        self.base = os.environ.get("DRAFT_SEARCH_DIR") or _home("draft_search")
        self.db_path = os.path.join(self.base, "kb.sqlite")
        self.cache_dir = os.path.join(self.base, "cache")
        self.draft_dir = _home("draft")
        here = os.path.dirname(os.path.abspath(__file__))
        self.draft_coach_path = os.path.join(here, "draft_coach.py")
        self.meta_tiers_path = os.path.join(self.draft_dir, "meta_tiers.json")
        self.notes_path = os.path.join(self.draft_dir, "notes.md")
        self.matchups_paths = [os.path.join(self.draft_dir, "matchups.json"), os.path.join(here, "matchups.json")]
        self.offline = os.environ.get("DRAFT_SEARCH_OFFLINE") == "1"
        self.vectors = os.environ.get("DRAFT_SEARCH_VECTORS", "hash")
        self.st_model = os.environ.get("DRAFT_SEARCH_ST_MODEL", "")
        self.force_no_fts = False


CFG = Config()


def configure(**kw):
    """Override paths/options (used by tests). Resets the in-memory cache."""
    global CFG
    for k, v in kw.items():
        if not hasattr(CFG, k):
            raise AttributeError(k)
        setattr(CFG, k, v)
        if k == "base":
            CFG.db_path = os.path.join(v, "kb.sqlite")
            CFG.cache_dir = os.path.join(v, "cache")
    _reset_store()


# ----------------------------------------------------------------- text utils
def fold(text: str) -> str:
    """Lowercase + strip Vietnamese diacritics (đ -> d)."""
    if not text:
        return ""
    t = unicodedata.normalize("NFD", text.lower()).replace("đ", "d").replace("ð", "d")
    return "".join(ch for ch in t if unicodedata.category(ch) != "Mn")


def compact(text: str) -> str:
    return re.sub(r"[^a-z0-9]", "", fold(text))


_TAG_RE = re.compile(r"<[^>]+>")
_PH_RE = re.compile(r"\{\{[^}]*\}\}|%i:[^%]*%|@[A-Za-z0-9_.]+@")


def clean(text: str) -> str:
    t = _TAG_RE.sub(" ", text or "")
    t = _PH_RE.sub("", t)
    return re.sub(r"\s+", " ", t).strip()


def tokens(text_folded: str):
    return re.findall(r"[a-z0-9]+", text_folded)


STOP = set("""dich ke tuong cua co la va nhieu rat khi thi nao gi cho voi nhung mot cac de bi duoc
nay do den tu trong ra vao len xuong hay hoac ma nen can phai con se da dang the nhu sao ai minh ban
toi chung no han em anh chi lam khien
the a an of to and or is are in on for with when it its his her their by be as at that this from""".split())

# folded Vietnamese phrase -> English expansions (also used for mechanics)
SYNONYMS = {
    "hoi mau": ["heal", "heals", "healing", "restore", "sustain"],
    "hut mau": ["lifesteal", "omnivamp", "drain"],
    "la chan": ["shield"], "khien": ["shield"],
    "luot": ["dash"], "nhay": ["leap", "jump", "blink"], "dich chuyen": ["teleport", "blink"],
    "choang": ["stun"], "trói": ["root"], "troi": ["root"], "troi chan": ["root"],
    "hat tung": ["knock", "airborne"], "ap che": ["suppress"], "lam cham": ["slow"],
    "cam lang": ["silence"], "khieu khich": ["taunt"], "hoang so": ["fear"], "me hoac": ["charm"],
    "tang hinh": ["invisible", "camouflage", "stealth"], "sat thuong chuan": ["true"],
    "vet thuong sau": ["grievous"], "giam hoi mau": ["grievous"], "khong che": ["stun", "root", "cc"],
    "danh xa": ["ranged", "range"], "can chien": ["melee"], "ca mau": ["poke"], "cau mau": ["poke"],
    "do don": ["tank"], "sat thu": ["assassin"], "dau si": ["fighter"], "phap su": ["mage"],
    "xa thu": ["marksman"], "ho tro": ["support"], "don tay": ["burst"], "don chi mang": ["critical"],
    "toc bien": ["mobility", "dash"], "chieu cuoi": ["ultimate"], "noi tai": ["passive"],
}


# --------------------------------------------------------- mechanics lexicon
MECH = {
    # key: (english regex, folded-vietnamese regex, vi label)
    "heal": (r"\bheal|restores? \d*\s*(health|hp)|regenerat|life ?steal|omnivamp|\bdrain",
             r"hoi (lai )?(\w+ )?mau|hoi phuc|hut mau", "hồi máu"),
    "shield": (r"\bshield", r"la chan|tao khien", "lá chắn"),
    "dash": (r"\bdash|\bleaps?\b|\blunges?\b|\bjumps?\b|\bvaults?\b|charges? (forward|toward)|\bblink|teleport",
             r"\bluot\b|\bnhay\b|dich chuyen|lao (toi|ve|den)", "lướt/nhảy"),
    "hard_cc": (r"\bstun|\broots?\b|\brooting|knock(s|ed|ing)? (up|back|aside)|airborne|suppress|\bcharm|\btaunt|\bfear|\bsleep|\bpull(s|ing)?\b",
                r"choang|troi chan|hat tung|ap che|me hoac|khieu khich|hoang so|ru ngu|day lui", "khống chế cứng"),
    "slow": (r"\bslow", r"lam cham", "làm chậm"),
    "stealth": (r"invisib|camouflag|stealth", r"tang hinh|nguy trang", "tàng hình"),
    "true_damage": (r"true damage", r"sat thuong chuan", "sát thương chuẩn"),
    "pct_hp": (r"(maximum|max|missing|current) health", r"mau toi da|mau da mat|luong mau hien tai", "sát thương theo % máu"),
    "antiheal": (r"grievous", r"vet thuong sau|giam (hieu qua )?hoi mau", "giảm hồi máu"),
    "cc_immune": (r"unstoppable|immune to (crowd control|cc|disables|slows)|cleanse|tenacity|untargetable",
                  r"mien nhiem (hieu ung )?khong che|khong the can pha|khong the bi chon", "miễn khống chế/không thể chọn"),
    "silence": (r"\bsilenc", r"cam lang", "câm lặng"),
}
_MECH_RE = {k: (re.compile(e, re.I), re.compile(v)) for k, (e, v, _) in MECH.items()}
MECH_VI = {k: v[2] for k, v in MECH.items()}


def mechanics_of(text_en: str, text_vi_folded: str):
    out = set()
    for k, (re_en, re_vi) in _MECH_RE.items():
        if (text_en and re_en.search(text_en)) or (text_vi_folded and re_vi.search(text_vi_folded)):
            out.add(k)
    return out


TAG_VI = {"Fighter": "Đấu sĩ", "Tank": "Đỡ đòn", "Mage": "Pháp sư", "Assassin": "Sát thủ",
          "Marksman": "Xạ thủ", "Support": "Hỗ trợ"}
ROLE_VI = {"TOP": "Đường trên", "JUNGLE": "Đi rừng", "MIDDLE": "Đường giữa", "BOTTOM": "Xạ thủ (bot)",
           "UTILITY": "Hỗ trợ"}

# Approximate main roles (hand-written, pre-2026 knowledge; unknown champions fall
# back to a tag heuristic). Overridden/extended by meta_tiers / matchups data.
_ROLE_TABLE = """
TOP: Aatrox Ambessa Camille Chogath Darius DrMundo Fiora Gangplank Garen Gnar Gragas Gwen Heimerdinger Illaoi Irelia Jax Jayce KSante Kayle Kennen Kled Malphite Mordekaiser Nasus Olaf Ornn Pantheon Poppy Quinn Renekton Riven Rumble Ryze Sett Shen Singed Sion Teemo Trundle Tryndamere Urgot Vayne Volibear MonkeyKing Yasuo Yone Yorick Akali Sylas Vladimir Cassiopeia Zac Warwick Aurora Skarner Udyr TahmKench
JUNGLE: Amumu Belveth Briar Diana Ekko Elise Evelynn Fiddlesticks Gragas Graves Hecarim Ivern JarvanIV Karthus Kayn Khazix Kindred LeeSin Lillia MasterYi Nidalee Nocturne Nunu Olaf Poppy Rammus RekSai Rengar Sejuani Shaco Shyvana Skarner Talon Trundle Udyr Vi Viego Volibear Warwick MonkeyKing XinZhao Zac Zed Naafiri Qiyana Jax Brand Zyra Taliyah Pantheon
MIDDLE: Ahri Akali Akshan Anivia Annie AurelionSol Aurora Azir Cassiopeia Corki Diana Ekko Fizz Galio Hwei Irelia Kassadin Katarina Leblanc Lissandra Lux Malzahar Mel Naafiri Neeko Orianna Qiyana Ryze Sylas Syndra Taliyah Talon TwistedFate Veigar Velkoz Vex Viktor Vladimir Xerath Yasuo Yone Zed Ziggs Zoe Smolder Tristana Swain Kennen Heimerdinger Lucian Pantheon Jayce Kayle Malphite
BOTTOM: Aphelios Ashe Caitlyn Draven Ezreal Jhin Jinx Kaisa Kalista KogMaw Lucian MissFortune Nilah Samira Senna Sivir Smolder Tristana Twitch Varus Vayne Xayah Zeri Yunara Ziggs Swain Seraphine Karthus Hwei Corki
UTILITY: Alistar Bard Blitzcrank Brand Braum Janna Karma Leona Lulu Lux Maokai Milio Morgana Nami Nautilus Neeko Pantheon Poppy Pyke Rakan Rell Renata Senna Seraphine Sona Soraka Swain TahmKench Taric Thresh Velkoz Xerath Yuumi Zilean Zyra Mel Hwei Elise Galio Camille Shaco Leblanc Ashe
"""
ROLE_TABLE = defaultdict(list)
for _line in _ROLE_TABLE.strip().splitlines():
    _r, _rnames = _line.split(":", 1)
    for _n in _rnames.split():
        if _r not in ROLE_TABLE[_n]:
            ROLE_TABLE[_n].append(_r)

# extra hand aliases (folded/compact form -> Data Dragon id)
EXTRA_ALIASES = {
    "mf": "MissFortune", "tf": "TwistedFate", "j4": "JarvanIV", "jarvan": "JarvanIV", "asol": "AurelionSol",
    "kog": "KogMaw", "rek": "RekSai", "ww": "Warwick", "mundo": "DrMundo", "cass": "Cassiopeia",
    "kat": "Katarina", "ez": "Ezreal", "yi": "MasterYi", "khi": "MonkeyKing", "wu": "MonkeyKing",
    "monkey": "MonkeyKing", "monkeyking": "MonkeyKing", "nunu": "Nunu", "willump": "Nunu", "lee": "LeeSin",
    "kha": "Khazix", "k6": "Khazix", "cho": "Chogath", "vel": "Velkoz", "lb": "Leblanc", "gp": "Gangplank",
    "heimer": "Heimerdinger", "fiddle": "Fiddlesticks", "fid": "Fiddlesticks", "tk": "TahmKench",
    "tahm": "TahmKench", "xin": "XinZhao", "trynd": "Tryndamere", "noc": "Nocturne", "morde": "Mordekaiser",
    "voli": "Volibear", "blitz": "Blitzcrank", "naut": "Nautilus", "sej": "Sejuani", "ori": "Orianna",
    "seju": "Sejuani", "ksante": "KSante", "belveth": "Belveth", "kaisa": "Kaisa", "renata": "Renata",
    "aphe": "Aphelios", "cait": "Caitlyn", "vlad": "Vladimir", "malph": "Malphite", "hec": "Hecarim",
    "panth": "Pantheon", "eve": "Evelynn", "kass": "Kassadin", "trist": "Tristana", "yum": "Yuumi",
}


# --------------------------------------------------------------- embedders
_EMBEDDERS = {}


def register_embedder(name, fn):
    """Plug in your own dense embedder: fn(list[str]) -> list[list[float]].
    Nothing remote is registered by default."""
    _EMBEDDERS[name] = fn


def _hash_feats(text_f: str):
    feats = Counter()
    for w in tokens(text_f):
        feats["w:" + w] += 1
        p = "#" + w + "#"
        for i in range(len(p) - 2):
            feats[p[i:i + 3]] += 1
    return feats


def _h(feat: str) -> int:
    return zlib.crc32(feat.encode()) & 0xFFFFF


def _st_embedder():
    os.environ.setdefault("HF_HUB_OFFLINE", "1")
    os.environ.setdefault("TRANSFORMERS_OFFLINE", "1")
    from sentence_transformers import SentenceTransformer  # noqa
    cands = [CFG.st_model] if CFG.st_model else [
        "sentence-transformers/paraphrase-multilingual-MiniLM-L12-v2",
        "sentence-transformers/all-MiniLM-L6-v2"]
    last = None
    for m in cands:
        try:
            model = SentenceTransformer(m, device="cpu", local_files_only=True)
            return m, (lambda texts: model.encode(list(texts), normalize_embeddings=True).tolist())
        except Exception as e:  # not cached
            last = e
    raise RuntimeError("no locally cached sentence-transformers model: %s" % last)


# ------------------------------------------------------------------ storage
SCHEMA = """
CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value TEXT);
CREATE TABLE IF NOT EXISTS champions(
  id TEXT PRIMARY KEY, key INTEGER, name_vi TEXT, name_en TEXT, title_vi TEXT, title_en TEXT,
  aliases TEXT, tags TEXT, roles TEXT, range_type TEXT, attack_range REAL, damage_type TEXT,
  mechanics TEXT, info TEXT);
CREATE TABLE IF NOT EXISTS aliases(alias TEXT PRIMARY KEY, champion TEXT, prio INTEGER);
CREATE TABLE IF NOT EXISTS docs(
  id INTEGER PRIMARY KEY, champion TEXT, kind TEXT, role TEXT, vs TEXT, text TEXT, text_en TEXT,
  fold TEXT, source TEXT, sgroup TEXT, patch TEXT, weight REAL, extra TEXT);
CREATE INDEX IF NOT EXISTS docs_ch ON docs(champion);
CREATE INDEX IF NOT EXISTS docs_vs ON docs(vs);
CREATE INDEX IF NOT EXISTS docs_sg ON docs(sgroup);
CREATE TABLE IF NOT EXISTS matchups(champion TEXT, vs TEXT, role TEXT, winrate REAL, games INTEGER,
  patch TEXT, source TEXT);
CREATE TABLE IF NOT EXISTS vectors(doc_id INTEGER PRIMARY KEY, data BLOB);
CREATE TABLE IF NOT EXISTS vec_idf(h INTEGER PRIMARY KEY, idf REAL);
"""


def _fts5_available(conn) -> bool:
    if CFG.force_no_fts:
        return False
    try:
        conn.execute("CREATE VIRTUAL TABLE IF NOT EXISTS temp._fts5probe USING fts5(x)")
        conn.execute("DROP TABLE temp._fts5probe")
        return True
    except sqlite3.OperationalError:
        return False


def _connect():
    os.makedirs(os.path.dirname(CFG.db_path) or ".", exist_ok=True)
    conn = sqlite3.connect(CFG.db_path, check_same_thread=False)
    conn.row_factory = sqlite3.Row
    conn.execute("PRAGMA journal_mode=WAL")
    conn.executescript(SCHEMA)
    return conn


def _meta_get(conn, k, default=None):
    r = conn.execute("SELECT value FROM meta WHERE key=?", (k,)).fetchone()
    return r[0] if r else default


def _meta_set(conn, k, v):
    conn.execute("INSERT OR REPLACE INTO meta(key,value) VALUES(?,?)", (k, str(v)))


# ------------------------------------------------------------ Data Dragon
def _http_json(url, timeout=20):
    req = urllib.request.Request(url, headers={"User-Agent": "lol-coach-draft-search/1"})
    with urllib.request.urlopen(req, timeout=timeout) as r:
        return json.loads(r.read().decode("utf-8"))


def _cached_versions():
    vs = []
    if os.path.isdir(CFG.cache_dir):
        for f in os.listdir(CFG.cache_dir):
            m = re.match(r"vi_VN_championFull_(.+)\.json$", f)
            if m:
                vs.append(m.group(1))
    return sorted(vs, key=lambda v: [int(x) if x.isdigit() else 0 for x in v.split(".")], reverse=True)


def _ddragon_version(conn, force=False):
    cached = _cached_versions()
    last = float(_meta_get(conn, "last_version_check", "0") or 0)
    if CFG.offline or (not force and cached and time.time() - last < VERSION_CHECK_EVERY):
        return cached[0] if cached else None
    try:
        v = _http_json(DDRAGON + "/api/versions.json", timeout=10)[0]
        _meta_set(conn, "last_version_check", time.time())
        return v
    except Exception:
        return cached[0] if cached else None


def _load_ddragon(version):
    """Return {'vi': data, 'en': data} for version, downloading once into cache."""
    out = {}
    os.makedirs(CFG.cache_dir, exist_ok=True)
    for loc, key in (("vi_VN", "vi"), ("en_US", "en")):
        p = os.path.join(CFG.cache_dir, "%s_championFull_%s.json" % (loc, version))
        if not os.path.exists(p) and loc == "en_US":
            alt = os.path.join(CFG.draft_dir, "ddragon_championFull_%s.json" % version)  # draft worker's copy
            if os.path.exists(alt):
                p = alt
        if not os.path.exists(p):
            if CFG.offline:
                continue
            try:
                data = _http_json("%s/cdn/%s/data/%s/championFull.json" % (DDRAGON, version, loc), timeout=60)
                tmp = p + ".tmp"
                with open(tmp, "w", encoding="utf-8") as f:
                    json.dump(data, f, ensure_ascii=False)
                os.replace(tmp, p)
            except Exception as e:
                print("[draft_search] Data Dragon %s download failed: %s" % (loc, e), file=sys.stderr)
                continue
        with open(p, encoding="utf-8") as f:
            out[key] = json.load(f).get("data", {})
    return out


# ------------------------------------------------------------- doc builders
def _champion_rows(dd, version, role_override=None):
    vi, en = dd.get("vi", {}), dd.get("en", {})
    ids = sorted(set(vi) | set(en))
    champs, docs = [], []
    for cid in ids:
        cv, ce = vi.get(cid) or en.get(cid), en.get(cid) or vi.get(cid)
        info = ce.get("info", {})
        stats = ce.get("stats", {})
        rng = float(stats.get("attackrange", 0) or 0)
        atk, mag = info.get("attack", 0), info.get("magic", 0)
        dmg = "AP" if mag >= atk + 3 else ("AD" if atk >= mag + 3 else "hybrid")
        tags = ce.get("tags", [])
        roles = list((role_override or {}).get(cid.lower()) or ROLE_TABLE.get(cid, []))
        if not roles:
            heur = {"Marksman": "BOTTOM", "Support": "UTILITY", "Mage": "MIDDLE", "Assassin": "MIDDLE",
                    "Fighter": "TOP", "Tank": "TOP"}
            roles = [heur[t] for t in tags[:1] if t in heur] or ["TOP"]
        all_en, all_vi = [], []
        sp_e, sp_v = ce.get("spells", []), cv.get("spells", [])
        keys = "QWER"
        name_vi, name_en = cv.get("name", cid), ce.get("name", cid)
        prefix = "%s" % name_vi
        # passive
        pe, pv = clean(ce.get("passive", {}).get("description", "")), clean(cv.get("passive", {}).get("description", ""))
        if pe or pv:
            docs.append(dict(champion=cid, kind="passive", role=None, vs=None,
                             text="%s - Nội tại %s: %s" % (prefix, cv.get("passive", {}).get("name", ""), pv),
                             text_en="%s - Passive %s: %s" % (name_en, ce.get("passive", {}).get("name", ""), pe),
                             source="ddragon", sgroup="ddragon", patch=version, extra=None))
            all_en.append(pe); all_vi.append(pv)
        for i in range(max(len(sp_e), len(sp_v))):
            se = sp_e[i] if i < len(sp_e) else {}
            sv = sp_v[i] if i < len(sp_v) else se
            de, dv = clean(se.get("description", "")), clean(sv.get("description", ""))
            cd, rg = se.get("cooldownBurn", ""), se.get("rangeBurn", "")
            k = keys[i] if i < 4 else str(i)
            meta = " (hồi chiêu %ss, tầm %s)" % (cd, rg) if cd else ""
            docs.append(dict(champion=cid, kind="spell", role=None, vs=None,
                             text="%s - %s %s%s: %s" % (prefix, k, sv.get("name", ""), meta, dv),
                             text_en="%s - %s %s: %s" % (name_en, k, se.get("name", ""), de),
                             source="ddragon", sgroup="ddragon", patch=version,
                             extra=json.dumps({"key": k, "cooldown": cd, "range": rg})))
            all_en.append(de); all_vi.append(dv)
        for kind in ("enemytips", "allytips"):
            tv, te = cv.get(kind, []) or [], ce.get(kind, []) or []
            for i in range(max(len(tv), len(te))):
                a = clean(tv[i]) if i < len(tv) else ""
                b = clean(te[i]) if i < len(te) else ""
                docs.append(dict(champion=cid, kind=kind[:-1], role=None, vs=None,
                                 text="%s: %s" % (prefix, a or b), text_en="%s: %s" % (name_en, b),
                                 source="ddragon", sgroup="ddragon", patch=version, extra=None))
        mech = mechanics_of(" ".join(all_en), fold(" ".join(all_vi)))
        # alias set
        al = {}
        for s, pr in ((cid, 0), (name_en, 0), (name_vi, 0)):
            al.setdefault(compact(s), pr)
            al.setdefault(fold(s).strip(), pr)
        for s in (name_en, name_vi):
            for w in re.split(r"[^A-Za-z0-9À-ỹđĐ]+", s):
                if len(compact(w)) >= 3:
                    al.setdefault(compact(w), 2)
        champs.append(dict(id=cid, key=int(ce.get("key", 0) or 0), name_vi=name_vi, name_en=name_en,
                           title_vi=cv.get("title", ""), title_en=ce.get("title", ""),
                           aliases=al, tags=tags, roles=roles,
                           range_type="ranged" if rng >= 300 else "melee", attack_range=rng,
                           damage_type=dmg, mechanics=sorted(mech), info=info))
    return champs, docs


def _literal_constants(path):
    """Top-level NAME = <literal> assignments of interest in a .py file, without importing it."""
    out = {}
    try:
        with open(path, encoding="utf-8") as f:
            tree = ast.parse(f.read())
    except Exception:
        return out
    for node in tree.body:
        targets, value = [], None
        if isinstance(node, ast.Assign):
            targets, value = [t for t in node.targets if isinstance(t, ast.Name)], node.value
        elif isinstance(node, ast.AnnAssign) and isinstance(node.target, ast.Name) and node.value is not None:
            targets, value = [node.target], node.value
        for t in targets:
            if re.search(r"COUNTER|COMBO|SYNERG|TIER|MATCHUP|ROLE_TABLE", t.id, re.I):
                try:
                    out[t.id] = ast.literal_eval(value)
                except Exception:
                    pass
    return out


def _draft_coach_tables(consts, res, source):
    """Parse draft_coach.py's string tables (their documented line formats)."""
    docs = []

    def add(kind, champ, text, role=None, vs=None):
        docs.append(dict(champion=champ, kind=kind, role=role, vs=vs, text=text, text_en="", source=source,
                         sgroup=source, patch=None, extra=None))

    ct = consts.get("_COUNTER_TABLE")
    if isinstance(ct, str):  # "ROLE Enemy: Counter = why; Counter = why"
        for line in ct.strip().splitlines():
            try:
                head, rest = line.split(":", 1)
                role, enemy = head.split(None, 1)
            except ValueError:
                continue
            e, role = res.exact(enemy), _as_role(role)
            for part in rest.split(";"):
                pick, _, why = part.partition("=")
                c = res.exact(pick.strip())
                if e and c:
                    add("counter_note", c, "%s khắc chế %s%s: %s" % (
                        c, e, (" (" + role + ")") if role else "", why.strip()), role, e)
    cb = consts.get("_COMBO_TABLE")
    if isinstance(cb, str):  # "A + B | mechanic | how"
        for line in cb.strip().splitlines():
            parts = [x.strip() for x in line.split("|")]
            if len(parts) != 3 or "+" not in parts[0]:
                continue
            a, b = (res.exact(x.strip()) for x in parts[0].split("+", 1))
            if a and b:
                txt = "Combo %s + %s (%s): %s" % (a, b, parts[1], parts[2])
                add("combo", a, txt, None, b)
                add("combo", b, txt, None, a)
    return docs


def _draft_coach_roles(path):
    """{champion_id_lower: [roles]} from draft_coach.py's _ROLE_TABLE ("Name:TJ ...")."""
    t = _literal_constants(path).get("_ROLE_TABLE")
    codes = {"T": "TOP", "J": "JUNGLE", "M": "MIDDLE", "B": "BOTTOM", "S": "UTILITY"}
    out = {}
    if isinstance(t, str):
        for tok in t.split():
            n, _, cs = tok.partition(":")
            rs = [codes[c] for c in cs if c in codes]
            if rs:
                out[re.sub(r"[^a-z0-9]", "", n.lower())] = rs
    return out


def _as_role(s):
    if not isinstance(s, str):
        return None
    u = s.strip().upper()
    if u in ROLES:
        return u
    return ROLE_ALIASES.get(fold(s).strip())


class _Resolver:
    def __init__(self, alias_map):
        self.map = alias_map  # compact/fold -> (champion, prio)
        self.keys = [k for k, v in alias_map.items() if v[1] <= 1 and k.isalnum()]

    def exact(self, s):
        if not isinstance(s, str) or not s.strip():
            return None
        for k in (compact(s), fold(s).strip()):
            if k in self.map:
                return self.map[k][0]
        return None

    def fuzzy(self, s, cutoff=0.72):
        r = self.exact(s)
        if r:
            return r
        c = compact(s)
        if len(c) < 3:
            return None
        m = difflib.get_close_matches(c, self.keys, n=1, cutoff=cutoff)
        return self.map[m[0]][0] if m else None


def _docs_from_constants(consts, res, source):
    docs = []

    def add(kind, champ, text, role=None, vs=None, extra=None):
        docs.append(dict(champion=champ, kind=kind, role=role, vs=vs, text=text, text_en="", source=source,
                         sgroup=source, patch=None, extra=json.dumps(extra, ensure_ascii=False) if extra else None))

    def name(c):
        return c

    docs.extend(_draft_coach_tables(consts, res, source))
    for cname, val in consts.items():
        up = cname.upper()
        if cname.startswith("_") or "ROLE_TABLE" in up or isinstance(val, str):
            continue
        if "COUNTER" in up or "MATCHUP" in up:
            def walk_counter(enemy, v, role=None):
                if isinstance(v, dict):
                    for kk, vv in v.items():
                        r = _as_role(kk)
                        if r:
                            walk_counter(enemy, vv, r)
                        else:
                            pick = res.exact(kk)
                            if pick:
                                note = vv if isinstance(vv, str) else json.dumps(vv, ensure_ascii=False)
                                add("counter_note", pick, "%s khắc chế %s: %s" % (pick, enemy, note), role, enemy)
                            elif isinstance(vv, str):
                                add("counter_note", enemy, "Đối đầu %s: %s" % (enemy, vv), role)
                elif isinstance(v, (list, tuple)):
                    if v and isinstance(v[0], str) and res.exact(v[0]) and len(v) == 2 and isinstance(v[1], str) and not res.exact(v[1]):
                        add("counter_note", res.exact(v[0]), "%s khắc chế %s: %s" % (res.exact(v[0]), enemy, v[1]), role, enemy)
                        return
                    for it in v:
                        if isinstance(it, str):
                            pick = res.exact(it)
                            if pick:
                                add("counter_note", pick, "%s khắc chế %s" % (pick, enemy), role, enemy)
                        elif isinstance(it, (list, tuple)) and it and isinstance(it[0], str) and res.exact(it[0]):
                            note = " ".join(str(x) for x in it[1:])
                            pick = res.exact(it[0])
                            add("counter_note", pick, ("%s khắc chế %s: %s" % (pick, enemy, note)).rstrip(": "), role, enemy)
                        elif isinstance(it, dict):
                            pick = res.exact(it.get("champion") or it.get("name") or it.get("pick") or it.get("counter") or "")
                            note = it.get("note") or it.get("reason") or it.get("why") or ""
                            r = _as_role(it.get("role")) or role
                            if pick:
                                add("counter_note", pick, ("%s khắc chế %s: %s" % (pick, enemy, note)).rstrip(": "), r, enemy)
                elif isinstance(v, str):
                    add("counter_note", enemy, "Đối đầu %s: %s" % (enemy, v), role)

            if isinstance(val, dict):
                for k, v in val.items():
                    if isinstance(k, tuple) and len(k) == 2:  # (pick, enemy) -> note
                        a, b = res.exact(k[0]), res.exact(k[1])
                        if a and b:
                            add("counter_note", a, "%s khắc chế %s: %s" % (a, b, v), None, b)
                        continue
                    enemy = res.exact(k)
                    if enemy:
                        walk_counter(enemy, v)
                    elif _as_role(k) and isinstance(v, dict):
                        for k2, v2 in v.items():
                            e2 = res.exact(k2)
                            if e2:
                                walk_counter(e2, v2, _as_role(k))
        elif "COMBO" in up or "SYNERG" in up:
            kind = "combo"
            items = val.items() if isinstance(val, dict) else enumerate(val if isinstance(val, (list, tuple)) else [])
            for k, v in items:
                champs = []
                for s in (k if isinstance(k, tuple) else (k,)):
                    if isinstance(s, str) and res.exact(s):
                        champs.append(res.exact(s))
                vals = v if isinstance(v, (list, tuple)) else [v]
                for x in vals:
                    if isinstance(x, dict):
                        cs = [res.exact(x.get(f)) for f in ("champion", "a", "b", "with", "partner") if isinstance(x.get(f), str)]
                        cs = [c for c in cs if c]
                        txt = x.get("note") or x.get("text") or x.get("why") or json.dumps(x, ensure_ascii=False)
                        allc = champs + cs
                    elif isinstance(x, str) and res.exact(x):
                        allc, txt = champs + [res.exact(x)], ""
                    else:
                        allc, txt = champs, str(x)
                    if allc:
                        add(kind, allc[0], ("Combo %s: %s" % (" + ".join(dict.fromkeys(allc)), txt)).rstrip(": "),
                            None, allc[1] if len(allc) > 1 else None)
        elif "TIER" in up:
            docs.extend(_tier_docs(val, res, source))
    return docs


def _tier_docs(val, res, source):
    out = []

    def add(champ, tier, role):
        out.append(dict(champion=champ, kind="meta_tier", role=role, vs=None,
                        text="%s xếp hạng meta %s%s" % (champ, tier, (" ở " + role) if role else ""), text_en="",
                        source=source, sgroup=source, patch=None, extra=json.dumps({"tier": str(tier)})))

    def walk(v, role=None, tier=None):
        if isinstance(v, dict):
            if any(k in v for k in ("champion", "name")):
                c = res.exact(v.get("champion") or v.get("name"))
                if c:
                    add(c, v.get("tier", tier) or "?", _as_role(v.get("role")) or role)
                return
            for k, x in v.items():
                r = _as_role(k) if isinstance(k, str) else None
                c = res.exact(k) if isinstance(k, str) else None
                if r:
                    walk(x, r, tier)
                elif c and isinstance(x, (str, int, float)):
                    add(c, x, role)
                elif c and isinstance(x, dict):
                    walk(dict(x, champion=k), role, tier)
                elif isinstance(k, str) and re.fullmatch(r"[SABCD][+\-]?|tier ?\d", k.strip(), re.I):
                    walk(x, role, k.strip().upper())
                elif isinstance(x, (dict, list)):
                    walk(x, role, tier)
        elif isinstance(v, (list, tuple)):
            for x in v:
                if isinstance(x, str) and res.exact(x):
                    add(res.exact(x), tier or "?", role)
                else:
                    walk(x, role, tier)

    walk(val)
    return out


def _notes_docs(path, res):
    docs = []
    try:
        with open(path, encoding="utf-8") as f:
            lines = f.read().splitlines()
    except Exception:
        return docs
    for ln in lines:
        s = ln.strip().lstrip("-*").strip()
        if not s or s.startswith("#") or ":" not in s:
            continue
        head, text = s.split(":", 1)
        text = text.strip()
        role = None
        m = re.search(r"\[([^\]]+)\]", head)
        if m:
            role = _as_role(m.group(1))
            head = head[:m.start()] + head[m.end():]
        if ">" in head:
            a, b = head.split(">", 1)
            ca, cb = res.fuzzy(a.strip()), res.fuzzy(b.strip())
            if ca and cb:
                docs.append(dict(champion=ca, kind="counter_note", role=role, vs=cb,
                                 text="%s khắc chế %s: %s" % (ca, cb, text), text_en="", source="notes.md",
                                 sgroup="notes", patch=None, extra=None))
            continue
        c = res.fuzzy(head.strip())
        if c and text:
            docs.append(dict(champion=c, kind="note", role=role, vs=None, text="%s: %s" % (c, text), text_en="",
                             source="notes.md", sgroup="notes", patch=None, extra=None))
    return docs


def _matchup_rows(paths, res):
    rows, docs = [], []
    for p in paths:
        try:
            with open(p, encoding="utf-8") as f:
                data = json.load(f)
        except Exception:
            continue
        items = data.get("matchups", []) if isinstance(data, dict) else data
        min_games = int(data.get("min_games", 0) or 0) if isinstance(data, dict) else 0
        if isinstance(items, dict):  # draft_coach.py format: {ROLE: {enemy: {my_pick: {winrate, games}}}}
            flat = []
            for role, enemies in items.items():
                for enemy, mine in (enemies or {}).items() if isinstance(enemies, dict) else []:
                    for cand, row in (mine or {}).items() if isinstance(mine, dict) else []:
                        if isinstance(row, dict):
                            flat.append(dict(row, champion=cand, vs=enemy, role=role,
                                             patch=row.get("patch") or data.get("patch")))
            items = flat
        for m in items if isinstance(items, list) else []:
            if not isinstance(m, dict):
                continue
            a, b = res.fuzzy(str(m.get("champion", ""))), res.fuzzy(str(m.get("vs", "")))
            try:
                wr = float(m.get("winrate"))
                wr = wr / 100 if wr > 1 else wr
            except Exception:
                continue
            if not (a and b):
                continue
            role = _as_role(m.get("role"))
            games = int(m.get("games") or 0)
            if games < min_games:
                continue
            patch = str(m.get("patch") or "")
            rows.append((a, b, role, wr, games, patch, os.path.basename(p)))
            docs.append(dict(champion=a, kind="matchup", role=role, vs=b,
                             text="%s đối đầu %s%s: tỉ lệ thắng %.1f%% qua %d trận%s" % (
                                 a, b, (" (" + role + ")") if role else "", wr * 100, games,
                                 (" (patch %s)" % patch) if patch else ""),
                             text_en="%s vs %s winrate" % (a, b), source=os.path.basename(p), sgroup="matchups",
                             patch=patch, extra=json.dumps({"winrate": wr, "games": games})))
    return rows, docs


def _sig(paths):
    h = hashlib.sha1()
    for p in paths:
        try:
            st = os.stat(p)
            h.update(("%s|%d|%d;" % (p, st.st_size, int(st.st_mtime))).encode())
        except OSError:
            h.update(("%s|-;" % p).encode())
    return h.hexdigest()


# ------------------------------------------------------------------- build
_build_lock = threading.Lock()


def build_index(force=False, vectors=None, verbose=False):
    """Build or incrementally refresh the knowledge base. Returns a stats dict.

    Data Dragon is re-ingested only when its version changes (checked online at
    most every 12 h); local sources only when their size/mtime changes."""
    t0 = time.time()
    vectors = vectors or CFG.vectors
    with _build_lock:
        conn = _connect()
        try:
            if _meta_get(conn, "schema") != SCHEMA_VERSION:
                force = True
            fts = _fts5_available(conn)
            if fts:
                conn.execute("CREATE VIRTUAL TABLE IF NOT EXISTS docs_fts USING fts5(fold, raw, "
                             "tokenize='unicode61 remove_diacritics 0')")
            if force:
                for t in ("docs", "champions", "aliases", "matchups", "vectors", "vec_idf"):
                    conn.execute("DELETE FROM " + t)
                if fts:
                    conn.execute("DELETE FROM docs_fts")
                conn.execute("DELETE FROM meta WHERE key LIKE 'sig_%'")
            changed = []
            version = _ddragon_version(conn, force=force)
            dd_sig = "%s|%s" % (version, _sig([CFG.draft_coach_path]))
            if version and (_meta_get(conn, "sig_ddragon") != dd_sig):
                dd = _load_ddragon(version)
                if dd.get("vi") or dd.get("en"):
                    champs, ddocs = _champion_rows(dd, version, _draft_coach_roles(CFG.draft_coach_path))
                    conn.execute("DELETE FROM champions")
                    conn.execute("DELETE FROM aliases")
                    for c in champs:
                        conn.execute("INSERT INTO champions VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?)", (
                            c["id"], c["key"], c["name_vi"], c["name_en"], c["title_vi"], c["title_en"],
                            json.dumps(sorted(c["aliases"]), ensure_ascii=False), json.dumps(c["tags"]),
                            json.dumps(c["roles"]), c["range_type"], c["attack_range"], c["damage_type"],
                            json.dumps(c["mechanics"]), json.dumps(c["info"])))
                    amap = {}
                    for c in champs:
                        for a, pr in c["aliases"].items():
                            if a and (a not in amap or amap[a][1] > pr):
                                amap.setdefault(a, (c["id"], pr))
                                if amap[a][1] > pr:
                                    amap[a] = (c["id"], pr)
                    # ambiguous low-priority word aliases are dropped
                    wordc = Counter(a for c in champs for a, pr in c["aliases"].items() if pr == 2)
                    ids = {c["id"] for c in champs}
                    for a, (cid, pr) in amap.items():
                        if pr == 2 and wordc[a] > 1:
                            continue
                        conn.execute("INSERT OR REPLACE INTO aliases VALUES(?,?,?)", (a, cid, pr))
                    for a, cid in EXTRA_ALIASES.items():
                        if cid in ids:
                            conn.execute("INSERT OR IGNORE INTO aliases VALUES(?,?,1)", (a, cid))
                    _replace_group(conn, "ddragon", ddocs, fts)
                    _meta_set(conn, "sig_ddragon", dd_sig)
                    _meta_set(conn, "ddragon_version", version)
                    changed.append("ddragon")
            res = _resolver_from_db(conn)
            if res.map:
                local = [
                    ("draft_coach", [CFG.draft_coach_path],
                     lambda: _docs_from_constants(_literal_constants(CFG.draft_coach_path), res, "draft_coach.py")),
                    ("meta_tiers", [CFG.meta_tiers_path], lambda: _tier_docs(_read_json(CFG.meta_tiers_path), res, "meta_tiers.json")),
                    ("notes", [CFG.notes_path], lambda: _notes_docs(CFG.notes_path, res)),
                ]
                for group, paths, fn in local:
                    sig = _sig(paths) + ("|" + (_meta_get(conn, "ddragon_version") or ""))
                    if _meta_get(conn, "sig_" + group) != sig:
                        docs = fn()
                        for d in docs:
                            d["sgroup"] = group
                        _replace_group(conn, group, docs, fts)
                        _meta_set(conn, "sig_" + group, sig)
                        changed.append(group)
                sig = _sig(CFG.matchups_paths) + ("|" + (_meta_get(conn, "ddragon_version") or ""))
                if _meta_get(conn, "sig_matchups") != sig:
                    rows, docs = _matchup_rows(CFG.matchups_paths, res)
                    conn.execute("DELETE FROM matchups")
                    conn.executemany("INSERT INTO matchups VALUES(?,?,?,?,?,?,?)", rows)
                    _replace_group(conn, "matchups", docs, fts)
                    _meta_set(conn, "sig_matchups", sig)
                    changed.append("matchups")
            # vectors
            backend_prev = _meta_get(conn, "vec_backend")
            if changed or backend_prev != vectors or (fts and _meta_get(conn, "fts") != "1"):
                used = _build_vectors(conn, vectors)
                _meta_set(conn, "vec_backend", used)
            if fts and _meta_get(conn, "fts") != "1":
                _rebuild_fts(conn)
            _meta_set(conn, "fts", "1" if fts else "0")
            _meta_set(conn, "schema", SCHEMA_VERSION)
            if changed:
                _meta_set(conn, "built_at", time.strftime("%Y-%m-%d %H:%M:%S"))
                _meta_set(conn, "build_id", "%f" % time.time())
            conn.commit()
            if changed:
                conn.execute("VACUUM")
        finally:
            conn.close()
    _reset_store()
    st = stats()
    st["changed"] = changed
    st["build_seconds"] = round(time.time() - t0, 2)
    if verbose:
        print(json.dumps(st, ensure_ascii=False, indent=1))
    return st


def _read_json(p):
    try:
        with open(p, encoding="utf-8") as f:
            return json.load(f)
    except Exception:
        return None


def _resolver_from_db(conn):
    return _Resolver({r[0]: (r[1], r[2]) for r in conn.execute("SELECT alias, champion, prio FROM aliases")})


def _names(conn):
    return {r[0]: (r[1], r[2]) for r in conn.execute("SELECT id, name_vi, name_en FROM champions")}


def _replace_group(conn, group, docs, fts):
    ids = [r[0] for r in conn.execute("SELECT id FROM docs WHERE sgroup=?", (group,))]
    if ids:
        conn.executemany("DELETE FROM vectors WHERE doc_id=?", [(i,) for i in ids])
        if fts:
            conn.executemany("DELETE FROM docs_fts WHERE rowid=?", [(i,) for i in ids])
        conn.execute("DELETE FROM docs WHERE sgroup=?", (group,))
    names = _names(conn)
    for d in docs:
        nv, ne = names.get(d["champion"], (d["champion"], d["champion"]))
        extra_names = ""
        if d.get("vs"):
            vv, ve = names.get(d["vs"], (d["vs"], d["vs"]))
            extra_names = " %s %s" % (vv, ve)
        f = fold("%s %s %s %s %s%s" % (d["champion"], nv, ne, d["text"], d.get("text_en") or "", extra_names))
        w = KIND_WEIGHT.get(d["kind"], 1.0)
        cur = conn.execute("INSERT INTO docs(champion,kind,role,vs,text,text_en,fold,source,sgroup,patch,weight,extra) "
                           "VALUES(?,?,?,?,?,?,?,?,?,?,?,?)",
                           (d["champion"], d["kind"], d.get("role"), d.get("vs"), d["text"], d.get("text_en"), f,
                            d["source"], d.get("sgroup") or group, d.get("patch"), w, d.get("extra")))
        if fts:
            conn.execute("INSERT INTO docs_fts(rowid, fold, raw) VALUES(?,?,?)", (cur.lastrowid, f, d["text"].lower()))


def _rebuild_fts(conn):
    conn.execute("DELETE FROM docs_fts")
    conn.execute("INSERT INTO docs_fts(rowid, fold, raw) SELECT id, fold, lower(text) FROM docs")


def _build_vectors(conn, backend):
    conn.execute("DELETE FROM vectors")
    conn.execute("DELETE FROM vec_idf")
    if backend == "off":
        return "off"
    rows = conn.execute("SELECT id, fold FROM docs").fetchall()
    if backend != "hash":
        try:
            if backend in _EMBEDDERS:
                name, fn = backend, _EMBEDDERS[backend]
            elif backend == "st":
                name, fn = _st_embedder()
                name = "st:" + name
            else:
                raise RuntimeError("unknown vector backend " + backend)
            texts = [r[1] for r in rows]
            vecs = []
            for i in range(0, len(texts), 64):
                vecs.extend(fn(texts[i:i + 64]))
            conn.executemany("INSERT INTO vectors VALUES(?,?)",
                             [(r[0], array("f", v).tobytes()) for r, v in zip(rows, vecs)])
            return name
        except Exception as e:
            print("[draft_search] vector backend %r unavailable (%s); using built-in hash vectors" % (backend, e),
                  file=sys.stderr)
    feats = [(r[0], _hash_feats(r[1])) for r in rows]
    df = Counter()
    for _, fc in feats:
        df.update({_h(k) for k in fc})
    n = max(1, len(feats))
    idf = {h: math.log((n + 1) / (c + 1)) + 1.0 for h, c in df.items()}
    conn.executemany("INSERT INTO vec_idf VALUES(?,?)", list(idf.items()))
    out = []
    for did, fc in feats:
        acc = defaultdict(float)
        for k, tf in fc.items():
            h = _h(k)
            acc[h] += (1 + math.log(tf)) * idf[h]
        norm = math.sqrt(sum(v * v for v in acc.values())) or 1.0
        idx = sorted(acc)
        out.append((did, array("I", idx).tobytes() + array("f", [acc[i] / norm for i in idx]).tobytes()))
    conn.executemany("INSERT INTO vectors VALUES(?,?)", out)
    return "hash"


# ------------------------------------------------------------- query store
class _Store:
    def __init__(self):
        self.conn = sqlite3.connect(CFG.db_path, check_same_thread=False)
        self.conn.row_factory = sqlite3.Row
        self.lock = threading.RLock()
        c = self.conn
        self.fts = _meta_get(c, "fts") == "1" and not CFG.force_no_fts
        self.backend = _meta_get(c, "vec_backend") or "off"
        self.res = _resolver_from_db(c)
        self.champs = {r["id"]: dict(r) for r in c.execute("SELECT * FROM champions")}
        for ch in self.champs.values():
            for k in ("tags", "roles", "mechanics", "info", "aliases"):
                ch[k] = json.loads(ch[k] or "[]")
        self.docs = {r["id"]: dict(r) for r in c.execute(
            "SELECT id, champion, kind, role, vs, text, source, sgroup, patch, weight, extra FROM docs")}
        self._vec = None
        self._bm25 = None
        self._embed_q = None

    # ---- lexical
    def bm25_index(self):
        if self._bm25 is None:
            post = defaultdict(dict)
            lens = {}
            for did, f in self.conn.execute("SELECT id, fold FROM docs"):
                toks = tokens(f)
                lens[did] = len(toks)
                tf = Counter(toks)
                tf.update(a + "_" + b for a, b in zip(toks, toks[1:]))
                for t, c in tf.items():
                    post[t][did] = c
            avg = (sum(lens.values()) / len(lens)) if lens else 1.0
            self._bm25 = (post, lens, avg)
        return self._bm25

    def lexical(self, terms, phrases, raw_terms, limit=80):
        if not terms and not phrases:
            return {}
        if self.fts:
            parts = ['"%s"' % p for p in phrases] + ['"%s"' % t for t in terms]
            q = "fold : (%s)" % " OR ".join(parts)
            if raw_terms:
                q = "(%s) OR (raw : (%s))" % (q, " OR ".join('"%s"' % t.replace('"', "") for t in raw_terms))
            try:
                rows = self.conn.execute("SELECT rowid, bm25(docs_fts, 1.0, 0.6) FROM docs_fts WHERE docs_fts MATCH ? "
                                         "ORDER BY 2 LIMIT ?", (q, limit)).fetchall()
                return {r[0]: -r[1] for r in rows}
            except sqlite3.OperationalError:
                pass
        post, lens, avg = self.bm25_index()
        n = len(lens) or 1
        k1, b = 1.2, 0.75
        scores = defaultdict(float)
        for t in list(terms) + [p.replace(" ", "_") for p in phrases if p.count(" ") == 1]:
            pl = post.get(t)
            if not pl:
                continue
            idf = math.log(1 + (n - len(pl) + 0.5) / (len(pl) + 0.5))
            for did, tf in pl.items():
                scores[did] += idf * tf * (k1 + 1) / (tf + k1 * (1 - b + b * lens[did] / avg))
        return dict(sorted(scores.items(), key=lambda x: -x[1])[:limit])

    # ---- vectors
    def vec_index(self):
        if self._vec is None:
            rows = self.conn.execute("SELECT doc_id, data FROM vectors").fetchall()
            if self.backend == "hash":
                idf = dict(self.conn.execute("SELECT h, idf FROM vec_idf").fetchall())
                post = defaultdict(lambda: ([], []))
                for did, blob in rows:
                    n = len(blob) // 8
                    idx = array("I"); idx.frombytes(blob[:4 * n])
                    val = array("f"); val.frombytes(blob[4 * n:])
                    for i, v in zip(idx, val):
                        p = post[i]
                        p[0].append(did); p[1].append(v)
                if _np is not None:
                    post = {k: (_np.array(a, dtype=_np.int64), _np.array(v, dtype=_np.float32)) for k, (a, v) in post.items()}
                else:
                    post = dict(post)
                self._vec = ("hash", post, idf)
            elif rows:
                ids = [r[0] for r in rows]
                vecs = []
                for _, blob in rows:
                    a = array("f"); a.frombytes(blob); vecs.append(a)
                mat = _np.array(vecs, dtype=_np.float32) if _np is not None else vecs
                self._vec = ("dense", ids, mat)
            else:
                self._vec = ("off",)
        return self._vec

    def vector(self, qfold, limit=80):
        vi = self.vec_index()
        if vi[0] == "hash":
            _, post, idf = vi
            fc = _hash_feats(qfold)
            q = defaultdict(float)
            for k, tf in fc.items():
                h = _h(k)
                if h in idf:
                    q[h] += (1 + math.log(tf)) * idf[h]
            norm = math.sqrt(sum(v * v for v in q.values())) or 1.0
            if _np is not None:
                ids = _np.fromiter(self.docs.keys(), dtype=_np.int64)
                maxid = int(ids.max()) + 1 if len(ids) else 1
                acc = _np.zeros(maxid, dtype=_np.float32)
                for h, w in q.items():
                    p = post.get(h)
                    if p is not None:
                        acc[p[0]] += p[1] * (w / norm)
                top = _np.argsort(-acc)[:limit]
                return {int(i): float(acc[i]) for i in top if acc[i] > 0}
            acc = defaultdict(float)
            for h, w in q.items():
                p = post.get(h)
                if p:
                    wn = w / norm
                    for did, v in zip(p[0], p[1]):
                        acc[did] += v * wn
            return dict(sorted(acc.items(), key=lambda x: -x[1])[:limit])
        if vi[0] == "dense":
            _, ids, mat = vi
            if self._embed_q is None:
                b = self.backend
                if b.startswith("st:"):
                    CFG.st_model = b[3:]
                    self._embed_q = _st_embedder()[1]
                elif b in _EMBEDDERS:
                    self._embed_q = _EMBEDDERS[b]
                else:
                    return {}
            qv = self._embed_q([qfold])[0]
            if _np is not None:
                s = mat @ _np.array(qv, dtype=_np.float32)
                top = _np.argsort(-s)[:limit]
                return {ids[i]: float(s[i]) for i in top if s[i] > 0}
            sc = [(ids[i], sum(a * b for a, b in zip(v, qv))) for i, v in enumerate(mat)]
            return dict(sorted(sc, key=lambda x: -x[1])[:limit])
        return {}


_store_obj = None
_store_lock = threading.Lock()


def _reset_store():
    global _store_obj
    with _store_lock:
        if _store_obj is not None:
            try:
                _store_obj.conn.close()
            except Exception:
                pass
        _store_obj = None


def _store():
    global _store_obj
    with _store_lock:
        if _store_obj is not None:
            return _store_obj
        if os.path.exists(CFG.db_path):
            c = sqlite3.connect(CFG.db_path)
            ok = c.execute("SELECT count(*) FROM sqlite_master WHERE name='docs'").fetchone()[0]
            built = ok and c.execute("SELECT count(*) FROM docs").fetchone()[0]
            c.close()
            if built:
                _store_obj = _Store()
                return _store_obj
    build_index()  # first use: build (also resets the store)
    with _store_lock:
        if _store_obj is None:
            _store_obj = _Store()
        return _store_obj


# --------------------------------------------------------------- public API
def resolve_champion(text):
    """Champion id (Data Dragon id, e.g. 'LeeSin', 'MonkeyKing') for a name/alias/typo, or None."""
    if not text:
        return None
    return _store().res.fuzzy(str(text))


def _parse_query(query, res):
    qf = fold(query)
    toks = tokens(qf)
    mentioned = set()
    used = set()
    # champion mentions: try 3,2,1-word windows (exact alias only, fuzzy for long single words)
    for n in (3, 2, 1):
        for i in range(len(toks) - n + 1):
            if any(j in used for j in range(i, i + n)):
                continue
            w = " ".join(toks[i:i + n])
            c = res.exact(w)
            if not c and n == 1 and len(w) >= 5 and w not in STOP:
                c = res.fuzzy(w, cutoff=0.8)
            if c:
                mentioned.add(c)
                used.update(range(i, i + n))
    rest = [t for j, t in enumerate(toks) if j not in used]
    content = [t for t in rest if t not in STOP]
    phrases = []
    for a, b in zip(rest, rest[1:]):
        if a not in STOP or b not in STOP:
            phrases.append(a + " " + b)
    expansions = []
    joined = " ".join(rest)
    for k, v in SYNONYMS.items():
        if re.search(r"\b%s\b" % re.escape(k), joined):
            expansions.extend(v)
    terms = list(dict.fromkeys(content + expansions + [compact(c) for c in mentioned]))
    raw_terms = [w for w in re.findall(r"\w+", query.lower()) if fold(w) != w]
    return qf, terms, phrases, raw_terms, mentioned


def search(query, k=5, role=None, kinds=None, vectors=True):
    """Hybrid search. Returns [{champion, name, kind, text, score, source, role, patch}]."""
    st = _store()
    role = _as_role(role) if role else None
    if isinstance(kinds, str):
        kinds = [kinds]
    kinds = set(kinds) if kinds else None
    qf, terms, phrases, raw_terms, mentioned = _parse_query(query, st.res)
    with st.lock:
        lex = st.lexical(terms, phrases, raw_terms)
        vec = st.vector(qf) if (vectors and st.backend != "off") else {}
    mx = max(lex.values()) if lex else 0.0
    vmx = max(vec.values()) if vec else 0.0
    cand = set(lex) | set(vec)
    if mentioned and not (set(terms) - {compact(c) for c in mentioned}):
        # query is just a champion name: return that champion's best docs
        cand |= {i for i, d in st.docs.items() if d["champion"] in mentioned}
    out = []
    for did in cand:
        d = st.docs.get(did)
        if not d:
            continue
        if kinds and d["kind"] not in kinds:
            continue
        if role:
            ch = st.champs.get(d["champion"], {})
            if d["role"] and d["role"] != role:
                continue
            if not d["role"] and ch and role not in ch.get("roles", []):
                continue
        l = (lex.get(did, 0.0) / mx) if mx > 0 else 0.0
        v = (vec.get(did, 0.0) / vmx) if vmx > 0 else 0.0
        s = (0.75 * l + 0.25 * v) if lex else v
        if d["champion"] in mentioned:
            s += 0.5
        elif d.get("vs") in mentioned:
            s += 0.2
        s *= d["weight"] or 1.0
        out.append((s, did))
    out.sort(key=lambda x: -x[0])
    hits = []
    for s, did in out[:k]:
        d = st.docs[did]
        ch = st.champs.get(d["champion"], {})
        hits.append(dict(champion=d["champion"], name=ch.get("name_vi", d["champion"]), kind=d["kind"],
                         text=d["text"], score=round(s, 4), source=d["source"], role=d["role"], vs=d["vs"],
                         patch=d["patch"]))
    return hits


# counter rules: (enemy condition, candidate mechanic/condition, points, reason template)
def _counter_rules(e, c, lane_role):
    em, cm = set(e["mechanics"]), set(c["mechanics"])
    et, ct = set(e["tags"]), set(c["tags"])
    einfo, cinfo = e.get("info", {}), c.get("info", {})
    R = []
    if "heal" in em and "antiheal" in cm:
        R.append((2.0, "antiheal", "%s có hiệu ứng giảm hồi máu, khắc chế khả năng hồi máu của %s"))
    if "heal" in em and ("true_damage" in cm or "pct_hp" in cm) and "Support" in et:
        R.append((0.6, "pct_hp", "%s dồn sát thương lớn (chuẩn/%% máu) nhanh hơn lượng hồi của %s"))
    if ("dash" in em) and ("hard_cc" in cm):
        R.append((1.4, "hard_cc", "%s có khống chế cứng để bắt %s, vốn phụ thuộc vào lướt/nhảy"))
    if e["range_type"] == "melee" and c["range_type"] == "ranged" and lane_role in ("TOP", "MIDDLE", None):
        R.append((1.3, None, "%s đánh xa, cấu máu được %s cận chiến ở giai đoạn đi đường"))
    if ("Marksman" in et or "Mage" in et or "Support" in et) and einfo.get("defense", 5) <= 4 and \
            "dash" in cm and ("Assassin" in ct or "Fighter" in ct or "hard_cc" in cm):
        R.append((1.2, "dash", "%s có lướt/áp sát để bắt %s mỏng máu, ít cơ động"))
    if ("Tank" in et or einfo.get("defense", 0) >= 7) and ("pct_hp" in cm or "true_damage" in cm):
        R.append((1.4, "pct_hp" if "pct_hp" in cm else "true_damage",
                  "%s gây sát thương theo %% máu/sát thương chuẩn, xuyên lớp chống chịu của %s"))
    if "hard_cc" in em and "cc_immune" in cm:
        R.append((0.9, "cc_immune", "%s có kỹ năng miễn khống chế/không thể chọn, né được khống chế của %s"))
    if "stealth" in em and ("hard_cc" in cm and c["range_type"] == "melee"):
        R.append((0.3, None, "%s có khống chế điểm-chọn để phản công khi %s lộ diện"))
    if "shield" in em and "true_damage" in cm:
        R.append((0.5, "true_damage", "%s có sát thương chuẩn, giảm giá trị lá chắn của %s"))
    if "Assassin" in et and ("Tank" in ct or "shield" in cm) and "hard_cc" in cm:
        R.append((0.8, "shield", "%s chống chịu tốt và có khống chế, khó bị %s hạ gục trong một combo"))
    return R


def _mech_snippet(st, champ, mech):
    """A spell/passive line of champ showing the mechanic."""
    if not mech:
        return None
    re_en, re_vi = _MECH_RE[mech]
    for d in st.docs.values():
        if d["champion"] == champ and d["kind"] in ("spell", "passive"):
            if re_vi.search(fold(d["text"])):
                t = d["text"]
                return (t[:157] + "...") if len(t) > 160 else t
    return None


def counters_for(enemy_champion, role=None, k=5):
    """Candidate counter picks vs enemy_champion, with Vietnamese reasons drawn from the docs.

    Returns [{champion, name, score, reasons:[str], evidence:[str], sources:[str]}]."""
    st = _store()
    eid = st.res.fuzzy(enemy_champion)
    if not eid or eid not in st.champs:
        return []
    role = _as_role(role) if role else None
    e = st.champs[eid]
    ename = e["name_vi"]
    tiers = {}
    for d in st.docs.values():
        if d["kind"] == "meta_tier" and (not role or not d["role"] or d["role"] == role):
            try:
                tiers[d["champion"]] = json.loads(d["extra"] or "{}").get("tier", "")
            except Exception:
                pass
    scores = defaultdict(float)
    reasons = defaultdict(list)
    evidence = defaultdict(list)
    sources = defaultdict(set)
    explicit = set()
    # explicit data: counter notes / matchups
    for d in st.docs.values():
        if d["kind"] in ("counter_note",) and d["vs"] == eid and d["champion"] != eid:
            if role and d["role"] and d["role"] != role:
                continue
            w = 3.5 if d["sgroup"] == "notes" else 3.0
            scores[d["champion"]] += w
            reasons[d["champion"]].append(d["text"])
            sources[d["champion"]].add(d["source"])
            explicit.add(d["champion"])
    with st.lock:
        rows = st.conn.execute("SELECT champion, vs, role, winrate, games, patch, source FROM matchups "
                               "WHERE champion=? OR vs=?", (eid, eid)).fetchall()
    for a, b, r, wr, games, patch, src in rows:
        if role and r and r != role:
            continue
        cand, cwr = (b, 1 - wr) if a == eid else (a, wr)
        if cand == eid:
            continue
        conf = min(1.0, (games or 0) / 500.0) if games else 0.3
        delta = (cwr - 0.5) * 40 * conf
        scores[cand] += delta
        sign = "thắng" if cwr >= 0.5 else "thua"
        reasons[cand].append("Dữ liệu matchup: %s %s %s với tỉ lệ thắng %.1f%% (%d trận%s)" % (
            st.champs.get(cand, {}).get("name_vi", cand), sign, ename, cwr * 100, games or 0,
            (", patch %s" % patch) if patch else ""))
        sources[cand].add(src)
        if delta > 0:
            explicit.add(cand)
    # mechanic heuristics
    for cid, c in st.champs.items():
        if cid == eid:
            continue
        if role and role not in c["roles"] and cid not in explicit:
            continue
        rules = _counter_rules(e, c, role)
        rules.sort(key=lambda x: -x[0])
        for pts, mech, tmpl in rules[:3]:
            scores[cid] += pts
            reasons[cid].append(tmpl % (c["name_vi"], ename))
            snip = _mech_snippet(st, cid, mech)
            if snip and snip not in evidence[cid]:
                evidence[cid].append(snip)
            sources[cid].add("ddragon")
        t = str(tiers.get(cid, "")).upper()
        if t and cid in scores:
            bonus = {"S+": 1.0, "S": 0.8, "A": 0.4, "B": 0.1}.get(t.rstrip("+-") if t not in ("S+",) else "S+", 0.0)
            if bonus:
                scores[cid] += bonus
                reasons[cid].append("Meta hiện tại: hạng %s" % t)
                sources[cid].add("meta_tiers")
    # enemy weakness from its enemytips, shown once on the best candidate
    tips = [d["text"].split(": ", 1)[-1] for d in st.docs.values() if d["champion"] == eid and d["kind"] == "enemytip"]
    ranked = sorted((s, cid) for cid, s in scores.items() if s > 0)
    ranked.sort(key=lambda x: (-x[0], x[1]))
    out = []
    for s, cid in ranked[:k]:
        c = st.champs.get(cid, {})
        out.append(dict(champion=cid, name=c.get("name_vi", cid), score=round(s, 2), reasons=reasons[cid],
                        evidence=evidence[cid], sources=sorted(sources[cid]), explicit=cid in explicit,
                        enemy_tips=tips[:2]))
    return out


def explain(champion):
    """Short Vietnamese digest for a champion."""
    st = _store()
    cid = st.res.fuzzy(champion)
    if not cid or cid not in st.champs:
        return "Không tìm thấy tướng '%s'." % champion
    c = st.champs[cid]
    docs = [d for d in st.docs.values() if d["champion"] == cid]
    tags = ", ".join(TAG_VI.get(t, t) for t in c["tags"])
    roles = ", ".join(ROLE_VI.get(r, r) for r in c["roles"])
    dmg = {"AP": "sát thương phép (AP)", "AD": "sát thương vật lý (AD)", "hybrid": "sát thương hỗn hợp"}[c["damage_type"]]
    lines = ["%s - %s" % (c["name_vi"], c["title_vi"]) + ("" if c["name_vi"] == c["name_en"] else " (%s)" % c["name_en"]),
             "Lớp tướng: %s. Vị trí thường gặp: %s." % (tags, roles),
             "%s, tầm đánh %d, %s." % ("Đánh xa" if c["range_type"] == "ranged" else "Cận chiến", c["attack_range"], dmg)]
    if c["mechanics"]:
        lines.append("Cơ chế đáng chú ý: %s." % ", ".join(MECH_VI[m] for m in c["mechanics"] if m in MECH_VI))
    ult = [d for d in docs if d["kind"] == "spell" and " - R " in d["text"]]
    if ult:
        t = ult[0]["text"].split(" - ", 1)[-1]
        lines.append("Chiêu cuối: " + ((t[:180] + "...") if len(t) > 180 else t))
    tiers = [d["text"] for d in docs if d["kind"] == "meta_tier"]
    if tiers:
        lines.append("Meta: " + "; ".join(tiers[:3]) + ".")
    et = [d["text"].split(": ", 1)[-1] for d in docs if d["kind"] == "enemytip"]
    if et:
        lines.append("Khi đối đầu: " + " ".join(et[:2]))
    notes = [d["text"].split(": ", 1)[-1] for d in docs if d["kind"] == "note"]
    if notes:
        lines.append("Ghi chú của ngài: " + " | ".join(notes[:3]))
    cn = [d for d in st.docs.values() if d["kind"] in ("counter_note",) and d["vs"] == cid]
    mu = st.conn.execute("SELECT champion, winrate, games FROM matchups WHERE vs=? AND winrate>0.5 "
                         "ORDER BY winrate DESC LIMIT 3", (cid,)).fetchall()
    good = list(dict.fromkeys([st.champs.get(d["champion"], {}).get("name_vi", d["champion"]) for d in cn] +
                              [st.champs.get(m[0], {}).get("name_vi", m[0]) for m in mu]))
    if good:
        lines.append("Bị khắc chế bởi (dữ liệu): %s." % ", ".join(good[:5]))
    else:
        cs = counters_for(cid, k=3)
        if cs:
            lines.append("Gợi ý khắc chế (suy từ kỹ năng): %s." % ", ".join(x["name"] for x in cs))
    return "\n".join(lines)


def stats():
    if not os.path.exists(CFG.db_path):
        return {"built": False}
    c = sqlite3.connect(CFG.db_path)
    try:
        g = lambda k: _meta_get(c, k)
        kinds = dict(c.execute("SELECT kind, count(*) FROM docs GROUP BY kind").fetchall())
        groups = dict(c.execute("SELECT sgroup, count(*) FROM docs GROUP BY sgroup").fetchall())
        return {"built": True, "db_path": CFG.db_path, "db_mb": round(os.path.getsize(CFG.db_path) / 1048576, 2),
                "ddragon_version": g("ddragon_version"), "built_at": g("built_at"),
                "fts5": g("fts") == "1", "vector_backend": g("vec_backend"), "numpy": _np is not None,
                "champions": c.execute("SELECT count(*) FROM champions").fetchone()[0],
                "docs": sum(kinds.values()), "kinds": kinds, "sources": groups,
                "matchup_rows": c.execute("SELECT count(*) FROM matchups").fetchone()[0],
                "vectors": c.execute("SELECT count(*) FROM vectors").fetchone()[0]}
    finally:
        c.close()


# --------------------------------------------------------------------- CLI
def _main(argv=None):
    try:
        sys.stdout.reconfigure(encoding="utf-8")
    except Exception:
        pass
    ap = argparse.ArgumentParser(description="Draft knowledge base search")
    ap.add_argument("--build", action="store_true")
    ap.add_argument("--force", action="store_true")
    ap.add_argument("--vectors", choices=["hash", "st", "off"] + sorted(_EMBEDDERS))
    ap.add_argument("--offline", action="store_true")
    ap.add_argument("--q")
    ap.add_argument("--counters")
    ap.add_argument("--explain")
    ap.add_argument("--resolve")
    ap.add_argument("--role")
    ap.add_argument("--kinds", help="comma list, e.g. enemytip,spell")
    ap.add_argument("-k", type=int, default=5)
    ap.add_argument("--stats", action="store_true")
    ap.add_argument("--json", action="store_true")
    a = ap.parse_args(argv)
    if a.offline:
        CFG.offline = True
    if a.vectors:
        CFG.vectors = a.vectors
    if a.build or a.force:
        st = build_index(force=a.force, vectors=a.vectors)
        print(json.dumps(st, ensure_ascii=False, indent=1))
    if a.resolve:
        print(resolve_champion(a.resolve))
    if a.q:
        t = time.perf_counter()
        hits = search(a.q, k=a.k, role=a.role, kinds=a.kinds.split(",") if a.kinds else None)
        ms = (time.perf_counter() - t) * 1000
        if a.json:
            print(json.dumps(hits, ensure_ascii=False, indent=1))
        else:
            for h in hits:
                print("%.3f  [%s/%s] %s  (%s)" % (h["score"], h["champion"], h["kind"], h["text"][:200], h["source"]))
            print("-- %d hits in %.1f ms" % (len(hits), ms))
    if a.counters:
        t = time.perf_counter()
        res = counters_for(a.counters, role=a.role, k=a.k)
        ms = (time.perf_counter() - t) * 1000
        if a.json:
            print(json.dumps(res, ensure_ascii=False, indent=1))
        else:
            if res:
                print("Mẹo đối đầu %s: %s" % (a.counters, " ".join(res[0]["enemy_tips"])))
            for r in res:
                print("%5.2f  %s%s" % (r["score"], r["name"], "  [dữ liệu]" if r["explicit"] else ""))
                for x in r["reasons"]:
                    print("        - " + x)
                for x in r["evidence"][:2]:
                    print("          > " + x)
            print("-- %.1f ms" % ms)
    if a.explain:
        print(explain(a.explain))
    if a.stats:
        print(json.dumps(stats(), ensure_ascii=False, indent=1))
    if not any([a.build, a.force, a.q, a.counters, a.explain, a.stats, a.resolve]):
        ap.print_help()


if __name__ == "__main__":
    _main()
