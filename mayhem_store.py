"""ARAM Mayhem data store: augments (names vi/en, rarity, tags) + real Mayhem statistics, cached on disk.

Sources (every URL below checked with curl on 2026-11-30):
  CommunityDragon (raw.communitydragon.org/latest, fan project, files extracted from the game client):
    plugins/rcp-be-lol-game-data/global/{default,vi_vn}/v1/cherry-augments.json
        id (numeric), augmentNameId, nameTRA (en / vi), rarity kSilver|kGold|kPrismatic (Arena + Mayhem)
    plugins/rcp-be-lol-game-data/global/default/v1/augment-lists.json   modeName KIWI* = Mayhem pool
  Data Dragon (Riot):  api/versions.json (patch check), cdn/<ver>/data/en_US/item.json (item stats/tags)
  ARAMKit (aramkit.com, credited as the source; robots.txt of data.aramkit.com: "Allow: /", terms allow
  personal non-commercial use and republishing with credit, forbid bulk/high-frequency scraping):
    data.aramkit.com/data/versions.json                                 latest dataPath (ETag, 304 works)
    data.aramkit.com/<dataPath>/stats/all/champion-rankings.json         per champion WR/PR/sample
    data.aramkit.com/<dataPath>/stats/all/augment-rankings.json          per augment WR/PR/sample
    data.aramkit.com/<resourcePath>/en-US/resources/augments.json        English tooltips (for tags)
    data.aramkit.com/<resourcePath>/en-US/resources/champions.json       champion id <-> riotId
    data.aramkit.com/<dataPath>/stats/all/champion-details/<id>.json     per champion augment WR/PR
  ARAMKit augment ids are the CommunityDragon cherry-augments ids (all 240 checked on 16.23).
  Request budget: a few files once per ARAMKit data build + one champion file per champion played per build,
  i.e. what one person browsing the site loads. Never more often than REFRESH_MIN_SEC.

Tiers are computed here from the numbers (TIER_* constants), not copied from ARAMKit's own tier field.

Cache (~/lol_coach_logs/mayhem/store/): meta.json, augments.json, champions.json, aug_global.json,
items_en.json, champ/<id>.json. Read at start-up before any network; a failed refresh keeps the cache.
"""
from __future__ import annotations

import gzip
import json
import os
import re
import threading
import time
import unicodedata
import urllib.error
import urllib.request
from pathlib import Path
from typing import Callable

from logutil import log

STORE_DIR = Path.home() / "lol_coach_logs" / "mayhem" / "store"
CDRAGON = "https://raw.communitydragon.org/latest"
DDRAGON = "https://ddragon.leagueoflegends.com"
ARAMKIT_DATA = "https://data.aramkit.com"
ARAMKIT_CREDIT = "ARAMKit (aramkit.com)"
CD_AUG_EN = f"{CDRAGON}/plugins/rcp-be-lol-game-data/global/default/v1/cherry-augments.json"
CD_AUG_VI = f"{CDRAGON}/plugins/rcp-be-lol-game-data/global/vi_vn/v1/cherry-augments.json"
CD_AUG_LISTS = f"{CDRAGON}/plugins/rcp-be-lol-game-data/global/default/v1/augment-lists.json"
DD_VERSIONS = f"{DDRAGON}/api/versions.json"
AK_VERSIONS = f"{ARAMKIT_DATA}/data/versions.json"
AK_BRACKET = "all"  # "all" or "high" (ARAMKit dataset)
HTTP_TIMEOUT = 20.0
USER_AGENT = "lol-coach-mayhem/2.0 (personal use)"
REFRESH_MIN_SEC = 6 * 3600.0  # at most one remote check per this many seconds (start-up + new games)

# ---- tier from real numbers -------------------------------------------------------------------------
# shrunk win rate  wr* = (wins + TIER_PRIOR_GAMES * base) / (games + TIER_PRIOR_GAMES)
# lift = wr* - base, base = the champion's own win rate (augments on a champion) or the sample-weighted mean.
# tier = first of TIER_CUTS whose lift threshold is reached, else "B". Fewer than TIER_MIN_GAMES -> no tier.
TIER_MIN_GAMES = 200  # ARAMKit's own default low-sample threshold
TIER_PRIOR_GAMES = 1000
TIER_CUTS = (("S+", 0.030), ("S", 0.015), ("A", 0.0))
TIER_ORDER = ("S+", "S", "A", "B")

