"""Tests for tip_selector (score + phase weight + anti-repeat) and its use in Coach.step()."""
import io
import contextlib

import lol_coach as lc
import tip_selector as ts
from tip_selector import TipSelector, classify, phase_of


def test_phase_boundaries():
    assert phase_of(0) == "early_laning"
    assert phase_of(479) == "early_laning"
    assert phase_of(480) == "mid_laning"
    assert phase_of(840) == "mid_game"
    assert phase_of(1500) == "late_game"


def test_classify_known_lines():
    assert classify("Còn 45 giây ra Rồng. Đẩy lính và cắm mắt sông.") == "objective_timer"
    assert classify("Mở màn: cắm mắt bụi sông để dò hướng rừng địch.") == "phase"
    assert classify("Rừng địch Lee Sin vừa gank đường trên.") == "jungle_track"
    assert classify("Đang ôm 2100 vàng chưa tiêu.") == "gold"
    assert classify("Nhìn bản đồ nhỏ một lượt.") == "map"
    assert classify("xyz") == ts.DEFAULT_KIND


def test_highest_score_wins_and_one_per_turn():
    s = TipSelector()
    out = s.select(["CS đang 4.0 mỗi phút. Tập trung last hit.", "Còn 45 giây ra Rồng."], 300.0)
    assert out == ["Còn 45 giây ra Rồng."]
    # second line waits for the turn gap
    assert s.select([], 301.0) == []
    assert s.select([], 300.0 + ts.TURN_GAP) == ["CS đang 4.0 mỗi phút. Tập trung last hit."]


def test_phase_weight_changes_ranking():
    s = TipSelector()
    # wave (cs) gains on vision early, vision gains on wave late
    early_cs, early_vis = s.score("cs", 100.0), s.score("vision", 100.0)
    late_cs, late_vis = s.score("cs", 1600.0), s.score("vision", 1600.0)
    assert early_cs / early_vis > late_cs / late_vis
    assert s.score("objective_timer", 1000.0) > s.score("objective_timer", 100.0)


def test_urgent_line_cuts_turn_gap_but_not_too_close():
    s = TipSelector()
    assert s.select(["Đang có 1400 vàng. Tìm góc đẩy lính rồi biến về."], 600.0)
    assert s.select(["Thua giao tranh 1-3: lùi về."], 600.5, {"Thua giao tranh 1-3: lùi về.": "teamfight"}) == []
    assert s.select([], 600.0 + ts.URGENT_GAP) == ["Thua giao tranh 1-3: lùi về."]


def test_no_same_text_within_repeat_window():
    s = TipSelector()
    line = "Nhìn bản đồ nhỏ một lượt."
    assert s.select([line], 100.0) == [line]
    assert s.select([line], 200.0) == []
    assert s.select([line], 100.0 + ts.REPEAT_SEC + 1) == [line]


def test_no_same_kind_within_kind_window():
    s = TipSelector()
    assert s.select(["Điểm tầm nhìn đang thấp (3). Nhớ cắm mắt."], 600.0)
    # another vision reminder with different text: blocked for REPEAT_SEC (vision kind window)
    assert s.select(["Điểm tầm nhìn đứng yên hơn 2 phút: dùng phụ kiện mắt."], 700.0) == []
    assert s.select(["Điểm tầm nhìn đứng yên hơn 2 phút: dùng phụ kiện mắt."], 901.0)


def test_event_kinds_not_blocked_by_kind_window():
    s = TipSelector()
    assert s.select(["Rừng địch Zac vừa gank đường trên."], 500.0)
    assert s.select(["Rừng địch Zac vừa gank đường dưới."], 520.0) == ["Rừng địch Zac vừa gank đường dưới."]


def test_history_keeps_last_20():
    s = TipSelector(turn_gap=0.0)
    for i in range(25):
        assert s.select([f"Mẹo số {i}."], float(i))
    assert len(s.history) == ts.HISTORY_MAX
    assert s.history[0][0] == "Mẹo số 5."


def test_configurable_windows():
    s = TipSelector(repeat_sec=10.0, turn_gap=0.0)
    line = "Nhìn bản đồ nhỏ một lượt."
    assert s.select([line], 0.0)
    assert s.select([line], 5.0) == []
    assert s.select([line], 11.0) == [line]


def test_pending_lines_expire():
    s = TipSelector()
    assert s.select(["Mẹo A."], 100.0)
    assert s.select(["Còn 45 giây ra Rồng."], 101.0) == []  # waits for the turn gap
    # the timer's ttl (6 s) passes before the next turn: never read late
    assert s.select([], 108.0) == []
    assert not s.pending


def test_same_category_loses_rank():
    s = TipSelector()
    s.last_category = "wave"
    assert s.score("cs", 600.0) < TipSelector().score("cs", 600.0)


def test_coach_step_speaks_one_line_and_selector_suite():
    with contextlib.redirect_stdout(io.StringIO()):
        lc.run_selector_tests()
    c = lc._live_coach(set())
    out = c.step(lc._lane_game(40.0))
    assert len(out) == 1


def test_attach_mid_game_still_says_only_connect_line():
    c = lc.Coach(habits=set())
    g = lc._lane_game(845.0)
    out = c.step(g)
    assert len(out) == 1 and out[0].startswith("Đã kết nối, trận đang ở phút 14."), out
