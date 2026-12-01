"""Low-latency TTS pipeline for the LoL voice coach.

Two daemon threads: the synth thread turns the next queued line into mp3 while the
playback thread plays the previous one, so per-line cost is max(synth, audio)
instead of synth + audio. Lines carry a TTL and are dropped when stale.

    engine = TTSEngine(voice="vi-VN-HoaiMyNeural", rate="+25%", print_fn=print)
    engine.speak("Còn 45 giây ra Rồng", priority="high", category="dragon")
    engine.close()

Stdlib only; uses the edge_tts library in-process when importable, else the
edge-tts CLI, then an installed vi-VN SAPI voice. Vietnamese voices only: no English
fallback; VietnameseVoiceError when none is available. Playback via ffplay.
"""
from __future__ import annotations

import asyncio
import atexit
import hashlib
import os
import shutil
import subprocess
import tempfile
import threading
import time
from pathlib import Path

from logutil import log

try:
    import edge_tts  # type: ignore
except Exception:  # ponytail: CLI fallback below when the library is missing
    edge_tts = None

DEFAULT_TTL = {"high": 12.0, "low": 6.0}
MAX_WAITING_BEFORE_LOW_DROP = 2
MAX_QUEUE = 3
SYNTH_TIMEOUT = 10.0
HEDGE_AFTER = 0.9  # seconds before another, parallel synth request is fired
HEDGE_MAX = 3
ERROR_LOG_EVERY = 60.0
_NO_WINDOW = getattr(subprocess, "CREATE_NO_WINDOW", 0)


def _find_edge_cli() -> str | None:
    found = shutil.which("edge-tts")
    if found:
        return found
    appdata = os.environ.get("APPDATA", "")
    for ver in ("Python311", "Python312", "Python313", "Python310"):
        cand = Path(appdata) / "Python" / ver / "Scripts" / "edge-tts.exe"
        if cand.exists():
            return str(cand)
    return None


class EdgeSynth:
    """synth(text, voice, rate) -> mp3 bytes. One asyncio loop per calling thread."""

    def __init__(self) -> None:
        self._local = threading.local()
        self._cli = None if edge_tts is not None else _find_edge_cli()

    def __call__(self, text: str, voice: str, rate: str) -> bytes:
        if edge_tts is not None:
            loop = getattr(self._local, "loop", None)
            if loop is None:
                loop = self._local.loop = asyncio.new_event_loop()
                loop.set_exception_handler(lambda _loop, _ctx: None)  # ponytail: silence Proactor cancel noise on Windows
            try:
                return loop.run_until_complete(asyncio.wait_for(self._hedged(text, voice, rate), SYNTH_TIMEOUT))
            except Exception:
                # fall through to CLI if available
                pass
        cli = self._cli or _find_edge_cli()
        if cli:
            self._cli = cli
            return self._run_cli(text, voice, rate)
        raise RuntimeError("edge_tts unavailable")

    async def _hedged(self, text: str, voice: str, rate: str) -> bytes:
        # ponytail: the Edge endpoint is bimodal (~0.5 s or ~3.5 s stall, sometimes NoAudioReceived);
        # if the first request is slow, fire a second one and take whichever succeeds first.
        # A new attempt starts every HEDGE_AFTER seconds or as soon as one fails, up to HEDGE_MAX.
        tasks: list[asyncio.Future] = []
        err: BaseException | None = None
        try:
            pending: set[asyncio.Future] = set()
            while True:
                if len(tasks) < HEDGE_MAX:
                    t = asyncio.ensure_future(self._lib(text, voice, rate))
                    tasks.append(t)
                    pending.add(t)
                elif not pending:
                    raise err or RuntimeError("edge_tts failed")
                timeout = HEDGE_AFTER if len(tasks) < HEDGE_MAX else None
                done, pending = await asyncio.wait(pending, timeout=timeout, return_when=asyncio.FIRST_COMPLETED)
                for t in done:
                    if t.exception() is None:
                        return t.result()
                    err = t.exception()
        finally:
            for t in tasks:
                if not t.done():
                    t.cancel()
            await asyncio.gather(*tasks, return_exceptions=True)

    @staticmethod
    async def _lib(text: str, voice: str, rate: str) -> bytes:
        buf = bytearray()
        async for chunk in edge_tts.Communicate(text, voice, rate=rate).stream():
            if chunk.get("type") == "audio":
                buf += chunk["data"]
        if not buf:
            raise RuntimeError("edge_tts returned no audio")
        return bytes(buf)

    def _run_cli(self, text: str, voice: str, rate: str) -> bytes:
        if not self._cli:
            raise FileNotFoundError("edge-tts CLI not found")
        fd, tmp = tempfile.mkstemp(suffix=".mp3", prefix="lol_tts_cli_")
        os.close(fd)
        try:
            subprocess.run(
                [self._cli, "--voice", voice, f"--rate={rate}", "--text", text, "--write-media", tmp],
                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                check=True, timeout=SYNTH_TIMEOUT, creationflags=_NO_WINDOW,
            )
            data = Path(tmp).read_bytes()
            if not data:
                raise RuntimeError("edge-tts CLI wrote no audio")
            return data
        finally:
            Path(tmp).unlink(missing_ok=True)


