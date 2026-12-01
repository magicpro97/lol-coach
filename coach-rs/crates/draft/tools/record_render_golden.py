"""Record draft_coach.render_full for many champ-select sessions (golden for lc-draft).

Run from anywhere (offline, no client, no network):
    python coach-rs/crates/draft/tools/record_render_golden.py

Writes coach-rs/tests/golden/draft_coach/render_scenarios.json (lc_core::golden format). Each tick:
input = {"session", "pickable", "queue", "patch"}; detect = render_full(...) lines without the
timestamp line; step = []. Mini ChampDB, default tiers, no matchups: machine independent.
Sessions: the test_draft_coach.py shapes plus seeded random drafts (blind, ranked, ARAM, locks).
"""
import hashlib
import json
import random
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[4]
sys.path.insert(0, str(ROOT))
import draft_coach as dc  # noqa: E402

OUT = ROOT / "coach-rs" / "tests" / "golden" / "draft_coach" / "render_scenarios.json"
DB = dc.ChampDB.mini()
AZ = dc.Analyzer(DB, tiers=dc.load_meta_tiers(Path("does-not-exist.json")), matchups={})
KEYS = sorted(DB.champs)
POS = ["top", "jungle", "middle", "bottom", "utility"]


def sessions():
    rng = random.Random(2611)
    act, fx = dc.act, dc.fx_session
    yield fx([(0, 0, "middle"), (1, 0, "top")], [(5, DB.get("zed").cid, "middle")]), None, None, None
    yield fx([(0, 0, "middle")], [(5, DB.get("zed").cid, "middle")]), None, None, "16.25.1"
    for n in range(120):
        ids = [DB.champs[k].cid for k in rng.sample(KEYS, 13)]
        aram = n % 10 == 9
        blank_pos = n % 3 == 0
        my = []
        for i in range(5):
            cid = ids[i] if (i > 0 and rng.random() < 0.7) or aram else 0
            if i == 0 and not aram and rng.random() < 0.4:
                cid = ids[0]
            my.append((i, cid, "" if blank_pos or aram else POS[(i + n) % 5], ids[12] if cid == 0 and rng.random() < 0.2 else 0,
                       (4, 11) if rng.random() < 0.15 else (4, 14)))
        th = []
        for i in range(5):
            cid = ids[5 + i] if rng.random() < 0.6 else 0
            th.append((5 + i, cid, "" if rng.random() < 0.7 else POS[i], 0, (4, 11) if rng.random() < 0.2 else (4, 7)))
        actions = []
        if rng.random() < 0.5:
            actions.append([act(1, 0, "ban", ids[11], True)])
        for cell, cid, *_ in my + th:
            if cid and rng.random() < 0.7:
                actions.append([act(10 + cell, cell, "pick", cid, True)])
        if rng.random() < 0.5:
            actions.append([act(30, 0, rng.choice(["pick", "ban"]), 0, False, True)])
        bans = {"myTeamBans": [ids[10]], "theirTeamBans": [], "numBans": 4} if rng.random() < 0.5 else None
        sess = fx(my, th, actions, phase=rng.choice(["BAN_PICK", "PLANNING", "FINALIZATION"]),
                  time_left_ms=rng.choice([0, 6000, 15000, 25499, 2500]), bans=bans,
                  bench=[ids[11], ids[12]] if aram else None, game_id=n)
        pickable = [DB.champs[k].cid for k in rng.sample(KEYS, 20)] if rng.random() < 0.2 else None
        queue = {"gameMode": "KIWI"} if aram and n % 20 == 19 else None
        patch = rng.choice([None, "16.23.1", "16.24.2"])
        yield sess, pickable, queue, patch


def main():
    ticks = []
    for sess, pickable, queue, patch in sessions():
        d = dc.parse_session(sess, DB, pickable, queue)
        d.patch = patch
        an = AZ.analyze(d)
        text = dc.render_full(d, an, AZ).split("\n", 1)[1]
        lines = text.split("\n")
        lines += ["counter: " + str(dc.counter_text(an, AZ)), "short: " + str(dc.counter_text(an, AZ, short=True)),
                  "synergy: " + str(dc.synergy_text(an, AZ)), "gaps: " + str(dc.gaps_text(an))]
        ticks.append({"input": {"session": sess, "pickable": pickable, "queue": queue, "patch": patch},
                      "command": None, "detect": lines, "step": []})
    src = dc.__file__
    sha = hashlib.sha1(Path(src).read_bytes()).hexdigest()[:12]
    doc = {"format": 1, "module": "draft_coach", "scenario": "render_scenarios", "source": f"draft_coach.py sha1={sha}",
           "setup": {"champdb": "mini", "kind": "render", "tiers": "default", "matchups": "none"}, "ticks": ticks, "final": {}}
    OUT.parent.mkdir(parents=True, exist_ok=True)
    OUT.write_text(json.dumps(doc, ensure_ascii=False, indent=1), encoding="utf-8")
    print(f"draft_coach/render_scenarios: {len(ticks)} ticks -> {OUT}")


if __name__ == "__main__":
    main()
