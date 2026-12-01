"""ARAM Mayhem build advice from the enemy team's REAL items (Live Client API) and the confirmed augments.

Pure functions, no I/O: the caller passes the Live Client payload, the champion profile, the confirmed
augments and an item table (Data Dragon en_US item.json, compacted by mayhem_store.compact_items).
Every line is short Vietnamese; item names go through item_names.item_name (Data Dragon vi_VN).

Rules (all thresholds are the constants below):
  armor / magic resist stacking  -> penetration item for the owner's damage type
  health stacking                -> %-health damage item
  enemy healing (items + healers) -> anti-heal item (skipped when the owner already has one)
  3+ enemy AD (or AP) threats    -> one defensive item for the owner's class
  augment "Upgrade <item>"       -> that item goes first in the buy list
  5 legendary items + boots      -> sell the boots unless the enemy team makes them worth keeping
  level ELIXIR_LEVEL             -> one 500-gold elixir chosen from champion + both team comps
"""
from __future__ import annotations

import re
from typing import Callable

# ---- thresholds (item stats summed per enemy, from Data Dragon item stats) ----
ARMOR_HEAVY = 60.0  # one enemy with this much armor from items counts as "stacking armor"
MR_HEAVY = 50.0
HP_HEAVY = 800.0
STACKERS_NEEDED = 2  # enemies that must stack the stat before the counter item is suggested
TANK_ARMOR = 120.0  # ...or one enemy with this much is enough
THREAT_AD = 40.0  # item attack damage that makes an enemy an AD threat (crit items count too)
THREAT_AP = 60.0  # item ability power that makes an enemy an AP threat
THREATS_NEEDED = 3  # threats of one kind before a defensive item is suggested
HEAL_SOURCES_NEEDED = 2  # healer champions + enemies carrying lifesteal/omnivamp items
FULL_BUILD = 5  # legendary items that make the build "complete" (boots-sell check)
ELIXIR_LEVEL = 9  # elixirs unlock at this level
BUY_LIST_MAX = 3

# ---- item ids (Data Dragon; checked on 16.23.1, all available on map 12 except where noted) ----
ELIXIR_IRON, ELIXIR_SORCERY, ELIXIR_WRATH = 2138, 2139, 2140
PEN_ARMOR = {"crit": (3036,), "AD": (6694, 3071), "tank": (3071,)}  # Lord Dominik's / Serylda's / Black Cleaver
PEN_MR = {"AP": (3135, 3137)}  # Void Staff / Cryptbloom
PCT_HP = {"auto": (3153,), "AP": (6653,), "AD": (3036,)}  # BotRK / Liandry's / Lord Dominik's
ANTIHEAL = {"AD": (3033, 6609), "crit": (3033,), "AP": (3165, 3916), "tank": (3075,)}
ANTIHEAL_ITEMS = {3033, 6609, 3123, 3165, 3916, 3075, 3076, 3011}
DEF_VS_AD = {"tank": (3143, 3110), "AP": (3157,), "AD": (6333,)}  # Randuin's, Frozen Heart / Zhonya's / Death's Dance
DEF_VS_AP = {"tank": (4401, 2504), "AP": (3102,), "AD": (3156, 3091)}  # FoN, Kaenic / Banshee's / Maw, Wit's End
BOOTS_VS_AD, BOOTS_VS_AP = 3047, 3111  # Plated Steelcaps, Mercury's Treads
# champions whose kit heals a lot (Data Dragon ids); items are checked separately
HEALERS = {"Soraka", "Yuumi", "Sona", "Nami", "Seraphine", "Milio", "Taric", "Vladimir", "Aatrox", "Swain",
           "Sylas", "Warwick", "DrMundo", "Fiddlesticks", "Briar", "Illaoi", "Olaf", "Senna", "Renata",
           "Maokai", "Volibear", "Nidalee", "Kayle", "Zac"}

NameFn = Callable[[int], str]


def item_info(items: dict, iid: int) -> dict | None:
    """Live Client item id -> item record. Mayhem may report 6-digit variants (e.g. 126697 Hubris)."""
    for k in (iid, iid % 100000 if iid >= 100000 else None, iid % 10000 if iid >= 100000 else None):
        if k is not None and str(k) in items:
            return items[str(k)]
    return None


