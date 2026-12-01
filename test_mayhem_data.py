"""Offline tests for mayhem_store.py / mayhem_build.py and the augment confirmation in aram_mayhem.py.
No network (fake fetcher), no screen. Run: python test_mayhem_data.py   or   pytest"""
import json
import tempfile
from pathlib import Path

import aram_mayhem as m
import mayhem_build as mb
import mayhem_store as ms

# ---------------------------------------------------------------------------------------------------
# tier from real numbers
# ---------------------------------------------------------------------------------------------------


def test_tier_from_stats():
    base = 0.50
    assert ms.tier_from_stats(0.60, 100_000, base) == "S+"  # big lift, big sample
    assert ms.tier_from_stats(0.52, 100_000, base) == "S"
    assert ms.tier_from_stats(0.505, 100_000, base) == "A"
    assert ms.tier_from_stats(0.48, 100_000, base) == "B"
    assert ms.tier_from_stats(0.70, ms.TIER_MIN_GAMES - 1, base) == ""  # too few games: no tier
    # shrinkage: the same 60% on a small sample is pulled toward the base
    assert ms.tier_from_stats(0.60, 300, base) in ("S", "A") and ms.shrunk_wr(0.60, 300, base) < 0.53
    # relative to the champion's own win rate, not 50%
    assert ms.tier_from_stats(0.47, 100_000, base=0.45) == "S"
    assert ms.tier_from_stats(None, 1000) == "" and ms.tier_from_stats(1.5, 1000) == ""
    rows = [{"id": 1, "winRate": 0.56, "sampleCount": 50_000, "pickRate": 0.1},
            {"id": 2, "winRate": 0.44, "sampleCount": 50_000, "pickRate": 0.05}]
    assert abs(ms.weighted_base(rows) - 0.50) < 1e-9
    c = ms.compact_stats(rows, 0.5)
    assert c["1"]["tier"] == "S+" and c["2"]["tier"] == "B" and c["1"]["pr"] == 0.1 and c["2"]["n"] == 50_000


# ---------------------------------------------------------------------------------------------------
# OCR name matching
# ---------------------------------------------------------------------------------------------------

IDX = ms.NameIndex([("Ngập Tràn Phép Thuật", "witch", "vi"), ("Witchful Thinking", "witch", "en"),
                    ("Siêu Trí Tuệ", "brain", "vi"), ("Big Brain", "brain", "en"),
                    ("Upgrade Zhonya's", "zh", "en"), ("Upgrade Sheen", "sheen", "en"),
                    ("Khéo Léo", "deft", "vi"), ("Deft", "deft", "en"), ("Quyền Năng Khổng Lồ", "titan", "vi")])


def _hit(q):
    return IDX.lookup(q)[0]


def test_match_with_diacritics():
    import unicodedata
    assert IDX.lookup("Ngập Tràn Phép Thuật")[1] == 1.0
    nfd = unicodedata.normalize("NFD", "Quyền Năng Khổng Lồ")  # OCR may return decomposed marks
    assert _hit(nfd) == "titan" and _hit("QUYỀN NĂNG KHỔNG LỒ") == "titan"


def test_match_lost_diacritics():
    p, s, _, layer = IDX.lookup("Ngap Tran Phep Thuat")
    assert p == "witch" and layer == "fold" and s >= ms.MATCH_MIN_FOLD
    assert _hit("Sieu Tri Tue") == "brain" and _hit("Kheo Leo") == "deft"
    assert _hit("Ngâp Tràn Phep Thuât") == "witch"  # wrong marks


def test_match_ocr_errors():
    assert _hit("Ngap Tran Phcp Thuat") == "witch"  # 1 char wrong
    assert _hit("Ngap Trn Phep Thuat") == "witch"  # 1 char missing
    assert _hit("Ngap Tran Phcp Thuet") == "witch"  # 2 chars wrong
    assert _hit("Witchfu1 Thinkinq") == "witch" and _hit("BIG BRAlN") == "brain"
    assert _hit("Upgrade Zh0nyas") == "zh" and _hit("Upgrade Shen") == "sheen"


