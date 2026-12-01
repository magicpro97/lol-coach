"""Offline tests for draft_search.py (fixture of 5 champions, no network). Run: python test_draft_search.py"""
import json
import os
import shutil
import sys
import tempfile
import time
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import draft_search as ds  # noqa: E402

V = "99.1.1"


def champ(cid, key, name_en, name_vi, tags, rng, info, passive, spells, enemytips, allytips=()):
    def mk(name, texts):
        return {"id": cid, "key": str(key), "name": name, "title": name + " title", "tags": tags,
                "info": info, "stats": {"attackrange": rng},
                "passive": {"name": "P", "description": texts[0]},
                "spells": [{"name": "S%d" % i, "description": d, "cooldownBurn": "10", "rangeBurn": "600"}
                           for i, d in enumerate(texts[1])],
                "enemytips": list(texts[2]), "allytips": list(allytips)}
    return cid, mk(name_en, (passive[0], [s[0] for s in spells], [t[0] for t in enemytips])), \
        mk(name_vi, (passive[1], [s[1] for s in spells], [t[1] for t in enemytips]))


FIXTURE = [
    champ("Malphite", 54, "Malphite", "Malphite", ["Tank", "Mage"], 125, {"attack": 5, "defense": 9, "magic": 7},
          ("Malphite gains a shield equal to 10% of maximum health.",
           "Malphite được bảo hộ bởi lá chắn bằng 10% máu tối đa."),
          [("Throws a shard that slows.", "Ném mảnh đá làm chậm kẻ địch."),
           ("Unstoppable Force: charges and knocks up enemies.", "Lao tới và hất tung kẻ địch.")],
          [("Malphite is weak to magic damage.", "Malphite yếu trước sát thương phép.")]),
    champ("Soraka", 16, "Soraka", "Soraka", ["Support", "Mage"], 550, {"attack": 2, "defense": 5, "magic": 7},
          ("Soraka runs faster toward low allies.", "Soraka chạy nhanh hơn về phía đồng minh thấp máu."),
          [("Astral Infusion: Soraka heals an ally.", "Soraka hồi máu cho đồng minh."),
           ("Wish: heals all allied champions.", "Điều Ước hồi máu cho toàn đội."),
           ("Equinox silences enemies in an area.", "Tạo vùng câm lặng kẻ địch.")],
          [("Attack Soraka when she goes to the frontline to heal.", "Tấn công Soraka khi cô lên tuyến đầu để hồi máu."),
           ("Grievous wounds reduce her healing a lot.", "Vết Thương Sâu làm giảm mạnh lượng hồi máu của cô.")]),
    champ("LeeSin", 64, "Lee Sin", "Lee Sin", ["Fighter", "Assassin"], 125, {"attack": 8, "defense": 5, "magic": 3},
          ("Lee Sin gains attack speed after casting.", "Lee Sin được tăng tốc độ đánh sau khi dùng chiêu."),
          [("Sonic Wave, then dash to the target.", "Sóng Âm rồi lướt tới mục tiêu."),
           ("Safeguard: dash to an ally and gain a shield.", "Lướt tới đồng minh và nhận lá chắn."),
           ("Dragon's Rage kicks the target, knocking back.", "Nộ Long Cước đá văng mục tiêu.")],
          [("Spread out to reduce the impact of Dragon's Rage.", "Hãy tản ra xa để giảm tác động của Nộ Long Cước.")]),
    champ("Khazix", 121, "Kha'Zix", "Kha'Zix", ["Assassin"], 125, {"attack": 9, "defense": 4, "magic": 3},
          ("Unseen Threat: isolated enemies take bonus damage.", "Kẻ địch đứng một mình nhận thêm sát thương."),
          [("Taste Their Fear deals damage and applies grievous wounds.", "Gây sát thương và gây Vết Thương Sâu, giảm hồi máu."),
           ("Leap to an area.", "Nhảy tới một khu vực."),
           ("Void Assault: becomes invisible.", "Trở nên tàng hình.")],
          [("Stay grouped against Kha'Zix.", "Hãy đi cùng đồng đội khi đối đầu Kha'Zix.")]),
    champ("MonkeyKing", 62, "Wukong", "Ngộ Không", ["Fighter", "Tank"], 175, {"attack": 8, "defense": 5, "magic": 2},
          ("Stone Skin grants armor.", "Da Đá tăng giáp."),
          [("Cyclone knocks up enemies.", "Lốc Xoáy hất tung kẻ địch."),
           ("Nimbus Strike: dash to an enemy.", "Lướt tới kẻ địch.")],
          [("Wukong's decoy can fool you.", "Phân thân của Ngộ Không có thể đánh lừa bạn.")]),
]

