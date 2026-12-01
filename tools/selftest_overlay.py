"""Self-test for the Rust overlay. Run ONLY with the game closed:  python tools\\selftest_overlay.py

Uses a small window in the top-left corner and takes about 15-18 s. It moves the mouse and clicks
there (SendInput) for a few seconds, so don't touch the mouse while it runs. It prints a
PASS/FAIL table. Nothing is left running afterwards.

  1. FPS     fpsgame (GPU-bound GL test load, 640x360 at the corner) measured without the
             overlay, then with the overlay on top of it; PASS if the drop is under 2%.
  2. CPU/GPU overlay + its engine (a fake engine that sends a tip every second), PASS if CPU
             is under 2% of one core and GPU is under 0.5%.
  3. capture screen BitBlt (PIL ImageGrab) of the overlay area over a magenta probe window:
             PASS if the capture shows only the probe (overlay absent); also checks that
             GetWindowDisplayAffinity reports WDA_EXCLUDEFROMCAPTURE (0x11).
  4. mouse   right / middle / wheel on the header and on the log, and left on the log, must reach
             the probe window underneath; left on the header must NOT reach it, and dragging
             the header with the left button must move the overlay.
  5. flicker a second overlay started with LOL_COACH_ALLOW_CAPTURE=1 (capture allowed only
             for this check) is grabbed ~20 times while tips arrive; a background pixel that
             jumps away from its usual colour counts as a flicker. PASS if 0.
Requires: psutil, pillow, pywin32 (already used by lol-coach). Exe: overlay-rs\\target\\release.
"""
from __future__ import annotations

import csv
import ctypes
import io
import os
import re
import statistics
import subprocess
import sys
import tempfile
import time
import tkinter as tk
from ctypes import wintypes
from pathlib import Path

import psutil
from PIL import ImageGrab

ROOT = Path(__file__).resolve().parent.parent
EXE = ROOT / "overlay-rs" / "target" / "release" / "lol-coach-overlay.exe"
GAME = ROOT / "overlay-rs" / "target" / "release" / "examples" / "fpsgame.exe"
u32 = ctypes.windll.user32
gdi = ctypes.windll.gdi32
u32.SetProcessDPIAware()

FAKE_ENGINE = r'''
import sys, json, time, threading
threading.Thread(target=lambda: [None for _ in sys.stdin], daemon=True).start()
print(json.dumps({"type": "status", "paused": False, "in_game": True}), flush=True)
i = 0
while True:
    i += 1
    parts = [["Còn %d giây ra " % i, None], ["Rồng", "objective"], [", ", None], ["Lee Sin", "champion"],
             [" có ", None], ["Tốc Biến", "spell"], [", lên ", None], ["Giày Thủy Ngân", "item"], [".", None]]
    print(json.dumps({"type": "tip", "text": "".join(p[0] for p in parts), "category": "general",
                      "priority": "low", "say": False, "parts": parts}, ensure_ascii=False), flush=True)
    time.sleep(1)
'''

results: list[tuple[str, bool, str]] = []


def res(name: str, ok: bool, detail: str) -> None:
    results.append((name, ok, detail))


def game_running() -> bool:
    names = {"league of legends.exe", "leagueclient.exe"}
    return any((p.info["name"] or "").lower() in names for p in psutil.process_iter(["name"]))


def start_overlay(engine_dir: str, allow_capture: bool = False) -> subprocess.Popen:
    env = dict(os.environ, LOL_COACH_DIR=engine_dir, LOL_COACH_TTS="python")
    if allow_capture:
        env["LOL_COACH_ALLOW_CAPTURE"] = "1"
    return subprocess.Popen([str(EXE)], env=env)


def kill_tree(p: subprocess.Popen | None) -> None:
    if p is None:
        return
    try:
        pp = psutil.Process(p.pid)
        for c in pp.children(recursive=True):
            c.kill()
        pp.kill()
    except psutil.Error:
        pass


def overlay_hwnd(timeout: float = 4.0) -> int:
    t = time.time()
    while time.time() - t < timeout:
        h = u32.FindWindowW("lol_coach_overlay", None)
        if h:
            return h
        time.sleep(0.05)
    return 0


def rect(h: int) -> tuple[int, int, int, int]:
    r = wintypes.RECT()
    u32.GetWindowRect(h, ctypes.byref(r))
    return r.left, r.top, r.right, r.bottom


def fps_lines(path: str) -> list[float]:
    try:
        return [float(x.split()[1]) for x in open(path) if x.startswith("fps")]
    except OSError:
        return []