def test_match_rejects_and_logs():
    for q in ("Shop", "Choose an Augment", "Gain Ability Power", "Upgrade", "zzzz", ""):
        assert IDX.lookup(q)[0] is None, q
    # aram_mayhem logs unmatched title-like lines (ISO time stamp via logutil)
    import io
    import contextlib
    db = m.AugmentDB(m.sample_db())
    buf = io.StringIO()
    with contextlib.redirect_stdout(buf):
        offers, _ = m.offers_from_ocr({"lines": [{"text": "Xyzzy Plugh", "x": 0.3, "x2": 0.4, "y": 0.4, "y2": 0.42}]}, db)
    assert offers == [] and "OCR không khớp" in buf.getvalue() and "Xyzzy Plugh" in buf.getvalue()
    assert buf.getvalue()[:4].isdigit() and "T" in buf.getvalue()[:12]


# ---------------------------------------------------------------------------------------------------
# store: download, ETag, cache when offline
# ---------------------------------------------------------------------------------------------------

DP, RP = "data/16.23-x", "resources/16.23-y"
CD_EN = [{"id": 1007, "augmentNameId": "ARAM_BluntForce", "nameTRA": "Blunt Force", "rarity": "kSilver"},
         {"id": 1318, "augmentNameId": "ARAM_UpgradeZhonyas", "nameTRA": "Upgrade Zhonya's", "rarity": "kGold"},
         {"id": 9001, "augmentNameId": "Cherry_Only", "nameTRA": "Arena Thing", "rarity": "kGold"}]
CD_VI = [{"id": 1007, "nameTRA": "Vũ Lực"}, {"id": 1318, "nameTRA": "NÂNG CẤP ZHONYA"}, {"id": 9001, "nameTRA": "X"}]
LISTS = [{"modeName": "KIWI", "augmentList": ["Maps/ModeSpecificData/Augments/ARAM_BluntForce",
                                                "Maps/ModeSpecificData/Augments/ARAM_UpgradeZhonyas"]},
         {"modeName": "CHERRY", "augmentList": ["Maps/ModeSpecificData/Augments/Cherry_Only"]}]
TIPS = {"1007": {"name": "Blunt Force", "tooltip": {"blocks": [{"spans": [{"type": "text", "text": "Gain 10% Attack Damage."}]}]}}}


class FakeNet:
    def __init__(self, dd="16.23.1"):
        self.dd = dd
        self.calls = []
        self.down = False

    def files(self):
        return {
            ms.DD_VERSIONS: [self.dd],
            ms.AK_VERSIONS: {"latest": "16.23", "versions": [{"version": "16.23", "dataPath": DP, "resourcePath": RP,
                                                              "dataDate": "2026-11-29", "allMatches": 100}]},
            ms.CD_AUG_EN: CD_EN, ms.CD_AUG_VI: CD_VI, ms.CD_AUG_LISTS: LISTS,
            f"{ms.ARAMKIT_DATA}/{RP}/en-US/resources/augments.json": TIPS,
            f"{ms.ARAMKIT_DATA}/{RP}/en-US/resources/champions.json": {"222": {"riotId": "Jinx", "name": "Jinx"}},
            f"{ms.ARAMKIT_DATA}/{DP}/stats/all/champion-rankings.json":
                {"rows": [{"id": 222, "winRate": 0.56, "sampleCount": 90_000, "pickRate": 0.1}]},
            f"{ms.ARAMKIT_DATA}/{DP}/stats/all/augment-rankings.json":
                {"all": [{"id": 1007, "winRate": 0.53, "sampleCount": 80_000, "pickRate": 0.02},
                         {"id": 1318, "winRate": 0.47, "sampleCount": 80_000, "pickRate": 0.02}]},
            f"{ms.ARAMKIT_DATA}/{DP}/stats/all/champion-details/222.json":
                {"stats": {"winRate": 0.50}, "augments": {"all": [{"id": 1007, "winRate": 0.55, "sampleCount": 9000}]}},
            f"{ms.DDRAGON}/cdn/{self.dd}/data/en_US/item.json":
                {"data": {"3157": {"name": "Zhonya's Hourglass", "gold": {"total": 3250}, "tags": ["Armor"],
                                   "stats": {"FlatArmorMod": 50}, "depth": 3, "maps": {"12": True}}}},
        }

    def __call__(self, url, etag=None):
        self.calls.append((url, etag))
        if self.down:
            raise OSError("mạng lỗi (giả lập)")
        f = self.files()
        if url not in f:
            return 404, b"", None
        tag = f'"{hash(json.dumps(f[url], sort_keys=True))}"'
        if etag == tag:
            return 304, b"", etag
        return 200, json.dumps(f[url]).encode("utf-8"), tag


