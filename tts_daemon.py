"""Persistent local TTS for lol_coach: load VieNeu once, then synth per line.

Protocol (line based, both directions):
  in : {"text": "...", "out": "C:\\\\tmp\\\\x.wav"}
  out: "ok <path>"  |  "err <message>"
Model load is ~10-100s (first run also downloads), so the coach must keep this
process alive instead of spawning it per sentence.
"""
import json
import sys

from vieneu import Vieneu


def main() -> None:
    tts = Vieneu(mode="v3turbo")
    print("ready", flush=True)
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        try:
            req = json.loads(line)
            wav = tts.infer(req["text"])
            tts.save(wav, req["out"])
            print(f"ok {req['out']}", flush=True)
        except Exception as exc:  # keep the daemon alive on a bad line
            print(f"err {exc.__class__.__name__}: {exc}", flush=True)


if __name__ == "__main__":
    main()
