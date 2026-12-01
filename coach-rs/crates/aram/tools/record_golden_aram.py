"""Deterministic aram_mayhem golden (inline OCR, clock = 1000 + gameTime) for lc-aram.
Run from the repo root: python coach-rs/crates/aram/tools/record_golden_aram.py . (writes coach-rs/tests/golden/aram_mayhem/)."""
import hashlib, json, sys, tempfile
from pathlib import Path
ROOT = Path(sys.argv[1])
sys.path.insert(0, str(ROOT))
import aram_mayhem as m
import test_aram_mayhem as tm

def sha(name):
    return f"{name} sha1={hashlib.sha1((ROOT / name).read_bytes()).hexdigest()[:12]}"

def run(scenario, champ, plan, names_by_tick):
    clock = [1000.0]
    names = {"v": []}
    adv = m.MayhemAdvisor(base=Path(tempfile.mkdtemp()), db=tm.DB, champs=tm.CHAMPS, ocr=lambda: tm._ocr(names["v"]),
                          online=False, clock=lambda: clock[0], write_files=False, ocr_async=False, builds=False)
    ticks = []
    for (t, lvl, cmd), nm in zip(plan, names_by_tick):
        clock[0] = 1000.0 + t
        names["v"] = nm
        out = []
        if cmd and cmd["cmd"] == "ocr":
            lines = adv.read_screen(level=adv.want_level or 0)
            out += lines or []
        elif cmd and cmd["cmd"] == "choose":
            out += adv.choose(cmd["which"]) or []
        g = tm._game(float(t), lvl, champ=champ)
        out += adv.step(g)
        ticks.append({"input": g, "command": cmd, "detect": out, "step": out,
                      "ocr_names": nm})
    d = ROOT / "coach-rs" / "tests" / "golden" / "aram_mayhem"
    d.mkdir(parents=True, exist_ok=True)
    doc = {"format": 1, "module": "aram_mayhem", "scenario": scenario, "source": sha("aram_mayhem.py"),
           "setup": {"clock0": 1000.0, "clock": "1000 + gameTime", "champ": champ, "ocr_async": False, "builds": False},
           "ticks": ticks, "final": {"picks": adv.state["picks"], "levels_done": adv.state["levels_done"]}}
    (d / f"{scenario}.json").write_text(json.dumps(doc, ensure_ascii=False, indent=1), encoding="utf-8")
    print(scenario, len(ticks))

N3 = ["Deft", "Witchful Thinking", "Typhoon"]
run("jinx_kiwi_inline", "Jinx",
    [(10, 3, None), (40, 3, {"cmd": "ocr"}), (60, 4, {"cmd": "choose", "which": "3"}), (400, 7, None),
     (402, 7, None), (900, 11, {"cmd": "choose", "which": "1"}), (1300, 15, None), (1302, 15, None), (1330, 15, None)],
    [N3, N3, N3, ["Leg Day", "Big Brain", "It's Critical"], [], ["Recursion", "Ngày Tập Chân", "Goredrink"],
     [], ["Eureka", "Dual Wield"], []])
run("lux_kiwi_inline", "Lux",
    [(5, 3, None), (8, 3, {"cmd": "choose", "which": "2"}), (300, 7, {"cmd": "ocr"}), (301, 7, None), (700, 11, None)],
    [["Witchful Thinking", "Blunt Force", "Deft"], [], ["Recursion", "Eureka", "Big Brain"], [], ["First-Aid Kit", "Sonic Boom", "Protein Shake"]])
