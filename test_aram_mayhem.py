"""Offline tests for aram_mayhem.py: no network, no screen. Run: python test_aram_mayhem.py"""
import subprocess
import sys
import tempfile
from pathlib import Path

import aram_mayhem as m

# Minimal Data Dragon stub (real tags/info/partype/range for these champions)
CHAMPS = {
    "Lux": {"name": "Lux", "tags": ["Mage", "Support"], "partype": "Mana", "info": {"attack": 2, "magic": 9, "defense": 4}, "stats": {"attackrange": 550}},
    "Jinx": {"name": "Jinx", "tags": ["Marksman"], "partype": "Mana", "info": {"attack": 9, "magic": 4, "defense": 2}, "stats": {"attackrange": 525}},
    "Leona": {"name": "Leona", "tags": ["Tank", "Support"], "partype": "Mana", "info": {"attack": 4, "magic": 3, "defense": 8}, "stats": {"attackrange": 125}},
    "Zed": {"name": "Zed", "tags": ["Assassin"], "partype": "Energy", "info": {"attack": 9, "magic": 1, "defense": 2}, "stats": {"attackrange": 125}},
    "Karthus": {"name": "Karthus", "tags": ["Mage"], "partype": "Mana", "info": {"attack": 2, "magic": 10, "defense": 2}, "stats": {"attackrange": 450}},
}
DB = m.AugmentDB(m.sample_db())


def A(name):
    a, s, _ = DB.match(name)
    assert a and s >= 0.9, (name, s)
    return a


def prof(name, spells=""):
    return m.champion_profile(name, CHAMPS, spells)


def rank(champ, cards, picks=(), spells=""):
    p = prof(champ, spells)
    sc = [m.score_card(A(c), p, [A(x) for x in picks], DB) for c in cards]
    return [s["aug"]["name_en"] for s in sorted(sc, key=lambda s: -s["score"])]


def test_profiles():
    lux, jinx, leona, zed = prof("Lux"), prof("Jinx"), prof("Leona", "Leona stuns and roots."), prof("Zed")
    assert (lux["dmg"], lux["role"], lux["ranged"]) == ("AP", "mage", True), lux
    assert (jinx["dmg"], jinx["role"], jinx["ranged"]) == ("AD", "marksman", True) and "auto" in jinx["scaling"], jinx
    assert (leona["dmg"], leona["role"], leona["ranged"]) == ("tank", "tank", False) and "cc" in leona["traits"], leona
    assert (zed["dmg"], zed["role"], zed["ranged"]) == ("AD", "assassin", False) and "mana" not in zed["traits"], zed
    k = prof("Karthus")
    assert k["source"] == "bảng tay" and "poke" in k["traits"], k  # override table
    u = m.champion_profile("NewChampXyz", CHAMPS)
    assert u["source"] == "mặc định" and u["notes"], u  # unknown champion says so


def test_scoring_order():
    assert rank("Lux", ["Blunt Force", "Witchful Thinking", "Deft"])[0] == "Witchful Thinking"
    assert rank("Lux", ["Blunt Force", "Witchful Thinking"])[-1] == "Blunt Force"
    assert rank("Jinx", ["Witchful Thinking", "Blunt Force"])[0] == "Blunt Force"
    assert rank("Leona", ["It's Critical", "Celestial Body"])[0] == "Celestial Body"
    # requirement: Outlaw's Grit needs a dash; Leona (no dash in spell text) ranks it below a plain tank card
    assert rank("Leona", ["Outlaw's Grit", "Mind to Matter"], spells="stuns")[0] == "Mind to Matter"
    # synergy: after an on-hit pick, Jinx prefers attack speed over a plain AD card
    no_pick = m.score_card(A("Deft"), prof("Jinx"), [], DB)["score"]
    with_pick = m.score_card(A("Deft"), prof("Jinx"), [A("Typhoon")], DB)["score"]
    assert with_pick > no_pick, (no_pick, with_pick)
    assert rank("Jinx", ["Deft", "Leg Day"], picks=["Typhoon"])[0] == "Deft"
    # redundancy: a second movement augment is worth less
    a = m.score_card(A("Leg Day"), prof("Zed"), [], DB)["score"]
    b = m.score_card(A("Leg Day"), prof("Zed"), [A("Leg Day")], DB)["score"]
    assert b < a, (a, b)