class VietnameseVoiceError(RuntimeError):
    """No Vietnamese voice is available; the coach never falls back to another language."""


def require_vietnamese_voice(voice: str) -> str:
    if not (voice or "").lower().startswith("vi-"):
        raise VietnameseVoiceError(
            f"Giọng TTS '{voice}' không phải tiếng Việt. Chỉ hỗ trợ giọng vi-VN "
            "(vd: vi-VN-HoaiMyNeural, vi-VN-NamMinhNeural)."
        )
    return voice


class SapiSynth:
    """Offline synth using Windows System.Speech (SAPI) with an installed vi-VN voice only.

    Never uses the system default voice (usually English): if no Vietnamese SAPI voice is
    installed, raises VietnameseVoiceError. Produces wav bytes.
    """

    def __call__(self, text: str, voice: str, rate: str) -> bytes:
        fd, tmp = tempfile.mkstemp(suffix=".wav", prefix="lol_tts_sapi_")
        os.close(fd)
        Path(tmp).unlink(missing_ok=True)
        txt_path = tmp + ".txt"
        ps_path = tmp + ".ps1"
        Path(txt_path).write_text(text or "", encoding="utf-8")
        ps = (
            "Add-Type -AssemblyName System.Speech\n"
            "$s = New-Object System.Speech.Synthesis.SpeechSynthesizer\n"
            "$v = $s.GetInstalledVoices() | Where-Object { $_.Enabled -and $_.VoiceInfo.Culture.Name -like 'vi*' } | Select-Object -First 1\n"
            "if (-not $v) { $s.Dispose(); exit 3 }\n"
            "$s.SelectVoice($v.VoiceInfo.Name)\n"
            f"$s.SetOutputToWaveFile('{tmp}')\n"
            f"$t = [System.IO.File]::ReadAllText('{txt_path}')\n"
            "$s.Speak($t)\n"
            "$s.Dispose()\n"
        )
        Path(ps_path).write_text(ps, encoding="utf-8")
        try:
            r = subprocess.run(
                ["powershell", "-NoProfile", "-File", ps_path],
                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                timeout=SYNTH_TIMEOUT, creationflags=_NO_WINDOW,
            )
            if r.returncode == 3:
                raise VietnameseVoiceError("Windows không có giọng SAPI tiếng Việt (vi-VN) được cài đặt")
            if r.returncode != 0:
                raise RuntimeError(f"SAPI lỗi (mã {r.returncode})")
            data = Path(tmp).read_bytes()
            if not data:
                raise RuntimeError("SAPI wrote no audio")
            return data
        finally:
            for p in (tmp, txt_path, ps_path):
                try:
                    Path(p).unlink(missing_ok=True)
                except OSError:
                    pass


class MultiSynth:
    """Try edge-tts (vi-VN neural) first, then an installed vi-VN SAPI voice. Vietnamese only."""

    def __init__(self) -> None:
        self._edge = EdgeSynth()
        self._sapi = SapiSynth()

    def __call__(self, text: str, voice: str, rate: str) -> bytes:
        require_vietnamese_voice(voice)
        try:
            return self._edge(text, voice, rate)
        except Exception as edge_err:
            try:
                return self._sapi(text, voice, rate)
            except Exception as sapi_err:
                raise VietnameseVoiceError(
                    f"Không có giọng tiếng Việt khả dụng: edge-tts {voice} lỗi "
                    f"({type(edge_err).__name__}: {edge_err}); SAPI: {sapi_err}"
                ) from sapi_err