def gpu_cpu(pids: set[int], procs: list[psutil.Process], secs: int) -> tuple[float, float]:
    for x in procs:
        x.cpu_percent(None)
    ty = subprocess.Popen(["typeperf", r"\GPU Engine(*)\Utilization Percentage", "-si", "1", "-sc", str(secs)],
                          stdout=subprocess.PIPE, text=True, errors="replace", creationflags=0x08000000)
    out = ty.communicate(timeout=secs + 10)[0]
    cpu = sum(x.cpu_percent(None) for x in procs if x.is_running())
    gpu = 0.0
    rows = list(csv.reader(io.StringIO(out.strip())))
    if rows:
        hdr = rows[0]
        data = [r for r in rows[1:] if len(r) == len(hdr)]
        for i, h in enumerate(hdr[1:], 1):
            m = re.search(r"pid_(\d+)_", h)
            if m and int(m.group(1)) in pids:
                vals = [float(r[i]) for r in data if r[i].strip()]
                gpu += sum(vals) / len(vals) if vals else 0.0
    return cpu, gpu


def send(flags: int, data: int = 0) -> None:
    u32.mouse_event(flags, 0, 0, data, 0)


LEFT, RIGHT, MIDDLE = (0x02, 0x04), (0x08, 0x10), (0x20, 0x40)
WHEEL = 0x0800