def player_items(p: dict) -> list[int]:
    out = []
    for it in p.get("items") or []:
        try:
            out.append(int(it.get("itemID")))
        except (TypeError, ValueError, AttributeError):
            continue
    return out


def _stat(items: dict, ids: list[int], key: str) -> float:
    return sum(float((item_info(items, i) or {}).get("stats", {}).get(key, 0) or 0) for i in ids)


def is_legendary(info: dict | None) -> bool:
    if not info:
        return False
    tags = set(info.get("tags") or [])
    if "Consumable" in tags or "Boots" in tags or "Trinket" in tags:
        return False
    return int(info.get("depth") or 1) >= 3 or (float(info.get("gold") or 0) >= 2200 and not info.get("into"))


RAW_CHAMP = re.compile(r"^game_character_(?:displayname_)?([A-Za-z0-9]+?)(?:_Name)?$")


def champ_key(p: dict) -> str:
    """Data Dragon id from rawChampionName. Seen in a live Mayhem game (16.23): both
    'game_character_displayname_LeeSin' and 'game_character_Seraphine_Name'."""
    m = RAW_CHAMP.match(str(p.get("rawChampionName") or ""))
    if m:
        return m.group(1)
    return str(p.get("championName") or "").replace(" ", "").replace("'", "").replace(".", "")


def enemy_profile(data: dict, me: dict, items: dict) -> dict:
    """Sum enemy item stats -> counts used by the rules."""
    team = me.get("team")
    enemies = [p for p in data.get("allPlayers", []) if p.get("team") and p.get("team") != team]
    prof = {"n": len(enemies), "armor": 0, "mr": 0, "hp": 0, "tank": 0, "ad": 0, "ap": 0, "heal": 0, "names": []}
    for p in enemies:
        ids = player_items(p)
        arm, mr, hp = _stat(items, ids, "FlatArmorMod"), _stat(items, ids, "FlatSpellBlockMod"), _stat(items, ids, "FlatHPPoolMod")
        ad, ap = _stat(items, ids, "FlatPhysicalDamageMod"), _stat(items, ids, "FlatMagicDamageMod")
        crit = _stat(items, ids, "FlatCritChanceMod")
        prof["armor"] += arm >= ARMOR_HEAVY
        prof["tank"] += arm >= TANK_ARMOR
        prof["mr"] += mr >= MR_HEAVY
        prof["hp"] += hp >= HP_HEAVY
        prof["ad"] += ad >= THREAT_AD or crit > 0
        prof["ap"] += ap >= THREAT_AP
        heal_items = any({"LifeSteal", "SpellVamp"} & set((item_info(items, i) or {}).get("tags") or []) for i in ids)
        prof["heal"] += champ_key(p) in HEALERS or heal_items
        prof["names"].append(champ_key(p))
    return prof


def my_style(prof: dict) -> str:
    """Owner's damage style for the item tables: AP | AD | crit | tank (auto handled separately)."""
    if prof.get("dmg") == "tank" or prof.get("role") == "tank":
        return "tank"
    if prof.get("dmg") == "AP":
        return "AP"
    if prof.get("role") == "marksman":
        return "crit"
    return "AD"


def augment_items(picks: list[dict], items: dict) -> list[tuple[int, str]]:
    """Confirmed augments named 'Upgrade <item>' -> [(item id, augment name)] (ARAM-available items)."""
    out = []
    for a in picks:
        en = str(a.get("name_en") or "")
        if not en.lower().startswith("upgrade "):
            continue
        want = en[8:].strip().lower().replace("'", "")
        best = None
        for k, v in items.items():
            nm = str(v.get("name", "")).lower().replace("'", "")
            if not nm or not v.get("aram") or int(k) >= 100000:
                continue
            if nm == want or nm.startswith(want + " ") or nm.endswith(" " + want) or nm == "the " + want:
                if best is None or (v.get("depth") or 1) > (items[best].get("depth") or 1):
                    best = k
        if best:
            out.append((int(best), a.get("name_vi") or en))
    return out


def _first_available(ids: tuple[int, ...], items: dict, owned: set[int]) -> int | None:
    if owned & set(ids):
        return None  # already has one of the answers
    for i in ids:
        info = item_info(items, i)
        if info is not None and not info.get("aram", True):
            continue
        return i
    return None


