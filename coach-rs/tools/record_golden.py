"""Record golden outputs from the Python coach for the Rust port to compare against.

Run from anywhere (offline, no game, no screen, no TTS):
    python coach-rs/tools/record_golden.py            # all modules
    python coach-rs/tools/record_golden.py lol_coach  # one module

Writes coach-rs/tests/golden/<module>/<scenario>.json in the format of lc_core::golden:
  {"format":1, "module", "scenario", "source", "setup", "ticks":[{"input","command","detect","step"}], "final"}
`detect` comes from a coach that only calls detect(); `step` from a second fresh coach that only calls
step() (both mutate state). Inputs: built-in synthetic scenarios below + any recorded live game in
coach-rs/tests/golden/scenarios/*.jsonl (one allgamedata snapshot per line, e.g. captured with
`--capture`). Re-run after any change to the Python files; commit the JSON with the Rust port.

Do NOT run while the owner is playing (it is cheap, but the rule is: no measurements during games).
"""
from __future__ import annotations

import copy
import hashlib
import json
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent                    # lol-coach/
OUT = HERE.parent / "tests" / "golden"
sys.path.insert(0, str(ROOT))


def _sha(name: str) -> str:
    p = ROOT / name
    return f"{name} sha1={hashlib.sha1(p.read_bytes()).hexdigest()[:12]}" if p.exists() else name


def _write(module: str, scenario: str, source: str, setup: dict, ticks: list, final: dict | None = None) -> None:
    d = OUT / module
    d.mkdir(parents=True, exist_ok=True)
    doc = {"format": 1, "module": module, "scenario": scenario, "source": source, "setup": setup,
           "ticks": ticks, "final": final or {}}
    (d / f"{scenario}.json").write_text(json.dumps(doc, ensure_ascii=False, indent=1), encoding="utf-8")
    print(f"  {module}/{scenario}: {len(ticks)} ticks")


# ------------------------------------------------------------------ lol_coach
def _sr_scenarios(lc) -> dict[str, tuple[set, list]]:
    """name -> (habits, [snapshot, ...]). Deterministic sequences built from the Python test helpers."""
    sc: dict[str, tuple[set, list]] = {}

    def timeline(make, t0: float, t1: float, dt: float, mutate=None) -> list:
        out, t = [], t0
        while t <= t1:
            g = make(t)
            if mutate:
                mutate(g, t)
            out.append(g)
            t += dt
        return out

    # jungle full game (Graves vs Lee Sin), CS/gold grow, a few events
    def jg_mut(g, t):
        me = g["allPlayers"][0]
        me["scores"]["creepScore"] = int(t / 60 * 5.5)
        me["level"] = min(18, 1 + int(t / 90))
        g["activePlayer"]["currentGold"] = float((t * 3) % 1800)
        ev = g["events"]["Events"]
        if t >= 330:
            ev.append({"EventID": 1, "EventName": "DragonKill", "EventTime": 320.0, "KillerName": "Me#VN2", "DragonType": "Fire", "Stolen": "False", "Assisters": []})
        if t >= 610:
            ev.append({"EventID": 2, "EventName": "ChampionKill", "EventTime": 600.0, "KillerName": "Me#VN2", "VictimName": "EJg#VN2", "Assisters": ["Mid#VN2"]})
    sc["jungle_graves_full"] = (set(), timeline(lambda t: lc._jg_game(t, me_champ="Graves"), 0.0, 1800.0, 15.0, jg_mut))

    # support Leona, items appear, ward score grows
    def sup_make(t):
        items = [3865] if t < 600 else [3867, 2055]
        return lc._sup_game(t, gold=float((t * 2) % 1400), me_lvl=min(18, 1 + int(t / 100)), items=items, ward=t / 60 * 0.8)
    sc["support_leona_full"] = (set(), timeline(sup_make, 0.0, 1800.0, 15.0))

    # mid-game attach (first poll at 14:00)
    sc["attach_mid_game"] = (set(), timeline(lambda t: lc._jg_game(t, me_champ="Graves"), 840.0, 1200.0, 10.0))

    # ARAM payload on the SR coach: must stay silent (mode guard)
    def aram(t):
        g = lc._jg_game(t)
        g["gameData"].update({"gameMode": "ARAM", "mapNumber": 12})
        return g
    sc["mode_guard_aram"] = (set(), timeline(aram, 0.0, 300.0, 30.0))

    # recorded live games (JSONL), if any
    for p in sorted((OUT / "scenarios").glob("*.jsonl")):
        snaps = [json.loads(l) for l in p.read_text(encoding="utf-8").splitlines() if l.strip()]
        sc[f"live_{p.stem}"] = (set(), snaps)
    return sc


def record_lol_coach() -> None:
    import lol_coach as lc
    lc._WRITE_STATUS = False  # never touch ~/lol_coach_logs/enemy_jungler.txt
    for name, (habits, snaps) in _sr_scenarios(lc).items():
        det, stp = lc._live_coach(set(habits)), lc._live_coach(set(habits))
        ticks = []
        for s in snaps:
            ticks.append({"input": s, "command": None,
                          "detect": det.detect(copy.deepcopy(s)),
                          "step": stp.step(copy.deepcopy(s))})
        _write("lol_coach", name, _sha("lol_coach.py"), {"habits": sorted(habits)}, ticks,
               {"summary": det.summarize(), "jungle_answer": det.jungle_answer()})