def test_store_download_and_tiers():
    d = Path(tempfile.mkdtemp())
    net = FakeNet()
    st = ms.MayhemStore(d, fetch=net, clock=lambda: 1000.0)
    assert not st.augments and st.refresh()
    names = {a["id"]: a for a in st.augments}
    assert set(names) == {"1007", "1318"}, names  # Arena-only augment dropped
    assert names["1007"]["name_vi"] == "Vũ Lực" and names["1007"]["rarity"] == 0 and "Attack Damage" in names["1007"]["desc_en"]
    assert names["1318"]["name_vi"] == "Nâng Cấp Zhonya" and names["1318"]["rarity"] == 1
    assert st.champions["222"]["tier"] == "S+" and st.aug_global["1007"]["tier"] in ("S+", "S") and st.aug_global["1318"]["tier"] == "B"
    assert st.champion_id("game_character_displayname_Jinx") == "222" and "3157" in st.items
    assert st.fetch_champion("222")["1007"]["tier"] == "S+"
    # same versions again: only the two version checks (DD has no ETag use; ARAMKit answers 304)
    n = len(net.calls)
    assert not st.refresh()
    assert [u for u, _ in net.calls[n:]] == [ms.DD_VERSIONS, ms.AK_VERSIONS]
    assert net.calls[-1][1]  # If-None-Match sent


def test_store_patch_change_reloads():
    d = Path(tempfile.mkdtemp())
    net = FakeNet()
    st = ms.MayhemStore(d, fetch=net)
    st.refresh()
    net.dd = "16.24.1"
    n = len(net.calls)
    assert st.refresh()
    urls = [u for u, _ in net.calls[n:]]
    assert ms.CD_AUG_EN in urls and f"{ms.DDRAGON}/cdn/16.24.1/data/en_US/item.json" in urls
    assert st.meta["dd_version"] == "16.24.1"


def test_store_offline_uses_cache():
    d = Path(tempfile.mkdtemp())
    net = FakeNet()
    ms.MayhemStore(d, fetch=net).refresh()
    net.down = True
    st = ms.MayhemStore(d, fetch=net)  # start-up: cache read before any network
    assert len(st.augments) == 2 and st.has_stats and st.champions["222"]["tier"] == "S+"
    assert not st.refresh()  # network error: logged, cache kept
    assert len(st.augments) == 2 and st.has_stats
    # the advisor's DB is built from the cache and scores with the real tier
    db = m.AugmentDB.load(d.parent / "x", store=st)
    assert db.has_data() and "ARAMKit" in db.data_source()
    tier, rec, per = db.real_tier(db.by_id["1007"], "Jinx")
    assert tier in ("S+", "S") and rec["wr"] == 0.53 and not per
    # empty cache + no network: nothing crashes, sample/legacy DB still works
    st2 = ms.MayhemStore(Path(tempfile.mkdtemp()), fetch=net)
    assert not st2.refresh() and not st2.augments
    assert m.AugmentDB.load(Path(tempfile.mkdtemp()), store=st2).augs


# ---------------------------------------------------------------------------------------------------
# augment confirmation (overlay cmd "pick")
# ---------------------------------------------------------------------------------------------------

