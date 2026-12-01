"""Headless engine for the Rust overlay (overlay-rs). Run: python overlay_engine.py

stdout: one JSON object per line, e.g. {"type":"tip","text":"...","category":"mayhem"}
        also {"type":"status","paused":bool,"in_game":bool} and {"type":"error","text":"..."}
stdin:  one JSON command per line: {"cmd":"ocr"} {"cmd":"pause"} {"cmd":"resume"}
        {"cmd":"toggle_pause"} {"cmd":"choose","which":"1"} {"cmd":"reset"} {"cmd":"quit"}
        {"cmd":"pick","index":1..3}  player confirms the augment card taken (Riot exposes no chosen
        augment): saved in current_game.json, drives combo scoring and the build advice.

OCR runs only (a) when an {"cmd":"ocr"} arrives (button press), or (b) in ARAM Mayhem when the
player's level hits an augment milestone not read yet (short burst, worker thread; aram_mayhem.py
MAYHEM_MODES / AUTO_OCR_*). Never in SR or classic ARAM.
TTS: default Python TTSEngine; with --tts=rust the overlay speaks the tips marked "say"
(Vietnamese voice only either way). Coaching logic is untouched; this only
wires lol_coach / aram_mayhem to JSON I/O like overlay.py does to tkinter.
"""
import json
import sys
import threading
import time
from queue import Empty, Queue

# Keep a private handle on the real stdout for JSON; everything the engine prints
# (speak() logs "[COACH] ...", TTS diagnostics) goes to stderr so stdout stays pure JSON.
_OUT = open(sys.stdout.fileno(), "w", encoding="utf-8", buffering=1, closefd=False)
sys.stdout = sys.stderr
try:
    sys.stderr.reconfigure(encoding="utf-8", errors="replace")  # type: ignore[attr-defined]
except Exception:
    pass
try:
    sys.stdin.reconfigure(encoding="utf-8", errors="replace")  # type: ignore[attr-defined]
except Exception:
    pass

import lol_coach as lc  # noqa: E402
from aram_mayhem import MayhemAdvisor, is_aram as _mayhem_is_aram  # noqa: E402
import tip_spans  # noqa: E402

_LOCK = threading.Lock()
COMMANDS: Queue = Queue()
# --tts=rust: the Rust overlay speaks (edge-tts WSS + in-process playback); Python only logs.
# default (--tts=python): the Python TTSEngine speaks, as before.
PY_TTS = "--tts=rust" not in sys.argv


def emit(obj: dict) -> None:
    with _LOCK:
        try:
            _OUT.write(json.dumps(obj, ensure_ascii=False) + "\n")
            _OUT.flush()
        except (BrokenPipeError, OSError, ValueError):
            pass


def tip(text: str, category: str | None, priority: str = "low", say: bool = True) -> None:
    try:  # display-only highlight parts; "text" (what TTS speaks) is unchanged
        parts = tip_spans.parts(text)
    except Exception:
        parts = None
    emit({"type": "tip", "text": text, "category": category or "general", "priority": priority,
          "say": bool(say), "tts_category": category, "parts": parts})
    if not say:
        return
    if PY_TTS:
        lc.speak(text, priority=priority, category=category)
    else:
        lc.log(f"[COACH] {text}")


def edge_wss() -> dict:
    """Signed edge-tts WSS URL + headers for the Rust TTS (DRM token stays in the edge_tts lib).

    The Sec-MS-GEC token is valid for the current 5-minute window."""
    try:
        import uuid
        from edge_tts.constants import SEC_MS_GEC_VERSION, WSS_HEADERS, WSS_URL
        from edge_tts.drm import DRM
        url = (f"{WSS_URL}&ConnectionId={uuid.uuid4().hex}&Sec-MS-GEC={DRM.generate_sec_ms_gec()}"
               f"&Sec-MS-GEC-Version={SEC_MS_GEC_VERSION}")
        return {"type": "edge_token", "url": url, "headers": DRM.headers_with_muid(WSS_HEADERS),
                "voice": lc.VOICE, "rate": lc.SPEECH_RATE}
    except Exception as e:
        return {"type": "edge_token", "error": f"{type(e).__name__}: {e}"}