RARITY_CODE = {"ksilver": 0, "kgold": 1, "kprismatic": 2, "silver": 0, "gold": 1, "prismatic": 2}

# ---- name matching (OCR) ----------------------------------------------------------------------------
MATCH_MIN = 0.86  # Jaro-Winkler needed with diacritics (NFC, case-folded)
MATCH_MIN_FOLD = 0.88  # Jaro-Winkler needed on the accent-free layer (OCR dropped the diacritics)
MATCH_MAX_EDITS = 2  # plus 1 per MATCH_EDITS_PER_CHARS chars: OCR may get this many characters wrong
MATCH_EDITS_PER_CHARS = 10
JW_PREFIX_SCALE = 0.1


# =====================================================================================================
# text helpers
# =====================================================================================================


def nfc_key(s: str) -> str:
    """NFC, case-folded, punctuation -> space, keeps Vietnamese letters with their marks."""
    s = unicodedata.normalize("NFC", s or "").casefold()
    s = re.sub(r"[^\w]+", " ", s, flags=re.UNICODE).replace("_", " ")
    return " ".join(s.split())


def fold_key(s: str) -> str:
    """Accent-free key: đ->d, marks dropped, a-z0-9 only, plus OCR look-alikes (l/1/|->i, 0->o, 5->s)."""
    s = (s or "").replace("đ", "d").replace("Đ", "D")
    s = unicodedata.normalize("NFKD", s)
    s = "".join(ch for ch in s if not unicodedata.combining(ch)).lower()
    s = "".join({"1": "i", "l": "i", "|": "i", "!": "i", "0": "o", "5": "s", "$": "s", "€": "c"}.get(c, c) for c in s)
    s = re.sub(r"[^a-z0-9]+", " ", s)
    return " ".join(s.split())