def buy_list(data: dict, me: dict, prof: dict, picks: list[dict], items: dict) -> list[tuple[int, str]]:
    """Ordered [(item id, reason)]: augment-required items first, then counters to the enemy's real items."""
    owned = set(player_items(me))
    owned |= {i % 10000 for i in owned if i >= 100000}
    style = my_style(prof)
    auto = "auto" in (prof.get("scaling") or set())
    ep = enemy_profile(data, me, items)
    out: list[tuple[int, str]] = []

    def add(iid: int | None, why: str) -> None:
        if iid and iid not in owned and all(iid != x for x, _ in out):
            out.append((iid, why))

    for iid, aug in augment_items(picks, items):
        add(iid, f"lõi {aug} cần")
    stackers = lambda k: ep[k] >= STACKERS_NEEDED  # noqa: E731
    if style in ("AD", "crit", "tank") and (stackers("armor") or ep["tank"] >= 1) and style in PEN_ARMOR:
        add(_first_available(PEN_ARMOR[style], items, owned), "địch nhiều giáp")
    if style == "AP" and stackers("mr"):
        add(_first_available(PEN_MR["AP"], items, owned), "địch nhiều kháng phép")
    if stackers("hp") and style != "tank":
        add(_first_available(PCT_HP["auto" if auto and style != "AP" else style if style == "AP" else "AD"], items, owned),
            "địch nhiều máu")
    if ep["heal"] >= HEAL_SOURCES_NEEDED and not (owned & ANTIHEAL_ITEMS):
        add(_first_available(ANTIHEAL[style], items, owned), "địch hồi máu")
    if ep["ad"] >= THREATS_NEEDED and ep["ad"] > ep["ap"]:
        add(_first_available(DEF_VS_AD[style if style != "crit" else "AD"], items, owned), "địch nhiều sát thương vật lý")
    elif ep["ap"] >= THREATS_NEEDED and ep["ap"] > ep["ad"]:
        add(_first_available(DEF_VS_AP[style if style != "crit" else "AD"], items, owned), "địch nhiều sát thương phép")
    return out[:BUY_LIST_MAX]


def buy_line(lst: list[tuple[int, str]], name: NameFn) -> str:
    if not lst:
        return ""
    return "Nên mua: " + "; ".join(f"{name(i)} vì {why}" for i, why in lst) + "."


def boots_tip(data: dict, me: dict, items: dict) -> str:
    """'' or the sell-boots line when the build is complete and the enemy comp does not need the boots."""
    ids = player_items(me)
    infos = [item_info(items, i) for i in ids]
    legend = sum(1 for x in infos if is_legendary(x))
    boots = [i for i, x in zip(ids, infos) if x and "Boots" in (x.get("tags") or [])]
    if legend < FULL_BUILD or not boots:
        return ""
    ep = enemy_profile(data, me, items)
    b = boots[0] % 10000 if boots[0] >= 100000 else boots[0]
    if b == BOOTS_VS_AD and ep["ad"] >= THREATS_NEEDED:
        return ""
    if b == BOOTS_VS_AP and ep["ap"] >= THREATS_NEEDED:
        return ""
    return "Đủ 5 món rồi: bán giày, mua thêm một món lớn."


def elixir_tip(data: dict, me: dict, prof: dict, items: dict, champs: dict | None, name: NameFn) -> str:
    """One elixir line at ELIXIR_LEVEL+ (caller says it once per game)."""
    try:
        level = int(me.get("level") or 0)
    except (TypeError, ValueError):
        level = 0
    if level < ELIXIR_LEVEL:
        return ""
    ep = enemy_profile(data, me, items)
    team = me.get("team")
    allies = [p for p in data.get("allPlayers", []) if p.get("team") == team and p is not me]
    front = sum(1 for p in allies if "Tank" in ((champs or {}).get(champ_key(p), {}).get("tags") or []))
    style = my_style(prof)
    melee = not prof.get("ranged", True)
    if style == "tank" or (melee and (front == 0 or ep["ad"] + ep["ap"] >= THREATS_NEEDED + 1)):
        iid, why = ELIXIR_IRON, ("đội thiếu đỡ đòn" if front == 0 and style != "tank" else "để lì đòn và giao tranh lâu")
    elif style == "AP":
        iid, why = ELIXIR_SORCERY, "để dồn sát thương phép"
    else:
        iid, why = ELIXIR_WRATH, "để thêm sát thương và hút máu"
    return f"Cấp {ELIXIR_LEVEL}: có 500 vàng thì mua {name(iid)}, {why}."