COACH_PY = '''
_COUNTER_TABLE = """
UTILITY Soraka: Khazix = giảm hồi máu và bắt lẻ
TOP Malphite: LeeSin = cơ động, né chiêu cuối
"""
_COMBO_TABLE = """
MonkeyKing + Malphite | hất tung | Malphite R rồi Ngộ Không R.
"""
_ROLE_TABLE = """
Malphite:TS Soraka:S LeeSin:J Khazix:J MonkeyKing:JT
"""
'''


class Base(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.mkdtemp(prefix="dstest_")
        cls.draft = os.path.join(cls.tmp, "draft")
        os.makedirs(os.path.join(cls.tmp, "kb", "cache"))
        os.makedirs(cls.draft)
        for loc, idx in (("en_US", 1), ("vi_VN", 2)):
            data = {"type": "champion", "version": V, "data": {c[0]: c[idx] for c in FIXTURE}}
            with open(os.path.join(cls.tmp, "kb", "cache", "%s_championFull_%s.json" % (loc, V)), "w",
                      encoding="utf-8") as f:
                json.dump(data, f, ensure_ascii=False)
        cls.coach = os.path.join(cls.tmp, "draft_coach.py")
        with open(cls.coach, "w", encoding="utf-8") as f:
            f.write(COACH_PY)
        cls.notes = os.path.join(cls.draft, "notes.md")
        with open(cls.notes, "w", encoding="utf-8") as f:
            f.write("# notes\nLee Sin: chơi tốt nhất khi có đồng đội đi cùng\n")
        with open(os.path.join(cls.draft, "matchups.json"), "w", encoding="utf-8") as f:
            json.dump({"patch": "26.23", "min_games": 100, "matchups": {"TOP": {"Malphite": {
                "Wukong": {"winrate": 54.0, "games": 900}, "Lee Sin": {"winrate": 0.6, "games": 5}}}}}, f)
        cls.cfg(base=os.path.join(cls.tmp, "kb"))
        cls.first = ds.build_index(force=True)

    @classmethod
    def cfg(cls, **kw):
        ds.configure(offline=True, draft_dir=cls.draft, draft_coach_path=cls.coach, notes_path=cls.notes,
                     meta_tiers_path=os.path.join(cls.draft, "meta_tiers.json"),
                     matchups_paths=[os.path.join(cls.draft, "matchups.json")], vectors="hash",
                     force_no_fts=False, **kw)

    @classmethod
    def tearDownClass(cls):
        ds._reset_store()
        shutil.rmtree(cls.tmp, ignore_errors=True)


class T(Base):
    def test_build(self):
        st = ds.stats()
        self.assertEqual(st["champions"], 5)
        self.assertEqual(st["vector_backend"], "hash")
        self.assertGreater(st["kinds"].get("counter_note", 0), 0)
        self.assertGreater(st["kinds"].get("combo", 0), 0)
        self.assertEqual(st["matchup_rows"], 1)  # the 5-game row is below min_games

    def test_alias_resolution(self):
        cases = {"Lee Sin": "LeeSin", "LeeSin": "LeeSin", "lee": "LeeSin", "Kha'Zix": "Khazix", "khazix": "Khazix",
                 "Wukong": "MonkeyKing", "MonkeyKing": "MonkeyKing", "Ngộ Không": "MonkeyKing",
                 "ngo khong": "MonkeyKing", "malfite": "Malphite", "SORAKA": "Soraka"}
        for q, want in cases.items():
            self.assertEqual(ds.resolve_champion(q), want, q)
        self.assertIsNone(ds.resolve_champion("zzqqxx"))

    def test_fts_ranking(self):
        hits = ds.search("heal ally", k=3)
        self.assertEqual(hits[0]["champion"], "Soraka")
        hits = ds.search("hất tung", k=5)
        self.assertTrue({h["champion"] for h in hits} & {"Malphite", "MonkeyKing"})

    def test_vietnamese_no_diacritics(self):
        a = ds.search("địch hồi máu nhiều", k=3)
        b = ds.search("dich hoi mau nhieu", k=3)
        self.assertEqual(a[0]["champion"], "Soraka")
        self.assertEqual(b[0]["champion"], "Soraka")

    def test_role_and_kind_filters(self):
        hits = ds.search("lướt", k=10, role="JUNGLE", kinds=["spell"])
        self.assertTrue(hits)
        self.assertTrue(all(h["kind"] == "spell" for h in hits))
        self.assertTrue(all(h["champion"] in ("LeeSin", "Khazix", "MonkeyKing") for h in hits))

    def test_vector_fuzzy_typo(self):
        st = ds._store()
        vec = st.vector(ds.fold("malfite"))
        top = max(vec, key=vec.get)
        self.assertEqual(st.docs[top]["champion"], "Malphite")
        self.assertEqual(ds.search("malfite", k=1)[0]["champion"], "Malphite")

    def test_counters_with_reasons(self):
        res = ds.counters_for("Soraka", k=5)
        self.assertTrue(res)
        kz = [r for r in res if r["champion"] == "Khazix"]
        self.assertTrue(kz, res)
        self.assertTrue(kz[0]["reasons"])
        self.assertTrue(any("hồi máu" in x for x in kz[0]["reasons"]))
        self.assertTrue(kz[0]["evidence"])
        mres = ds.counters_for("Malphite", role="TOP")
        mk = [r for r in mres if r["champion"] == "MonkeyKing"]
        self.assertTrue(mk and any("54.0%" in x for x in mk[0]["reasons"]))
        self.assertEqual(ds.counters_for("not a champ"), [])

    def test_explain(self):
        t = ds.explain("lee sin")
        self.assertIn("Lee Sin", t)
        self.assertIn("Đi rừng", t)
        self.assertIn("đồng đội đi cùng", t)  # owner's note
        self.assertIn("Không tìm thấy", ds.explain("zzqqxx"))

    def test_performance_smoke(self):
        ds.search("warm up")
        qs = ["địch hồi máu nhiều", "malfite", "lá chắn", "khống chế cứng", "Lee Sin lướt"]
        t = time.perf_counter()
        for _ in range(20):
            for q in qs:
                ds.search(q)
            ds.counters_for("Soraka")
        per = (time.perf_counter() - t) * 1000 / (20 * (len(qs) + 1))
        self.assertLess(per, 50, "%.1f ms per call" % per)


class TIncremental(Base):
    def test_incremental_and_notes(self):
        again = ds.build_index()
        self.assertEqual(again["changed"], [])
        self.assertEqual(ds.search("chuyên gia bắt rồng", k=1)[0]["kind"] != "note", True)
        time.sleep(1.1)
        with open(self.notes, "a", encoding="utf-8") as f:
            f.write("Soraka [UTILITY]: chuyen gia bat rong khi doi minh manh\n")
            f.write("Malphite > Soraka: lao vào bắt Soraka đứng sai vị trí\n")
        r = ds.build_index()
        self.assertEqual(r["changed"], ["notes"])
        hit = ds.search("chuyên gia bắt rồng", k=1)[0]
        self.assertEqual((hit["champion"], hit["kind"], hit["role"]), ("Soraka", "note", "UTILITY"))
        c = ds.counters_for("Soraka")
        m = [x for x in c if x["champion"] == "Malphite"]
        self.assertTrue(m and m[0]["explicit"] and "notes.md" in m[0]["sources"], c)


class TNoFTS(Base):
    @classmethod
    def setUpClass(cls):
        super().setUpClass()
        cls.cfg(base=os.path.join(cls.tmp, "kb_nofts"))
        shutil.copytree(os.path.join(cls.tmp, "kb", "cache"), os.path.join(cls.tmp, "kb_nofts", "cache"))
        ds.CFG.force_no_fts = True
        ds.build_index(force=True)

    def test_fallback_bm25(self):
        self.assertFalse(ds.stats()["fts5"])
        self.assertFalse(ds._store().fts)
        self.assertEqual(ds.search("dich hoi mau nhieu", k=1)[0]["champion"], "Soraka")
        self.assertEqual(ds.search("heal ally", k=1)[0]["champion"], "Soraka")
        self.assertTrue(ds.counters_for("Soraka"))

    def test_no_vectors(self):
        ds.build_index(force=True, vectors="off")
        self.assertEqual(ds.stats()["vectors"], 0)
        self.assertEqual(ds.search("Soraka heal", k=1)[0]["champion"], "Soraka")
        ds.build_index(force=True, vectors="hash")


if __name__ == "__main__":
    r = unittest.main(exit=False, verbosity=2).result
    sys.exit(0 if r.wasSuccessful() else 1)