def test_combo_hint_and_speech():
    assert "on-hit" in m.combo_hint(prof("Jinx"), [A("Typhoon"), A("Deft")])
    assert "đỡ đòn" in m.combo_hint(prof("Leona", "stuns"), [])
    speech, full = m.advise([A("Blunt Force"), A("Witchful Thinking"), A("Deft")], prof("Lux"), [], DB, 3, "vi")
    assert speech.startswith("Lõi cấp 3: Thẻ giữa, Ngập Tràn Phép Thuật, hợp tướng nhất vì"), speech
    assert "heuristic, không phải tỉ lệ thắng" in speech and "không bấm hộ" in full, full


def test_tierlist_dropin():
    db = m.AugmentDB(m.sample_db(), {"source": "test", "augments": {"Deft": {"tier": "S", "winrate": 0.56}}})
    base = m.score_card(A("Deft"), prof("Jinx"), [], DB)["score"]
    boosted = m.score_card(db.by_id["Deft"], prof("Jinx"), [], db)
    assert boosted["score"] > base and any("dữ liệu ngoài" in r for r in boosted["pros"]), boosted
    assert "heuristic" not in m.advise([db.by_id["Deft"]], prof("Jinx"), [], db)[0]


def test_fuzzy():
    assert DB.match("Ngay Tap Chan")[0]["name_en"] == "Leg Day"
    assert DB.match("ngày tập chân")[2] == "vi"
    assert DB.match("Witchfu1 Thinkinq")[0]["name_en"] == "Witchful Thinking"
    assert DB.match("BIG BRAlN")[0]["name_en"] == "Big Brain"
    assert DB.match("Typhon")[0]["name_en"] == "Typhoon"
    a, s, _ = DB.match("Shop")
    assert not a or s < m.OCR_MATCH_MIN, (a, s)


def _ocr(names):
    xs = [0.3, 0.5, 0.7]
    return {"lang": "en-US", "lines": [{"text": "Choose an Augment", "x": 0.4, "x2": 0.6, "y": 0.2, "y2": 0.23}] +
            [{"text": n, "x": x - 0.05, "x2": x + 0.05, "y": 0.4, "y2": 0.43} for n, x in zip(names, xs)] +
            [{"text": "Gain Ability Power.", "x": 0.25, "x2": 0.35, "y": 0.5, "y2": 0.52}]}


def test_ocr_parse():
    offers, lang = m.offers_from_ocr(_ocr(["Deft", "Ngày Tập Chân", "Typhoon"]), DB)
    assert lang in ("en", "vi"), lang
    assert [a["name_en"] for a in offers] == ["Deft", "Leg Day", "Typhoon"], offers
    assert m.offers_from_ocr(None, DB) == ([], "")


def _game(t, level, champ="Jinx", mode="KIWI", who="Me#VN2"):
    return {"gameData": {"gameTime": t, "gameMode": mode, "mapNumber": 12},
            "activePlayer": {"riotId": who, "level": level},
            "allPlayers": [{"riotId": who, "championName": champ, "level": level}]}


def test_persistence_and_reset():
    base = Path(tempfile.mkdtemp())
    clock = [1000.0]
    screen = {"names": ["Deft", "Witchful Thinking", "Typhoon"]}
    mk = lambda: m.MayhemAdvisor(base=base, db=DB, champs=CHAMPS, ocr=lambda: _ocr(screen["names"]),
                                 online=False, clock=lambda: clock[0], ocr_async=False)
    adv = mk()
    out = adv.step(_game(10, 3))
    assert any("ARAM" in l for l in out) and any(l.startswith("Lõi cấp 3") for l in out), out
    assert (base / m.ADVICE_NAME).read_text(encoding="utf-8").count("Lời đọc") == 1
    assert adv.on_key("3") and adv.state["picks"] == ["Typhoon"]
    # restart mid-game: picks survive
    clock[0] += 30
    adv2 = mk()
    adv2.step(_game(40, 4))
    assert [a["name_en"] for a in adv2.picks()] == ["Typhoon"], adv2.state
    # new game (different start time): picks reset
    clock[0] += 3000
    adv3 = mk()
    adv3.step(_game(5, 3))
    assert adv3.state["picks"] == [], adv3.state
    # typed fallback
    lines = adv3.offer_names(["deft", "leg day", "zzzz"])
    assert lines[0].startswith("Không nhận ra: zzzz") and lines[-1].startswith("Lõi"), lines


