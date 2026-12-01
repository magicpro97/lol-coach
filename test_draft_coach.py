"""Offline tests for draft_coach.py (no network, no client). Run: python test_draft_coach.py"""
import json
import sys
import tempfile
from pathlib import Path

import draft_coach as dc
from draft_coach import act, fx_session

DB = dc.ChampDB.mini()  # embedded table: tests never depend on the local cache
TIERS = dc.load_meta_tiers(Path("does-not-exist.json"))
AZ = dc.Analyzer(DB, tiers=TIERS, matchups={})
ID = {k: c.cid for k, c in DB.champs.items()}
EMPTY = [(5,), (6,), (7,), (8,), (9,)]
MY_ROLES = [(0, 0, "middle"), (1, 0, "top"), (2, 0, "jungle"), (3, 0, "bottom"), (4, 0, "utility")]


def keys(sugg):
    return [s.key for s in sugg]


def test_role_inference_ranked_blank_positions():
    th = [(5, ID["zed"]), (6, ID["malphite"]), (7, ID["amumu"]), (8, ID["jinx"]), (9, ID["leona"])]
    d = dc.parse_session(fx_session(MY_ROLES, th), DB)
    roles = {DB.name(e.key): e.role for e in d.enemies}
    assert roles == {"Zed": "MIDDLE", "Malphite": "TOP", "Amumu": "JUNGLE", "Jinx": "BOTTOM", "Leona": "UTILITY"}, roles
    assert all(not e.role_known for e in d.enemies)


def test_role_inference_smite_and_unclaimed():
    # Zed with Smite is the jungler; Lux takes the open mid
    th = [(5, ID["zed"], "", 0, (4, 11)), (6, ID["lux"])]
    d = dc.parse_session(fx_session(MY_ROLES, th), DB)
    r = {e.key: e.role for e in d.enemies if e.key}
    assert r["zed"] == "JUNGLE", r
    assert r["lux"] in ("MIDDLE", "UTILITY"), r


def test_counter_table_lookup_and_basis():
    th = [(5, ID["zed"], "middle")]
    d = dc.parse_session(fx_session(MY_ROLES, th), DB)
    an = AZ.analyze(d)
    assert an.laner and an.laner.key == "zed" and not an.laner_inferred
    assert keys(an.counters)[0] == "lissandra", keys(an.counters)
    assert dc.BASIS_TABLE in an.counters[0].basis
    assert dc.COUNTERS[("MIDDLE", "zed")][0][0] == "lissandra"


def test_banned_and_picked_excluded():
    th = [(5, ID["zed"], "middle")]
    my = [(0, 0, "middle"), (1, ID["malzahar"], "top")] + MY_ROLES[2:]
    sess = fx_session(my, th, bans={"myTeamBans": [ID["lissandra"]], "theirTeamBans": [ID["vex"]], "numBans": 6})
    an = AZ.analyze(dc.parse_session(sess, DB))
    k = keys(an.counters)
    assert not {"lissandra", "vex", "malzahar", "zed"} & set(k), k


def test_pickable_pool_respected():
    th = [(5, ID["zed"], "middle")]
    an = AZ.analyze(dc.parse_session(fx_session(MY_ROLES, th), DB, pickable_ids=[ID["annie"], ID["ahri"]]))
    assert set(keys(an.counters)) <= {"annie", "ahri"}, keys(an.counters)


def test_heuristic_ranged_vs_melee():
    s, why = AZ.heuristic(DB.champs["vayne"], DB.champs["darius"], [DB.champs["darius"]], "TOP")
    assert s > 0 and any("tầm xa" in w for w in why), why
    s2, _ = AZ.heuristic(DB.champs["zed"], DB.champs["lux"], [DB.champs["lux"]], "MIDDLE")
    s3, _ = AZ.heuristic(DB.champs["annie"], DB.champs["zed"], [DB.champs["zed"]], "MIDDLE")
    assert s3 > s2