def stdin_reader() -> None:
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        try:
            obj = json.loads(line)
            if isinstance(obj, dict) and obj.get("cmd"):
                COMMANDS.put(obj)
        except json.JSONDecodeError:
            emit({"type": "error", "text": f"lệnh không hợp lệ: {line[:80]}"})
    COMMANDS.put({"cmd": "quit"})  # parent closed stdin -> exit


def main() -> None:
    threading.Thread(target=stdin_reader, daemon=True).start()
    # build the highlight lexicon off the main loop (item_names may wait on the network once)
    threading.Thread(target=tip_spans.parts, args=("",), daemon=True, name="tip-spans").start()
    coach = lc.Coach()
    mayhem = MayhemAdvisor() if MayhemAdvisor is not None else None  # auto OCR only at Mayhem milestones
    in_game = False
    paused = False
    last_pick = ""
    emit({"type": "status", "paused": paused, "in_game": in_game})
    emit({"type": "tip", "text": "Engine sẵn sàng. Đang chờ trận...", "category": "system", "priority": "low"})

    while True:
        deadline = time.monotonic() + (lc.POLL_SEC if in_game else lc.POLL_IDLE_SEC)
        # handle UI commands (block until the next poll so button presses feel instant)
        while True:
            try:
                cmd = COMMANDS.get(timeout=max(0.0, deadline - time.monotonic()))
            except Empty:
                break
            name = cmd.get("cmd")
            if name == "quit":
                return
            if name in ("pause", "resume", "toggle_pause"):
                paused = (not paused) if name == "toggle_pause" else (name == "pause")
                emit({"type": "status", "paused": paused, "in_game": in_game})
                continue
            if name == "edge_token":
                emit(edge_wss())
                continue
            if mayhem is None:
                emit({"type": "error", "text": "MayhemAdvisor không khả dụng"})
                continue
            try:
                if name == "ocr":
                    # button: always reads now (cancels an in-flight auto run, resets the milestone burst)
                    lines = mayhem.read_screen(level=mayhem.want_level or 0)
                    if not lines:
                        emit({"type": "tip", "text": "OCR: không đọc được lựa chọn nào.", "category": "system"})
                    for t in (lines or []):
                        tip(t, "mayhem")
                elif name == "pick":
                    for t in (mayhem.pick(cmd.get("index", cmd.get("which", ""))) or []):
                        tip(t, "mayhem")
                elif name == "choose":
                    for t in (mayhem.choose(str(cmd.get("which", ""))) or []):
                        tip(t, "mayhem")
                elif name == "reset":
                    champ = mayhem.state.get("champion", "")
                    mayhem.reset(champ=champ)
                    mayhem.state["champion"] = champ
                    tip("Đã reset trạng thái trận.", "system", say=False)
                else:
                    emit({"type": "error", "text": f"lệnh lạ: {name}"})
            except Exception as e:
                emit({"type": "error", "text": str(e)})

        if paused:
            continue
        try:
            data = lc.fetch_game_data()
            if data:
                if not in_game:
                    in_game = True
                    emit({"type": "status", "paused": paused, "in_game": in_game})
                    try:
                        tip_spans.add_game(data)
                    except Exception:
                        pass
                if mayhem is not None and _mayhem_is_aram(data):
                    for t in mayhem.step(data):
                        tip(t, "mayhem")
                else:
                    for t in coach.step(data):
                        prio, cat = lc._tip_meta(t)
                        tip(t, cat, prio)
            elif in_game:
                in_game = False
                if mayhem is not None:
                    mayhem.cancel_ocr()
                coach = lc.Coach()
                emit({"type": "status", "paused": paused, "in_game": in_game})
                tip("=== Kết thúc trận ===", "system", say=False)
            else:
                pick = lc.champ_select_tip()
                if pick and pick != last_pick:
                    last_pick = pick
                    tip(pick, "pick")
        except Exception as e:
            emit({"type": "error", "text": str(e)})


if __name__ == "__main__":
    try:
        main()
    except KeyboardInterrupt:
        pass
    finally:
        emit({"type": "exit"})