def main() -> int:
    if game_running():
        print("League of Legends / LeagueClient đang chạy: tự kiểm KHÔNG chạy (chỉ chạy khi đã tắt game).")
        return 2
    for f in (EXE, GAME):
        if not f.exists():
            print(f"thiếu {f} (cargo build --release && cargo build --release --example fpsgame)")
            return 2
    tmp = tempfile.mkdtemp(prefix="overlay_selftest_")
    Path(tmp, "overlay_engine.py").write_text(FAKE_ENGINE, encoding="utf-8")
    fps_out = str(Path(tmp, "fps.txt"))
    old_cursor = wintypes.POINT()
    u32.GetCursorPos(ctypes.byref(old_cursor))
    ov = game = ov2 = None
    t_start = time.time()
    try:
        # ---- 1+2: FPS without / with overlay, CPU/GPU of overlay + engine
        game = subprocess.Popen([str(GAME)], env=dict(os.environ, FPSGAME_WINDOW="0,0,640,360", FPSGAME_SECS="9",
                                                       FPS_OUT=fps_out), stdout=subprocess.DEVNULL,
                                creationflags=0x00004000)  # BELOW_NORMAL
        time.sleep(3.2)
        base = fps_lines(fps_out)[1:3]
        ov = start_overlay(tmp)
        hwnd = overlay_hwnd()
        time.sleep(0.8)
        procs = [psutil.Process(ov.pid)] + psutil.Process(ov.pid).children(recursive=True)
        n0 = len(fps_lines(fps_out))
        cpu, gpu = gpu_cpu({p.pid for p in procs}, procs, 3)
        withv = fps_lines(fps_out)[n0:n0 + 3]
        kill_tree(game)
        game = None
        if base and withv:
            b, w = statistics.median(base), statistics.median(withv)
            drop = 100 * (b - w) / b
            res("FPS (fpsgame 640x360)", drop < 2.0, f"không overlay {b:.0f} fps, có overlay {w:.0f} fps, tụt {drop:.1f}%")
        else:
            res("FPS (fpsgame 640x360)", False, "không đọc được FPS")
        res("CPU overlay+engine", cpu < 2.0, f"{cpu:.2f}% một lõi (có tip mỗi giây)")
        res("GPU overlay+engine", gpu < 0.5, f"{gpu:.2f}%")
        if not hwnd:
            res("cửa sổ overlay", False, "không thấy cửa sổ lol_coach_overlay")
            return finish(t_start)
        l, t, r, b = rect(hwnd)
        ppp = u32.GetDpiForWindow(hwnd) / 96.0

        # ---- probe window underneath (magenta), records what it receives
        got: list[tuple[str, int, int]] = []
        tkroot = tk.Tk()
        tkroot.overrideredirect(True)
        tkroot.geometry(f"{r - l + 80}x{b - t + 80}+{max(0, l - 40)}+{max(0, t - 40)}")
        tkroot.configure(bg="#ff00ff")
        for ev, name in (("<ButtonPress-1>", "left"), ("<ButtonPress-2>", "middle"), ("<ButtonPress-3>", "right"),
                         ("<MouseWheel>", "wheel")):
            tkroot.bind(ev, lambda e, n=name: got.append((n, e.x_root, e.y_root)))
        tkroot.update()
        tkroot.focus_force()
        u32.SetWindowPos(hwnd, -1, 0, 0, 0, 0, 0x0001 | 0x0002 | 0x0010)  # keep overlay above (topmost, no activate)

        def pump(sec: float) -> None:
            end = time.time() + sec
            while time.time() < end:
                tkroot.update()
                time.sleep(0.01)

        pump(0.4)
        # ---- 3: capture
        img = ImageGrab.grab(bbox=(l, t, r, b), all_screens=True).convert("RGB")
        px = list(img.getdata())
        magenta = sum(1 for (R, G, B) in px if R > 230 and G < 30 and B > 230)
        frac = magenta / len(px)
        res("capture BitBlt (ImageGrab)", frac > 0.99, f"{frac * 100:.1f}% điểm ảnh là nền thử -> overlay {'vắng mặt' if frac > 0.99 else 'BỊ LỘ'}")
        aff = wintypes.DWORD()
        u32.GetWindowDisplayAffinity(hwnd, ctypes.byref(aff))
        res("WDA_EXCLUDEFROMCAPTURE", aff.value == 0x11, f"affinity = {aff.value:#x}")

        # ---- 4: mouse
        hx, hy = l + int(60 * ppp), t + int(22 * ppp)       # header (title)
        lx, ly = l + int(280 * ppp), t + int(320 * ppp)     # log area
        for where, (x, y) in (("header", (hx, hy)), ("log", (lx, ly))):
            for name, flags in (("right", RIGHT), ("middle", MIDDLE)):
                got.clear()
                u32.SetCursorPos(x, y)
                pump(0.08)
                send(flags[0]); send(flags[1])
                pump(0.25)
                ok = any(n == name for n, _, _ in got)
                res(f"chuột {name} trên {where}", ok, "xuống cửa sổ dưới" if ok else "BỊ overlay chặn")
            got.clear()
            send(WHEEL, 120)
            pump(0.25)
            ok = any(n == "wheel" for n, _, _ in got)
            res(f"con lăn trên {where}", ok, "xuống cửa sổ dưới" if ok else "BỊ overlay chặn")
        got.clear()
        u32.SetCursorPos(lx, ly)
        pump(0.08)
        send(LEFT[0]); send(LEFT[1])
        pump(0.25)
        res("chuột trái trên log", any(n == "left" for n, _, _ in got), "xuống cửa sổ dưới")
        # left drag on the header: overlay moves, probe sees nothing
        got.clear()
        before = rect(hwnd)
        u32.SetCursorPos(hx, hy)
        pump(0.1)
        send(LEFT[0])
        for i in range(1, 9):
            u32.SetCursorPos(hx + 8 * i, hy + 5 * i)
            pump(0.05)
        send(LEFT[1])
        pump(0.3)
        after = rect(hwnd)
        moved = (after[0] - before[0], after[1] - before[1])
        res("chuột trái header không lọt xuống", not any(n == "left" for n, _, _ in got), f"cửa sổ dưới nhận {len(got)} click trái")
        res("chuột trái header kéo được overlay", abs(moved[0]) > 10 and abs(moved[1]) > 5, f"dịch {moved}")
        tkroot.destroy()
        kill_tree(ov)
        ov = None

        # ---- 5: flicker (capture allowed only for this second instance)
        ov2 = start_overlay(tmp, allow_capture=True)
        h2 = overlay_hwnd()
        time.sleep(1.0)
        l, t, r, b = rect(h2)
        ppp = u32.GetDpiForWindow(h2) / 96.0
        sx, sy = l + int(552 * ppp) - l, t + int(392 * ppp) - t  # bottom-right inside the panel, no text
        samples = []
        for _ in range(20):
            img = ImageGrab.grab(bbox=(l, t, r, b), all_screens=True).convert("RGB")
            samples.append(img.getpixel((min(sx, img.width - 1), min(sy, img.height - 1))))
            time.sleep(0.1)
        med = tuple(statistics.median(c[i] for c in samples) for i in range(3))
        flick = sum(1 for c in samples if max(abs(c[i] - med[i]) for i in range(3)) > 30)
        res("chớp (20 khung, 2 s, có tip mới)", flick == 0, f"{flick} khung lệch màu nền (nền {tuple(int(v) for v in med)})")
    finally:
        kill_tree(ov)
        kill_tree(ov2)
        kill_tree(game)
        u32.SetCursorPos(old_cursor.x, old_cursor.y)
    return finish(t_start)


def finish(t0: float) -> int:
    w = max(len(n) for n, _, _ in results) if results else 10
    print(f"\n{'bài kiểm':{w}}  kết quả  chi tiết")
    for n, ok, d in results:
        print(f"{n:{w}}  {'PASS' if ok else 'FAIL':7}  {d}")
    bad = sum(1 for _, ok, _ in results if not ok)
    print(f"\n{len(results) - bad}/{len(results)} PASS trong {time.time() - t0:.1f} s")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