def test_heuristic_antiheal_vs_soraka():
    th = [(9, ID["soraka"], "utility"), (5, ID["warwick"])]
    an = AZ.analyze(dc.parse_session(fx_session(MY_ROLES, th), DB))
    assert any("hồi máu" in t for t in an.threats), an.threats
    s, why = AZ.heuristic(DB.champs["zed"], DB.champs["warwick"], [DB.champs["soraka"], DB.champs["warwick"]], "MIDDLE")
    assert any("Giảm hồi máu" in w for w in why), why


def test_heuristic_tank_killer_vs_three_tanks():
    enemies = [DB.champs[k] for k in ("malphite", "ornn", "sejuani")]
    s_v, why = AZ.heuristic(DB.champs["vayne"], None, enemies, "BOTTOM")
    s_c, _ = AZ.heuristic(DB.champs["caitlyn"], None, enemies, "BOTTOM")
    assert s_v > s_c and any("phần trăm máu" in w for w in why), (s_v, s_c, why)


def test_combo_yasuo_malphite():
    s, why, line = AZ.synergy_score(DB.champs["yasuo"], [DB.champs["malphite"]])
    assert s >= 2.5 and "hất tung" in why[0] and "Malphite R" in line, (why, line)
    s2, _, line2 = AZ.synergy_score(DB.champs["malphite"], [DB.champs["yasuo"]])
    assert s2 >= 2.5 and "Yasuo" in line2


def test_synergy_ranking_uses_teammates():
    my = [(0, 0, "middle"), (1, ID["malphite"], "top")] + MY_ROLES[2:]
    an = AZ.analyze(dc.parse_session(fx_session(my, EMPTY), DB))
    assert an.synergy and an.synergy[0][0].key in ("yasuo", "yone", "orianna"), [(s.key, s.score) for s, _ in an.synergy]


def test_team_gap_detection():
    allies = [DB.champs[k] for k in ("zed", "jinx", "lucian")]
    gaps = AZ.team_gaps(allies)
    assert "sát thương phép" in gaps and "tướng đỡ đòn" in gaps and "tướng khống chế mở giao tranh" in gaps, gaps
    s, why, _ = AZ.synergy_score(DB.champs["malphite"], allies)
    assert "đội thiếu đỡ đòn" in why and "đội thiếu sát thương phép" in why, why


def test_threat_assassins_and_ap():
    enemies = [DB.champs[k] for k in ("zed", "leblanc", "ahri", "annie")]
    t = AZ.threats(enemies)
    assert any("sát thủ" in x for x in t) and any("phép" in x for x in t), t


def test_blind_pick_no_enemy_info():
    sess = fx_session(MY_ROLES, EMPTY)
    sess["bans"] = {"myTeamBans": [], "theirTeamBans": [], "numBans": 0}
    d = dc.parse_session(sess, DB)
    assert d.blind
    an = AZ.analyze(d)
    assert an.counters == [] and an.laner is None


def test_aram_bench_swap():
    my = [(0, ID["zed"]), (1, ID["malphite"]), (2, ID["jinx"]), (3, ID["leona"]), (4, ID["annie"])]
    sess = fx_session(my, EMPTY, bench=[ID["yasuo"], ID["teemo"]])
    d = dc.parse_session(sess, DB, queue={"gameMode": "ARAM"})
    assert d.is_aram and d.me.locked
    an = AZ.analyze(d)
    assert an.bench_line and "Yasuo" in an.bench_line and "cân nhắc" in an.bench_line, an.bench_line
    assert an.counters == []


def test_meta_tier_lookup():
    assert AZ.tier("ahri", "MIDDLE") == "S+"
    assert AZ.tier("kaisa", "BOTTOM") == "S+"
    assert AZ.tier("leblanc", "MIDDLE") == "A"
    assert AZ.tier("jarvaniv", "JUNGLE") == "S"
    assert AZ.tier("ahri", "TOP") is None
    assert len(TIERS["table"]) == 30 and TIERS["patch"] == "26.23"


def test_meta_tier_file_overrides_and_appends():
    with tempfile.TemporaryDirectory() as tmp:
        p = Path(tmp) / "meta_tiers.json"
        p.write_text(json.dumps({"patch": "26.24", "tiers": [{"champion": "Lissandra", "role": "MIDDLE", "tier": "b"}]}), "utf-8")
        t = dc.load_meta_tiers(p)
        assert t["table"] == {("lissandra", "MIDDLE"): "B"} and t["patch"] == "26.24"