# ------------------------------------------------------------------ tip_selector
def record_tip_selector() -> None:
    import tip_selector as ts
    sel = ts.TipSelector()
    seq = [
        (30.0, ["Đầu trận: farm đều", "Còn 45 giây ra Rồng"], {}),
        (31.0, ["Farm đều tay"], {}),
        (36.0, [], {}),
        (37.5, ["Chết 2 mạng, chơi chậm lại"], {"Chết 2 mạng, chơi chậm lại": "death"}),
        (900.0, ["Còn 45 giây ra Rồng", "Đẩy lính rồi về"], {}),
        (1300.0, ["Còn 45 giây ra Rồng"], {}),
    ]
    ticks = [{"input": {"t": t, "tips": tips, "kinds": kinds}, "command": None, "detect": tips,
              "step": sel.select(list(tips), t, kinds)} for t, tips, kinds in seq]
    _write("tip_selector", "basic", _sha("tip_selector.py"), {}, ticks)


# ------------------------------------------------------------------ aram_mayhem
def record_aram() -> None:
    import tempfile
    import aram_mayhem as m
    sys.path.insert(0, str(ROOT))
    import test_aram_mayhem as tm  # CHAMPS stub, DB, _ocr, _game
    base = Path(tempfile.mkdtemp())
    clock = [1000.0]
    names = ["Deft", "Witchful Thinking", "Typhoon"]
    adv = m.MayhemAdvisor(base=base, db=tm.DB, champs=tm.CHAMPS, ocr=lambda: tm._ocr(names),
                          online=False, clock=lambda: clock[0], write_files=False, ocr_enabled=False)
    plan = [(10, 3, None), (40, 3, {"cmd": "ocr"}), (60, 4, {"cmd": "choose", "which": "3"}), (400, 7, None), (900, 11, None)]
    ticks = []
    for t, lvl, cmd in plan:
        out = []
        if cmd and cmd["cmd"] == "ocr":
            adv.ocr_enabled = True
            out += adv.read_screen(level=adv.want_level or 0) or []
            adv.ocr_enabled = False
        elif cmd and cmd["cmd"] == "choose":
            out += adv.choose(cmd["which"]) or []
        g = tm._game(float(t), lvl)
        out += adv.step(g)
        ticks.append({"input": g, "command": cmd, "detect": out, "step": out})
    _write("aram_mayhem", "jinx_kiwi", _sha("aram_mayhem.py"), {"clock": 1000.0, "ocr_names": names}, ticks)


# ------------------------------------------------------------------ draft_coach
def record_draft() -> None:
    import draft_coach as dc
    db = dc.ChampDB.mini()
    t = [0.0]
    spoken: list[str] = []
    coach = dc.DraftCoach(dc.Analyzer(db), speak=lambda s, **k: spoken.append(s), clock=lambda: t[0],
                          out_dir=None, printer=lambda s: None)
    ids = {k: db.get(k).cid for k in ("zed", "malphite", "yasuo", "soraka", "lux")}
    my = [(0, 0, "middle"), (1, 0, "top"), (2, 0, "jungle"), (3, 0, "bottom"), (4, 0, "utility")]
    th = [(5,), (6,), (7,), (8,), (9,)]
    my2 = [(0, 0, "middle"), (1, ids["malphite"], "top")] + my[2:]
    th2 = [(5, ids["zed"]), (6,), (7,), (8,), (9, ids["soraka"])]
    a2 = [[dc.act(1, 0, "ban", ids["lux"], True)], [dc.act(2, 1, "pick", ids["malphite"], True)],
          [dc.act(3, 5, "pick", ids["zed"], True), dc.act(4, 9, "pick", ids["soraka"], True)]]
    a3 = a2 + [[dc.act(5, 0, "pick", 0, False, True)]]
    my4 = [(0, ids["yasuo"], "middle")] + my2[1:]
    a4 = a2 + [[dc.act(5, 0, "pick", ids["yasuo"], True)]]
    steps = [(0, "ChampSelect", dc.fx_session(my, th, [[dc.act(1, 0, "ban", 0, False, True)]], time_left_ms=27000)),
             (3, "ChampSelect", dc.fx_session(my2, th2, a2)), (6, "ChampSelect", dc.fx_session(my2, th2, a2)),
             (14, "ChampSelect", dc.fx_session(my2, th2, a3, time_left_ms=15000)),
             (20, "ChampSelect", dc.fx_session(my4, th2, a4)), (40, "ChampSelect", dc.fx_session(my4, th2, a4, phase="FINALIZATION")),
             (60, "InProgress", None)]
    ticks = []
    for when, phase, sess in steps:
        t[0] = float(when)
        out = coach.feed(phase, dc.parse_session(sess, db) if sess else None)
        ticks.append({"input": {"clock": float(when), "phase": phase, "session": sess}, "command": None, "detect": out, "step": out})
    _write("draft_coach", "demo_mini_db", _sha("draft_coach.py"), {"champdb": "mini"}, ticks)


def capture_live(path: Path, seconds: float = 1800.0) -> None:
    """--capture <file.jsonl>: append one Live Client snapshot per 0.5 s (only reads 127.0.0.1:2999)."""
    import lol_coach as lc
    end = time.monotonic() + seconds
    with path.open("a", encoding="utf-8") as f:
        while time.monotonic() < end:
            d = lc.fetch_game_data()
            if d:
                f.write(json.dumps(d, ensure_ascii=False) + "\n")
            time.sleep(0.5)


RECORDERS = {"lol_coach": record_lol_coach, "tip_selector": record_tip_selector,
             "aram_mayhem": record_aram, "draft_coach": record_draft}

if __name__ == "__main__":
    args = sys.argv[1:]
    if args[:1] == ["--capture"]:
        capture_live(Path(args[1]))
        sys.exit(0)
    for name in (args or list(RECORDERS)):
        print(f"[golden] {name}")
        try:
            RECORDERS[name]()
        except Exception as e:  # one broken module must not block the others
            print(f"  FAILED {name}: {type(e).__name__}: {e}")
