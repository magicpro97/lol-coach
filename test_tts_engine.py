"""Tests for tts_engine with stub synth/player (no network, no audio). Run: python test_tts_engine.py"""
import os
import threading
import time
import unittest

from tts_engine import TTSEngine


class Log:
    def __init__(self):
        self.lines = []
        self.lock = threading.Lock()

    def __call__(self, msg):
        with self.lock:
            self.lines.append(msg)

    def having(self, s):
        with self.lock:
            return [l for l in self.lines if s in l]


class StubSynth:
    def __init__(self, delay=0.0, gate=None):
        self.delay, self.gate, self.calls = delay, gate, []

    def __call__(self, text, voice, rate):
        if self.gate is not None:
            self.gate.wait()
        self.calls.append(text)
        time.sleep(self.delay)
        return b"ID3" + text.encode("utf-8")


class StubPlayer:
    def __init__(self, delay=0.0):
        self.delay, self.played, self.times = delay, [], []

    def __call__(self, path):
        with open(path, "rb") as f:
            self.played.append(f.read()[3:].decode("utf-8"))
        self.times.append(time.monotonic())
        time.sleep(self.delay)


def wait_until(cond, timeout=3.0):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        if cond():
            return True
        time.sleep(0.01)
    return cond()


class EngineTests(unittest.TestCase):
    def make(self, synth=None, player=None):
        self.log = Log()
        self.synth = synth or StubSynth()
        self.player = player or StubPlayer()
        self.engine = TTSEngine(print_fn=self.log, synth=self.synth, player=self.player)
        return self.engine

    def tearDown(self):
        self.engine.close()

    def test_ttl_drop_at_dequeue(self):
        gate = threading.Event()
        e = self.make(synth=StubSynth(gate=gate))
        e.speak("blocker", priority="high")          # synth thread blocks on the gate
        time.sleep(0.05)
        e.speak("cu roi", ttl=0.1)
        time.sleep(0.2)
        gate.set()
        self.assertTrue(wait_until(lambda: self.log.having("(bỏ qua, quá hạn) cu roi")))
        self.assertTrue(wait_until(lambda: "blocker" in self.player.played))
        self.assertNotIn("cu roi", self.player.played)

    def test_ttl_drop_before_playback(self):
        e = self.make(synth=StubSynth(delay=0.3))
        e.speak("cham qua", ttl=0.1)                  # synth itself outlives the TTL
        self.assertTrue(wait_until(lambda: self.log.having("(bỏ qua, quá hạn) cham qua")))
        self.assertEqual(self.player.played, [])

    def test_priority_drop_when_deep(self):
        gate = threading.Event()
        e = self.make(synth=StubSynth(gate=gate))
        e.speak("blocker", priority="high")
        time.sleep(0.05)
        e.speak("low1")
        e.speak("high1", priority="high")
        e.speak("high2", priority="high")             # 3 waiting -> low1 dropped
        self.assertTrue(self.log.having("(bỏ qua, hàng đợi) low1"))
        gate.set()
        self.assertTrue(wait_until(lambda: len(self.player.played) == 3))
        self.assertEqual(self.player.played, ["blocker", "high1", "high2"])

    def test_category_dedup(self):
        gate = threading.Event()
        e = self.make(synth=StubSynth(gate=gate))
        e.speak("blocker", priority="high")
        time.sleep(0.05)
        e.speak("Còn 60 giây ra Rồng", category="dragon")
        e.speak("Còn 45 giây ra Rồng", category="dragon")
        gate.set()
        self.assertTrue(wait_until(lambda: len(self.player.played) == 2))
        time.sleep(0.1)
        self.assertEqual(self.player.played, ["blocker", "Còn 45 giây ra Rồng"])

    def test_queue_cap(self):
        gate = threading.Event()
        e = self.make(synth=StubSynth(gate=gate))
        e.speak("blocker", priority="high")
        time.sleep(0.05)
        for i in range(5):
            e.speak(f"h{i}", priority="high")
        with e._cv:
            self.assertEqual([i.text for i in e._pending], ["h2", "h3", "h4"])
        gate.set()
        self.assertTrue(wait_until(lambda: len(self.player.played) == 4))

    def test_high_jumps_ahead(self):
        gate = threading.Event()
        e = self.make(synth=StubSynth(gate=gate))
        e.speak("blocker", priority="high")
        time.sleep(0.05)
        e.speak("low1")
        e.speak("urgent", priority="high")
        gate.set()
        self.assertTrue(wait_until(lambda: len(self.player.played) == 3))
        self.assertEqual(self.player.played, ["blocker", "urgent", "low1"])

    def test_synth_playback_overlap(self):
        e = self.make(synth=StubSynth(delay=0.5), player=StubPlayer(delay=0.5))
        t0 = time.monotonic()
        e.speak("mot", priority="high")
        e.speak("hai", priority="high")
        self.assertTrue(wait_until(lambda: len(self.player.played) == 2, 4))
        total = self.player.times[-1] + 0.5 - t0
        self.assertLess(total, 1.8, f"no overlap: {total:.2f}s")
        self.assertGreater(total, 1.4)

    def test_latency_log(self):
        e = self.make(synth=StubSynth(delay=0.2))
        e.speak("do tre", priority="high")
        self.assertTrue(wait_until(lambda: self.log.having(") do tre")))
        line = self.log.having("do tre")[0]
        self.assertRegex(line, r"^\[COACH\] \(độ trễ 0\.[1-4]s\) do tre$")

    def test_cache_and_prewarm(self):
        e = self.make()
        e.prewarm(["Rồng sắp ra"])
        self.assertTrue(wait_until(lambda: len(e._cache) == 1))
        e.speak("Rồng sắp ra")
        self.assertTrue(wait_until(lambda: self.player.played == ["Rồng sắp ra"]))
        self.assertEqual(self.synth.calls, ["Rồng sắp ra"])  # served from cache

    def test_synth_failure_logs_once_and_never_raises(self):
        def bad(text, voice, rate):
            raise OSError("no network")
        e = self.make(synth=bad)
        for i in range(3):
            e.speak(f"x{i}", priority="high")
        time.sleep(0.3)
        self.assertEqual(len(self.log.having("không tổng hợp được")), 1)
        self.assertEqual(self.player.played, [])

    def test_player_missing_logs_once(self):
        def missing(path):
            raise FileNotFoundError("ffplay")
        e = self.make(player=missing)
        e.speak("a", priority="high")
        e.speak("b", priority="high")
        time.sleep(0.3)
        self.assertEqual(len(self.log.having("không tìm thấy ffplay")), 1)

    def test_close_is_fast_and_cleans(self):
        e = self.make(synth=StubSynth(delay=0.1), player=StubPlayer(delay=0.1))
        for i in range(3):
            e.speak(f"c{i}", priority="high")
        time.sleep(0.05)
        cache = e._cache_dir
        t0 = time.monotonic()
        e.close()
        self.assertLess(time.monotonic() - t0, 1.2)
        self.assertFalse(os.path.exists(cache))
        e.speak("after close")  # never raises


if __name__ == "__main__":
    unittest.main(verbosity=2)