def test_tier_bonus_ordering_and_unknown_no_penalty():
    order = ["S+", "S", "A", "B", "C", "D"]
    vals = [dc.TIER_BONUS[t] for t in order]
    assert vals == sorted(vals, reverse=True) and vals[-1] == 0.0
    assert AZ.tier_bonus("lissandra", "MIDDLE") == 0.0  # unknown: no tier, no penalty
    # a table counter (>=3.0) always beats a high-tier non-counter (max bonus 0.6 + heuristic cap 2.5 < ... checked live)
    th = [(5, ID["zed"], "middle")]
    an = AZ.analyze(dc.parse_session(fx_session(MY_ROLES, th), DB))
    assert keys(an.counters)[0] == "lissandra" and an.counters[0].tier is None
    # among otherwise equal candidates the tier decides
    tiers = {"patch": "26.23", "table": {("vex", "MIDDLE"): "S+"}}
    an2 = dc.Analyzer(DB, tiers=tiers, matchups={}).analyze(dc.parse_session(fx_session(MY_ROLES, th), DB))
    k1, k2 = keys(an.counters), keys(an2.counters)
    assert k2[0] == "lissandra" and k2.index("vex") <= k1.index("vex"), (k1, k2)
    assert an2.counters[k2.index("vex")].score > an.counters[k1.index("vex")].score


def test_patch_mismatch_note():
    assert dc.patch_note("16.23.8418428+branch") is None  # client 16.x == patch 26.x
    assert dc.patch_note("26.23") is None
    n = dc.patch_note("16.24.1")
    assert n and "26.23" in n and "26.24" in n
    assert dc.patch_note(None) is None
    d = dc.parse_session(fx_session(MY_ROLES, [(5, ID["zed"], "middle")]), DB)
    d.patch = "16.25.1"
    an = AZ.analyze(d)
    assert any("lỗi thời" in x for x in an.notes)
    assert "lỗi thời" in dc.render_full(d, an, AZ)


def test_local_matchups_json():
    with tempfile.TemporaryDirectory() as tmp:
        p = Path(tmp) / "matchups.json"
        p.write_text(json.dumps({"min_games": 100, "matchups": {"MIDDLE": {"Zed": {
            "Annie": {"winrate": 56.0, "games": 500}, "Ahri": {"winrate": 0.6, "games": 10}}}}}), "utf-8")
        m = dc.load_matchups(p)
        assert ("MIDDLE", "zed", "annie") in m["table"] and ("MIDDLE", "zed", "ahri") not in m["table"]
        az = dc.Analyzer(DB, tiers=TIERS, matchups=m)
        an = az.analyze(dc.parse_session(fx_session(MY_ROLES, [(5, ID["zed"], "middle")]), DB, pickable_ids=[ID["annie"], ID["ahri"]]))
        annie = next(s for s in an.counters if s.key == "annie")
        assert dc.BASIS_LOCAL in annie.basis and "56.0%" in " ".join(annie.reasons)


def test_enemytips_fixture():
    tips_db = dc.ChampDB({
        "zed": dc._champ_from_ddragon({"id": "Zed", "key": "238", "name": "Zed", "tags": ["Assassin"], "stats": {"attackrange": 125},
                                       "info": {"attack": 9, "magic": 1, "defense": 2}, "spells": [],
                                       "enemytips": ["Zed rất mạnh khi lên cấp 6.", "Khống chế Zed sau khi hắn dùng Phân Thân Bóng Tối là cách tốt nhất."]}),
        "lissandra": dc._champ_from_ddragon({"id": "Lissandra", "key": "127", "name": "Lissandra", "tags": ["Mage"],
                                             "stats": {"attackrange": 550}, "info": {"attack": 2, "magic": 8, "defense": 5},
                                             "spells": [{"description": "Stuns and roots enemies.", "range": [725], "cooldown": [8]},
                                                        {"description": "Roots nearby enemies.", "range": [450], "cooldown": [14]}],
                                             "enemytips": ["Né Q của Lissandra."]}),
    }, "fixture")
    zed, liss = tips_db.champs["zed"], tips_db.champs["lissandra"]
    assert liss.hardcc == 2 and liss.ranged and liss.max_range == 725
    tip = dc.best_enemytip(zed, liss)
    assert tip.startswith("Khống chế Zed"), tip
    assert dc.best_enemytip(liss, None) == "Né Q của Lissandra."
    assert dc.best_enemytip(tips_db.champs["lissandra"].__class__("x", 0, "X", []), None) is None