class FfplayPlayer:
    """player(mp3_path) -> blocks until playback ends. stop() kills the current one."""

    def __init__(self) -> None:
        self._exe = shutil.which("ffplay")
        self._proc: subprocess.Popen | None = None
        self._lock = threading.Lock()

    def __call__(self, path: str) -> None:
        if not self._exe:
            self._exe = shutil.which("ffplay")
            if not self._exe:
                raise FileNotFoundError("ffplay not found on PATH")
        proc = subprocess.Popen(
            [self._exe, "-nodisp", "-autoexit", "-loglevel", "quiet", path],
            stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
            creationflags=_NO_WINDOW,
        )
        with self._lock:
            self._proc = proc
        try:
            proc.wait()
        finally:
            with self._lock:
                self._proc = None

    def stop(self) -> None:
        with self._lock:
            proc = self._proc
        if proc is not None and proc.poll() is None:
            try:
                proc.kill()
            except OSError:
                pass


class _Item:
    __slots__ = ("text", "priority", "category", "ttl", "t_enq", "path")

    def __init__(self, text: str, priority: str, category: str | None, ttl: float) -> None:
        self.text = text
        self.priority = priority
        self.category = category
        self.ttl = ttl
        self.t_enq = time.monotonic()
        self.path: str | None = None

    def expired(self, now: float | None = None) -> bool:
        return (time.monotonic() if now is None else now) - self.t_enq > self.ttl