ITEMS = {
    "3157": {"name": "Zhonya's Hourglass", "gold": 3250, "tags": ["Armor", "SpellDamage"], "stats": {"FlatArmorMod": 50, "FlatMagicDamageMod": 105}, "depth": 3, "into": False, "aram": True},
    "3135": {"name": "Void Staff", "gold": 3000, "tags": ["MagicPenetration"], "stats": {"FlatMagicDamageMod": 95}, "depth": 3, "into": False, "aram": True},
    "3137": {"name": "Cryptbloom", "gold": 3000, "tags": ["MagicPenetration"], "stats": {"FlatMagicDamageMod": 75}, "depth": 3, "into": False, "aram": True},
    "3165": {"name": "Morellonomicon", "gold": 2850, "tags": ["SpellDamage"], "stats": {"FlatMagicDamageMod": 75}, "depth": 3, "into": False, "aram": True},
    "3036": {"name": "Lord Dominik's Regards", "gold": 3300, "tags": ["ArmorPenetration"], "stats": {"FlatPhysicalDamageMod": 35, "FlatCritChanceMod": 0.25}, "depth": 3, "into": False, "aram": True},
    "3033": {"name": "Mortal Reminder", "gold": 3000, "tags": ["ArmorPenetration"], "stats": {"FlatPhysicalDamageMod": 35, "FlatCritChanceMod": 0.25}, "depth": 3, "into": False, "aram": True},
    "3075": {"name": "Thornmail", "gold": 2450, "tags": ["Health", "Armor"], "stats": {"FlatHPPoolMod": 150, "FlatArmorMod": 75}, "depth": 3, "into": False, "aram": True},
    "3143": {"name": "Randuin's Omen", "gold": 2700, "tags": ["Health", "Armor"], "stats": {"FlatHPPoolMod": 350, "FlatArmorMod": 75}, "depth": 3, "into": False, "aram": True},
    "3065": {"name": "Spirit Visage", "gold": 2700, "tags": ["Health", "SpellBlock"], "stats": {"FlatHPPoolMod": 450, "FlatSpellBlockMod": 60}, "depth": 3, "into": False, "aram": True},
    "3153": {"name": "Blade of The Ruined King", "gold": 3200, "tags": ["LifeSteal"], "stats": {"FlatPhysicalDamageMod": 40}, "depth": 3, "into": False, "aram": True},
    "3031": {"name": "Infinity Edge", "gold": 3450, "tags": ["CriticalStrike"], "stats": {"FlatPhysicalDamageMod": 65, "FlatCritChanceMod": 0.25}, "depth": 3, "into": False, "aram": True},
    "3020": {"name": "Sorcerer's Shoes", "gold": 1100, "tags": ["Boots"], "stats": {}, "depth": 2, "into": False, "aram": True},
    "3047": {"name": "Plated Steelcaps", "gold": 1200, "tags": ["Armor", "Boots"], "stats": {"FlatArmorMod": 25}, "depth": 2, "into": False, "aram": True},
    "3089": {"name": "Rabadon's Deathcap", "gold": 3600, "tags": ["SpellDamage"], "stats": {"FlatMagicDamageMod": 130}, "depth": 3, "into": False, "aram": True},
    "4645": {"name": "Shadowflame", "gold": 3200, "tags": ["SpellDamage"], "stats": {"FlatMagicDamageMod": 110}, "depth": 3, "into": False, "aram": True},
    "3102": {"name": "Banshee's Veil", "gold": 3000, "tags": ["SpellBlock"], "stats": {"FlatMagicDamageMod": 105, "FlatSpellBlockMod": 40}, "depth": 3, "into": False, "aram": True},
}
NAME = lambda i: ITEMS.get(str(i), {}).get("name", f"#{i}")  # noqa: E731
ZH_DB = m.AugmentDB({"augments": [
    {"id": "1318", "name_en": "Upgrade Zhonya's", "name_vi": "Nâng Cấp Zhonya", "desc_en": "Zhonya's Hourglass cooldown.", "rarity": 1},
    {"id": "1007", "name_en": "Blunt Force", "name_vi": "Vũ Lực", "desc_en": "Gain Attack Damage.", "rarity": 0},
    {"id": "1009", "name_en": "Witchful Thinking", "name_vi": "Ngập Tràn Phép Thuật", "desc_en": "Gain Ability Power.", "rarity": 0}]})


def _adv(**kw):
    return m.MayhemAdvisor(base=Path(tempfile.mkdtemp()), db=ZH_DB, champs={}, online=False, write_files=True,
                           ocr=lambda: None, auto_ocr=False, items=ITEMS, item_name=NAME, **kw)