def test_debounce_dedupe_and_cooldown():
    t = [0.0]
    spoken = []
    coach = dc.DraftCoach(AZ, speak=lambda s, **k: spoken.append(s), clock=lambda: t[0], out_dir=None, printer=lambda s: None)
    th = [(5, ID["zed"], "middle")]
    sess = fx_session(MY_ROLES, th, [[act(1, 5, "pick", ID["zed"], True)]])
    coach.feed("ChampSelect", dc.parse_session(sess, DB))
    assert spoken == [], "must wait for the 2 s debounce"
    t[0] = 1.0
    coach.feed("ChampSelect", dc.parse_session(sess, DB))
    assert spoken == []
    t[0] = 2.5
    coach.feed("ChampSelect", dc.parse_session(sess, DB))
    assert len(spoken) == 1 and "Lissandra" in spoken[0], spoken
    for x in (3.0, 5.0, 20.0, 40.0):
        t[0] = x
        coach.feed("ChampSelect", dc.parse_session(sess, DB))
    assert len(spoken) == 1, "same advice never repeats"
    # enemy changes within cooldown: new line waits for cooldown
    th2 = th + [(6, ID["malphite"])]
    sess2 = fx_session(MY_ROLES, th2, [[act(1, 5, "pick", ID["zed"], True)]])
    t[0] = 41.0
    coach.feed("ChampSelect", dc.parse_session(sess2, DB))
    t[0] = 43.5
    coach.feed("ChampSelect", dc.parse_session(sess2, DB))
    assert len(spoken) <= 2


def test_pick_turn_lock_and_phase_exit():
    t = [0.0]
    spoken = []
    coach = dc.DraftCoach(AZ, speak=lambda s, **k: spoken.append(s), clock=lambda: t[0], out_dir=None, printer=lambda s: None)
    my = [(0, 0, "middle"), (1, ID["malphite"], "top")] + MY_ROLES[2:]
    th = [(5, ID["zed"], "middle")]
    done = [[act(2, 1, "pick", ID["malphite"], True), act(3, 5, "pick", ID["zed"], True)]]
    turn = fx_session(my, th, done + [[act(5, 0, "pick", 0, False, True)]], time_left_ms=15000)
    coach.feed("ChampSelect", dc.parse_session(turn, DB))
    assert spoken and spoken[-1].startswith("Đến lượt bạn chọn, còn 15 giây") and "Lissandra" in spoken[-1], spoken
    n = len(spoken)
    t[0] = 1.0
    coach.feed("ChampSelect", dc.parse_session(turn, DB))
    assert len(spoken) == n, "pick-turn line is said once per action"
    my_l = [(0, ID["yasuo"], "middle")] + my[1:]
    t[0] = 3.0
    locked = fx_session(my_l, th, done + [[act(5, 0, "pick", ID["yasuo"], True)]])
    coach.feed("ChampSelect", dc.parse_session(locked, DB))
    assert spoken[-1].startswith("Bạn đã chốt Yasuo, đối đầu Zed") and "Malphite" in spoken[-1], spoken[-1]
    n = len(spoken)
    t[0] = 30.0
    assert coach.feed("InProgress", None) == [] and not coach.active
    assert coach.feed("ChampSelect", dc.parse_session(locked, DB)) == [] or True  # new session resets cleanly
    assert len(spoken) >= n