def jaro_winkler(a: str, b: str) -> float:
    if a == b:
        return 1.0 if a else 0.0
    la, lb = len(a), len(b)
    if not la or not lb:
        return 0.0
    win = max(0, max(la, lb) // 2 - 1)
    ma, mb = [False] * la, [False] * lb
    m = 0
    for i, ca in enumerate(a):
        lo, hi = max(0, i - win), min(lb, i + win + 1)
        for j in range(lo, hi):
            if not mb[j] and b[j] == ca:
                ma[i] = mb[j] = True
                m += 1
                break
    if not m:
        return 0.0
    t, k = 0, 0
    for i in range(la):
        if ma[i]:
            while not mb[k]:
                k += 1
            if a[i] != b[k]:
                t += 1
            k += 1
    jaro = (m / la + m / lb + (m - t / 2) / m) / 3
    pre = 0
    for x, y in zip(a[:4], b[:4]):
        if x != y:
            break
        pre += 1
    return jaro + pre * JW_PREFIX_SCALE * (1 - jaro)


def edit_distance(a: str, b: str) -> int:
    if a == b:
        return 0
    if not a or not b:
        return len(a) + len(b)
    prev = list(range(len(b) + 1))
    for i, ca in enumerate(a, 1):
        cur = [i]
        for j, cb in enumerate(b, 1):
            cur.append(min(prev[j] + 1, cur[j - 1] + 1, prev[j - 1] + (ca != cb)))
        prev = cur
    return prev[-1]


def max_edits(n: int) -> int:
    return MATCH_MAX_EDITS + n // MATCH_EDITS_PER_CHARS


class NameIndex:
    """Fuzzy lookup of augment names (vi + en) for OCR / typed text. Two layers:
    1) NFC with diacritics, Jaro-Winkler >= MATCH_MIN;  2) both sides accent-free, >= MATCH_MIN_FOLD.
    A hit must also be within max_edits() character edits, so a 1-2 character OCR error is accepted
    but a different augment sharing a prefix is not."""

    def __init__(self, entries: list[tuple[str, object, str]]) -> None:
        # entries: (display name, payload, lang)
        self.rows = []
        for name, payload, lang in entries:
            nk, fk = nfc_key(name), fold_key(name)
            if nk:
                self.rows.append((nk.replace(" ", ""), fk.replace(" ", ""), payload, lang))

    def lookup(self, text: str) -> tuple[object | None, float, str, str]:
        """-> (payload, score 0..1, lang, layer 'exact'|'nfc'|'fold'|'')."""
        q = nfc_key(text)
        if not q:
            return None, 0.0, "", ""
        qn, qf = q.replace(" ", ""), fold_key(text).replace(" ", "")
        best: tuple[object | None, float, str, str] = (None, 0.0, "", "")
        for nn, nf, payload, lang in self.rows:
            if nn == qn:
                return payload, 1.0, lang, "exact"
            if nf and nf == qf and best[1] < 1.0:
                best = (payload, 1.0, lang, "fold")  # same letters, OCR lost only the diacritics
                continue
            for layer, a, b, need in (("nfc", qn, nn, MATCH_MIN), ("fold", qf, nf, MATCH_MIN_FOLD)):
                if not a or not b or abs(len(a) - len(b)) > max_edits(max(len(a), len(b))):
                    continue
                s = jaro_winkler(a, b)
                if s < need or s <= best[1]:
                    continue
                if edit_distance(a, b) > max_edits(max(len(a), len(b))):
                    continue
                best = (payload, s, lang, layer)
        return best


# =====================================================================================================
# tier math
# =====================================================================================================


def shrunk_wr(wr: float, games: float, base: float, prior: float = TIER_PRIOR_GAMES) -> float:
    return (wr * games + prior * base) / (games + prior)


def tier_from_stats(wr: float | None, games: float | None, base: float = 0.5) -> str:
    """'' when the sample is too small or numbers are missing, else S+/S/A/B (see TIER_* above)."""
    if wr is None or games is None or not (0.0 <= wr <= 1.0) or games < TIER_MIN_GAMES:
        return ""
    lift = shrunk_wr(wr, games, base) - base
    for tier, cut in TIER_CUTS:
        if lift >= cut:
            return tier
    return "B"


def weighted_base(rows: list[dict]) -> float:
    n = sum(float(r.get("sampleCount") or 0) for r in rows)
    if n <= 0:
        return 0.5
    return sum(float(r.get("winRate") or 0) * float(r.get("sampleCount") or 0) for r in rows) / n


def compact_stats(rows: list[dict], base: float) -> dict[str, dict]:
    """ARAMKit rows -> {id: {wr, pr, n, tier}} with our own tier."""
    out: dict[str, dict] = {}
    for r in rows:
        try:
            rid = str(int(r["id"]))
            wr, n = float(r.get("winRate")), float(r.get("sampleCount") or 0)  # type: ignore[arg-type]
        except (KeyError, TypeError, ValueError):
            continue
        pr = r.get("pickRate")
        out[rid] = {"wr": round(wr, 4), "pr": round(float(pr), 4) if isinstance(pr, (int, float)) else None,
                    "n": int(n), "tier": tier_from_stats(wr, n, base)}
    return out


# =====================================================================================================
# HTTP with ETag
# =====================================================================================================


def http_get(url: str, etag: str | None = None, timeout: float = HTTP_TIMEOUT) -> tuple[int, bytes, str | None]:
    """-> (status, body, etag). 304 -> (304, b"", etag). Raises OSError/URLError on network trouble."""
    headers = {"User-Agent": USER_AGENT, "Accept-Encoding": "gzip"}
    if etag:
        headers["If-None-Match"] = etag
    req = urllib.request.Request(url, headers=headers)
    try:
        with urllib.request.urlopen(req, timeout=timeout) as r:
            body = r.read()
            if (r.headers.get("Content-Encoding") or "").lower() == "gzip":
                body = gzip.decompress(body)
            return r.status, body, r.headers.get("ETag") or etag
    except urllib.error.HTTPError as e:
        if e.code == 304:
            return 304, b"", etag
        raise


Fetcher = Callable[[str, "str | None"], "tuple[int, bytes, str | None]"]


def _read(path: Path) -> object | None:
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return None


def _write(path: Path, obj: object) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_suffix(path.suffix + ".tmp")
    tmp.write_text(json.dumps(obj, ensure_ascii=False, separators=(",", ":")), encoding="utf-8")
    os.replace(tmp, path)


def tooltip_text(t: dict | None) -> str:
    if not isinstance(t, dict):
        return ""
    parts = [s.get("text", "") for b in t.get("blocks", []) for s in b.get("spans", []) if s.get("type") == "text"]
    return " ".join(" ".join(parts).split())


def _low_priority_thread() -> None:
    if os.name == "nt":
        try:
            import ctypes
            k32 = ctypes.windll.kernel32
            k32.SetThreadPriority(k32.GetCurrentThread(), -2)
        except Exception:
            pass


# =====================================================================================================
# the store
# =====================================================================================================


class MayhemStore:
    """Disk cache first, background refresh second. All public reads are lock-free snapshots."""

    def __init__(self, folder: Path = STORE_DIR, fetch: Fetcher | None = None, clock=time.time) -> None:
        self.folder = folder
        self.fetch = fetch or http_get
        self.clock = clock
        self._lock = threading.Lock()
        self._busy: set[str] = set()
        self.generation = 0  # bumped when augments/stats change, so callers can rebuild
        self.meta: dict = {}
        self.augments: list[dict] = []
        self.champions: dict[str, dict] = {}  # ak id -> {riotId, name, wr, pr, n, tier}
        self.aug_global: dict[str, dict] = {}
        self.items: dict[str, dict] = {}  # Data Dragon en_US item.json "data"
        self._champ_aug: dict[str, dict] = {}  # ak champion id -> {aug id: stats}
        self.load_cache()

    # ---- cache ----
    def _p(self, name: str) -> Path:
        return self.folder / name

    def load_cache(self) -> bool:
        meta = _read(self._p("meta.json"))
        self.meta = meta if isinstance(meta, dict) else {}
        augs = _read(self._p("augments.json"))
        self.augments = augs.get("augments", []) if isinstance(augs, dict) else []
        ch = _read(self._p("champions.json"))
        self.champions = ch if isinstance(ch, dict) else {}
        ag = _read(self._p("aug_global.json"))
        self.aug_global = ag if isinstance(ag, dict) else {}
        it = _read(self._p("items_en.json"))
        self.items = it if isinstance(it, dict) else {}
        self._champ_aug = {}
        if self.augments:
            self.generation += 1
        return bool(self.augments)

    @property
    def patch(self) -> str:
        return str(self.meta.get("ak_version") or self.meta.get("dd_version") or "?")

    @property
    def has_stats(self) -> bool:
        return bool(self.aug_global)

    # ---- network ----
    def _get_json(self, url: str, use_etag: bool = True) -> object | None:
        """GET with If-None-Match. None = 304 (unchanged). Raises on network/parse errors."""
        etags = self.meta.setdefault("etags", {})
        status, body, etag = self.fetch(url, etags.get(url) if use_etag else None)
        if status == 304:
            return None
        if status != 200:
            raise OSError(f"HTTP {status} {url}")
        obj = json.loads(body.decode("utf-8"))
        if etag:
            etags[url] = etag
        return obj

    def due(self) -> bool:
        return self.clock() - float(self.meta.get("checked", 0) or 0) >= REFRESH_MIN_SEC or not self.augments

    def refresh_async(self, force: bool = False) -> bool:
        """Start refresh() in a low-priority daemon thread unless one runs or the last check is recent."""
        if not (force or self.due()):
            return False
        with self._lock:
            if "refresh" in self._busy:
                return False
            self._busy.add("refresh")

        def work() -> None:
            _low_priority_thread()
            try:
                self.refresh(force=force)
            finally:
                with self._lock:
                    self._busy.discard("refresh")

        threading.Thread(target=work, daemon=True, name="mayhem-store").start()
        return True

    def refresh(self, force: bool = False) -> bool:
        """Check versions; download only what changed. Returns True when anything new was stored.
        Network/format errors are logged and the cache stays in use."""
        changed = False
        meta = self.meta
        try:
            vers = self._get_json(DD_VERSIONS, use_etag=False)
            dd_ver = str(vers[0]) if isinstance(vers, list) and vers else meta.get("dd_version")
        except (OSError, ValueError, urllib.error.URLError) as e:
            log(f"[MAYHEM] Không kiểm được bản Data Dragon ({e}); dùng cache {meta.get('dd_version') or 'trống'}")
            dd_ver = meta.get("dd_version")
        try:
            ak = self._get_json(AK_VERSIONS)
            if isinstance(ak, dict):
                latest = str(ak.get("latest") or "")
                row = next((v for v in ak.get("versions", []) if str(v.get("version")) == latest), None)
                if row:
                    meta["ak_next"] = {"version": latest, "dataPath": row.get("dataPath"),
                                       "resourcePath": row.get("resourcePath"), "dataDate": row.get("dataDate"),
                                       "matches": row.get("allMatches")}
        except (OSError, ValueError, urllib.error.URLError) as e:
            log(f"[MAYHEM] Không kiểm được ARAMKit ({e}); dùng số liệu cache {meta.get('ak_dataPath') or 'trống'}")
        nxt = meta.get("ak_next") or {}
        try:
            # 1) names / rarity / Mayhem pool: new Data Dragon patch, or never built
            if dd_ver and (force or dd_ver != meta.get("dd_version") or not self.augments or not self.items):
                changed |= self._refresh_names(dd_ver, nxt.get("resourcePath"))
            # 2) statistics: new ARAMKit data build
            if nxt.get("dataPath") and (force or nxt["dataPath"] != meta.get("ak_dataPath") or not self.aug_global):
                changed |= self._refresh_stats(nxt)
                if not any(a.get("desc_en") for a in self.augments) and nxt.get("resourcePath"):
                    changed |= self._refresh_names(dd_ver or meta.get("dd_version") or "", nxt["resourcePath"])
        except (OSError, ValueError, KeyError, TypeError, urllib.error.URLError) as e:
            log(f"[MAYHEM] Cập nhật dữ liệu lõi lỗi ({e}); giữ cache")
        meta["checked"] = self.clock()
        meta["checked_iso"] = time.strftime("%Y-%m-%dT%H:%M:%S%z")
        try:
            _write(self._p("meta.json"), meta)
        except OSError as e:
            log(f"[MAYHEM] Không ghi được meta cache: {e}")
        if changed:
            self.generation += 1
        return changed

    def _refresh_names(self, dd_ver: str, resource_path: str | None) -> bool:
        en = self._get_json(CD_AUG_EN, use_etag=bool(self.augments))
        vi = self._get_json(CD_AUG_VI, use_etag=bool(self.augments))
        lists = self._get_json(CD_AUG_LISTS, use_etag=bool(self.augments))
        tips: dict = {}
        if resource_path:
            try:
                t = self._get_json(f"{ARAMKIT_DATA}/{resource_path}/en-US/resources/augments.json", use_etag=False)
                tips = t if isinstance(t, dict) else {}
            except (OSError, ValueError, urllib.error.URLError) as e:
                log(f"[MAYHEM] Không tải được mô tả lõi ARAMKit ({e}); tag lõi sẽ ít hơn")
        if en is None and vi is None and lists is None and not tips and self.augments:
            changed = False  # all 304
        else:
            if en is None or vi is None or lists is None:  # partial 304: re-download without ETag
                en = en if en is not None else self._get_json(CD_AUG_EN, use_etag=False)
                vi = vi if vi is not None else self._get_json(CD_AUG_VI, use_etag=False)
                lists = lists if lists is not None else self._get_json(CD_AUG_LISTS, use_etag=False)
            old_desc = {a["id"]: a.get("desc_en", "") for a in self.augments}
            augs = build_augments(en, vi, lists, tips, old_desc)  # type: ignore[arg-type]
            if not augs:
                raise ValueError("cherry-augments không có lõi Mayhem nào")
            _write(self._p("augments.json"), {"source": "CommunityDragon cherry-augments (en_US + vi_VN) + "
                                              "augment-lists KIWI; mô tả: " + ARAMKIT_CREDIT,
                                              "dd_version": dd_ver, "augments": augs})
            self.augments = augs
            changed = True
            log(f"[MAYHEM] Đã cập nhật {len(augs)} lõi Mayhem (Data Dragon {dd_ver})")
        if dd_ver and (dd_ver != self.meta.get("dd_version") or not self.items):
            raw = self._get_json(f"{DDRAGON}/cdn/{dd_ver}/data/en_US/item.json", use_etag=False)
            if isinstance(raw, dict) and raw.get("data"):
                self.items = compact_items(raw["data"])
                _write(self._p("items_en.json"), self.items)
                changed = True
        self.meta["dd_version"] = dd_ver
        return changed

    def _refresh_stats(self, nxt: dict) -> bool:
        dp, rp = nxt["dataPath"], nxt.get("resourcePath")
        cr = self._get_json(f"{ARAMKIT_DATA}/{dp}/stats/{AK_BRACKET}/champion-rankings.json", use_etag=False)
        ar = self._get_json(f"{ARAMKIT_DATA}/{dp}/stats/{AK_BRACKET}/augment-rankings.json", use_etag=False)
        names = {}
        if rp:
            res = self._get_json(f"{ARAMKIT_DATA}/{rp}/en-US/resources/champions.json", use_etag=False)
            names = res if isinstance(res, dict) else {}
        rows = (cr or {}).get("rows", []) if isinstance(cr, dict) else []
        arows = (ar or {}).get("all", []) if isinstance(ar, dict) else []
        if not rows or not arows:
            raise ValueError("ARAMKit trả về bảng trống")
        champs = compact_stats(rows, 0.5)
        for cid, c in champs.items():
            n = names.get(cid) or {}
            c["riotId"], c["name"] = n.get("riotId", ""), n.get("name", "")
        aug_g = compact_stats(arows, weighted_base(arows))
        _write(self._p("champions.json"), champs)
        _write(self._p("aug_global.json"), aug_g)
        # per-champion files belong to the old build: drop them
        for f in (self.folder / "champ").glob("*.json") if (self.folder / "champ").exists() else []:
            try:
                f.unlink()
            except OSError:
                pass
        self.champions, self.aug_global, self._champ_aug = champs, aug_g, {}
        self.meta.update(ak_version=nxt.get("version"), ak_dataPath=dp, ak_resourcePath=rp,
                         ak_dataDate=nxt.get("dataDate"), ak_matches=nxt.get("matches"))
        log(f"[MAYHEM] Số liệu ARAMKit {nxt.get('version')} ({nxt.get('dataDate')}, {nxt.get('matches')} trận): "
            f"{len(champs)} tướng, {len(aug_g)} lõi")
        return True

    # ---- champions ----
    def champion_id(self, name: str) -> str | None:
        """Live Client championName / rawChampionName / Data Dragon id -> ARAMKit numeric id."""
        raw = str(name or "")
        m = re.match(r"^game_character_(?:displayname_)?([A-Za-z0-9]+?)(?:_Name)?$", raw)
        if m:
            raw = m.group(1)
        f = fold_key(raw).replace(" ", "")
        if not f:
            return None
        for cid, c in self.champions.items():
            if f in (fold_key(c.get("riotId", "")).replace(" ", ""), fold_key(c.get("name", "")).replace(" ", "")):
                return cid
        return None

    def champion(self, name: str) -> dict | None:
        cid = self.champion_id(name)
        return dict(self.champions[cid], id=cid) if cid else None

    def champion_augments(self, name: str, fetch_missing: bool = True) -> dict[str, dict] | None:
        """{aug id: {wr, pr, n, tier}} for one champion, or None until loaded. Missing data starts a
        background download (one file per champion per ARAMKit build), never blocks the caller."""
        cid = self.champion_id(name)
        if not cid:
            return None
        if cid in self._champ_aug:
            return self._champ_aug[cid]
        d = _read(self.folder / "champ" / f"{cid}.json")
        if isinstance(d, dict) and d.get("dataPath") == self.meta.get("ak_dataPath") and isinstance(d.get("augments"), dict):
            self._champ_aug[cid] = d["augments"]
            return d["augments"]
        if fetch_missing and self.meta.get("ak_dataPath"):
            self._fetch_champion_async(cid)
        return None

    def _fetch_champion_async(self, cid: str) -> None:
        key = f"champ:{cid}"
        with self._lock:
            if key in self._busy:
                return
            self._busy.add(key)

        def work() -> None:
            _low_priority_thread()
            try:
                self.fetch_champion(cid)
            finally:
                with self._lock:
                    self._busy.discard(key)

        threading.Thread(target=work, daemon=True, name=f"mayhem-champ-{cid}").start()

    def fetch_champion(self, cid: str) -> dict | None:
        dp = self.meta.get("ak_dataPath")
        if not dp:
            return None
        url = f"{ARAMKIT_DATA}/{dp}/stats/{AK_BRACKET}/champion-details/{cid}.json"
        try:
            d = self._get_json(url, use_etag=False)
        except (OSError, ValueError, urllib.error.URLError) as e:
            log(f"[MAYHEM] Không tải được số liệu lõi theo tướng {cid} ({e})")
            return None
        if not isinstance(d, dict):
            return None
        base = (d.get("stats") or {}).get("winRate")
        rows = ((d.get("augments") or {}).get("all")) or []
        stats = compact_stats(rows, float(base) if isinstance(base, (int, float)) else weighted_base(rows))
        try:
            _write(self.folder / "champ" / f"{cid}.json", {"dataPath": dp, "base_wr": base, "augments": stats})
        except OSError as e:
            log(f"[MAYHEM] Không ghi được cache tướng {cid}: {e}")
        self._champ_aug[cid] = stats
        self.generation += 1
        return stats


def compact_items(data: dict) -> dict[str, dict]:
    """Data Dragon item.json data -> the fields the build advice needs."""
    out = {}
    for k, v in data.items():
        if not k.isdigit() or not isinstance(v, dict):
            continue
        out[k] = {"name": v.get("name", ""), "gold": (v.get("gold") or {}).get("total", 0), "tags": v.get("tags") or [],
                  "stats": {s: x for s, x in (v.get("stats") or {}).items() if x}, "depth": v.get("depth") or 1,
                  "into": bool(v.get("into")), "aram": bool((v.get("maps") or {}).get("12"))}
    return out


def build_augments(en: list, vi: list, lists: list, tips: dict, old_desc: dict | None = None) -> list[dict]:
    """Merge CommunityDragon en + vi cherry-augments with the KIWI pool and ARAMKit tooltips."""
    pool: dict[str, list[str]] = {}
    for lst in lists or []:
        mode = str(lst.get("modeName", ""))
        if mode.startswith("KIWI"):
            for p in lst.get("augmentList", []):
                pool.setdefault(str(p).rsplit("/", 1)[-1].lower(), []).append(mode)
    vi_by = {int(a["id"]): a for a in vi or [] if isinstance(a, dict) and "id" in a}
    out = []
    for a in en or []:
        if not isinstance(a, dict) or "id" not in a:
            continue
        aid = str(int(a["id"]))
        key = str(a.get("augmentNameId") or "")
        modes = pool.get(key.lower(), [])
        if not modes and aid not in tips:
            continue  # Arena-only augment
        name_en = (a.get("nameTRA") or "").strip()
        if not name_en:
            continue
        name_vi = ((vi_by.get(int(a["id"])) or {}).get("nameTRA") or "").strip() or name_en
        if name_vi.isupper() and len(name_vi) > 3:  # some vi strings ship upper-case
            name_vi = name_vi.title()
        desc = tooltip_text((tips.get(aid) or {}).get("tooltip")) or (old_desc or {}).get(aid, "")
        out.append({"id": aid, "key": key, "name_en": name_en, "name_vi": unicodedata.normalize("NFC", name_vi),
                    "desc_en": desc, "desc_vi": "", "rarity": RARITY_CODE.get(str(a.get("rarity", "")).lower(), 0),
                    "ability": False, "riot_tags": 0, "display_tags": a.get("augmentDisplayTags") or [],
                    "modes": modes or ["KIWI"]})
    return out


_STORE: MayhemStore | None = None
_STORE_LOCK = threading.Lock()


def get_store(folder: Path = STORE_DIR) -> MayhemStore:
    """Process-wide store (cache read once)."""
    global _STORE
    with _STORE_LOCK:
        if _STORE is None or _STORE.folder != folder:
            _STORE = MayhemStore(folder)
        return _STORE