def test_pick_confirmation_saved_and_used():
    adv = _adv()
    adv.state["champion"] = "Lux"
    adv.set_champion("Lux")
    assert adv.pick(1)[0].startswith("Chưa có thẻ lõi")  # nothing on offer yet
    adv.offer([ZH_DB.by_id["1007"], ZH_DB.by_id["1318"], ZH_DB.by_id["1009"]], level=3)
    assert adv.pick(4)[0] == "Chỉ chọn thẻ từ 1 đến 3." and adv.pick("x")[0] == "Số thẻ không hợp lệ."
    out = adv.pick(2)
    assert out[0].startswith("Đã ghi nhận Nâng Cấp Zhonya"), out
    assert any("cần Zhonya's Hourglass" in l for l in out), out
    assert adv.state["picks"] == ["1318"] and adv.state["pending"] is None
    saved = json.loads((adv.base / m.STATE_NAME).read_text(encoding="utf-8"))
    assert saved["picks"] == ["1318"]  # survives a restart
    # overlay protocol carries the command
    src = (Path(m.__file__).parent / "overlay_engine.py").read_text(encoding="utf-8")
    assert 'name == "pick"' in src and "mayhem.pick(" in src


# ---------------------------------------------------------------------------------------------------
# build advice from the enemy's real items
# ---------------------------------------------------------------------------------------------------


def _game(me_items, enemy_items, me_champ="Lux", level=8, t=600.0, enemies=("Garen", "Darius", "Ashe", "Zed", "Annie")):
    me = {"riotId": "Me#VN", "championName": me_champ, "team": "ORDER", "level": level,
          "items": [{"itemID": i} for i in me_items]}
    allies = [{"riotId": f"A{i}", "championName": "Ezreal", "team": "ORDER", "items": []} for i in range(4)]
    foes = [{"riotId": f"E{i}", "championName": c, "rawChampionName": f"game_character_displayname_{c}", "team": "CHAOS",
             "items": [{"itemID": x} for x in enemy_items[i % len(enemy_items)]] if enemy_items else []}
            for i, c in enumerate(enemies)]
    return {"gameData": {"gameTime": t, "gameMode": "KIWI", "mapNumber": 12},
            "activePlayer": {"riotId": "Me#VN", "level": level}, "allPlayers": [me] + allies + foes}


AP = {"dmg": "AP", "role": "mage", "ranged": True, "scaling": {"ability"}}
ADC = {"dmg": "AD", "role": "marksman", "ranged": True, "scaling": {"auto"}}
TANK = {"dmg": "tank", "role": "tank", "ranged": False, "scaling": {"ability"}}


def test_build_counters_enemy_items():
    me = lambda g: g["allPlayers"][0]  # noqa: E731
    # enemies stack armor: AD carry gets armor penetration
    g = _game([], [[3075, 3143]])
    assert mb.buy_list(g, me(g), ADC, [], ITEMS)[0] == (3036, "địch nhiều giáp")
    # enemies stack magic resist: mage gets Void Staff
    g = _game([], [[3065], [3065], [], [], []])
    assert (3135, "địch nhiều kháng phép") in mb.buy_list(g, me(g), AP, [], ITEMS)
    # healing (items + healer champions): anti-heal, but not when owned already
    g = _game([], [[3153]], enemies=("Soraka", "Aatrox", "Ashe", "Zed", "Annie"))
    assert (3165, "địch hồi máu") in mb.buy_list(g, me(g), AP, [], ITEMS)
    g2 = _game([3165], [[3153]], enemies=("Soraka", "Aatrox", "Ashe", "Zed", "Annie"))
    assert all(i != 3165 for i, _ in mb.buy_list(g2, me(g2), AP, [], ITEMS))
    # 3+ AD threats: a mage gets Zhonya's, a tank Randuin's
    g = _game([], [[3031], [3031], [3031], [], []])
    assert (3157, "địch nhiều sát thương vật lý") in mb.buy_list(g, me(g), AP, [], ITEMS)
    assert (3143, "địch nhiều sát thương vật lý") in mb.buy_list(g, me(g), TANK, [], ITEMS)
    # nothing special about the enemy: no line
    g = _game([], [])
    assert mb.buy_list(g, me(g), AP, [], ITEMS) == [] and mb.buy_line([], NAME) == ""