class TTSEngine:
    def __init__(self, voice: str = "vi-VN-HoaiMyNeural", rate: str = "+25%", print_fn=log,
                 synth=None, player=None) -> None:
        self.voice = require_vietnamese_voice(voice)
        self.rate = rate
        self._print = print_fn
        self._synth = synth if synth is not None else MultiSynth()
        self._player = player if player is not None else FfplayPlayer()
        self._cache_dir = Path(tempfile.mkdtemp(prefix="lol_tts_cache_"))
        self._cache: dict[str, str] = {}
        self._cache_lock = threading.Lock()
        self._pending: list[_Item] = []
        self._cv = threading.Condition()
        self._ready: _Item | None = None  # synthesized, waiting for the player
        self._ready_cv = threading.Condition()
        self._closed = False
        self._last_err: dict[str, float] = {}
        self._threads = [
            threading.Thread(target=self._synth_loop, name="tts-synth", daemon=True),
            threading.Thread(target=self._play_loop, name="tts-play", daemon=True),
        ]
        for t in self._threads:
            t.start()
        atexit.register(self.close)

    # ---------- public API ----------
    def speak(self, text: str, priority: str = "low", category: str | None = None,
              ttl: float | None = None) -> None:
        try:
            text = (text or "").strip()
            if not text or self._closed:
                return
            priority = "high" if priority == "high" else "low"
            item = _Item(text, priority, category, DEFAULT_TTL[priority] if ttl is None else float(ttl))
            dropped: list[_Item] = []
            with self._cv:
                if category is not None:
                    dropped += [i for i in self._pending if i.category == category]
                    self._pending = [i for i in self._pending if i.category != category]
                self._pending.append(item)
                while len(self._pending) > MAX_WAITING_BEFORE_LOW_DROP:
                    low = next((i for i in self._pending if i.priority == "low"), None)
                    if low is None:
                        break
                    self._pending.remove(low)
                    dropped.append(low)
                while len(self._pending) > MAX_QUEUE:
                    dropped.append(self._pending.pop(0))
                self._cv.notify_all()
            for d in dropped:
                self._log(f"[COACH] (bỏ qua, hàng đợi) {d.text}")
        except Exception:
            pass

    def prewarm(self, texts) -> None:
        """Synthesize lines into the cache in the background (no playback)."""
        texts = [t.strip() for t in texts if t and t.strip()]

        def run() -> None:
            for t in texts:
                if self._closed:
                    return
                try:
                    self._get_audio(t)
                except Exception:
                    pass

        threading.Thread(target=run, name="tts-prewarm", daemon=True).start()

    def close(self, timeout: float = 1.0) -> None:
        if self._closed:
            return
        self._closed = True
        with self._cv:
            self._pending.clear()
            self._cv.notify_all()
        with self._ready_cv:
            self._ready = None
            self._ready_cv.notify_all()
        stop = getattr(self._player, "stop", None)
        if callable(stop):
            try:
                stop()
            except Exception:
                pass
        deadline = time.monotonic() + timeout
        for t in self._threads:
            if t is not threading.current_thread():
                t.join(max(0.0, deadline - time.monotonic()))
        shutil.rmtree(self._cache_dir, ignore_errors=True)

    # ---------- internals ----------
    def _log(self, msg: str) -> None:
        try:
            self._print(msg)
        except Exception:
            pass

    def _log_error(self, kind: str, msg: str) -> None:
        now = time.monotonic()
        if now - self._last_err.get(kind, -1e9) >= ERROR_LOG_EVERY:
            self._last_err[kind] = now
            self._log(msg)

    def _stale(self, item: _Item) -> None:
        self._log(f"[COACH] (bỏ qua, quá hạn) {item.text}")

    def _key(self, text: str) -> str:
        return hashlib.sha1(f"{self.voice}|{self.rate}|{text}".encode("utf-8")).hexdigest()

    def _get_audio(self, text: str) -> str:
        key = self._key(text)
        with self._cache_lock:
            hit = self._cache.get(key)
        if hit and os.path.exists(hit):
            return hit
        data = self._synth(text, self.voice, self.rate)
        path = self._cache_dir / f"{key}.mp3"
        tmp = path.with_suffix(f".{threading.get_ident()}.part")
        tmp.write_bytes(data)
        os.replace(tmp, path)
        with self._cache_lock:
            self._cache[key] = str(path)
        return str(path)

    def _next_item(self) -> _Item | None:
        """Wait for the player slot to be free, then take the best fresh item."""
        with self._ready_cv:
            while self._ready is not None and not self._closed:
                self._ready_cv.wait()
        with self._cv:
            while not self._closed:
                now = time.monotonic()
                fresh = []
                for i in self._pending:
                    if i.expired(now):
                        self._stale(i)
                    else:
                        fresh.append(i)
                self._pending = fresh
                if fresh:
                    item = next((i for i in fresh if i.priority == "high"), fresh[0])
                    self._pending.remove(item)
                    return item
                self._cv.wait()
        return None

    def _synth_loop(self) -> None:
        while not self._closed:
            try:
                item = self._next_item()
                if item is None:
                    return
                try:
                    item.path = self._get_audio(item.text)
                except VietnameseVoiceError as e:
                    self._log_error("synth", f"[COACH] (LỖI giọng tiếng Việt: {e}; tạm bỏ qua)")
                    continue
                except Exception as e:
                    self._log_error("synth", f"[COACH] (không tổng hợp được giọng nói, có thể mất mạng: {type(e).__name__}; tạm bỏ qua)")
                    continue
                with self._ready_cv:
                    if self._closed:
                        return
                    self._ready = item
                    self._ready_cv.notify_all()
            except Exception:
                time.sleep(0.1)

    def _play_loop(self) -> None:
        while not self._closed:
            try:
                with self._ready_cv:
                    while self._ready is None and not self._closed:
                        self._ready_cv.wait()
                    item = self._ready
                    self._ready = None
                    self._ready_cv.notify_all()
                if item is None or self._closed:
                    return
                if item.expired():
                    self._stale(item)
                    continue
                self._log(f"[COACH] (độ trễ {time.monotonic() - item.t_enq:.1f}s) {item.text}")
                try:
                    self._player(item.path)
                except FileNotFoundError:
                    self._log_error("player", "[COACH] (không tìm thấy ffplay, tạm bỏ qua giọng nói)")
                except Exception as e:
                    self._log_error("player", f"[COACH] (lỗi phát âm thanh: {type(e).__name__})")
            except Exception:
                time.sleep(0.1)
