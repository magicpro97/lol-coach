"""Self-check for the local TTS path used by lol_coach (_start_local_daemon/_synth_local).

Run: python test_tts_local.py   (uses ~/lol-coach/.venv, model already cached)
"""
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import lol_coach as c

TEXT = "Địch 2 người ở lane thì lùi về trụ, chỉ trao đổi khi có đồng đội bên cạnh."

t0 = time.time()
first = c._synth_local(TEXT)
cold = time.time() - t0
assert first is not None, "local daemon unavailable"
assert first.exists() and first.stat().st_size > 1000, f"empty wav: {first}"

t0 = time.time()
second = c._synth_local(TEXT, first)   # same call shape as _tts_worker's cache path
warm = time.time() - t0
assert second == first, "cold and warm must resolve to the same cache file"
assert warm < 0.2, f"cached line should be instant, took {warm:.2f}s"

print(f"PASS cold={cold:.1f}s warm={warm:.3f}s file={first.name} {first.stat().st_size} bytes")

# Callout backlog: a full queue must drop the oldest line, never speak stale advice late.
c._TTS_STARTED = True          # speak() must not spawn the worker (no model load here)
c._TTS_QUEUE.queue.clear()
for line in ("mot", "hai", "ba"):
    c.speak(line)
assert c._TTS_QUEUE.qsize() == 2, f"queue cap broken: {c._TTS_QUEUE.qsize()}"
assert [t for _, t in c._TTS_QUEUE.queue] == ["hai", "ba"], f"oldest not dropped: {list(c._TTS_QUEUE.queue)}"
c.speak.__globals__["_TTS_QUEUE"].queue.clear()
print("PASS queue drops oldest, keeps 2")