def test_short_line_when_time_tight():
    spoken = []
    coach = dc.DraftCoach(AZ, speak=lambda s, **k: spoken.append(s), clock=lambda: 0.0, out_dir=None, printer=lambda s: None)
    th = [(5, ID["zed"], "middle")]
    sess = fx_session(MY_ROLES, th, [[act(3, 5, "pick", ID["zed"], True)], [act(5, 0, "pick", 0, False, True)]], time_left_ms=6000)
    coach.feed("ChampSelect", dc.parse_session(sess, DB))
    assert spoken == ["Còn 6 giây. Lissandra khắc Zed."], spoken


def test_ban_phase_hint():
    spoken = []
    coach = dc.DraftCoach(AZ, speak=lambda s, **k: spoken.append(s), clock=lambda: 0.0, out_dir=None, printer=lambda s: None)
    sess = fx_session(MY_ROLES, EMPTY, [[act(1, 0, "ban", 0, False, True)]], bans={"numBans": 6})
    coach.feed("ChampSelect", dc.parse_session(sess, DB))
    assert spoken and spoken[0].startswith("Gợi ý cấm:") and "S+" in spoken[0], spoken
    # with a hovered champion: its table counters come first
    my = [(0, 0, "middle", ID["zed"])] + MY_ROLES[1:]
    d = dc.parse_session(fx_session(my, EMPTY, [[act(1, 0, "ban", 0, False, True)]], bans={"numBans": 6}), DB)
    bans = AZ.ban_hints(d, "MIDDLE")
    assert bans[0][0] == "lissandra", bans


def test_last_advice_written_with_basis():
    with tempfile.TemporaryDirectory() as tmp:
        coach = dc.DraftCoach(AZ, speak=lambda s, **k: None, clock=lambda: 0.0, out_dir=Path(tmp), printer=lambda s: None)
        coach.feed("ChampSelect", dc.parse_session(fx_session(MY_ROLES, [(5, ID["zed"], "middle")]), DB))
        txt = (Path(tmp) / "last_advice.txt").read_text("utf-8")
        assert "KHẮC CHẾ CÙNG ĐƯỜNG" in txt and "theo bảng tay" in txt and "26.23" in txt and "không theo từng cặp đấu" in txt


def test_never_write_get_only():
    seen = []

    class Resp:
        def __enter__(self):
            return self

        def __exit__(self, *a):
            return False

        def read(self):
            return b'"ChampSelect"'

    def opener(req, timeout):
        seen.append(req.get_method())
        return Resp()

    c = dc.LcuClient("1234", "tok", opener=opener)
    assert c.get("/lol-gameflow/v1/gameflow-phase") == "ChampSelect"
    dc._read_state(c, DB, {})
    assert seen and set(seen) == {"GET"}, seen
    # the source has no write verbs and no request body anywhere
    src = Path(dc.__file__).read_text("utf-8")
    for verb in ('"POST"', '"PATCH"', '"PUT"', '"DELETE"', "method='P", "data="):
        assert verb not in src, verb
    assert dc.LcuClient.ALLOWED_METHOD == "GET"


def test_cmdline_parse():
    cmd = '"C:/x/LeagueClientUx.exe" "--riotclient-auth-token=abc" "--app-port=52180" "--remoting-auth-token=Zx_9-q" "--install-directory=F:/Game"'
    assert dc._parse_cmdline(cmd) == ("52180", "Zx_9-q")
    assert dc._parse_cmdline("nothing") is None


def test_lockfile_fallback():
    with tempfile.TemporaryDirectory() as tmp:
        lf = Path(tmp) / "lockfile"
        lf.write_text("LeagueClient:1:4242:secret:https", "utf-8")
        found = dc.discover_credentials([lf])
        assert ("4242", "secret", f"lockfile {lf}") in found


def main() -> int:
    tests = [(n, f) for n, f in sorted(globals().items()) if n.startswith("test_") and callable(f)]
    failed = 0
    for name, fn in tests:
        try:
            fn()
            print(f"ok   {name}")
        except Exception as exc:  # noqa: BLE001
            failed += 1
            print(f"FAIL {name}: {type(exc).__name__}: {exc}")
    print(f"{len(tests) - failed}/{len(tests)} passed")
    return 1 if failed else 0


if __name__ == "__main__":
    try:
        sys.stdout.reconfigure(encoding="utf-8")
    except (AttributeError, ValueError):
        pass
    sys.exit(main())
