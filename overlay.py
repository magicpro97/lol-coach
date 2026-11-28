"""Minimal always-on-top overlay for lol_coach (run: python overlay.py)."""
import threading
import time
from queue import Queue

import tkinter as tk

import lol_coach as lc
from aram_mayhem import MayhemAdvisor, is_aram as _mayhem_is_aram

TIPS = Queue()


def worker() -> None:
    coach = lc.Coach()
    mayhem = MayhemAdvisor() if MayhemAdvisor is not None else None
    in_game = False
    in_mayhem = False
    while True:
        data = lc.fetch_game_data()
        if data:
            is_m = mayhem is not None and _mayhem_is_aram(data)
            if not in_game:
                in_game = True
                in_mayhem = is_m
            if is_m:
                in_mayhem = True
                for tip in mayhem.step(data):
                    TIPS.put(tip)
                    lc.speak(tip, priority="low", category="mayhem")
            else:
                for tip in coach.step(data):
                    TIPS.put(tip)
                    prio, cat = lc._tip_meta(tip)
                    lc.speak(tip, priority=prio, category=cat)
        elif in_game:
            in_game = False
            in_mayhem = False
            coach = lc.Coach()
        else:
            pick = lc.champ_select_tip()
            if pick:
                TIPS.put(pick)
        time.sleep(lc.POLL_SEC)


threading.Thread(target=worker, daemon=True).start()

root = tk.Tk()
root.title("lol-coach")
root.overrideredirect(True)
root.attributes("-topmost", True)
root.attributes("-alpha", 0.85)
root.configure(bg="black")
root.geometry("420x120+20+20")

label = tk.Label(root, text="Waiting for game...", fg="#00ff88", bg="black",
                 font=("Consolas", 11), wraplength=400, justify="left", anchor="nw")
label.pack(fill="both", expand=True, padx=8, pady=8)


def poll() -> None:
    try:
        while True:
            tip = TIPS.get_nowait()
            label.config(text=tip)
    except Exception:
        pass
    root.after(300, poll)


poll()
root.mainloop()