class _Rig:
    """Advisor with a fake clock and a counting OCR stub (inline OCR unless async_=True)."""

    def __init__(self, names=(), async_=False, ocr=None):
        self.clock = [1000.0]
        self.names = list(names)
        self.calls = []  # clock time of every OCR run
        self.adv = m.MayhemAdvisor(base=Path(tempfile.mkdtemp()), db=DB, champs=CHAMPS, ocr=ocr or self._ocr,
                                   online=False, clock=lambda: self.clock[0], write_files=False, ocr_async=async_)

    def _ocr(self):
        self.calls.append(self.clock[0])
        return _ocr(self.names) if self.names else {"lang": "en-US", "lines": []}

    def run(self, secs, level, mode="KIWI", t0=100.0, dt=0.5, game=None):
        out = []
        for _ in range(int(secs / dt)):
            self.clock[0] += dt
            g = game(level) if game else _game(t0 + self.clock[0] - 1000.0, level, mode=mode)
            out += self.adv.step(g)
        return out


def _sr(level, t=300.0):
    return {"gameData": {"gameTime": t, "gameMode": "CLASSIC", "mapNumber": 11},
            "activePlayer": {"riotId": "Me#VN2", "level": level},
            "allPlayers": [{"riotId": "Me#VN2", "championName": "Jinx", "level": level}]}


def test_ocr_never_in_sr():
    r = _Rig(names=["Deft", "Witchful Thinking", "Typhoon"])
    for lv in range(1, 19):
        r.run(30, lv, game=_sr)
    assert r.calls == [] and r.adv.ocr_runs == [], r.adv.ocr_runs
    # lol_coach / overlay_engine never route SR to the advisor either
    assert not m.is_aram(_sr(3)) and not m.is_mayhem(_sr(3))


def test_ocr_never_in_classic_aram():
    r = _Rig(names=["Deft", "Witchful Thinking", "Typhoon"])
    for lv in range(1, 19):
        r.run(30, lv, mode="ARAM")
    assert r.calls == [], r.calls
    assert m.is_aram(_game(1, 3, mode="ARAM")) and not m.is_mayhem(_game(1, 3, mode="ARAM"))


def test_mayhem_ocr_only_at_milestones_bounded_burst():
    r = _Rig()  # nothing readable on screen
    r.run(30, 1)
    r.run(30, 2)
    assert r.calls == [], "no OCR before the first milestone"
    r.run(40, 3)  # unreadable screen: exactly MAX_TRIES runs, >= GAP apart, then sleep
    assert len(r.calls) == m.AUTO_OCR_MAX_TRIES, r.calls
    assert all(b - a >= m.AUTO_OCR_GAP_SEC for a, b in zip(r.calls, r.calls[1:])), r.calls
    assert r.calls[-1] - r.calls[0] <= m.AUTO_OCR_WINDOW_SEC
    assert 3 in r.adv.state["levels_done"] and r.adv.burst is None
    n = len(r.calls)
    for lv in (4, 5, 6):  # between milestones: zero OCR
        r.run(30, lv)
    assert len(r.calls) == n, r.calls
    # level 7: cards readable -> one run, advice, milestone done, no repeat while still level 7
    r.names = ["Deft", "Witchful Thinking", "Typhoon"]
    out = r.run(60, 7)
    assert len(r.calls) == n + 1, r.calls
    assert any(l.startswith("Lõi cấp 7") for l in out), out
    assert r.adv.state["levels_done"] == [3, 7] and r.adv.burst is None
    assert {why for why, _ in r.adv.ocr_runs} == {"auto-level"}
    # level 11: unreadable, player levels up after 2 runs -> burst stops at once
    r.names = []
    r.run(2.0, 11)
    k = len(r.calls)
    assert 1 <= k - (n + 1) <= 2, r.calls
    r.run(30, 12)
    assert len(r.calls) == k and 11 in r.adv.state["levels_done"], r.calls


def test_mayhem_burst_window_and_choose():
    r = _Rig()
    r.run(60, 3, dt=10.0)  # slow poll: the 25 s window ends the burst before MAX_TRIES
    assert 1 <= len(r.calls) < m.AUTO_OCR_MAX_TRIES, r.calls
    assert r.calls[-1] - r.calls[0] <= m.AUTO_OCR_WINDOW_SEC and 3 in r.adv.state["levels_done"]
    # choosing a card ends the burst
    r2 = _Rig()
    r2.run(1.0, 3)
    r2.adv.state["pending"] = {"ids": ["Deft", "Typhoon"], "level": 3, "lang": "en"}
    r2.adv.choose("1")
    k = len(r2.calls)
    r2.run(30, 3)
    assert len(r2.calls) == k and r2.adv.burst is None and 3 in r2.adv.state["levels_done"]


