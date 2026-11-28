"""Minimal always-on-top overlay for lol_coach (run: python overlay.py)."""
import threading
import time
from queue import Empty, Queue

import tkinter as tk
from tkinter import scrolledtext

import lol_coach as lc
from aram_mayhem import MayhemAdvisor, is_aram as _mayhem_is_aram

TIPS = Queue()
COMMANDS = Queue()


def worker() -> None:
    coach = lc.Coach()
    mayhem = MayhemAdvisor(ocr_enabled=False) if MayhemAdvisor is not None else None
    in_game = False
    in_mayhem = False
    while True:
        # handle UI commands
        try:
            while True:
                cmd = COMMANDS.get_nowait()
                if mayhem is None:
                    continue
                if cmd[0] == "ocr":
                    try:
                        mayhem.ocr_enabled = True
                        lines = mayhem.read_screen(level=mayhem.want_level or 0)
                        if lines:
                            for t in lines:
                                TIPS.put(t)
                                lc.speak(t, priority="low", category="mayhem")
                    except Exception as e:
                        TIPS.put(f"[ERR] {e}")
                elif cmd[0] == "choose":
                    try:
                        lines = mayhem.choose(cmd[1])
                        for t in (lines or []):
                            TIPS.put(t)
                            lc.speak(t, priority="low", category="mayhem")
                    except Exception as e:
                        TIPS.put(f"[ERR] {e}")
                elif cmd[0] == "reset":
                    try:
                        champ = mayhem.state.get("champion", "")
                        mayhem.reset(champ=champ)
                        mayhem.state["champion"] = champ
                        TIPS.put("Đã reset trạng thái trận.")
                    except Exception as e:
                        TIPS.put(f"[ERR] {e}")
        except Empty:
            pass

        data = lc.fetch_game_data()
        if data:
            is_m = mayhem is not None and _mayhem_is_aram(data)
            if not in_game:
                in_game = True
                in_mayhem = is_m
            if is_m:
                in_mayhem = True
                try:
                    for tip in mayhem.step(data):
                        TIPS.put(tip)
                        lc.speak(tip, priority="low", category="mayhem")
                except Exception as e:
                    TIPS.put(f"[ERR] {e}")
            else:
                try:
                    for tip in coach.step(data):
                        TIPS.put(tip)
                        prio, cat = lc._tip_meta(tip)
                        lc.speak(tip, priority=prio, category=cat)
                except Exception as e:
                    TIPS.put(f"[ERR] {e}")
        elif in_game:
            in_game = False
            in_mayhem = False
            coach = lc.Coach()
            TIPS.put("=== Kết thúc trận ===")
        else:
            pick = lc.champ_select_tip()
            if pick:
                TIPS.put(pick)
        time.sleep(0.8)


threading.Thread(target=worker, daemon=True).start()

root = tk.Tk()
root.title("lol-coach")
root.overrideredirect(True)
root.attributes("-topmost", True)
root.attributes("-alpha", 0.9)
root.configure(bg="#0d1117")
root.geometry("560x400+20+20")

# header
hdr = tk.Frame(root, bg="#0d1117")
hdr.pack(fill="x", padx=8, pady=6)
title_lbl = tk.Label(hdr, text="⚔ lol-coach", fg="#f0b429", bg="#0d1117", font=("Segoe UI", 13, "bold"), cursor="fleur")
title_lbl.pack(side="left")

# drag support
_drag = {"x": 0, "y": 0}


def _start_drag(e):
    _drag["x"] = e.x_root - root.winfo_x()
    _drag["y"] = e.y_root - root.winfo_y()


def _do_drag(e):
    root.geometry(f"+{e.x_root - _drag['x']}+{e.y_root - _drag['y']}")


for w in (hdr, title_lbl):
    w.bind("<Button-1>", _start_drag)
    w.bind("<B1-Motion>", _do_drag)

_collapsed = {"v": False}


def _toggle():
    _collapsed["v"] = not _collapsed["v"]
    if _collapsed["v"]:
        txt.pack_forget()
        btns.pack_forget()
        root.geometry("220x34")
    else:
        txt.pack(fill="both", expand=True, padx=6, pady=4)
        btns.pack(fill="x", padx=6, pady=4)
        root.geometry("520x360")


tk.Button(hdr, text="—", command=_toggle, bg="black", fg="#888", relief="flat",
          font=("Consolas", 12)).pack(side="right")
# close button
tk.Button(hdr, text="×", command=root.destroy, bg="black", fg="#888", relief="flat",
          font=("Consolas", 12)).pack(side="right")

# scrollable text
txt = scrolledtext.ScrolledText(root, wrap="word", bg="#161b22", fg="#e6edf3",
                               font=("Segoe UI", 11), height=12, state="disabled",
                               borderwidth=0, highlightthickness=0)
txt.pack(fill="both", expand=True, padx=8, pady=4)

# buttons
btns = tk.Frame(root, bg="black")
btns.pack(fill="x", padx=6, pady=4)


def send(cmd):
    COMMANDS.put(cmd)


def _short(text: str) -> str:
    text = text.strip()
    if len(text) <= 140:
        return text
    cut = text.find(". ")
    if 0 < cut <= 160:
        return text[:cut + 1]
    return text[:137] + "..."


def append(text: str) -> None:
    txt.config(state="normal")
    txt.insert("end", _short(text) + "\n")
    txt.see("end")
    txt.config(state="disabled")


for label, cmd in [("OCR", ("ocr",)), ("1", ("choose", "1")), ("2", ("choose", "2")),
                   ("3", ("choose", "3")), ("Reset", ("reset",))]:
    tk.Button(btns, text=label, command=lambda c=cmd: send(c), bg="#21262d", fg="#e6edf3",
              relief="flat", padx=10, pady=2, font=("Segoe UI", 10)).pack(side="left", padx=2)


def poll() -> None:
    try:
        while True:
            tip = TIPS.get_nowait()
            append(tip)
    except Empty:
        pass
    root.after(200, poll)


poll()
root.mainloop()