def test_build_augment_item_goes_first():
    g = _game([], [[3031], [3031], [3031], [], []])
    lst = mb.buy_list(g, g["allPlayers"][0], ADC, [ZH_DB.by_id["1318"]], ITEMS)
    assert lst[0] == (3157, "lõi Nâng Cấp Zhonya cần"), lst
    assert mb.buy_line(lst, NAME).startswith("Nên mua: Zhonya's Hourglass vì lõi Nâng Cấp Zhonya cần")
    owned = _game([3157], [])
    assert mb.buy_list(owned, owned["allPlayers"][0], AP, [ZH_DB.by_id["1318"]], ITEMS) == []


def test_build_boots_and_elixir():
    full = [3089, 4645, 3135, 3165, 3102]
    g = _game(full + [3020], [])
    assert mb.boots_tip(g, g["allPlayers"][0], ITEMS).startswith("Đủ 5 món rồi: bán giày")
    g = _game(full[:4] + [3020], [])
    assert mb.boots_tip(g, g["allPlayers"][0], ITEMS) == ""  # not complete yet
    g = _game(full + [3047], [[3031], [3031], [3031], [], []])
    assert mb.boots_tip(g, g["allPlayers"][0], ITEMS) == ""  # steelcaps still needed vs 3 AD
    # elixir: level 9 only, chosen from the champion
    g = _game([], [], level=8)
    assert mb.elixir_tip(g, g["allPlayers"][0], AP, ITEMS, {}, NAME) == ""
    g = _game([], [], level=9)
    assert "#2139" in mb.elixir_tip(g, g["allPlayers"][0], AP, ITEMS, {}, NAME)  # Sorcery for a mage
    assert "#2140" in mb.elixir_tip(g, g["allPlayers"][0], ADC, ITEMS, {}, NAME)  # Wrath for a marksman
    assert "#2138" in mb.elixir_tip(g, g["allPlayers"][0], TANK, ITEMS, {}, NAME)  # Iron for a tank


def test_advisor_build_tips_through_selector():
    adv = _adv()
    out, t = [], 300.0
    g = _game([], [[3031], [3031], [3031], [], []], level=9, t=t)
    for k in range(40):  # 20 s of polls
        g["gameData"]["gameTime"] = t + k * 0.5
        out += adv.step(g)
    builds = [l for l in out if l.startswith(("Nên mua", "Cấp 9"))]
    assert any(l.startswith("Nên mua: Zhonya's Hourglass") for l in builds), out
    assert any(l.startswith("Cấp 9: có 500 vàng") for l in builds), out
    assert len(builds) == len(set(builds)) == 2  # each said once, one per turn
    import tip_selector as ts
    assert {"mayhem_item", "mayhem_counter", "mayhem_elixir", "mayhem_boots"} <= set(ts.KINDS)
    assert ts.KINDS["mayhem_item"][1] > ts.KINDS["mayhem_counter"][1] > ts.KINDS["mayhem_boots"][1]


def test_mayhem_modes_configurable():
    import os
    d = Path(tempfile.mkdtemp())
    old = os.environ.pop(m.MODES_ENV, None)
    try:
        assert m._load_mayhem_modes(d) == {"KIWI"}
        (d / m.CONFIG_NAME).write_text(json.dumps({"mayhem_modes": ["KIWI", "aram_mayhem", "ARAM"]}), encoding="utf-8")
        assert m._load_mayhem_modes(d) == {"KIWI", "ARAM_MAYHEM"}  # classic ARAM can never be Mayhem
        os.environ[m.MODES_ENV] = "kiwi2"
        assert m._load_mayhem_modes(d) == {"KIWI2"}
    finally:
        os.environ.pop(m.MODES_ENV, None)
        if old is not None:
            os.environ[m.MODES_ENV] = old


if __name__ == "__main__":
    fns = [v for k, v in sorted(globals().items()) if k.startswith("test_") and callable(v)]
    for f in fns:
        f()
        print("ok", f.__name__)
    print(f"ALL {len(fns)} TESTS PASSED")