def test_button_always_runs_and_resets_burst():
    r = _Rig(names=["Deft", "Witchful Thinking", "Typhoon"])
    r.adv.step(_sr(5))
    assert r.adv.read_screen() and r.calls, "button must read in SR"
    r.adv.step(_game(100, 5, mode="ARAM"))
    n = len(r.calls)
    r.adv.read_screen()
    assert len(r.calls) == n + 1, "button must read in classic ARAM"
    # Mayhem burst in progress, button read fails -> burst restarts with fresh tries
    r.names = []
    r.run(3.0, 3)
    assert r.adv.burst and r.adv.burst["tries"] >= 1
    r.adv.read_screen()
    assert r.adv.burst and r.adv.burst["tries"] == 0
    assert r.adv.ocr_runs[-1] == ("button", 3)
    # button read succeeds during a burst -> milestone done, no more auto runs
    r.names = ["Deft", "Witchful Thinking", "Typhoon"]
    r.adv.read_screen()
    k = len(r.calls)
    r.run(30, 3)
    assert len(r.calls) == k and 3 in r.adv.state["levels_done"]


def test_auto_ocr_async_does_not_block():
    import threading
    import time as _t
    gate = threading.Event()
    calls = []

    def slow_ocr():
        calls.append(1)
        gate.wait(5)
        return _ocr(["Deft", "Witchful Thinking", "Typhoon"])

    r = _Rig(async_=True, ocr=slow_ocr)
    t = _t.perf_counter()
    r.run(3.0, 3)  # OCR is blocked: steps must return at once, no second run while one is in flight
    assert _t.perf_counter() - t < 1.0
    for _ in range(50):  # the worker thread starts asynchronously
        if calls:
            break
        _t.sleep(0.02)
    r.run(3.0, 3)
    assert len(calls) == 1, calls
    gate.set()
    out = []
    for _ in range(50):
        _t.sleep(0.02)
        out += r.run(0.5, 3)
        if out:
            break
    assert any(l.startswith("Lõi cấp 3") for l in out), out
    assert 3 in r.adv.state["levels_done"] and len(calls) == 1
    # cancel drops an in-flight run's result
    r2 = _Rig(async_=True, ocr=lambda: (gate.wait(5), _ocr(["Deft", "Typhoon", "Leg Day"]))[1])
    gate.clear()
    r2.run(0.5, 3)
    r2.adv.cancel_ocr()
    gate.set()
    _t.sleep(0.1)
    assert r2.adv.burst is None


def test_api_picks_if_exposed():
    g = _game(500, 9)
    g["activePlayer"]["augments"] = [{"displayName": "Typhoon"}]  # hypothetical field; real shape unverified
    assert [a["name_en"] for a in m.api_picks(g, DB)] == ["Typhoon"]
    assert m.api_picks(_game(500, 9), DB) == []


def test_mode_hook():
    import lol_coach as lc
    assert m.is_aram(_game(10, 3, mode="ARAM")) and m.is_aram(_game(10, 3, mode="KIWI"))
    sr = {"gameData": {"gameMode": "CLASSIC", "mapNumber": 11}}
    assert not m.is_aram(sr) and lc.mode_supported(sr)
    assert lc.MayhemAdvisor is not None, "lol_coach could not import aram_mayhem"
    assert lc._mayhem_is_aram(_game(10, 3)) and not lc._mayhem_is_aram(sr)
    # main loop routes ARAM to the advisor (string check: main() is a live loop)
    src = Path(lc.__file__).read_text(encoding="utf-8")
    assert "mayhem_coach.step(data)" in src and "coach.step(data)" in src
    r = subprocess.run([sys.executable, "lol_coach.py", "--test"], capture_output=True, text=True, timeout=600,
                       cwd=Path(__file__).parent)
    assert "SELF-TEST PASSED" in r.stdout, r.stdout[-500:] + r.stderr[-500:]


if __name__ == "__main__":
    fns = [v for k, v in sorted(globals().items()) if k.startswith("test_") and callable(v)]
    for f in fns:
        f()
        print("ok", f.__name__)
    print(f"ALL {len(fns)} TESTS PASSED")
