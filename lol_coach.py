import base64
import hashlib
import http.client
import json
import os
import queue
import random
import ssl
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.request
from pathlib import Path

try:  # ponytail: Windows console key 'j' (enemy jungler answer); absent elsewhere
    import msvcrt
except ImportError:
    msvcrt = None

API_URL = "https://127.0.0.1:2999/liveclientdata/allgamedata"
LOG_DIR = Path.home() / "lol_coach_logs"
POLL_SEC = 5
# ponytail: in-game API answers in 21ms measured, so 2s poll costs ~1% of a core
# and halves detection delay (5s -> 2s); 5s stays for lobby, where LCU is polled instead
POLL_IN_GAME_SEC = 2
VOICE = "vi-VN-HoaiMyNeural"  # HoaiMy (nu) hoac NamMinh (nam)
# ponytail: PATH co the tro vao ban edge-tts cu (handshake 403 -> mp3 0 byte); uu tien ban uv tool moi
_TTS_BIN = Path.home() / ".local" / "bin" / "edge-tts.exe"
EDGE_TTS = str(_TTS_BIN) if _TTS_BIN.exists() else "edge-tts"

MACRO_LESSONS = [
    "Quản lý lính: yếu thì giữ lính gần trụ, mạnh thì đẩy nhanh để lấy tempo.",
    "Tempo: đẩy xong lính trước đối thủ thì được quyền đi trước.",
    "Đổi mục tiêu: không giữ được Rồng thì đẩy trụ hoặc ăn Sứ Giả, đừng mất cả hai.",
    "Tầm nhìn: cắm mắt trước mục tiêu 45 giây, không cắm khi địch đã tới.",
    "Biến về: đẩy lính vào trụ địch rồi về, để lính chết dưới trụ và không mất CS.",
    "Power spike: mốc tướng mạnh lên là lên 6, hoàn thành món đồ, hoặc đủ cấp.",
    "Lane priority: đẩy lính trước thì đi trước, không có thì ôm trụ farm.",
    "Hơn người thì ép mục tiêu, thiếu người thì lùi về farm an toàn.",
]

JUNGLE_MACRO_LESSONS = [
    "Đi rừng: gank đường đang thắng để lăn cầu tuyết, đừng cứu mãi đường đã thua quá xa.",
    "Đi rừng: thấy rừng địch ở một phía thì sang phía còn lại ăn mục tiêu hoặc cướp bãi.",
    "Đi rừng: mỗi lần gank hỏng là mất một bãi, chỉ gank khi lính đẩy về phía đồng đội.",
    "Đi rừng: có mặt ở hang mục tiêu trước 60 giây, dọn bãi phía đó và cắm mắt trước.",
    "Đi rừng: biến về khi đã dọn xong một vòng, ra lại đúng lúc bãi hồi sinh.",
    "Đi rừng: giữ một lượt Trừng Phạt khi gần Rồng, Sứ Giả hoặc Baron.",
]

# ponytail: objective timers change by patch; tune here, nothing else hardcodes them
DRAGON_FIRST, DRAGON_RESPAWN, ELDER_RESPAWN = 300.0, 300.0, 360.0
BARON_FIRST, BARON_RESPAWN = 1200.0, 360.0
GRUBS_SPAWN, HERALD_SPAWN, SCUTTLE_SPAWN = 480.0, 900.0, 175.0  # scuttle 2:55 since V26.01

# Summoner's Rift only (mapNumber 11). ARAM, Arena, Swiftplay etc. have other timers: coach stays silent there.
SUPPORTED_MODES = {"CLASSIC", "PRACTICETOOL"}
SR_MAP = 11

# ---------------------------------------------------------------------------
# ponytail: PATCH-DEPENDENT jungle constants (live patch 26.24, Data Dragon 16.24.1). Tune here only.
# Verified 2026-12-12 against LoL wiki camp pages (V26.01 spawn rework):
#   blue/red/wolves/raptors spawn 0:55, gromp/krugs 1:07; non-buff camps respawn 2:15,
#   buffs 5:00; scuttle 2:55 / 2:30; every camp = 4 CS; gold blue 90, red 90, gromp 80,
#   wolves 85 (55+2x15), raptors 75 (35+5x8), krugs 109 (15+10+6x14).
# Patch 26.22-26.24 changed no jungle monster stats (champion balance only).
# ---------------------------------------------------------------------------
CAMP_SPAWN = 55.0  # first camps at 0:55 (gromp/krugs 1:07); pathing adds ~10 s
BUFF_RESPAWN, SMALL_CAMP_RESPAWN, SCUTTLE_RESPAWN = 300.0, 135.0, 150.0
CAMP_GOLD = {"blue": 90, "red": 90, "gromp": 80, "wolves": 85, "raptors": 75, "krugs": 109}
FULL_CLEAR_GOLD = sum(CAMP_GOLD.values())
PASSIVE_GOLD_PER_SEC = 2.1
SMITE_CHARGES, SMITE_RECHARGE = 2, 90.0
# creepScore after the first clear, checked at 4:15; verify in Practice Tool after CS/camp patches
FULL_CLEAR_CS, THREE_CAMP_CS, FIRST_CLEAR_CHECK = 24, 12, 255.0
# jungle CS checkpoints (minute, expected creepScore), ~5.5/min after minute 6; warn below 80%
JG_CS_TARGETS = ((4, 20), (6, 32), (8, 44), (10, 56), (12, 68), (15, 85), (20, 112), (25, 140))
JG_BACK_GOLD, JG_MAX_OUT, JG_LOW_HP = 1300, 420.0, 0.30  # back ~1300 gold; > 7 min out = late back
# CS-stall seconds. ponytail: if the API turns out to update creepScore in steps of 10, raise these
JG_STALL_EARLY, JG_STALL_LATE, LANE_STALL, OWN_STALL = 45.0, 75.0, 60.0, 90.0
JG_STALE_AFTER = 75.0  # "lost track of the enemy jungler" reminder after this many seconds
LOW_TALK_GAP = 25.0  # min seconds between low-priority lines (farm tips, reminders)
# meta heuristic: seconds per camp including walking, by clear-speed class
CLEAR_SEC = {"fast": 15.0, "medium": 18.0, "slow": 21.0}

CAMP_VI = {"blue": "Xanh", "gromp": "Ếch", "wolves": "Sói", "raptors": "Chim", "red": "Đỏ", "krugs": "Đá"}
# map coords 0..15000, ORDER (blue side) base bottom-left. Buffs from patch.json, small camps approximate.
# Used only to reason which half (top/bot lane side) a camp is on, never for live tracking.
CAMP_POS = {
    "ORDER": {"blue": (3746, 7948), "gromp": (2090, 8430), "wolves": (3800, 6500),
              "raptors": (7000, 5400), "red": (7769, 4027), "krugs": (8400, 2700)},
    "CHAOS": {"blue": (11080, 6948), "gromp": (12700, 6440), "wolves": (11000, 8400),
              "raptors": (7850, 9500), "red": (7095, 10900), "krugs": (6300, 12250)},
}
SIDE_VI = {"top": "phía đường trên", "bot": "phía đường dưới"}
TEAM_VI = {"ORDER": "phe xanh", "CHAOS": "phe đỏ"}
ROUTE_ORDERS = {
    ("full", "red"): ("red", "krugs", "raptors", "wolves", "blue", "gromp"),
    ("full", "blue"): ("blue", "gromp", "wolves", "raptors", "red", "krugs"),
    ("full", "krugs"): ("krugs", "red", "raptors", "wolves", "blue", "gromp"),
    ("full", "gromp"): ("gromp", "blue", "wolves", "raptors", "red", "krugs"),
    ("3camp", "red"): ("red", "blue", "gromp"),
    ("3camp", "blue"): ("blue", "red", "krugs"),
}
# ponytail: META HEURISTICS (patch 16.21), edit freely. champion -> (gank style, plan, start camp,
# takes first scuttle, first-gank lane: top/mid/bot/end = lane on the side the clear ends, clear speed)
JUNGLE_META = {
    "LeeSin": ("fighter", "3camp", "red", True, "end", "medium"),
    "Graves": ("fighter", "full", "red", True, "end", "fast"),
    "Kayn": ("assassin", "full", "blue", True, "end", "medium"),
    "Elise": ("mage", "3camp", "red", False, "end", "medium"),
    "Viego": ("fighter", "full", "red", True, "end", "medium"),
    "Khazix": ("assassin", "full", "red", True, "end", "fast"),
    "Nidalee": ("assassin", "full", "red", True, "end", "fast"),
    "Amumu": ("tank", "full", "blue", True, "end", "medium"),
    "Warwick": ("fighter", "full", "blue", True, "end", "medium"),
    "MasterYi": ("fighter", "full", "krugs", False, "end", "fast"),
    "Sejuani": ("tank", "full", "red", True, "end", "medium"),
    "Lillia": ("mage", "full", "gromp", True, "end", "fast"),
    "Ivern": ("mage", "full", "blue", True, "end", "fast"),
    "Rammus": ("tank", "full", "red", True, "end", "medium"),
    "Nocturne": ("assassin", "full", "red", True, "end", "fast"),
    "Shaco": ("assassin", "3camp", "red", False, "end", "medium"),
    "RekSai": ("fighter", "3camp", "red", True, "end", "medium"),
    "JarvanIV": ("fighter", "3camp", "red", True, "end", "medium"),
    "Vi": ("fighter", "full", "red", True, "end", "medium"),
    "XinZhao": ("fighter", "3camp", "red", True, "end", "medium"),
    "Diana": ("fighter", "full", "blue", True, "mid", "fast"),
    "Fiddlesticks": ("mage", "full", "blue", True, "end", "medium"),
    "Hecarim": ("fighter", "full", "red", True, "end", "fast"),
    "Briar": ("fighter", "full", "red", True, "end", "fast"),
    "Belveth": ("fighter", "full", "red", True, "end", "fast"),
    "Zac": ("tank", "full", "blue", True, "end", "medium"),
    "Maokai": ("tank", "full", "blue", True, "end", "slow"),
    "Ekko": ("assassin", "full", "red", True, "mid", "medium"),
    "Kindred": ("fighter", "full", "red", True, "end", "medium"),
    "Volibear": ("fighter", "full", "red", True, "end", "medium"),
    "Udyr": ("fighter", "full", "red", True, "end", "fast"),
    "Skarner": ("tank", "full", "red", True, "end", "medium"),
    "Evelynn": ("assassin", "full", "red", True, "mid", "medium"),
    "Karthus": ("mage", "full", "blue", True, "end", "fast"),
    "Rengar": ("assassin", "full", "red", True, "end", "medium"),
    "Taliyah": ("mage", "full", "blue", True, "end", "fast"),
    "Talon": ("assassin", "full", "red", True, "mid", "fast"),
    "Nunu": ("tank", "full", "blue", True, "end", "medium"),
    "Shyvana": ("fighter", "full", "red", True, "end", "fast"),
    "Zyra": ("mage", "full", "blue", True, "end", "fast"),
    "Brand": ("mage", "full", "blue", True, "end", "fast"),
}
JG_STYLE_TIPS = {
    "assassin": "Kiểu gank sát thủ: vào từ sau lưng hoặc bên hông, nhắm chủ lực mỏng ở đường giữa và đường dưới, tránh gank tướng đỡ đòn.",
    "tank": "Kiểu gank đỡ đòn: vào trước mở bằng khống chế để đồng đội dồn sát thương, ưu tiên đường có sát thương mạnh.",
    "mage": "Kiểu gank pháp sư: đặt khống chế hoặc cấu máu từ xa trước, đừng lao vào đầu, ưu tiên đường có khống chế nối được.",
    "fighter": "Kiểu gank đấu sĩ: đánh tay đôi được, ép Tốc Biến rồi bám đuổi, gank được cả đường trên.",
}
# one-shot clearing lessons (game time, line); low priority, they wait for a quiet moment
JG_CLEAR_TIPS = (
    (270.0, f"Giờ hồi bãi: bãi nhỏ {int(SMALL_CAMP_RESPAWN)} giây, bùa {int(BUFF_RESPAWN) // 60} phút, Cua {int(SCUTTLE_RESPAWN)} giây sau khi bị ăn. Nhớ giờ dọn để quay lại đúng lúc."),
    (330.0, "Dọn bãi: dùng chiêu diện rộng trúng cả bãi, đánh thường xen giữa các chiêu, kéo quái nhỏ về một chỗ."),
    (390.0, "Bùa Đỏ làm chậm và thiêu đốt, gank khi đang có Đỏ. Bùa Xanh hồi năng lượng và giảm hồi chiêu, giữ để dọn nhanh."),
    (450.0, "Đi gank thì dọn bãi nằm trên đường đi trước. Đừng bỏ bãi dở dang, quái hồi đầy máu là mất thời gian."),
    (570.0, "Cua cho tầm nhìn sông và tốc chạy: lấy Cua phía mục tiêu sắp ra, hoặc phía ngược với rừng địch vừa lộ."),
    (690.0, f"Tránh đi bộ thừa: một vòng 6 bãi cho khoảng {FULL_CLEAR_GOLD} tiền, rời rừng phải có lý do là gank, mục tiêu hoặc về nhà."),
)
TURRET_LANE = {"L": ("đường trên", "top"), "C": ("đường giữa", "mid"), "R": ("đường dưới", "bot")}
CONF_SURE = "chắc chắn"
CONF_VI = {3: "cao", 2: "vừa", 1: "thấp"}
DEATH_ADVICE = {
    "bị bắt khi thiếu người": "Thiếu người thì lùi, đừng đứng gần đối thủ khi không thấy ai trên bản đồ.",
    "bị rừng địch bắt lẻ": "Cắm mắt lối vào rừng nhà, dọn bãi gần đồng đội khi rừng địch mất dấu.",
    "bị gank hoặc phản gank, thiếu tầm nhìn": "Trước khi gank, xem rừng địch lần cuối ở đâu và cắm mắt bụi gần lane.",
    "lặn trụ hỏng": "Chỉ lặn trụ khi có lính trong trụ và đồng đội đỡ đòn trụ trước.",
    "bị 2 người ép": "Địch 2 người ở lane thì lùi về trụ, chỉ trao đổi khi có đồng đội bên cạnh.",
    "thua đổi chiêu tay đôi": "Đánh tay đôi khi hơn cấp hoặc hơn đồ, không thì kéo về gần đồng đội.",
}

# ponytail: live API names champion kills "ChampionKill"; "Kill" kept for older mocks
KILL_EVENTS = {"Kill", "ChampionKill"}
# first poll later than this = coach attached mid-game: replay history silently
CATCHUP_MIN_T = 60.0
OBJ_VI = {"DragonKill": "Rồng", "BaronKill": "Baron", "HeraldKill": "Sứ Giả", "HordeKill": "Bọ Hư Không"}
LANE_VI = {"TOP": "đường trên", "MIDDLE": "đường giữa", "BOTTOM": "đường dưới", "UTILITY": "đường dưới"}
LANE_SIDE = {"TOP": "top", "BOTTOM": "bot", "UTILITY": "bot"}  # mid has no side

# ponytail: Riot Live Client API uses a self-signed local cert on 127.0.0.1:2999
_SSL_CTX = ssl.create_default_context()
_SSL_CTX.check_hostname = False
_SSL_CTX.verify_mode = ssl.CERT_NONE

_TTS_QUEUE: queue.Queue[tuple[float, str]] = queue.Queue(maxsize=2)
_TTS_STARTED = False
# ponytail: edge-tts is a cloud call (1.5-13s, retries, 403 handshakes); local VieNeu
# daemon answers in ~1.5s offline. Edge stays as fallback when the venv is absent.
_TTS_DAEMON: subprocess.Popen | None = None
_TTS_CACHE = Path(tempfile.gettempdir()) / "lol_coach_tts_cache"


def _start_local_daemon() -> subprocess.Popen | None:
    global _TTS_DAEMON
    if _TTS_DAEMON and _TTS_DAEMON.poll() is None:
        return _TTS_DAEMON
    here = Path(sys.executable).resolve().parent if getattr(sys, "frozen", False) else Path(__file__).resolve().parent
    py = here / ".venv" / "Scripts" / "python.exe"
    if not py.exists():
        print(f"[TTS] khong co venv: {py}", flush=True)
        _TTS_DAEMON = None
        return None
    proc = subprocess.Popen(
        [str(py), str(here / "tts_daemon.py")],
        stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        text=True, encoding="utf-8", bufsize=1,
        creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
    )
    assert proc.stdin and proc.stdout
    ready = [""]

    def _wait() -> None:
        ready[0] = (proc.stdout.readline() or "").strip()
    th = threading.Thread(target=_wait, daemon=True)
    th.start()
    th.join(180)  # first run also downloads the model
    if ready[0] != "ready":
        print(f"[TTS] daemon khong ready sau 180s: {ready[0]!r}", flush=True)
        proc.kill()
        _TTS_DAEMON = None
        return None
    _TTS_DAEMON = proc
    return proc


def _synth_local(text: str, cache_hit: Path | None = None) -> Path | None:
    """Render text to a wav with the local daemon; None when unavailable."""
    if cache_hit and cache_hit.exists():
        return cache_hit
    proc = _start_local_daemon()
    if not proc:
        return None
    out = _TTS_CACHE / (hashlib.sha1(text.encode("utf-8")).hexdigest() + ".wav")
    out.parent.mkdir(parents=True, exist_ok=True)
    try:
        proc.stdin.write(json.dumps({"text": text, "out": str(out)}) + "\n")
        proc.stdin.flush()
        line = (proc.stdout.readline() or "").strip()
    except (OSError, ValueError):
        return None
    if not line.startswith("ok"):
        print(f"[TTS] daemon tra ve: {line!r}", flush=True)
        return None
    return out


def _synth_edge(text: str, mp3: Path) -> Path | None:
    last: Exception | None = None
    for attempt in range(4):  # ponytail: edge-tts tra NoAudioReceived tung luc (rc=1, mp3 0 byte) -> thu lai
        if attempt:
            time.sleep(0.5 * 2 ** (attempt - 1))
        try:
            subprocess.run(
                [EDGE_TTS, "--voice", VOICE, "--rate=+15%", "--text", text, "--write-media", str(mp3)],
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                check=True,
                creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
            )
        except subprocess.CalledProcessError as exc:
            last = exc  # rc=1 cung phai retry, khong chi mp3 rong
            continue
        if mp3.exists() and mp3.stat().st_size > 0:
            return mp3
        last = subprocess.CalledProcessError(1, EDGE_TTS, stderr="mp3 rong")
    print(f"[TTS LỖI] edge-tts: {last}", flush=True)
    return None


def _tts_worker() -> None:
    while True:
        queued_at, text = _TTS_QUEUE.get()
        t_synth_start = time.time()
        mp3 = Path(tempfile.gettempdir()) / f"lol_coach_{time.time_ns()}.mp3"
        cached = _TTS_CACHE / (hashlib.sha1(text.encode("utf-8")).hexdigest() + ".wav")
        try:
            audio = _synth_local(text, cached) or _synth_edge(text, mp3)
            if not audio:
                print("[TTS LỖI] không đọc được câu vừa rồi (daemon + edge-tts đều lỗi)", flush=True)
                continue
            t_play_start = time.time()
            subprocess.run(
                ["ffplay", "-nodisp", "-autoexit", "-loglevel", "quiet", str(audio)],
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
            )
            # ponytail: real end-to-end numbers, no guessing; drop this line once latency is settled
            print(
                f"[TTS] wait={t_synth_start - queued_at:.2f}s synth={t_play_start - t_synth_start:.2f}s "
                f"play={time.time() - t_play_start:.2f}s",
                flush=True,
            )
        except (OSError, subprocess.CalledProcessError) as exc:
            # ponytail: silent per-callout TTS failure hid a dead engine for a whole session
            print(f"[TTS LỖI] {exc.__class__.__name__}: {exc}", flush=True)
        finally:
            mp3.unlink(missing_ok=True)
            _TTS_QUEUE.task_done()


def speak(text: str) -> None:
    global _TTS_STARTED
    print(f"[COACH] {time.strftime('%H:%M:%S')} {text}", flush=True)
    if not _TTS_STARTED:
        threading.Thread(target=_tts_worker, daemon=True).start()
        _TTS_STARTED = True
    try:
        _TTS_QUEUE.put_nowait((time.time(), text))
    except queue.Full:
        # ponytail: drop the oldest callout instead of speaking stale advice 3 fights late;
        # raise maxsize if a role ever needs to hear every line.
        _TTS_QUEUE.get_nowait()
        _TTS_QUEUE.task_done()
        _TTS_QUEUE.put_nowait((time.time(), text))


def fetch_game_data() -> dict | None:
    try:
        with urllib.request.urlopen(API_URL, context=_SSL_CTX, timeout=2) as resp:
            return json.loads(resp.read().decode("utf-8"))
    # ponytail: game closes the socket at match end -> RemoteDisconnected, not URLError; poll loop must never die
    except (OSError, ValueError, http.client.HTTPException):
        return None


# ponytail: compact dict covers common champs; unknown champs fall back to team-comp rules
CHAMP_SELF_TIPS = {
    "Ahri": "Đánh Ahri: giữ E ngắt lao vào, đẩy lính rồi đảo gank.",
    "Yasuo": "Đánh Yasuo: tích lốc trước khi trade, dùng W chặn skill quan trọng.",
    "Yone": "Đánh Yone: dùng E cấu máu an toàn, đừng E quá sâu khi không có tầm nhìn.",
    "Zed": "Đánh Zed: cấu máu bằng W E Q, giữ W để thoát khi rừng địch gank.",
    "Lux": "Đánh Lux: giữ Q để tự bảo vệ, đừng spam Q hụt rồi bị lao vào.",
    "Jinx": "Đánh Jinx: giữ vị trí ngoài rìa combat, đặt E chặn đường lao vào.",
    "KaiSa": "Đánh KaiSa: ưu tiên Giày Tốc Độ để tiến hoá E sớm, chỉ R khi chắc chắn dứt điểm được.",
    "Ezreal": "Đánh Ezreal: giày hút máu được vì nội tại đã có tốc đánh, xen kẽ đánh thường giữa các Q, giữ E né chiêu khống chế.",
    "Caitlyn": "Đánh Caitlyn: tận dụng tầm xa ép lính dưới trụ, đặt bẫy sau trụ địch.",
    "LeeSin": "Đánh Lee Sin: ép giao tranh sớm trước phút 15, tìm góc đá chủ lực.",
    "Darius": "Đánh Darius: kéo E khi địch định bỏ chạy, tích đủ 5 nội tại mới R.",
    "Garen": "Đánh Garen: trade ngắn bằng Q E rồi lùi hồi máu, canh R kết liễu.",
    "Aatrox": "Đánh Aatrox: giữ khoảng cách rìa Q1 Q2, dùng E chỉnh góc trúng ngọt.",
    "Jhin": "Đánh Jhin: tận dụng viên đạn thứ 4 cấu rỉa rồi lùi lại nạp đạn, đặt bẫy E ở bụi tránh gank, mở R từ xa khi team bắt được địch.",
}

CHAMP_ENEMY_TIPS = {
    "Zed": "Gặp Zed: giữ skill khống chế cho lúc Zed R ra sau lưng, lên Giáp Tay sớm.",
    "Yasuo": "Gặp Yasuo: đánh thường phá giáp nội tại trước khi dồn sát thương.",
    "Yone": "Gặp Yone: né Q3 lốc và cẩn thận tầm băng vào từ bóng E.",
    "Blitzcrank": "Gặp Blitzcrank: luôn đứng sau lính, mất lính còn hơn dính Q.",
    "Thresh": "Gặp Thresh: giữ lính che góc Q, cẩn thận đèn lồng gọi rừng.",
    "Morgana": "Gặp Morgana: né Q trói 3 giây, nhớ khiên đen E chặn khống chế.",
    "Fizz": "Gặp Fizz: đừng đứng gần khi Fizz còn E, lên Đồng Hồ Cát sớm.",
    "Akali": "Gặp Akali: tránh đánh nhau trong bom khói W, lên Máy Quét.",
    "Katarina": "Gặp Katarina: tránh đứng gần dao rơi dưới đất, giữ khống chế ngắt R.",
    "Darius": "Gặp Darius: đánh ngắn rồi rút, tuyệt đối không để tích đủ 5 cộng dồn.",
    "Draven": "Gặp Draven: đừng trade tay đôi đầu game, gọi rừng ép mất rìu.",
    "Evelynn": "Gặp Evelynn: cắm mắt kiểm soát ở bãi quái rừng thay vì bụi sông.",
    "Shaco": "Gặp Shaco: cắm mắt bãi đầu để biết hướng khởi đầu, đừng dọn rừng một mình khi máu thấp.",
    "Nidalee": "Gặp Nidalee: đừng để bị cướp bãi đầu game, gọi đường gần hỗ trợ khi Nidalee xâm lấn.",
    "Kindred": "Gặp Kindred: giữ bãi có dấu ấn, cắm mắt chỗ đó và chờ Kindred tới để bắt.",
    "Graves": "Gặp Graves: đừng giao tranh rừng 1v1 đầu game, Graves dọn nhanh và cướp bãi rất mạnh.",
}

# ponytail: jungle-only openers; looked up before CHAMP_SELF_TIPS when my_pos == JUNGLE
JUNGLE_SELF_TIPS = {
    "LeeSin": "Rừng Lee Sin: mạnh nhất đầu game, gank cấp 3 hoặc xâm lấn sớm, hết nhịp thì chuyển sang tìm góc đá chủ lực.",
    "Graves": "Rừng Graves: dọn nhanh, cướp bãi địch khi biết vị trí rừng địch, nạp đạn trước mỗi lần vào gank.",
    "Kayn": "Rừng Kayn: farm nhanh để có dạng, đánh tướng cận chiến thì chọn Đỏ, nhiều tướng xa thì chọn Xanh.",
    "Elise": "Rừng Elise: gank cấp 3 bằng kén E, giữ dạng nhện đánh bãi để hồi máu, mạnh nhất trước phút 15.",
    "Viego": "Rừng Viego: vào giao tranh sau khi có mạng đầu để nhập xác reset, đừng mở giao tranh khi một mình.",
    "Khazix": "Rừng Kha'Zix: săn mục tiêu đứng lẻ, ưu tiên tiến hoá Q hoặc R, tránh giao tranh trước đám đông.",
    "Nidalee": "Rừng Nidalee: dọn bãi bằng dạng báo để giữ tốc độ, cấu Q từ xa trước khi gank, cướp bãi địch thường xuyên.",
    "Amumu": "Rừng Amumu: dọn rừng chậm đầu game, gank sau cấp 6 bằng R, luôn đi cùng team trước mục tiêu.",
    "Warwick": "Rừng Warwick: gank cấp 3 rất mạnh, đuổi theo đường máu thấp, R khống chế mục tiêu cho đồng đội.",
    "MasterYi": "Rừng Master Yi: farm ổn định tới hai món, chỉ vào giao tranh sau khi địch đã dùng khống chế.",
}

HEALERS = {"Aatrox", "Soraka", "DrMundo", "Vladimir", "Sylas", "Warwick", "Swain", "Briar", "Yuumi", "Zac"}
TANKS = {"Malphite", "Rammus", "Ornn", "KSante", "Leona", "Nautilus", "Alistar", "Braum", "Maokai", "Sejuani", "Sion", "TahmKench"}


# ponytail: LCU (client) API for champ select; no game memory, same source Blitz/Porofessor read
LCU_LOCKFILES = [
    Path(r"F:\Games\Riot Games\League of Legends\lockfile"),
    Path(r"C:\Riot Games\League of Legends\lockfile"),
    Path(r"D:\Riot Games\League of Legends\lockfile"),
]
_CHAMP_NAMES: dict[int, str] = {}


def _lcu_get(path: str, port: str, pwd: str) -> object | None:
    req = urllib.request.Request(f"https://127.0.0.1:{port}{path}")
    req.add_header("Authorization", "Basic " + base64.b64encode(f"riot:{pwd}".encode()).decode())
    try:
        with urllib.request.urlopen(req, context=_SSL_CTX, timeout=2) as resp:
            return json.loads(resp.read().decode("utf-8"))
    except (urllib.error.URLError, TimeoutError, json.JSONDecodeError, OSError):
        return None


def _norm(name: str) -> str:
    return "".join(ch for ch in name if ch.isalnum())


def _champ_tip(table: dict[str, str], name: str) -> str | None:
    # ponytail: live API gives display names ("Lee Sin", "Kha'Zix"); match keys loosely
    key = _norm(name).lower()
    return next((v for k, v in table.items() if _norm(k).lower() == key), None) if key else None


def _player_by_name(name: str | None, players: list[dict]) -> dict | None:
    if not name:
        return None
    for p in players:
        rid = p.get("riotId") or ""
        if name in (rid, p.get("summonerName"), p.get("riotIdGameName"), rid.split("#")[0] if rid else None):
            return p
    return None


def _side_of(name: str | None, players: list[dict], my_team: str) -> str | None:
    p = _player_by_name(name, players)
    if not p:
        return None
    return "mine" if p.get("team") == my_team else "theirs"


def _mmss(sec: float) -> str:
    return f"{int(sec) // 60}:{int(sec) % 60:02d}"


_TANKS_N = {_norm(n) for n in TANKS}
_HEALERS_N = {_norm(n) for n in HEALERS}
_WRITE_STATUS = True  # self-test turns this off so it never touches the live coach's file


def mode_supported(data: dict) -> bool:
    gd = data.get("gameData", {})
    # mocks and very old clients omit these fields: treat missing as Summoner's Rift
    return (gd.get("gameMode") or "CLASSIC") in SUPPORTED_MODES and int(gd.get("mapNumber") or SR_MAP) == SR_MAP


def _map_side(xy: tuple[int, int]) -> str:
    # mid lane is the (0,0)-(15000,15000) diagonal: above it is the top-lane half
    return "top" if xy[1] > xy[0] else "bot"


def _jg_meta(champ: str) -> tuple | None:
    key = _norm(champ).lower()
    return next((v for k, v in JUNGLE_META.items() if _norm(k).lower() == key), None) if key else None


def predict_path(champ: str, team: str) -> dict:
    """Meta-based first-clear prediction for one jungler on one side. Heuristic, not fact."""
    meta = _jg_meta(champ)
    known = meta is not None
    if meta is None:
        meta = ("tank" if _norm(champ) in _TANKS_N else "fighter", "full", "red", True, "end", "medium")
    style, plan, start, scuttle, gank, speed = meta
    order = ROUTE_ORDERS[(plan, start)]
    pos = CAMP_POS.get(team, CAMP_POS["ORDER"])
    per = CLEAR_SEC[speed]
    timeline: list[tuple[float, float, str, str]] = [(0.0, CAMP_SPAWN, f"đường tới bãi {CAMP_VI[order[0]]}", _map_side(pos[order[0]]))]
    at = CAMP_SPAWN
    for c in order:
        timeline.append((at, at + per, f"bãi {CAMP_VI[c]}", _map_side(pos[c])))
        at += per
    clear_end = at
    end_side = _map_side(pos[order[-1]])
    gank_side = gank if gank in ("top", "mid", "bot") else end_side
    gank_lane = {"top": "đường trên", "mid": "đường giữa", "bot": "đường dưới"}[gank_side]
    gank_win = (clear_end, clear_end + 45.0)
    after = max(gank_win[1], SCUTTLE_SPAWN + 15.0) if scuttle else gank_win[1]
    timeline.append((clear_end, after, f"khu Cua hoặc cửa gank {gank_lane}" if scuttle else f"cửa gank {gank_lane}", gank_side))
    timeline.append((after, after + 40.0, "căn cứ (biến về)", ""))
    return {
        "champ": champ, "team": team, "known": known, "style": style, "plan": plan, "start": start,
        "order": order, "scuttle": scuttle, "speed": speed, "timeline": timeline, "clear_end": clear_end,
        "end_side": end_side, "gank_win": gank_win, "gank_lane": gank_lane, "gank_side": gank_side,
        "per_camp": per,
    }


def where_at(pred: dict, t: float) -> tuple[str, str]:
    for a, b, place, side in pred["timeline"]:
        if a <= t < b:
            return place, side
    return "", ""


def route_text(pred: dict) -> str:
    camps = ", ".join(CAMP_VI[c] for c in pred["order"])
    head = "dọn đủ 6 bãi" if pred["plan"] == "full" else "3 bãi"
    return f"{head}: {camps}" + (", rồi Cua" if pred["scuttle"] else "")


class EnemyJungle:
    """Last known location of the enemy jungler, inferred from events and CS only.
    The Live Client API has no positions: everything here is inference, never real tracking."""

    def __init__(self) -> None:
        self.player: dict | None = None
        self.pred: dict | None = None
        self.meta_conf = 3
        self.last: tuple[float, str, str, str, str] | None = None  # (t, where, side, confidence, source)
        self.confirmed: tuple[float, str, str] | None = None  # last event-based sighting
        self.prev_cs: int | None = None
        self.cs_rise_t = 0.0
        self.stall_said = False
        self.prev_dead: bool | None = None
        self.last_contra_t = -999.0

    @property
    def champ(self) -> str:
        return (self.player or {}).get("championName", "")

    def bind(self, p: dict) -> None:
        self.player = p
        if self.pred is None:
            self.pred = predict_path(p.get("championName", ""), p.get("team", ""))

    def contradict(self, ts: float) -> None:
        if ts - self.last_contra_t >= 20:
            self.last_contra_t = ts
            self.meta_conf = max(1, self.meta_conf - 1)

    def record(self, ts: float, where: str, side: str, conf: str, source: str) -> bool:
        if conf == CONF_SURE:
            if self.confirmed and ts < self.confirmed[0]:
                return False
            if self.pred and ts < self.pred["gank_win"][1]:
                _, exp_side = where_at(self.pred, ts)
                in_lane = where.startswith(("đường", "trụ"))
                if (exp_side and side in ("top", "bot") and side != exp_side) or (in_lane and ts < self.pred["clear_end"] - 10):
                    self.contradict(ts)
            self.confirmed = (ts, where, side)
            if not self.last or self.last[3] != CONF_SURE or ts >= self.last[0]:
                self.last = (ts, where, side, conf, source)
            return True
        # weak evidence never hides a fresh confirmed sighting
        if self.last and (ts < self.last[0] or (self.last[3] == CONF_SURE and ts - self.last[0] < 20)):
            return False
        self.last = (ts, where, side, conf, source)
        return True

    def observe(self, t: float, p: dict) -> list[tuple[str, int]]:
        out: list[tuple[str, int]] = []
        dead = bool(p.get("isDead"))
        cs = int(p.get("scores", {}).get("creepScore", 0))
        if self.prev_dead and not dead:
            self.record(t, "căn cứ/gần suối", "", "khá chắc", "respawn")
            self.cs_rise_t, self.stall_said = t, False
            out.append(("respawn", 0))
        if self.prev_cs is None or dead:
            self.cs_rise_t = t
        elif cs > self.prev_cs:
            self.cs_rise_t, self.stall_said = t, False
            self.record(t, "đang farm rừng, chưa rõ phía", "", "thấp", "cs")
        elif t >= CAMP_SPAWN + 60:
            stall = t - self.cs_rise_t
            if stall >= (JG_STALL_EARLY if t < 600 else JG_STALL_LATE) and not self.stall_said:
                self.stall_said = True
                self.record(t, f"có thể đang ở một đường (CS đứng {int(stall)} giây)", "", "thấp", "stall")
                if self.pred and t < self.pred["clear_end"]:
                    self.contradict(t)
                out.append(("stall", int(stall)))
        # CS far behind the predicted clear = not following the meta path (invade, leash, early gank)
        if self.pred and not dead and CAMP_SPAWN + 2 * self.pred["per_camp"] <= t <= self.pred["clear_end"] + 15:
            done = sum(1 for _a, b, _p, _s in self.pred["timeline"][1:len(self.pred["order"]) + 1] if b <= t)
            if done >= 2 and cs < 0.5 * done * FULL_CLEAR_CS / 6:
                self.contradict(t)
        self.prev_cs, self.prev_dead = cs, dead
        return out

    def answer(self, t: float) -> tuple[str, int | None, str]:
        """(where, seconds_ago, confidence) for the enemy jungler. Inference only."""
        if not self.last:
            place = where_at(self.pred, t)[0] if self.pred else ""
            if place:
                return f"chưa lộ; dự đoán theo meta: {place}", None, CONF_VI[self.meta_conf]
            return "chưa lộ lần nào", None, "không có"
        ts, where, _, conf, source = self.last
        ago = int(t - ts)
        if source == "respawn" and ago > 25:
            where, conf = "đã rời căn cứ, chưa rõ phía", "thấp"
        elif conf == CONF_SURE and ago > 90:
            conf = "thấp, tin cũ"
        return where, ago, conf

    def meta_now(self, t: float) -> str:
        if self.confirmed and t - self.confirmed[0] <= 90:
            ts, where, side = self.confirmed
            back = f", rồi khả năng quay về dọn rừng {SIDE_VI[side]}" if side in SIDE_VI else ""
            return f"neo theo lần lộ ở {where} lúc {_mmss(ts)}{back}"
        if not self.pred:
            return ""
        place, side = where_at(self.pred, t)
        if not place:
            return ""
        where = f"{place} {SIDE_VI[side]}" if side in SIDE_VI else place
        return f"lúc này có thể đang ở {where}, kết thúc vòng đầu {SIDE_VI[self.pred['end_side']]}"

    def status_line(self, t: float) -> str:
        if not self.player:
            return "Chưa có dữ liệu rừng địch."
        where, ago, conf = self.answer(t)
        s = self.player.get("scores", {})
        line = f"Rừng địch {self.champ}: {where}"
        if ago is not None:
            line += f", {ago} giây trước"
        line += f" (độ tin {conf}), {s.get('kills', 0)}/{s.get('deaths', 0)}/{s.get('assists', 0)}, cấp {self.player.get('level', 1)}."
        mn = self.meta_now(t) if self.last else ""
        if mn:
            line += f" Dự đoán theo meta (độ tin {CONF_VI[self.meta_conf]}): {mn}."
        return line


def pick_advice(enemy_names: list[str], role: str = "", habits: set[str] | None = None) -> str | None:
    raw = [n for n in enemy_names if n]
    if not raw:
        return None
    tanks = [n for n in raw if _norm(n) in _TANKS_N]
    healers = [n for n in raw if _norm(n) in _HEALERS_N]
    tips: list[str] = []
    if len(tanks) >= 2:
        if role == "UTILITY":
            tips.append("địch nhiều tank: cầm engage/tank (Nautilus, Leona) hoặc mage sát thương theo phần trăm máu (Brand, Zyra)")
        else:
            tips.append("địch nhiều tank, ưu tiên sát thương theo phần trăm máu (Vayne, Fiora, Gwen)")
    if healers:
        tips.append(f"địch có hồi máu ({', '.join(healers[:2])}), chọn tướng có Giảm hồi máu hoặc lên Giảm hồi máu sớm")
    if len(enemy_names) >= 4 and not tanks:
        if role == "UTILITY":
            tips.append("địch toàn tướng mỏng: cầm mage support dồn sát thương (Brand, Zyra, Lux) hoặc engage (Nautilus, Leona); đừng pick sát thủ, support thiếu vàng")
        else:
            tips.append("địch toàn tướng mỏng, chọn sát thủ hoặc tướng dồn sát thương nhanh")
    # the habit comes from the last 10 logs; support never farms, so it only applies to farming roles
    if habits and "mid_cs_drop" in habits and role != "UTILITY":
        tips.append("bạn tụt lính sau phút 15 ở các ván gần đây — ưu tiên tướng đẩy lính nhanh, đừng rời lane khi lính còn")
    if not tips:
        tips.append("chưa lộ rõ đội hình, giữ tướng tủ thay vì pick lạ")
    return "Chọn tướng: " + "; ".join(tips) + "."


def champ_select_tip(habits: set[str] | None = None) -> str | None:
    for lockfile in LCU_LOCKFILES:
        try:
            parts = lockfile.read_text(encoding="utf-8").strip().split(":")
        except OSError:
            continue
        if len(parts) < 5:
            continue
        port, pwd = parts[2], parts[3]
        session = _lcu_get("/lol-champ-select/v1/session", port, pwd)
        if not isinstance(session, dict):
            continue
        global _CHAMP_NAMES
        if not _CHAMP_NAMES:
            summary = _lcu_get("/lol-game-data/assets/v1/champion-summary.json", port, pwd)
            if isinstance(summary, list):
                _CHAMP_NAMES = {int(c["id"]): c["name"] for c in summary if isinstance(c.get("id"), int) and c.get("name")}
        names = [_CHAMP_NAMES.get(int(c.get("championId") or 0), "") for c in session.get("theirTeam", [])]
        cell = session.get("localPlayerCellId")
        role = next((str(c.get("assignedPosition") or "") for c in session.get("myTeam", []) if c.get("cellId") == cell), "")
        return pick_advice([n for n in names if n], role=role.upper(), habits=habits)
    return None


def load_bad_habits() -> set[str]:
    habits: set[str] = set()
    if not LOG_DIR.exists():
        return habits
    # ponytail: scan last 10 match JSONs with stdlib; swap to SQLite if logs > 500
    for p in sorted(LOG_DIR.glob("match_*.json"))[-10:]:
        try:
            snaps = json.loads(p.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError):
            continue
        if not snaps:
            continue
        last = snaps[-1]
        if last["t"] >= 1200 and (last.get("kills", 0) + last.get("assists", 0)) < 8:
            habits.add("low_kp")
        cs15 = next((s["cs"] for s in snaps if s["t"] >= 900), None)
        cs20 = next((s["cs"] for s in snaps if s["t"] >= 1200), None)
        if cs15 is not None and cs20 is not None and (cs20 - cs15) < 25:
            habits.add("mid_cs_drop")
        prev_d, mid_deaths = 0, 0
        for s in snaps:
            if s["deaths"] > prev_d:
                prev_d = s["deaths"]
                if 720 <= s["t"] <= 1200:
                    mid_deaths += 1
        if mid_deaths >= 2:
            habits.add("mid_death_cluster")
    return habits


class Coach:
    def __init__(self, habits: set[str] | None = None) -> None:
        self.habits = habits if habits is not None else load_bad_habits()
        self.announced_matchup = False
        self.announced_phases: set[str] = set()
        self.last_gold_warn = -999.0
        self.last_cs_check = 0
        self.last_dragon_warn = -999.0
        self.last_baron_warn = -999.0
        self.last_num_adv_warn = -999.0
        self.last_ward_warn = -999.0
        self.last_lvl_warn = -999.0
        self.last_deny_warn = -999.0
        self.cs_gap = 0
        self.cs_gap_time = 0.0
        self.last_item_warn = -999.0
        self.last_fight_ping = -999.0
        self.warned_items: set[str] = set()
        self.last_kp = 0
        self.last_kp_time = 0.0
        self.last_macro_tick = 0
        self.last_macro_q = -999.0
        self.last_adc_warn = -999.0
        self.seen_events: set[int] = set()
        self.warned_fed: set[str] = set()
        self.death_times: list[float] = []
        self.objective_lost_while_dead = 0
        self.prev_deaths = 0
        # attach state: first poll of a game already in progress is replayed silently
        self.attached = False
        self.catching_up = False
        self.upcoming: list[tuple[str, float]] = []
        self.objs_up: list[str] = []
        self.snapshots: list[dict] = []
        # jungle state: objectives per side (for summary), last sighting of enemy jungler
        self.obj_taken: dict[str, dict[str, int]] = {"mine": {}, "theirs": {}}
        self.enemy_jg_seen: tuple[float, str] | None = None
        self.last_gank_call = -999.0
        self.last_grub_call = -999.0
        # back timing / gank follow-up / farm routine
        self.last_back_t = 0.0
        self.prev_gold: float | None = None
        self.last_hp_warn = -999.0
        self.gank_pending: tuple[float, int, str] | None = None
        self.last_farm_route = -999.0
        self.ejg = EnemyJungle()
        self.my_pred: dict | None = None
        self.last_stale_warn = -999.0
        self.last_ejg_stall_warn = -999.0
        self.last_lane_stall = -999.0
        self.last_own_stall = -999.0
        self.last_minimap = -999.0
        self.last_trinket = -999.0
        self.last_low_talk = -999.0
        self.last_any_tip = -999.0
        self.own_cs_rise: tuple[int, float] | None = None
        self.ward_rise: tuple[float, float] | None = None
        self.lane_cs: dict[str, tuple[int, float, bool]] = {}
        self.death_causes: dict[str, int] = {}
        self.death_log: list[tuple[float, str]] = []
        self.behind_tip_said = False
        self.early_death_said = False
        self.sup_mark: tuple[int, float] | None = None
        self.adc_mark: tuple[int, float] | None = None
        self.last_roam_warn = -999.0
        self.mode_off_printed = False
        self.last_t = 0.0

    def step(self, data: dict) -> list[str]:
        if not mode_supported(data):
            if not self.mode_off_printed:
                self.mode_off_printed = True
                gd = data.get("gameData", {})
                print(f"[COACH] Chế độ {gd.get('gameMode', '?')} (bản đồ {gd.get('mapNumber', '?')}): tắt coach, chỉ hỗ trợ Summoner's Rift.", flush=True)
            return []
        if not self.attached:
            self.attached = True
            t0 = float(data.get("gameData", {}).get("gameTime", 0.0))
            if t0 >= CATCHUP_MIN_T:
                return self._catch_up(data, t0)
        return self._step(data)

    def _catch_up(self, data: dict, t: float) -> list[str]:
        # ponytail: started mid-game -> run one normal step with speech discarded so every
        # past event, passed phase, cooldown and objective count is marked; say only what is ahead
        active = data.get("activePlayer", {})
        me_id = active.get("riotId") or active.get("summonerName")
        me = next((p for p in data.get("allPlayers", []) if (p.get("riotId") or p.get("summonerName")) == me_id), None)
        if me:
            # past deaths are not a death streak and have no known time
            self.prev_deaths = int(me.get("scores", {}).get("deaths", 0))
        self.last_back_t = t  # unknown when they last recalled; never claim "out N minutes" from history
        self.catching_up = True
        try:
            self._step(data)
        finally:
            self.catching_up = False
        line = f"Đã kết nối, trận đang ở phút {int(t // 60)}."
        ahead = sorted((at, name) for name, at in self.upcoming if at > t)
        if self.objs_up:
            line += f" {self.objs_up[0]} đang có trên bản đồ."
        elif ahead:
            line += f" {ahead[0][1]} ra lúc {_mmss(ahead[0][0])}."
        return [line]

    def _step(self, data: dict) -> list[str]:
        tips: list[str] = []
        t = float(data.get("gameData", {}).get("gameTime", 0.0))
        if t < 5:
            return tips

        active = data.get("activePlayer", {})
        me_id = active.get("riotId") or active.get("summonerName")
        gold = float(active.get("currentGold", 0.0))

        players = data.get("allPlayers", [])
        me = next(
            (p for p in players if (p.get("riotId") or p.get("summonerName")) == me_id),
            None,
        )
        if not me:
            return tips

        my_team = me.get("team")
        my_champ = me.get("championName", "")
        my_pos = me.get("position", "")
        is_support = my_pos == "UTILITY"
        is_jungle = my_pos == "JUNGLE"

        if not self.announced_matchup:
            self.announced_matchup = True
            enemies = [p for p in players if p.get("team") != my_team]
            lane_opp = next((e for e in enemies if my_pos and e.get("position") == my_pos), None)
            self_tip = (is_jungle and _champ_tip(JUNGLE_SELF_TIPS, my_champ)) or _champ_tip(CHAMP_SELF_TIPS, my_champ)
            if self_tip:
                tips.append(self_tip)
            if is_jungle:
                tips.append(JG_STYLE_TIPS[predict_path(my_champ, my_team or "ORDER")["style"]])
            opp_tip = _champ_tip(CHAMP_ENEMY_TIPS, lane_opp.get("championName", "")) if lane_opp else None
            if opp_tip:
                tips.append(opp_tip)
            heal_cnt = sum(1 for e in enemies if e.get("championName") in HEALERS)
            if heal_cnt >= 2:
                tips.append("Địch có nhiều hồi máu, nhớ lên Giảm Hồi Máu sớm.")
            tank_cnt = sum(1 for e in enemies if e.get("championName") in TANKS)
            if tank_cnt >= 2:
                tips.append("Địch nhiều chống chịu, nhớ lên Xuyên Giáp từ món thứ ba.")

        if t < 30:
            return tips
        self.last_t = t
        # low-priority lines (farm tips, reminders, tracker staleness): (text, one-shot key, cooldown attr).
        # At most one is spoken, only in a step where nothing more important was said.
        low: list[tuple[str, str | None, str | None]] = []
        enemies = [p for p in players if p.get("team") != my_team]
        ej = next((p for p in enemies if p.get("position") == "JUNGLE"), None)
        if ej is None and not any(p.get("position") == "JUNGLE" for p in enemies):
            # no positions reported: fall back to the champion table
            ej = next((p for p in enemies if not p.get("position") and _jg_meta(p.get("championName", ""))), None)
        ejg_events: list[tuple[str, int]] = []
        if ej:
            self.ejg.bind(ej)
            ejg_events = self.ejg.observe(t, ej)
        if is_jungle and self.my_pred is None:
            self.my_pred = predict_path(my_champ, my_team or "ORDER")

        # Phase macro coaching (Opening Vision / Level 3 Gank / Early / Mid / Late)
        if t >= 30 and "macro_lesson" not in self.announced_phases:
            self.announced_phases.add("macro_lesson")
            tips.append("Khái niệm macro: " + random.choice(JUNGLE_MACRO_LESSONS if is_jungle else MACRO_LESSONS))
        if t >= 30 and "vision_0" not in self.announced_phases:
            self.announced_phases.add("vision_0")
            if is_jungle:
                tips.append("Mở màn: chọn hướng dọn rừng kết thúc ở phía đường có lợi thế để gank cấp 3, nhờ đường gần hỗ trợ bãi đầu.")
            else:
                tips.append("Mở màn: cắm mắt bụi sông hoặc bãi chim địch trước 1 phút 20 để dò hướng rừng địch.")
        if is_jungle:
            if t >= 60 and "jg_smite" not in self.announced_phases:
                self.announced_phases.add("jg_smite")
                tips.append(
                    "Trừng Phạt: dùng cho quái lớn để giữ nhịp, nhưng luôn giữ một lượt khi gần Rồng, Sứ Giả hoặc Baron."
                    f" Đầu game có {SMITE_CHARGES} lượt, mỗi lượt hồi {int(SMITE_RECHARGE)} giây: dùng một lượt ở bãi thứ hai để giữ máu."
                )
            if t >= 30 and "jg_route" not in self.announced_phases and self.my_pred:
                self.announced_phases.add("jg_route")
                mp = self.my_pred
                line = (
                    f"Bạn là {TEAM_VI.get(my_team, 'phe xanh')}, {my_champ}, lộ trình gợi ý {route_text(mp)}."
                    f" Dự kiến xong vòng đầu khoảng {_mmss(mp['clear_end'])} {SIDE_VI[mp['end_side']]}, cửa gank đầu ở {mp['gank_lane']}."
                    " Muốn gank đường nào thì bắt đầu ở phía ngược lại, về nhà khi đủ khoảng 1300 tiền hoặc sau vòng đầu có 2 bùa."
                )
                if not mp["known"]:
                    line += " Chưa có dữ liệu riêng cho tướng này, dùng lộ trình chung."
                tips.append(line)
            if t >= 100 and "jg_invade" not in self.announced_phases and self.ejg.pred:
                self.announced_phases.add("jg_invade")
                ep = self.ejg.pred
                if t < 200:
                    last, first = ep["order"][-1], ep["order"][0]
                    last_t = ep["timeline"][len(ep["order"])][0]
                    first_back = CAMP_SPAWN + ep["per_camp"] + (BUFF_RESPAWN if first in ("red", "blue") else SMALL_CAMP_RESPAWN)
                    tips.append(
                        f"Dự đoán theo meta: bãi {CAMP_VI[last]} của địch dự kiến còn nguyên đến khoảng {_mmss(last_t)},"
                        f" bãi {CAMP_VI[first]} địch hồi lại khoảng {_mmss(first_back)}. Cướp được khi đường gần có ưu thế."
                    )
        if ej and self.ejg.pred and t >= 30 and "ejg_meta" not in self.announced_phases:
            self.announced_phases.add("ejg_meta")
            ep = self.ejg.pred
            if t <= 150:
                line = (
                    f"Dự đoán theo meta: rừng địch {ej.get('championName', '')} ({TEAM_VI.get(ej.get('team', ''), 'địch')})"
                    f" thường bắt đầu {CAMP_VI[ep['order'][0]]} rồi {CAMP_VI[ep['order'][1]]}, dự kiến kết thúc {SIDE_VI[ep['end_side']]},"
                    f" cửa gank đầu khoảng {_mmss(ep['gank_win'][0])} ở {ep['gank_lane']}."
                )
                if not ep["known"]:
                    line += " Chưa có dữ liệu riêng cho tướng này."
                tips.append(line)
        if is_jungle:
            if t >= 165 and "jg_lvl3" not in self.announced_phases:
                self.announced_phases.add("jg_lvl3")
                tips.append("Cấp 3 rồi, cửa gank đầu tiên: chọn đường có lính đẩy về phía đồng đội và đối thủ đẩy cao. Không có cơ hội thì đi ăn Cua.")
            if t >= SCUTTLE_SPAWN - 30 and "jg_scuttle" not in self.announced_phases:
                self.announced_phases.add("jg_scuttle")
                tips.append(f"Cua sông ra lúc {_mmss(SCUTTLE_SPAWN)}. Chỉ tranh Cua khi đường giữa và đường gần có ưu thế, thua người thì nhường.")
        elif t >= 180 and "gank_3" not in self.announced_phases:
            self.announced_phases.add("gank_3")
            tips.append("Phút 3 rồi, rừng địch sắp dọn xong vòng rừng đầu, giữ lính an toàn và cắm mắt sông.")
        if t >= 90 and "early" not in self.announced_phases:
            self.announced_phases.add("early")
            if is_jungle:
                tips.append("Đầu trận: dọn rừng từ trên xuống dưới (trừ khi đường trên đang bị đẩy cần cứu), đừng đứng chờ ở lane quá 15 giây, mỗi lần gank hỏng là mất một bãi.")
            elif my_pos == "BOTTOM":
                tips.append("Đầu trận: ưu tiên farm, giữ máu đổi chiêu cùng hỗ trợ, tận dụng cấp 2 sớm.")
            elif is_support:
                tips.append("Đầu trận: giữ lane cho ADC farm, đứng trước mặt ADC, chỉ cắm mắt khi đã đẩy lính xong.")
            else:
                tips.append("Đầu trận: tập trung last hit, không đẩy quá cao khi chưa thấy rừng địch.")
        elif t >= 840 and "mid" not in self.announced_phases:
            self.announced_phases.add("mid")
            if is_jungle:
                tips.append("Giữa trận: gom team quanh mục tiêu sắp ra, dọn bãi phía đó, không xâm lấn khi chưa thấy rừng địch.")
            elif is_support:
                tips.append("Giữa trận: giữ thế lính cho ADC — chỉ đẩy khi có mục tiêu, đừng phá lính bừa rồi để đường dâng.")
            elif my_pos == "BOTTOM":
                tips.append("Giữa trận: giữ thế lính (thả cho lính về gần trụ mình) thay vì đẩy bừa; chỉ đẩy nhanh khi có Rồng, trụ hoặc đảo cánh.")
            else:
                tips.append("Giữa trận: hết giáp trụ rồi, đẩy lính nhanh rồi di chuyển cùng rừng ăn mục tiêu.")
        elif t >= 1500 and "late" not in self.announced_phases:
            self.announced_phases.add("late")
            tips.append("Cuối trận: tuyệt đối không đi lẻ, bám sát team giữ vị trí quanh Baron.")

        # Targeted habit reminders from past match logs
        if t >= 720 and "mid_death_cluster" in self.habits and "habit_mid_death" not in self.announced_phases:
            self.announced_phases.add("habit_mid_death")
            tips.append("Cảnh báo thói quen cũ: bạn hay chết liên tiếp từ phút 12 đến 19. Cắm mắt sâu trước khi đẩy.")
        if t >= 900 and "mid_cs_drop" in self.habits and "habit_mid_cs" not in self.announced_phases:
            self.announced_phases.add("habit_mid_cs")
            tips.append("Cảnh báo thói quen cũ: từ phút 15 trở đi bạn hay tụt lính. Đẩy xong đợt lính giữa rồi mới di chuyển.")
        if t >= 840 and "low_kp" in self.habits and "habit_low_kp" not in self.announced_phases:
            self.announced_phases.add("habit_low_kp")
            tips.append("Cảnh báo thói quen cũ: bạn ít tham gia giao tranh. Giữa trận nhớ đi cùng team ăn mục tiêu.")

        scores = me.get("scores", {})
        deaths = int(scores.get("deaths", 0))
        cs = int(scores.get("creepScore", 0))
        kp = int(scores.get("kills", 0)) + int(scores.get("assists", 0))
        if kp > self.last_kp:
            self.last_kp = kp
            self.last_kp_time = t
        elif t >= 1080 and (t - self.last_kp_time >= 360):
            self.last_kp_time = t
            tips.append("6 phút rồi chưa tham gia giao tranh. Đẩy xong lính thì di chuyển ra cùng team.")
        ward_score = float(scores.get("wardScore", 0.0))
        my_level = int(me.get("level", 1))

        team_kills = sum(int(p.get("scores", {}).get("kills", 0)) for p in players if p.get("team") == my_team)
        team_deaths = sum(int(p.get("scores", {}).get("deaths", 0)) for p in players if p.get("team") == my_team)
        # ponytail: kill gap is the only "team is behind" signal the API gives; advice from group post (Chia Sẻ Cùng Thách Đấu, 18/11)
        if t >= 900 and not self.behind_tip_said and team_deaths - team_kills >= 6 and deaths <= 2:
            self.behind_tip_said = True
            tips.append("Trận này không cần thắng đường. Bạn đang chết ít, cứ giữ lính an toàn, không đẩy qua sông một mình, đợi địch sai rồi ăn mục tiêu.")
        self.snapshots.append(
            {"t": round(t), "gold": round(gold), "cs": cs, "deaths": deaths, "kills": scores.get("kills", 0), "assists": scores.get("assists", 0), "wardScore": round(ward_score, 1), "pos": my_pos, "teamKills": team_kills, "teamDeaths": team_deaths}
        )

        events = data.get("events", {}).get("Events", [])
        team_names = {p.get(k) for p in players if p.get("team") == my_team for k in ("riotId", "summonerName", "riotIdGameName") if p.get(k)}

        # 1. Death streak check
        if deaths > self.prev_deaths:
            self.death_times.append(t)
            self.prev_deaths = deaths
            self.last_back_t = t  # respawn = back in base with a shop
            self.own_cs_rise = (cs, t)
            traded = any(
                e.get("EventName") in KILL_EVENTS
                and float(e.get("EventTime") or 0) >= t - 25
                and e.get("KillerName") in team_names
                for e in events
            )
            if traded:
                tips.append("Vừa ăn mạng xong lại chết ngay. Giao tranh thắng thì lùi ra reset, đừng đứng lại ăn lính hay đuổi.")
            recent = [dt for dt in self.death_times if t - dt <= 180]
            if len(recent) >= 2:
                if is_jungle:
                    tips.append("Chết 2 mạng trong 3 phút rồi. Dừng xâm lấn, farm bãi nhà, chỉ gank khi có đồng đội theo.")
                else:
                    tips.append("Chết 2 mạng trong 3 phút rồi. Đánh chậm lại, ôm trụ farm.")
                tips.append("Vừa hồi sinh đừng chạy lại chỗ cũ. Hái rừng hoặc đẩy lane khác, chờ đồng đội.")
            early = [dt for dt in self.death_times if dt < 900]
            if len(early) >= 3 and not self.early_death_said and t < 1200:
                self.early_death_said = True
                tips.append(
                    f"Mạng thứ {len(early)} trước phút 15. Đổi cách chơi tới khi có món đầu:"
                    " chỉ farm dưới trụ, không đánh tay đôi, không đẩy qua sông."
                )

        # 2. Recall gold threshold (stronger call at 2000+ unspent gold)
        # a big gold drop while alive = shopped in base = a back
        if self.prev_gold is not None and gold < self.prev_gold - 400 and not me.get("isDead"):
            self.last_back_t = t
            self.own_cs_rise = (cs, t)
        self.prev_gold = gold
        if not me.get("isDead") and gold >= 2000 and (t - self.last_gold_warn >= 60):
            self.last_gold_warn = t
            tips.append(f"Đang ôm {int(gold)} vàng chưa tiêu. Biến về mua đồ ngay kẻo đánh nhau bị thua đồ.")
        elif not me.get("isDead") and gold >= 1300 and (t - self.last_gold_warn >= 90):
            self.last_gold_warn = t
            out = t - self.last_back_t
            if is_jungle and out >= JG_MAX_OUT:
                tips.append(f"Đã ở ngoài {int(out // 60)} phút, đang có {int(gold)} vàng. Dọn nốt bãi gần rồi biến về, ra lại đúng lúc bãi hồi.")
            elif is_jungle:
                tips.append(f"Đang có {int(gold)} vàng. Dọn nốt bãi gần rồi biến về, ra lại đúng lúc bãi hồi.")
            else:
                tips.append(f"Đang có {int(gold)} vàng. Tìm góc đẩy lính rồi biến về.")

        # 3. CS/min every 5 minutes (support: measure vision instead, CS is ADC's job)
        bucket = int(t // 300)
        if bucket >= 1 and bucket > self.last_cs_check:
            self.last_cs_check = bucket
            cs_min = cs / (t / 60.0)
            if is_support:
                vis_min = ward_score / (t / 60.0)
                if vis_min < 1.0:
                    tips.append(f"Tầm nhìn {vis_min:.1f} mỗi phút, còn thấp. Mỗi lần về mua 1 mắt kiểm soát, cắm sông và bụi sâu.")
            elif is_jungle:
                pass  # jungle pace uses the JG_CS_TARGETS checkpoints below
            elif cs_min < 6.0:
                tips.append(f"CS đang {cs_min:.1f} mỗi phút. Tập trung last hit.")

        # 4. Dragon timer; after a team reaches soul (4 elemental) the next one is Elder
        dragon_evs = [e for e in events if e.get("EventName") == "DragonKill"]
        drag_cnt = {"mine": 0, "theirs": 0}
        for e in dragon_evs:
            side = _side_of(e.get("KillerName"), players, my_team)
            if side and e.get("DragonType") != "Elder":
                drag_cnt[side] += 1
        soul = max(drag_cnt.values()) >= 4
        dragon_name = "Rồng Ngàn Tuổi" if soul else "Rồng"
        next_dragon = (float(dragon_evs[-1].get("EventTime") or 0) + (ELDER_RESPAWN if soul else DRAGON_RESPAWN)) if dragon_evs else DRAGON_FIRST
        time_to_dragon = next_dragon - t
        if 30 <= time_to_dragon <= 50 and (t - self.last_dragon_warn >= 60):
            self.last_dragon_warn = t
            tips.append(f"Còn {int(time_to_dragon)} giây ra {dragon_name}. Đẩy lính và cắm mắt sông.")

        # 5. Baron timer
        baron_kills = [float(e.get("EventTime") or 0) for e in events if e.get("EventName") == "BaronKill"]
        next_baron = (baron_kills[-1] + BARON_RESPAWN) if baron_kills else BARON_FIRST
        time_to_baron = next_baron - t
        if 30 <= time_to_baron <= 50 and (t - self.last_baron_warn >= 60):
            self.last_baron_warn = t
            tips.append(f"Còn {int(time_to_baron)} giây ra Baron. Đẩy lính rồi cắm mắt quanh hang Baron.")

        # 5b. Objectives on the map right now (used by jungle calls below)
        grubs_done = any(e.get("EventName") == "HordeKill" for e in events)
        herald_done = any(e.get("EventName") == "HeraldKill" for e in events)
        objs_up: list[str] = []
        if t >= next_baron:
            objs_up.append("Baron")
        if t >= next_dragon:
            objs_up.append(dragon_name)
        # ponytail: grubs leave when Herald spawns, Herald leaves before Baron; approximate windows
        if HERALD_SPAWN <= t < BARON_FIRST and not herald_done:
            objs_up.append("Sứ Giả")
        if GRUBS_SPAWN <= t < HERALD_SPAWN and not grubs_done:
            objs_up.append("Bọ Hư Không")
        self.objs_up = objs_up
        self.upcoming = [(dragon_name, next_dragon), ("Baron", next_baron)]
        if not grubs_done and t < HERALD_SPAWN:
            self.upcoming.append(("Bọ Hư Không", GRUBS_SPAWN))
        if not herald_done and t < BARON_FIRST:
            self.upcoming.append(("Sứ Giả", HERALD_SPAWN))

        if is_jungle:
            # 5c. Jungle pre-timers from this game's own kill times: 55-90 s early (clear + ward),
            # the 30-50 s call above is the second countdown
            schedule: list[tuple[str, float]] = [(dragon_name, next_dragon)]
            if t >= BARON_FIRST - 120:
                schedule.append(("Baron", next_baron))
            if not grubs_done:
                schedule.append(("Bọ Hư Không", GRUBS_SPAWN))
            if not herald_done:
                schedule.append(("Sứ Giả", HERALD_SPAWN))
            for name, at in schedule:
                key = f"jg_obj:{name}:{int(at)}"
                if 55 <= at - t <= 90 and key not in self.announced_phases:
                    self.announced_phases.add(key)
                    msg = f"Còn {int(at - t)} giây ra {name}. Dọn bãi phía đó, cắm mắt, giữ Trừng Phạt."
                    if name == "Rồng Ngàn Tuổi":
                        msg += " Rồng Ngàn Tuổi quyết định trận, cả team phải có mặt."
                    elif name == "Rồng" and drag_cnt["mine"] == 3:
                        msg += " Đây là Rồng linh hồn cho team mình."
                    elif name == "Rồng" and drag_cnt["theirs"] == 3:
                        msg += " Đây là Rồng linh hồn của địch, không được để mất."
                    tips.append(msg)
                # back early enough to shop and still be at the pit first
                bkey = f"jg_objback:{name}:{int(at)}"
                if 100 <= at - t <= 140 and gold >= 1100 and not me.get("isDead") and bkey not in self.announced_phases:
                    self.announced_phases.add(bkey)
                    tips.append(f"Còn {int(at - t)} giây ra {name}: biến về ngay để kịp quay lại.")

            # 5d. Level / item spikes = gank windows
            if my_level >= 6 and "ult:6" not in self.announced_phases:
                self.announced_phases.add("ult:6")
                if t < 1200:
                    tips.append("Cấp 6 rồi, nhớ nâng chiêu cuối. Đây là cửa gank mạnh: ưu tiên đường đồng đội có khống chế.")
            big_items = sum(1 for it in me.get("items", []) if float(it.get("price", 0)) >= 2000)
            if big_items >= 1 and "jg_item1" not in self.announced_phases:
                self.announced_phases.add("jg_item1")
                if t < 1200:
                    tips.append("Vừa có món lớn đầu tiên, mạnh hơn rõ rệt: 2 phút tới là lúc gank hoặc xâm lấn tốt.")

            # 5e. Fast-clear pace: first clear, then CS checkpoints by minute
            if t >= FIRST_CLEAR_CHECK and "jg_first_clear" not in self.announced_phases:
                self.announced_phases.add("jg_first_clear")
                target = THREE_CAMP_CS if self.my_pred and self.my_pred["plan"] == "3camp" else FULL_CLEAR_CS
                if t < 330 and cs < 0.75 * target:
                    tips.append(
                        f"Vòng rừng đầu chậm: {_mmss(t)} mới {cs} lính, dọn đủ cần khoảng {target}."
                        " Dùng Trừng Phạt ở bãi thứ hai, kéo quái về một chỗ, đánh thường xen chiêu."
                    )
            due = [(m, tgt) for m, tgt in JG_CS_TARGETS if m * 60 <= t and f"jg_cs:{m}" not in self.announced_phases]
            for m, _ in due:
                self.announced_phases.add(f"jg_cs:{m}")
            if due:
                m, tgt = due[-1]
                if t < (m + 2) * 60 and cs < 0.8 * tgt:
                    tips.append(
                        f"CS rừng đang {cs / (t / 60.0):.1f} mỗi phút: phút {m} chuẩn khoảng {tgt} lính, mới có {cs}."
                        " Dọn bãi trên đường đi gank, đừng đứng chờ ở lane."
                    )

            # 5f. Low HP = no gank, clear a small camp and back
            stats = active.get("championStats", {})
            hp, hp_max = float(stats.get("currentHealth") or 0), float(stats.get("maxHealth") or 0)
            if hp_max > 0 and not me.get("isDead") and t >= 150 and hp / hp_max < JG_LOW_HP and t - self.last_hp_warn >= 90:
                self.last_hp_warn = t
                tips.append(f"Máu còn {int(100 * hp / hp_max)}%. Đừng gank với máu này: dọn một bãi nhỏ gần đó rồi biến về.")

            # 5g. Failed / successful gank follow-up (a gank call 45-120 s ago)
            if self.gank_pending and t - self.gank_pending[0] >= 45:
                t0, kp0, lane0 = self.gank_pending
                self.gank_pending = None
                if t - t0 <= 120 and not me.get("isDead"):
                    if kp > kp0:
                        tips.append("Có mạng rồi. Đừng ăn lính của đồng đội, đi mục tiêu gần hoặc dọn bãi.")
                    else:
                        tips.append(f"Nếu gank {lane0} vừa rồi không ra mạng, đừng đứng chờ: đi dọn bãi gần nhất.")

            # 5h. Gank choice by situation (objective-window lines above take priority by being said first)
            if not me.get("isDead") and 210 <= t < 1200:
                g = self._gank_call(t, players, my_team, me, objs_up)
                if g and t - self.last_gank_call >= (60 if g[0] else 150):
                    self.last_gank_call = t
                    tips.append(g[2])
                    if not self.catching_up:
                        self.gank_pending = (t, kp, g[1])

            # 5i. Low priority: tracker staleness, clear lessons, farm routine between objectives
            conf = self.ejg.confirmed
            # once per sighting (the key carries its time), never-seen once per game
            if ej and not ej.get("isDead") and t - self.last_stale_warn >= 120:
                mn = self.ejg.meta_now(t)
                if conf and t - conf[0] > JG_STALE_AFTER and f"ejg_stale:{int(conf[0])}" not in self.announced_phases:
                    line = f"Mất dấu rừng địch {int(t - conf[0])} giây, lần cuối ở {conf[1]}; coi chừng phía còn lại."
                    low.append((line + (f" Theo meta {mn}." if mn else ""), f"ejg_stale:{int(conf[0])}", "last_stale_warn"))
                elif not conf and t >= 240 and "ejg_never" not in self.announced_phases:
                    low.append((f"Chưa thấy rừng địch lộ lần nào; {('theo meta ' + mn) if mn else 'coi chừng cả hai phía'}.", "ejg_never", "last_stale_warn"))
            for at, line in JG_CLEAR_TIPS:
                if t >= at and f"jg_clear:{int(at)}" not in self.announced_phases:
                    low.append((line, f"jg_clear:{int(at)}", None))
            if t >= 840 and not me.get("isDead") and not objs_up and t - self.last_farm_route >= 240:
                ahead = sorted((at, name) for name, at in self.upcoming if at - t > 90)
                if ahead:
                    low.append((
                        f"Giữa hai mục tiêu: {ahead[0][1]} ra lúc {_mmss(ahead[0][0])}. Dọn rừng phía đó, ăn bãi cạnh đường vừa đẩy, có mặt ở hang trước 60 giây.",
                        None, "last_farm_route",
                    ))

        # 5j. Enemy jungler tracker voice: respawn (jungle only), CS stall = likely in a lane (everyone)
        for kind, secs in ejg_events:
            if kind == "respawn" and is_jungle:
                tips.append(f"Rừng địch {self.ejg.champ} vừa hồi sinh, đang ở căn cứ.")
            elif kind == "stall" and t - self.last_ejg_stall_warn >= 60 and t < 1500:
                self.last_ejg_stall_warn = t
                if is_jungle:
                    tips.append(f"CS rừng địch đứng {secs} giây: khả năng đang ở một đường, gank phía ngược lại.")
                else:
                    tips.append(f"CS rừng địch đứng {secs} giây: có thể đang đi gank, giữ lính an toàn.")

        # 6. Tactical events: First turret / Baron kill
        for e in events:
            eid = e.get("EventID")
            if eid is None or eid in self.seen_events:
                continue
            self.seen_events.add(eid)
            ename = e.get("EventName")
            ets = float(e.get("EventTime") or t)
            # enemy jungler last-known location from this event (each event's own time, also in catch-up)
            sight = self._ejg_event(e, players)
            if sight and self.ejg.record(ets, sight[0], sight[1], CONF_SURE, sight[2]):
                if sight[2] != "kill" and sight[1] and (not self.enemy_jg_seen or ets >= self.enemy_jg_seen[0]):
                    self.enemy_jg_seen = (ets, "" if sight[1] == "mid" else sight[1])
                if is_jungle and sight[2] == "structure" and t - ets <= 20:
                    tips.append(f"Rừng địch {self.ejg.champ} vừa lộ ở {sight[0]}, {int(t - ets)} giây trước.")
            # why did I die (counted for the summary; spoken for jungle)
            if ename in KILL_EVENTS and _player_by_name(e.get("VictimName"), players) is me and not self.catching_up:
                cause = self._death_cause(e, players)
                self.death_causes[cause] = self.death_causes.get(cause, 0) + 1
                self.death_log.append((ets, cause))
                tips.append(f"Nguyên nhân chết: {cause}. {DEATH_ADVICE[cause]}")
            if ename in OBJ_VI:
                side = _side_of(e.get("KillerName"), players, my_team)
                okey = "Elder" if (ename == "DragonKill" and e.get("DragonType") == "Elder") else ename
                if side:
                    self.obj_taken[side][okey] = self.obj_taken[side].get(okey, 0) + 1
                # ponytail: one HordeKill per grub; speak once per wave
                if is_jungle and side and not (ename == "HordeKill" and t - self.last_grub_call < 60):
                    if ename == "HordeKill":
                        self.last_grub_call = t
                    name = "Rồng Ngàn Tuổi" if okey == "Elder" else OBJ_VI[ename]
                    nxt = f" {dragon_name} tiếp theo lúc {_mmss(next_dragon)}." if ename == "DragonKill" else ""
                    if side == "mine" and ename != "BaronKill":
                        herald = " Thả Sứ Giả vào đường có trụ yếu nhất." if ename == "HeraldKill" else ""
                        # gank after the objective trade: the near lanes, while the enemy is resetting
                        near = {"DragonKill": " Tiện đường gank đường dưới hoặc đường giữa trước khi về.",
                                "HordeKill": " Tiện đường gank đường trên hoặc đường giữa trước khi về."}.get(ename, "")
                        tips.append(f"Team mình lấy {name}.{nxt}{herald}{near}")
                    elif side == "theirs":
                        away = {"DragonKill": " Rừng địch đang ở hố Rồng: gank đường trên lúc này an toàn hơn.",
                                "HordeKill": " Rừng địch đang ở phía trên: gank đường dưới lúc này an toàn hơn.",
                                "HeraldKill": " Rừng địch đang ở phía trên: gank đường dưới lúc này an toàn hơn."}.get(ename, "")
                        tips.append(f"Địch lấy {name}.{nxt} Đổi mục tiêu: ăn bãi hoặc ép trụ phía đối diện, đừng lao vào đánh muộn.{away}")
            if ename == "TurretKilled" and "Turret_T" in str(e.get("TurretKilled", "")) and t >= 480 and "bot_swap" not in self.announced_phases:
                if "_R_" in str(e.get("TurretKilled", "")) and my_pos == "BOTTOM":
                    self.announced_phases.add("bot_swap")
                    tips.append("Trụ bot đã vỡ, chuyển lên đường giữa đẩy lính để kiểm soát mục tiêu.")
            elif ename == "BaronKill":
                killer = e.get("KillerName", "")
                if any((p.get("summonerName") == killer or p.get("riotIdGameName") == killer) and p.get("team") == my_team for p in players):
                    tips.append("Team vừa ăn Baron, tập trung đi chung đẩy trụ, đừng farm lẻ.")
                elif me.get("isDead") and not self.catching_up:
                    self.objective_lost_while_dead += 1
            elif ename == "DragonKill":
                killer = e.get("KillerName", "")
                if not any((p.get("summonerName") == killer or p.get("riotIdGameName") == killer) and p.get("team") == my_team for p in players) and me.get("isDead") and not self.catching_up:
                    self.objective_lost_while_dead += 1
            elif ename in KILL_EVENTS:
                victim = e.get("VictimName", "")
                vp = _player_by_name(victim, players)
                # enemy jungler down = free objective / invade window
                if is_jungle and vp and vp.get("team") != my_team and vp.get("position") == "JUNGLE":
                    respawn = float(vp.get("respawnTimer") or 0)
                    msg = f"Rừng địch {vp.get('championName', '')} vừa chết"
                    if respawn > 0:
                        msg += f", hồi sinh sau {int(respawn)} giây"
                    msg += f". Ăn {objs_up[0]} ngay." if objs_up else ". Vào cướp bãi rừng địch hoặc ép đường có lợi thế."
                    tips.append(msg)
                # ponytail: API has no x/y; infer jungler position from kill events only
                names = [e.get("KillerName", "")] + list(e.get("Assisters") or [])
                jg = next(
                    (p for p in (_player_by_name(n, players) for n in names)
                     if p and p.get("team") != my_team and p.get("position") == "JUNGLE"),
                    None,
                )
                if jg:
                    lane = vp.get("position", "") if vp else ""
                    lane_vi = LANE_VI.get(lane, "trong rừng" if lane == "JUNGLE" else "bản đồ")
                    self.enemy_jg_seen = (ets, LANE_SIDE.get(lane, ""))
                    if is_jungle:
                        other = {"top": "phía dưới gần Rồng", "bot": "phía trên gần Sứ Giả"}.get(LANE_SIDE.get(lane, ""))
                        follow = f" Sang {other} cướp bãi." if other else " Dọn bãi phía bên kia."
                        tips.append(f"Rừng địch {jg.get('championName', '')} vừa gank {lane_vi}, {max(0, int(t - ets))} giây trước.{follow}")
                    else:
                        tips.append(f"Rừng địch {jg.get('championName', '')} vừa gank {lane_vi}. Cẩn thận 30 giây tới.")

        # 6b. Ward score & lane level gap check
        if t >= 600 and ward_score < (t / 60.0) * 0.4 and (t - self.last_ward_warn >= 240):
            self.last_ward_warn = t
            tips.append(f"Điểm tầm nhìn đang thấp ({int(ward_score)}). Nhớ cắm mắt trước khi đẩy cao.")
        lane_opp = next((p for p in players if p.get("team") != my_team and my_pos and p.get("position") == my_pos), None)
        if lane_opp and not is_support and (int(lane_opp.get("level", 1)) - my_level >= 2) and (t - self.last_lvl_warn >= 180):
            self.last_lvl_warn = t
            if is_jungle:
                tips.append(f"Đang thua 2 cấp so với rừng địch {lane_opp.get('championName', '')}. Đừng xâm lấn hay đánh 1v1, farm bãi nhà và đi theo đường mạnh.")
            else:
                tips.append(f"Đang thua 2 cấp so với {lane_opp.get('championName', 'đối thủ')}. Tránh đánh tay đôi, ôm lính farm.")

        # 6c. Farm denied by lane opponent (not for support: low CS is expected)
        if lane_opp and t >= 480 and not is_support:
            opp_cs = int(lane_opp.get("scores", {}).get("creepScore", 0))
            gap = opp_cs - cs
            if not self.cs_gap_time:
                self.cs_gap, self.cs_gap_time = gap, t
            elif (t - self.cs_gap_time) >= 120:
                gained = gap - self.cs_gap
                self.cs_gap, self.cs_gap_time = gap, t
                if gained >= 12 and gap >= 15 and (t - self.last_deny_warn >= 120):
                    self.last_deny_warn = t
                    if is_jungle:
                        tips.append(f"Rừng địch hơn {gap} lính, có thể đang bị cướp bãi. Cắm mắt lối vào rừng nhà, gọi đường giữa hỗ trợ.")
                    else:
                        tips.append(f"Địch đang phá farm liên tục, hơn {gap} lính. Ôm trụ last hit an toàn, gọi rừng gank.")

        # 6d. Enemy lane opponent item spike; support tracks her ADC instead
        if is_support:
            my_adc = next((p for p in players if p.get("team") == my_team and p.get("position") == "BOTTOM"), None)
            opp_adc = next((p for p in players if p.get("team") != my_team and p.get("position") == "BOTTOM"), None)
            if my_adc and opp_adc and t >= 480 and (t - self.last_adc_warn >= 180):
                adc_cs = int(my_adc.get("scores", {}).get("creepScore", 0))
                opp_adc_cs = int(opp_adc.get("scores", {}).get("creepScore", 0))
                if opp_adc_cs - adc_cs >= 20:
                    self.last_adc_warn = t
                    tips.append(f"ADC mình kém {opp_adc_cs - adc_cs} lính. Ở lại lane giữ farm, đừng roam lâu, giữ mắt sông cho ADC.")
        elif lane_opp:
            opp_items = sum(1 for it in lane_opp.get("items", []) if float(it.get("price", 0)) >= 2000)
            key = f"{lane_opp.get('championName', '')}:{opp_items}"
            if opp_items >= 2 and key not in self.warned_items and (t - self.last_item_warn >= 60):
                self.warned_items.add(key)
                self.last_item_warn = t
                tips.append(f"{lane_opp.get('championName', 'Địch')} đã {opp_items} món hoàn chỉnh. Không đánh tay đôi khi thua đồ.")

        # 7. Numbers advantage / disadvantage (dead players)
        # ponytail: tu phut 4 (khong phai 10) vi nua so mang chet cua owner roi vao 2-13 phut;
        # nhanh tan cong ("ep tru") giu nguyen vi muc tieu som (Rong phut 5) cung can goi
        if t >= 240 and (t - self.last_num_adv_warn >= 75):
            dead_enemies = sum(1 for p in players if p.get("team") != my_team and p.get("isDead"))
            dead_allies = sum(1 for p in players if p.get("team") == my_team and p.get("isDead"))
            if dead_enemies >= 2:
                self.last_num_adv_warn = t
                tips.append(f"Địch đang chết {dead_enemies} người, ép trụ hoặc ăn mục tiêu lớn ngay.")
            elif not me.get("isDead") and dead_allies >= 2:
                self.last_num_adv_warn = t
                tips.append(f"Đồng đội chết {dead_allies} người rồi, lùi về thủ trụ, không giao tranh.")

        # 7b. Team đang giao tranh: suy từ event Kill của đồng đội trong 12 giây gần nhất
        # ponytail: API không có toạ độ -> "gần" chỉ suy được từ event, không biết khoảng cách thật
        if not me.get("isDead") and (t - self.last_fight_ping >= 90):
            fight = [
                e for e in events
                if e.get("EventName") in KILL_EVENTS
                and float(e.get("EventTime") or 0) >= t - 12
                and (e.get("KillerName") in team_names or e.get("VictimName") in team_names)
            ]
            if fight:
                self.last_fight_ping = t
                dead_enemies = sum(1 for p in players if p.get("team") != my_team and p.get("isDead"))
                dead_allies = sum(1 for p in players if p.get("team") == my_team and p.get("isDead"))
                if dead_enemies > dead_allies:
                    tips.append("Team đang đánh nhau và đang hơn người. Chạy tới ngay, đừng ăn lính — tới muộn là mất mạng vô ích.")
                elif dead_allies > dead_enemies:
                    tips.append("Team đang đánh nhau và đang thua người. Đừng lao vào; đẩy lính hoặc ép trụ đường đối diện.")
                else:
                    tips.append("Team đang đánh nhau. Ở gần thì vào cùng ngay, xa hơn 3 giây chạy thì đẩy lính đường khác, đừng chạy nửa đường.")

        # 8. Situational self-check question (every 6 min, picks by game state)
        if t >= 600 and (t - self.last_macro_q >= 360):
            self.last_macro_q = t
            opp_cs = int(lane_opp.get("scores", {}).get("creepScore", 0)) if lane_opp else cs
            if is_jungle:
                if self.enemy_jg_seen and t - self.enemy_jg_seen[0] <= 120:
                    q = f"Rừng địch lộ {int(t - self.enemy_jg_seen[0])} giây trước. Phía bên kia bản đồ đang trống: ăn mục tiêu hoặc cướp bãi ở đó."
                elif objs_up:
                    q = f"{objs_up[0]} đang có trên bản đồ. Gọi đường gần đẩy lính, cắm mắt rồi mới đánh."
                elif gold >= 1300:
                    q = f"Đang có {int(gold)} vàng. Dọn nốt bãi gần rồi biến về, ra lại đúng lúc bãi hồi."
                else:
                    q = "Mục tiêu tiếp theo là gì? Dọn bãi phía mục tiêu sắp ra, kéo đường gần đẩy lính trước."
            elif is_support:
                if ward_score < (t / 60.0) * 1.0:
                    q = "Mắt đang ở đâu? Support phải giữ tầm nhìn sông và bụi sâu: mỗi lần về mua 1 mắt kiểm soát, cắm trước mục tiêu 45 giây."
                elif any(p.get("team") != my_team and p.get("isDead") for p in players):
                    q = "Địch đang chết. Đi cùng ADC ép trụ hoặc cắm mắt sâu vào rừng địch, đừng về lane farm."
                else:
                    q = "ADC có đang an toàn không? Nếu ADC đẩy cao, đứng trước mặt giữ tầm nhìn; nếu lane an toàn, roam cùng rừng cắm mắt."
            elif cs < opp_cs - 15:
                q = "Lính đang đẩy về phía nào? Nếu về phía mình: giữ gần trụ, chỉ last hit, gọi rừng. Nếu về phía địch: đẩy nhanh rồi về."
            elif gold >= 1300:
                q = f"Đang có {int(gold)} vàng. Đẩy lính vào trụ địch rồi biến về mua món, đừng ôm vàng đi giao tranh."
            elif lane_opp and int(lane_opp.get("level", 1)) > my_level:
                q = f"Đang thua cấp so với {lane_opp.get('championName', 'đối thủ')}. Farm gần trụ, không đánh tay đôi, chờ rừng."
            elif ward_score < (t / 60.0) * 0.4:
                q = "Điểm tầm nhìn thấp. Cắm mắt bụi sông trước khi đẩy cao, đừng cắm lúc địch đã tới."
            elif any(p.get("team") != my_team and p.get("isDead") for p in players):
                q = "Địch đang chết. Dùng 20 đến 30 giây đó ép trụ hoặc ăn mục tiêu, đừng về farm."
            else:
                q = "Mục tiêu tiếp theo là gì? Rồng sắp ra thì đẩy lính rồi cắm mắt sông trước 45 giây."
            tips.append(q)

        # 9. Periodic macro posture (every 4 minutes after 12m)
        macro_bucket = int(t // 240)
        if t >= 720 and macro_bucket > self.last_macro_tick:
            self.last_macro_tick = macro_bucket
            my_kills = sum(int(p.get("scores", {}).get("kills", 0)) for p in players if p.get("team") == my_team)
            en_kills = sum(int(p.get("scores", {}).get("kills", 0)) for p in players if p.get("team") != my_team)
            if my_kills - en_kills >= 5:
                tips.append("Team đang dẫn mạng, đi cùng đồng đội ép trụ và kiểm soát rừng địch.")
            elif en_kills - my_kills >= 5:
                tips.append("Team đang thua mạng, tránh giao tranh tổng, đẩy lính an toàn chờ đủ đồ.")

        # 9. Fed enemy alert
        for p in players:
            if p.get("team") != my_team:
                champ = p.get("championName", "Địch")
                k = int(p.get("scores", {}).get("kills", 0))
                if k >= 4 and champ not in self.warned_fed:
                    self.warned_fed.add(champ)
                    tips.append(f"{champ} đã có {k} mạng. Giữ vị trí cẩn thận.")

        # 10. Low-priority reminders (each its own cooldown), after jungle tracker/farm lines
        alive = not me.get("isDead")
        # enemy support off bot lane: the usual source of the 2v1 deaths in the logs.
        # support CS barely moves, so "not farming" alone means nothing; a missing support is
        # inferred when our bot ADC keeps farming while the support's CS stands still.
        if my_pos in ("BOTTOM", "UTILITY") and alive and 150 <= t <= 1200 and (t - self.last_roam_warn >= 120):
            sup = next((p for p in enemies if p.get("position") == "UTILITY"), None)
            opp_bot = next((p for p in enemies if p.get("position") == "BOTTOM"), None)
            if sup and opp_bot and not sup.get("isDead"):
                sup_cs = int(sup.get("scores", {}).get("creepScore", 0))
                bot_cs = int(opp_bot.get("scores", {}).get("creepScore", 0))
                if self.sup_mark is None or sup_cs > self.sup_mark[0]:
                    self.sup_mark = (sup_cs, t)
                if self.adc_mark is None or bot_cs > self.adc_mark[0]:
                    self.adc_mark = (bot_cs, t)
                if t - self.sup_mark[1] >= 90 and t - self.adc_mark[1] <= 30 and t - self.last_roam_warn >= 120:
                    self.last_roam_warn = t
                    tips.append(
                        f"Hỗ trợ địch {sup.get('championName', '')} mất hút {int(t - self.sup_mark[1])} giây trong khi ADC địch vẫn farm:"
                        " nó đang roam. Lùi về gần trụ, đừng đứng trước mặt ADC khi chỉ thấy một người."
                    )
        # enemy laner CS stall = roaming or backed
        for p in enemies:
            pos = p.get("position", "")
            if pos not in ("TOP", "MIDDLE", "BOTTOM"):
                continue
            pid = p.get("riotId") or p.get("summonerName") or p.get("championName", "")
            pcs, pdead = int(p.get("scores", {}).get("creepScore", 0)), bool(p.get("isDead"))
            prev = self.lane_cs.get(pid)
            if prev is None or pcs > prev[0] or pdead or prev[2]:
                self.lane_cs[pid] = (pcs, t, pdead)
            elif 150 <= t <= 1200 and t - prev[1] >= LANE_STALL and t - self.last_lane_stall >= 120:
                low.append((
                    f"{p.get('championName', 'Địch')} {LANE_VI[pos]} địch không farm {int(t - prev[1])} giây: có thể đang roam hoặc đã về, báo đồng đội.",
                    None, "last_lane_stall",
                ))
        # own CS stall
        if self.own_cs_rise is None or cs > self.own_cs_rise[0] or not alive:
            self.own_cs_rise = (cs, t)
        elif not is_support and 120 <= t <= 1500 and t - self.own_cs_rise[1] >= OWN_STALL and t - self.last_own_stall >= 150:
            low.append((f"Đã {int(t - self.own_cs_rise[1])} giây không thêm lính hay quái: đang đứng không farm, quay lại dọn bãi hoặc đẩy lính.", None, "last_own_stall"))
        for lvl in (6, 11, 16):
            if my_level >= lvl and f"ult:{lvl}" not in self.announced_phases:
                low.append((f"Cấp {lvl} rồi, nhớ nâng chiêu cuối.", f"ult:{lvl}", None))
        if self.ward_rise is None or ward_score > self.ward_rise[0]:
            self.ward_rise = (ward_score, t)
        elif alive and t >= 120 and t - self.ward_rise[1] >= 150 and t - self.last_trinket >= 180:
            low.append(("Điểm tầm nhìn đứng yên hơn 2 phút: dùng phụ kiện mắt hoặc mua thêm mắt.", None, "last_trinket"))
        if alive and t >= 120 and t - self.last_minimap >= 90 and t - self.last_any_tip >= 30:
            low.append(("Nhìn bản đồ nhỏ một lượt.", None, "last_minimap"))

        # one low line at most, only in a quiet step; catch-up marks them all as said
        if low:
            if self.catching_up:
                for _, key, cd in low:
                    self._mark(key, cd, t)
            elif not tips and t - self.last_low_talk >= LOW_TALK_GAP:
                text, key, cd = low[0]
                tips.append(text)
                self._mark(key, cd, t)
                self.last_low_talk = t
        if tips:
            self.last_any_tip = t
        self._write_ejg(t)
        return tips

    def _mark(self, key: str | None, cd: str | None, t: float) -> None:
        if key:
            self.announced_phases.add(key)
        if cd:
            setattr(self, cd, t)

    def _write_ejg(self, t: float) -> None:
        if not _WRITE_STATUS or not self.ejg.player:
            return
        try:
            LOG_DIR.mkdir(parents=True, exist_ok=True)
            (LOG_DIR / "enemy_jungler.txt").write_text(
                f"[{_mmss(t)}] {self.ejg.status_line(t)}\n(Suy luận từ sự kiện và CS, API không có vị trí thật.)\n",
                encoding="utf-8",
            )
        except OSError:
            pass

    def jungle_answer(self) -> str:
        return self.ejg.status_line(self.last_t)

    def _ejg_event(self, e: dict, players: list[dict]) -> tuple[str, str, str] | None:
        """(where, side, kind) when this event shows the enemy jungler, else None."""
        ej = self.ejg.player
        if not ej:
            return None
        ename = e.get("EventName")
        names = [e.get("KillerName", "")] + list(e.get("Assisters") or [])
        involved = any(_player_by_name(n, players) is ej for n in names if n)
        victim = _player_by_name(e.get("VictimName"), players) if ename in KILL_EVENTS else None
        if not involved and victim is not ej:
            return None
        if ename in KILL_EVENTS:
            ref = _player_by_name(e.get("KillerName"), players) if victim is ej else victim
            lane = (ref or {}).get("position", "")
            if lane in LANE_VI:
                return LANE_VI[lane], LANE_SIDE.get(lane, "mid"), "kill"
            return ("trong rừng" if lane == "JUNGLE" else "giao tranh, không rõ chỗ"), "", "kill"
        if ename == "DragonKill":
            return "hố Rồng", "bot", "objective"
        if ename in ("BaronKill", "HeraldKill", "HordeKill"):
            return "hố Baron/Sứ Giả", "top", "objective"
        if ename in ("TurretKilled", "InhibKilled"):
            parts = str(e.get("TurretKilled") or e.get("InhibKilled") or "").split("_")
            lane_vi, side = TURRET_LANE.get(parts[2][:1] if len(parts) > 2 else "", ("không rõ đường", ""))
            return f"{'trụ' if ename == 'TurretKilled' else 'nhà lính'} {lane_vi}", side, "structure"
        return None

    def _death_cause(self, e: dict, players: list[dict]) -> str:
        killer = str(e.get("KillerName", ""))
        if killer.startswith("Turret"):
            return "lặn trụ hỏng"
        n = len(e.get("Assisters") or [])
        kp = _player_by_name(killer, players)
        jg_in = any(_player_by_name(x, players) is self.ejg.player for x in [killer] + list(e.get("Assisters") or []) if x) and self.ejg.player
        if n >= 2:
            return "bị bắt khi thiếu người"
        if kp and kp.get("position") == "JUNGLE" and n == 0:
            return "bị rừng địch bắt lẻ"
        if jg_in:
            return "bị gank hoặc phản gank, thiếu tầm nhìn"
        if n == 1:
            return "bị 2 người ép"
        return "thua đổi chiêu tay đôi"

    def _gank_call(self, t: float, players: list[dict], my_team: str | None, me: dict, objs_up: list[str]) -> tuple[bool, str, str] | None:
        """(urgent, lane name, line) for the best gank right now, from live state only.
        ponytail: no positions or wave state in the API; 'pushed/frozen' are approximated by lane lead."""
        allies = {p.get("position"): p for p in players if p.get("team") == my_team}
        opps = {p.get("position"): p for p in players if p.get("team") != my_team}
        ej = self.ejg.player
        ej_dead = bool(ej and ej.get("isDead"))
        conf = self.ejg.confirmed
        if conf and t - conf[0] <= 60 and conf[2] in ("top", "bot"):
            seen_side = conf[2]
        else:
            seen_side = self.enemy_jg_seen[1] if self.enemy_jg_seen and t - self.enemy_jg_seen[0] <= 60 else ""
        style = self.my_pred["style"] if self.my_pred else "fighter"
        my_lvl = int(me.get("level", 1))

        def kd(p: dict | None) -> int:
            s = (p or {}).get("scores", {})
            return int(s.get("kills", 0)) - int(s.get("deaths", 0))

        cands: list[tuple[float, str, str]] = []
        for pos in ("TOP", "MIDDLE", "BOTTOM"):
            a, o = allies.get(pos), opps.get(pos)
            if not a or not o or o.get("isDead"):
                continue
            lane = LANE_VI[pos]
            an, on = a.get("championName", "đồng đội"), o.get("championName", "đối thủ")
            if a.get("isDead"):
                rt = float(a.get("respawnTimer") or 0)
                if 0 < rt <= 15:  # opponent is shoving into our tower alone = overextended when ally returns
                    cands.append((6.0, pos, f"{on} đang đẩy vào trụ khi {an} chờ hồi sinh. Phục gần trụ {lane}, vào khi {an} quay lại."))
                continue
            lead = (
                2 * (int(a.get("level", 1)) - int(o.get("level", 1))) + kd(a) - kd(o)
                + (int(a.get("scores", {}).get("creepScore", 0)) - int(o.get("scores", {}).get("creepScore", 0))) / 15
            )
            if pos == "BOTTOM":
                asup, osup = allies.get("UTILITY"), opps.get("UTILITY")
                lead += kd(asup) - kd(osup)
                if osup and osup.get("isDead") and not (asup and asup.get("isDead")):
                    cands.append((9.0, pos, f"Hỗ trợ địch {osup.get('championName', '')} đang chết: gank {lane} ngay, dễ ăn {on}."))
                    continue
            if seen_side and LANE_SIDE.get(pos) and LANE_SIDE[pos] != seen_side:
                lead += 2
            if (style in ("assassin", "mage") and pos in ("MIDDLE", "BOTTOM")) or (style == "fighter" and pos == "TOP"):
                lead += 0.5
            if ej_dead and not objs_up:
                cands.append((7.0 + lead / 10, pos, f"Rừng địch đang chết: gank {lane} ngay, không sợ bị phản."))
            elif lead >= 6 and int(a.get("level", 1)) >= 6 and my_lvl >= 6:
                cands.append((5.0 + lead / 10, pos, f"Có thể lặn trụ {lane}: chờ lính vào trụ, để {an} đỡ đòn trụ trước."))
            elif lead >= 2:
                cands.append((3.0 + lead / 10, pos, f"Ưu tiên gank {lane}: {an} đang hơn {on}. Vào khi lính về phía đồng đội."))
            elif lead <= -4:
                cands.append((1.0, pos, f"{an} ở {lane} đang thua. Phục bụi gần trụ nhà, cắm mắt cho {an}."))
        if not cands:
            return None
        prio, pos, msg = max(cands, key=lambda c: c[0])
        if conf and t - conf[0] <= 90 and conf[2] in ("top", "bot") and LANE_SIDE.get(pos) and LANE_SIDE[pos] != conf[2]:
            msg += f" Rừng địch lần cuối ở {conf[1]}, phía này an toàn hơn."
        return prio >= 6, LANE_VI[pos], msg

    def summarize(self) -> str:
        if not self.snapshots:
            return "Chưa có dữ liệu trận đấu."
        last = self.snapshots[-1]
        mins = max(last["t"] / 60.0, 1.0)
        cs_min = last["cs"] / mins
        is_support = last.get("pos") == "UTILITY"
        is_jungle = last.get("pos") == "JUNGLE"
        vis_min = float(last.get("wardScore", 0)) / mins
        team_kills = int(last.get("teamKills", 0))
        team_deaths = int(last.get("teamDeaths", 0))
        # ponytail: derive from snapshots so replaying a saved match JSON gives the real list
        death_times, death_gold, seen, prev_gold = [], [], 0, None
        for snap in self.snapshots:
            if snap["deaths"] > seen:
                death_times.append(snap["t"])
                death_gold.append(snap["gold"] if prev_gold is None else prev_gold)
                seen = snap["deaths"]
            prev_gold = snap["gold"]
        poor_deaths = sum(1 for g in death_gold if g < 700)
        tk = int(last.get("teamKills", 0))
        kp_pct = round(100 * (int(last["kills"]) + int(last["assists"])) / tk) if tk else 0
        mine, theirs = self.obj_taken["mine"], self.obj_taken["theirs"]
        # ponytail: grubs fire one event each, leave them out of the won/lost balance
        obj_won = sum(v for k, v in mine.items() if k != "HordeKill")
        obj_lost = sum(v for k, v in theirs.items() if k != "HordeKill")
        early_deaths = sum(1 for d in death_times if d <= 900)
        clustered = any(
            sum(1 for d2 in death_times if d1 <= d2 <= d1 + 180) >= 2
            for d1 in death_times
        )
        if early_deaths >= 3 and early_deaths * 2 >= last["deaths"]:
            focus = f"{early_deaths} lần chết trước phút 15 — nửa số chết đến từ đầu trận. Farm dưới trụ khi chưa thấy rừng địch, đừng đẩy cao."
        elif self.objective_lost_while_dead >= 1:
            focus = f"Tránh chết trước mục tiêu (mất {self.objective_lost_while_dead} mục tiêu lúc bạn đang đếm số). Biến về sớm 45s."
        elif team_deaths and last["deaths"] <= max(2, team_deaths * 0.25) and team_kills < team_deaths and not is_support and cs_min >= 6.5:
            focus = f"Bạn đánh đủ trách nhiệm ({last['deaths']} mạng trên {team_deaths} mạng của team, {cs_min:.1f} CS/phút). Trận này thua do team — cầm cự, ép trụ chéo và đừng chết theo team."
        elif clustered:
            focus = "Chết dồn cụm. Sau mỗi lần chết chờ 30 giây xem map rồi mới farm lại, đừng lao về chỗ cũ."
        elif last["deaths"] >= 6 or early_deaths >= 3:
            focus = "Giảm số lần chết trước phút 15 (cắm mắt trước khi đẩy cao)."
        elif is_jungle and obj_lost > obj_won + 1:
            focus = f"Mất mục tiêu nhiều hơn lấy ({obj_won}-{obj_lost}). Có mặt quanh hang trước 60 giây, dọn bãi phía đó và cắm mắt trước."
        elif is_jungle and cs_min < 5.0:
            focus = f"Nhịp farm rừng chậm ({cs_min:.1f} -> 5.5+ CS/phút). Dọn bãi trên đường đi gank, đừng đứng chờ ở lane."
        elif is_jungle and tk and kp_pct < 50:
            focus = f"Tham gia giao tranh {kp_pct}%, thấp với vị trí rừng. Gank đường đang thắng và có mặt ở mọi mục tiêu."
        elif is_jungle:
            focus = "Nền tảng ổn. Theo dõi rừng địch và đổi mục tiêu ngay khi địch lộ ở phía bên kia."
        elif is_support and vis_min < 1.0:
            focus = f"Tầm nhìn {vis_min:.1f}/phút còn thấp. Mỗi lần về mua 1 mắt kiểm soát, cắm sông và rừng địch."
        elif is_support:
            focus = "Nền tảng ổn. Roam cùng rừng sau khi đẩy lính, giữ mắt trước mục tiêu 45 giây."
        elif cs_min < 6.0:
            focus = f"Cải thiện chỉ số lính ({cs_min:.1f} -> 6.5+ CS/phút)."
        else:
            focus = "Nền tảng ổn. Tập trung setup mục tiêu sớm 45 giây."

        death_list = ", ".join(f"{d / 60.0:.1f}" for d in death_times) or "không chết"

        first_cs: dict[int, tuple[float, int]] = {}
        last_cs: dict[int, tuple[float, int]] = {}
        for snap in self.snapshots:
            b = int(snap["t"] // 300)
            first_cs.setdefault(b, (snap["t"], snap["cs"]))
            last_cs[b] = (snap["t"], snap["cs"])
        worst = None
        for b, (t0, c0) in first_cs.items():
            t1, c1 = last_cs[b]
            if t1 - t0 >= 240:
                rate = (c1 - c0) / ((t1 - t0) / 60.0)
                if worst is None or rate < worst[0]:
                    worst = (rate, t0 / 60.0, t1 / 60.0)

        stat = f"Tầm nhìn/phút: {vis_min:.1f}" if is_support else f"CS/phút: {cs_min:.1f}"
        lines = [
            f"Thời lượng: {mins:.1f}p | KDA: {last['kills']}/{last['deaths']}/{last['assists']} | "
            f"{stat} | Chết <=15p: {early_deaths} | Tầm nhìn: {last.get('wardScore', 0)}",
            f"Chết ở phút: {death_list}",
        ]
        if team_deaths:
            lines.append(f"Team: {team_kills} mạng / {team_deaths} chết — bạn chiếm {last['deaths'] / team_deaths * 100:.0f}% số mạng chết")
        if worst is not None and not is_support:
            lines.append(f"CS tệ nhất: phút {worst[1]:.0f}-{worst[2]:.0f} ({worst[0]:.1f} lính/phút)")
        if last.get("gold", 0) >= 1300:
            lines.append(f"Kết trận còn {int(last['gold'])} vàng chưa tiêu — mua đồ trước khi giao tranh cuối.")
        if poor_deaths >= 3:
            lines.append(f"{poor_deaths}/{len(death_times)} lần chết khi chưa đủ 700 vàng — về mua đồ trước khi giao tranh.")
        if self.death_log:
            # ponytail: live events only — saved .json holds snapshots, no event log, so replayed old matches stay blank
            lines.append("Vì sao chết: " + " | ".join(f"{_mmss(t)} {c}" for t, c in self.death_log))
        if is_jungle:
            objs = [
                f"{vi} {mine.get(k, 0)}-{theirs.get(k, 0)}"
                for k, vi in (("DragonKill", "Rồng"), ("Elder", "Rồng Ngàn Tuổi"), ("HordeKill", "Bọ"), ("HeraldKill", "Sứ Giả"), ("BaronKill", "Baron"))
                if k == "DragonKill" or mine.get(k) or theirs.get(k)
            ]
            lines.append(
                f"Rừng: mục tiêu (mình-địch) {', '.join(objs)} | Tham gia giao tranh: {kp_pct}% | "
                f"CS/phút: {cs_min:.1f} (chuẩn 5.5+)"
            )
            # first-clear pace vs target (F1-style split: compare to the same target every game)
            fc = next((s for s in self.snapshots if s["t"] >= FIRST_CLEAR_CHECK), None)
            if fc and fc["t"] <= FIRST_CLEAR_CHECK + 60:
                verdict = "đạt" if fc["cs"] >= FULL_CLEAR_CS * 0.9 else "chậm"
                lines.append(f"Vòng rừng đầu: {fc['cs']} lính lúc {_mmss(fc['t'])} (mục tiêu ~{FULL_CLEAR_CS} lúc {_mmss(FIRST_CLEAR_CHECK)}, {verdict})")
        if self.death_causes and last["deaths"] >= 3:
            worst_cause, n = max(self.death_causes.items(), key=lambda kv: kv[1])
            lines.append(f"Thói quen đắt nhất: {worst_cause} ({n} lần chết). {DEATH_ADVICE[worst_cause]}")
        lines.append(f"Ván sau tập trung: {focus}")
        return "\n".join(lines)


def save_report(coach: Coach) -> Path | None:
    if not coach.snapshots:
        return None
    LOG_DIR.mkdir(parents=True, exist_ok=True)
    ts = time.strftime("%Y%m%d_%H%M%S")
    summary = coach.summarize()
    txt_path = LOG_DIR / f"match_{ts}.txt"
    txt_path.write_text(summary + "\n", encoding="utf-8")
    (LOG_DIR / f"match_{ts}.json").write_text(json.dumps(coach.snapshots), encoding="utf-8")
    return txt_path


def _live_coach(habits: set[str]) -> Coach:
    # self-test mocks jump straight to mid-game times; behave as if attached from minute 0
    c = Coach(habits=habits)
    c.attached = True
    return c


def run_self_test() -> None:
    global _WRITE_STATUS
    _WRITE_STATUS = False
    c = _live_coach({"mid_death_cluster", "mid_cs_drop", "low_kp"})
    base = {
        "gameData": {"gameTime": 255.0},
        "activePlayer": {"riotId": "Me#VN2", "currentGold": 1350.0},
        "allPlayers": [
            {"riotId": "Me#VN2", "team": "ORDER", "championName": "Ahri", "position": "MIDDLE", "isDead": False, "scores": {"kills": 1, "deaths": 0, "assists": 0, "creepScore": 22}},
            {"riotId": "Enemy#VN2", "team": "CHAOS", "championName": "Zed", "position": "MIDDLE", "isDead": False, "scores": {"kills": 4, "deaths": 0, "assists": 0, "creepScore": 30}},
        ],
        "events": {"Events": []},
    }
    tips = c.step(base)
    assert any("Đánh Ahri" in x for x in tips), tips
    assert any("Gặp Zed" in x for x in tips), tips
    assert any("1350 vàng" in x for x in tips), tips
    assert any("Đầu trận:" in x for x in tips), tips
    assert any("Khái niệm macro:" in x for x in tips), tips
    assert any("Còn 45 giây ra Rồng" in x for x in tips), tips
    assert any("Zed đã có 4 mạng" in x for x in tips), tips

    base["gameData"]["gameTime"] = 305.0
    base["allPlayers"][0]["scores"]["deaths"] = 1
    tips_cs = c.step(base)
    assert any("CS đang" in x for x in tips_cs), tips_cs
    base["gameData"]["gameTime"] = 360.0
    base["allPlayers"][0]["scores"]["deaths"] = 2
    tips2 = c.step(base)
    assert any("Chết 2 mạng" in x for x in tips2), tips2
    assert any("Vừa hồi sinh đừng chạy lại chỗ cũ" in x for x in tips2), tips2
    base["gameData"]["gameTime"] = 420.0
    base["allPlayers"][0]["scores"]["deaths"] = 3
    tips3death = c.step(base)
    assert any("Mạng thứ 3 trước phút 15" in x for x in tips3death), tips3death

    roam = {
        "gameData": {"gameTime": 200.0},
        "activePlayer": {"riotId": "Me#VN2", "currentGold": 300.0},
        "allPlayers": [
            {"riotId": "Me#VN2", "team": "ORDER", "championName": "Jinx", "position": "BOTTOM", "isDead": False, "scores": {"kills": 0, "deaths": 0, "assists": 0, "creepScore": 20}},
            {"riotId": "AllySup#VN2", "team": "ORDER", "championName": "Lulu", "position": "UTILITY", "isDead": False, "scores": {"kills": 0, "deaths": 0, "assists": 0, "creepScore": 3}},
            {"riotId": "OppAdc#VN2", "team": "CHAOS", "championName": "Caitlyn", "position": "BOTTOM", "isDead": False, "scores": {"kills": 0, "deaths": 0, "assists": 0, "creepScore": 25}},
            {"riotId": "OppSup#VN2", "team": "CHAOS", "championName": "Thresh", "position": "UTILITY", "isDead": False, "scores": {"kills": 0, "deaths": 0, "assists": 0, "creepScore": 4}},
        ],
        "events": {"Events": []},
    }
    c_roam = _live_coach(set())
    assert not any("mất hút" in x for x in c_roam.step(roam)), "support-chua-roam"
    roam["gameData"]["gameTime"] = 300.0
    roam["allPlayers"][2]["scores"]["creepScore"] = 35  # ADC địch vẫn farm, hỗ trợ đứng im
    tips_roam = c_roam.step(roam)
    assert any("Hỗ trợ địch Thresh mất hút" in x for x in tips_roam), tips_roam
    base["gameData"]["gameTime"] = 610.0
    base["allPlayers"][1]["isDead"] = True
    base["allPlayers"].append({"riotId": "Enemy2#VN2", "team": "CHAOS", "championName": "Lux", "isDead": True, "scores": {"kills": 0, "deaths": 1, "assists": 0, "creepScore": 10}})
    tips3 = c.step(base)
    assert any("Địch đang chết 2 người" in x for x in tips3), tips3
    assert any("Đẩy lính vào trụ địch rồi biến về" in x for x in tips3), tips3
    base["gameData"]["gameTime"] = 905.0
    tips_habit = c.step(base)
    assert any("Cảnh báo thói quen cũ:" in x for x in tips_habit), tips_habit

    deny = {
        "gameData": {"gameTime": 600.0},
        "activePlayer": {"riotId": "Me#VN2", "currentGold": 500.0},
        "allPlayers": [
            {"riotId": "Me#VN2", "team": "ORDER", "championName": "Jhin", "position": "BOTTOM", "isDead": False, "scores": {"kills": 0, "deaths": 1, "assists": 0, "creepScore": 40}},
            {"riotId": "Opp#VN2", "team": "CHAOS", "championName": "Caitlyn", "position": "BOTTOM", "isDead": False, "scores": {"kills": 2, "deaths": 0, "assists": 0, "creepScore": 70}},
        ],
        "events": {"Events": []},
    }
    c3 = _live_coach(set())
    deny["allPlayers"][1]["items"] = [{"price": 2600}, {"price": 3000}]
    tips_deny0 = c3.step(deny)
    assert any("2 món" in x for x in tips_deny0), tips_deny0
    deny["gameData"]["gameTime"] = 730.0
    deny["allPlayers"][0]["scores"]["creepScore"] = 48
    deny["allPlayers"][1]["scores"]["creepScore"] = 95
    tips_deny = c3.step(deny)
    assert any("phá farm liên tục" in x for x in tips_deny), tips_deny

    gank = {
        "gameData": {"gameTime": 400.0},
        "activePlayer": {"riotId": "Me#VN2", "currentGold": 0.0},
        "allPlayers": [
            {"riotId": "Me#VN2", "team": "ORDER", "championName": "Ahri", "position": "MIDDLE", "isDead": False, "scores": {"kills": 0, "deaths": 0, "assists": 0, "creepScore": 50}},
            {"riotId": "Ally#VN2", "team": "ORDER", "championName": "Garen", "position": "TOP", "isDead": True, "scores": {"kills": 0, "deaths": 1, "assists": 0, "creepScore": 30}},
            {"riotId": "Jg#VN2", "team": "CHAOS", "championName": "LeeSin", "position": "JUNGLE", "isDead": False, "scores": {"kills": 0, "deaths": 0, "assists": 1, "creepScore": 20}},
        ],
        "events": {"Events": [{"EventID": 99, "EventName": "Kill", "EventTime": 399.0, "KillerName": "Enemy#VN2", "VictimName": "Ally#VN2", "Assisters": ["Jg#VN2"]}]},
    }
    tips_gank = _live_coach(set()).step(gank)
    assert any("Rừng địch LeeSin" in x and "đường trên" in x for x in tips_gank), tips_gank

    deny["gameData"]["gameTime"] = 780.0
    deny["allPlayers"][0]["scores"]["deaths"] = 3
    c3.step(deny)
    summ3 = c3.summarize()
    assert "Chết ở phút:" in summ3, summ3
    assert "Chết dồn cụm" in summ3, summ3

    # every role hears why it died, and the reason survives into the report
    death = {
        "gameData": {"gameTime": 500.0},
        "activePlayer": {"riotId": "Me#VN2", "currentGold": 300.0},
        "allPlayers": [
            {"riotId": "Me#VN2", "team": "ORDER", "championName": "Ahri", "position": "MIDDLE", "isDead": True, "scores": {"kills": 0, "deaths": 1, "assists": 0, "creepScore": 50}},
            {"riotId": "Jg#VN2", "team": "CHAOS", "championName": "LeeSin", "position": "JUNGLE", "isDead": False, "scores": {"kills": 1, "deaths": 0, "assists": 0, "creepScore": 20}},
        ],
        "events": {"Events": [{"EventID": 501, "EventName": "ChampionKill", "EventTime": 495.0, "KillerName": "Jg#VN2", "VictimName": "Me#VN2", "Assisters": []}]},
    }
    c4 = _live_coach(set())
    tips_death = c4.step(death)
    assert any("Nguyên nhân chết" in x and "bị rừng địch bắt lẻ" in x for x in tips_death), tips_death
    assert "Vì sao chết: 8:15 bị rừng địch bắt lẻ" in c4.summarize(), c4.summarize()

    # ADC in a lost game: wave discipline at 14:00 + one "play from behind" call, never repeated
    behind = {
        "gameData": {"gameTime": 900.0},
        "activePlayer": {"riotId": "Me#VN2", "currentGold": 800.0},
        "allPlayers": [
            {"riotId": "Me#VN2", "team": "ORDER", "championName": "Jinx", "position": "BOTTOM", "isDead": False, "scores": {"kills": 1, "deaths": 1, "assists": 0, "creepScore": 120}},
            {"riotId": "Sup#VN2", "team": "ORDER", "championName": "Lulu", "position": "UTILITY", "isDead": False, "scores": {"kills": 0, "deaths": 7, "assists": 1, "creepScore": 10}},
            {"riotId": "Mid#VN2", "team": "ORDER", "championName": "Ahri", "position": "MIDDLE", "isDead": False, "scores": {"kills": 1, "deaths": 8, "assists": 0, "creepScore": 120}},
            {"riotId": "Jg#VN2", "team": "ORDER", "championName": "Vi", "position": "JUNGLE", "isDead": False, "scores": {"kills": 0, "deaths": 6, "assists": 1, "creepScore": 60}},
            {"riotId": "Top#VN2", "team": "ORDER", "championName": "Garen", "position": "TOP", "isDead": False, "scores": {"kills": 0, "deaths": 5, "assists": 0, "creepScore": 110}},
            {"riotId": "E1#VN2", "team": "CHAOS", "championName": "Ashe", "position": "BOTTOM", "isDead": False, "scores": {"kills": 6, "deaths": 0, "assists": 4, "creepScore": 150}},
        ],
        "events": {"Events": []},
    }
    c5 = _live_coach(set())
    tips_behind = c5.step(behind)
    assert any("không cần thắng đường" in x for x in tips_behind), tips_behind
    tips_mid = c5.step(behind)
    assert any("giữ thế lính" in x for x in tips_mid), tips_mid
    assert not any("không cần thắng đường" in x for x in tips_mid), "behind tip must fire once per match"

    cs = Coach(habits=set())
    cs.snapshots = [
        {"t": 600, "cs": 100, "gold": 500, "deaths": 0, "kills": 0, "assists": 0, "wardScore": 0},
        {"t": 899, "cs": 120, "gold": 500, "deaths": 0, "kills": 0, "assists": 0, "wardScore": 0},
    ]
    assert "4.0 lính/phút" in cs.summarize(), cs.summarize()

    # dying poor (gold < 700 before death) is the dominant pattern in every saved log
    poor = Coach(habits=set())
    poor.snapshots = [
        {"t": 300, "cs": 20, "gold": 400, "deaths": 0, "kills": 0, "assists": 0, "wardScore": 0},
        {"t": 600, "cs": 40, "gold": 200, "deaths": 1, "kills": 0, "assists": 0, "wardScore": 0},
        {"t": 900, "cs": 60, "gold": 300, "deaths": 2, "kills": 0, "assists": 0, "wardScore": 0},
        {"t": 1200, "cs": 80, "gold": 900, "deaths": 3, "kills": 0, "assists": 0, "wardScore": 0},
    ]
    sp = poor.summarize()
    assert "3/3 lần chết khi chưa đủ 700 vàng" in sp, sp

    # habit line needs a real sample, not one death
    poor.death_causes = {"thua đổi chiêu tay đôi": 1}
    few = Coach(habits=set())
    few.snapshots = [
        {"t": 300, "cs": 20, "gold": 900, "deaths": 0, "kills": 0, "assists": 0, "wardScore": 0},
        {"t": 600, "cs": 40, "gold": 900, "deaths": 1, "kills": 0, "assists": 0, "wardScore": 0},
    ]
    few.death_causes = dict(poor.death_causes)
    assert "Thói quen đắt nhất" not in few.summarize(), few.summarize()
    poor.snapshots += [
        {"t": 1500, "cs": 100, "gold": 900, "deaths": 4, "kills": 0, "assists": 0, "wardScore": 0},
        {"t": 1800, "cs": 120, "gold": 900, "deaths": 5, "kills": 0, "assists": 0, "wardScore": 0},
    ]
    assert "Thói quen đắt nhất" in poor.summarize(), poor.summarize()

    over = {
        "gameData": {"gameTime": 800.0},
        "activePlayer": {"riotId": "Me#VN2", "currentGold": 0.0},
        "allPlayers": [
            {"riotId": "Me#VN2", "team": "ORDER", "championName": "Jhin", "position": "BOTTOM", "level": 9, "isDead": True, "scores": {"kills": 3, "deaths": 1, "assists": 2, "creepScore": 70}},
            {"riotId": "Ally#VN2", "team": "ORDER", "championName": "Lulu", "position": "UTILITY", "level": 8, "isDead": False, "scores": {"kills": 1, "deaths": 0, "assists": 4, "creepScore": 6}},
        ],
        "events": {"Events": [{"EventID": 1, "EventName": "Kill", "EventTime": 790.0, "KillerName": "Me#VN2", "VictimName": "Opp#VN2", "Assisters": []}]},
    }
    tips_over = _live_coach(set()).step(over)
    assert any("ăn mạng xong lại chết" in x for x in tips_over), tips_over

    tf = {
        "gameData": {"gameTime": 900.0},
        "activePlayer": {"riotId": "Me#VN2", "currentGold": 0.0},
        "allPlayers": [
            {"riotId": "Me#VN2", "team": "ORDER", "championName": "Jhin", "position": "BOTTOM", "level": 11, "isDead": False, "scores": {"kills": 2, "deaths": 1, "assists": 2, "creepScore": 100}},
            {"riotId": "Ally#VN2", "team": "ORDER", "championName": "Garen", "position": "TOP", "level": 11, "isDead": False, "scores": {"kills": 2, "deaths": 1, "assists": 1, "creepScore": 90}},
            {"riotId": "AllySup#VN2", "team": "ORDER", "championName": "Lulu", "position": "UTILITY", "level": 9, "isDead": True, "scores": {"kills": 0, "deaths": 2, "assists": 3, "creepScore": 8}},
            {"riotId": "E1#VN2", "team": "CHAOS", "championName": "Zed", "position": "MIDDLE", "level": 11, "isDead": True, "scores": {"kills": 3, "deaths": 2, "assists": 0, "creepScore": 95}},
            {"riotId": "E2#VN2", "team": "CHAOS", "championName": "Malphite", "position": "TOP", "level": 11, "isDead": True, "scores": {"kills": 1, "deaths": 2, "assists": 1, "creepScore": 90}},
            {"riotId": "E3#VN2", "team": "CHAOS", "championName": "Jinx", "position": "BOTTOM", "level": 11, "isDead": False, "scores": {"kills": 4, "deaths": 0, "assists": 1, "creepScore": 110}},
        ],
        "events": {"Events": [{"EventID": 7, "EventName": "Kill", "EventTime": 896.0, "KillerName": "Ally#VN2", "VictimName": "E1#VN2", "Assisters": []}]},
    }
    c5 = _live_coach(set())
    tips_tf = c5.step(tf)
    assert any("Team đang đánh nhau và đang hơn người" in x for x in tips_tf), tips_tf
    c5.last_fight_ping = -999.0
    tf["gameData"]["gameTime"] = 1000.0
    tf["events"]["Events"] = [{"EventID": 8, "EventName": "Kill", "EventTime": 996.0, "KillerName": "Me#VN2", "VictimName": "E3#VN2", "Assisters": []}]
    for p in tf["allPlayers"]:
        p["isDead"] = False
    assert any("đang đánh nhau. Ở gần thì vào cùng" in x for x in c5.step(tf)), "teamfight even call miss"

    for p in tf["allPlayers"]:
        p["isDead"] = False
    tf["gameData"]["gameTime"] = 1000.0
    tf["allPlayers"][0]["scores"]["creepScore"] = 120
    tf["allPlayers"][2]["scores"]["deaths"] = 6
    tf["allPlayers"][3]["scores"]["deaths"] = 0
    tf["allPlayers"][4]["scores"]["deaths"] = 0
    c5.step(tf)
    summ_tf = c5.summarize()
    assert "Team:" in summ_tf, summ_tf
    assert "đủ trách nhiệm" in summ_tf, summ_tf
    assert "CS tệ nhất" not in summ_tf, f"short window must not be reported: {summ_tf}"
    c5.snapshots[-1]["gold"] = 2828
    assert "vàng chưa tiêu" in c5.summarize(), c5.summarize()

    sup = {
        "gameData": {"gameTime": 600.0},
        "activePlayer": {"riotId": "Me#VN2", "currentGold": 500.0},
        "allPlayers": [
            {"riotId": "Me#VN2", "team": "ORDER", "championName": "Lulu", "position": "UTILITY", "level": 6, "isDead": False, "scores": {"kills": 0, "deaths": 0, "assists": 5, "creepScore": 6, "wardScore": 3.0}},
            {"riotId": "Adc#VN2", "team": "ORDER", "championName": "Jinx", "position": "BOTTOM", "level": 7, "isDead": False, "scores": {"kills": 1, "deaths": 0, "assists": 0, "creepScore": 40}},
            {"riotId": "OppSup#VN2", "team": "CHAOS", "championName": "Thresh", "position": "UTILITY", "level": 8, "isDead": False, "scores": {"kills": 0, "deaths": 1, "assists": 2, "creepScore": 9}},
            {"riotId": "OppAdc#VN2", "team": "CHAOS", "championName": "Caitlyn", "position": "BOTTOM", "level": 8, "isDead": False, "scores": {"kills": 2, "deaths": 0, "assists": 0, "creepScore": 80}},
        ],
        "events": {"Events": []},
    }
    c4 = _live_coach(set())
    tips_sup = c4.step(sup)
    assert not any("CS đang" in x for x in tips_sup), tips_sup
    assert not any("thua 2 cấp" in x for x in tips_sup), tips_sup
    assert any("Tầm nhìn" in x and "mỗi phút" in x for x in tips_sup), tips_sup
    assert any("ADC mình kém" in x for x in tips_sup), tips_sup
    summ_sup = c4.summarize()
    assert "Tầm nhìn/phút" in summ_sup and "CS/phút" not in summ_sup, summ_sup

    assert "nhiều tank" in pick_advice(["Ornn", "Sion"]), pick_advice(["Ornn", "Sion"])
    assert "nhiều tank" in pick_advice(["Tahm Kench", "Malphite"]), pick_advice(["Tahm Kench", "Malphite"])
    assert "hồi máu" in pick_advice(["Dr. Mundo"]), pick_advice(["Dr. Mundo"])
    assert "hồi máu" in pick_advice(["Soraka"]), pick_advice(["Soraka"])
    assert "mỏng" in pick_advice(["Zed", "Lux", "Jinx", "Ahri"]), pick_advice(["Zed", "Lux", "Jinx", "Ahri"])
    assert pick_advice([]) is None
    # support must not be told to pick an assassin; the CS habit only applies to farming roles
    assert "mage support" in (pick_advice(["Zed", "Lux", "Jinx", "Ahri"], role="UTILITY") or "")
    assert "Nautilus" in (pick_advice(["Ornn", "Sion"], role="UTILITY") or ""), "no Vayne advice on support"
    assert "Vayne" in (pick_advice(["Ornn", "Sion"]) or ""), "ADC keeps the %HP pick"
    assert "tụt lính" in (pick_advice(["Ornn"], habits={"mid_cs_drop"}) or "")
    assert "tụt lính" not in (pick_advice(["Ornn"], role="UTILITY", habits={"mid_cs_drop"}) or ""), "support farms nothing"

    # JUNGLE: opening, smite, lvl3, scuttle, objective pre-timers, gank priority,
    # enemy jungler death/sighting, objective events, CS pace, recall, summary
    jg = {
        "gameData": {"gameTime": 170.0},
        "activePlayer": {"riotId": "Me#VN2", "currentGold": 0.0},
        "allPlayers": [
            {"riotId": "Me#VN2", "team": "ORDER", "championName": "Graves", "position": "JUNGLE", "level": 3, "isDead": False, "scores": {"kills": 0, "deaths": 0, "assists": 0, "creepScore": 12}},
            {"riotId": "Top#VN2", "team": "ORDER", "championName": "Garen", "position": "TOP", "level": 5, "isDead": False, "scores": {"kills": 2, "deaths": 0, "assists": 0, "creepScore": 30}},
            {"riotId": "Mid#VN2", "team": "ORDER", "championName": "Ahri", "position": "MIDDLE", "level": 4, "isDead": False, "scores": {"kills": 0, "deaths": 0, "assists": 0, "creepScore": 25}},
            {"riotId": "Adc#VN2", "team": "ORDER", "championName": "Jinx", "position": "BOTTOM", "level": 3, "isDead": False, "scores": {"kills": 0, "deaths": 1, "assists": 0, "creepScore": 20}},
            {"riotId": "ETop#VN2", "team": "CHAOS", "championName": "Darius", "position": "TOP", "level": 3, "isDead": False, "scores": {"kills": 0, "deaths": 2, "assists": 0, "creepScore": 22}},
            {"riotId": "EMid#VN2", "team": "CHAOS", "championName": "Zed", "position": "MIDDLE", "level": 4, "isDead": False, "scores": {"kills": 0, "deaths": 0, "assists": 0, "creepScore": 25}},
            {"riotId": "EAdc#VN2", "team": "CHAOS", "championName": "Caitlyn", "position": "BOTTOM", "level": 4, "isDead": False, "scores": {"kills": 1, "deaths": 0, "assists": 0, "creepScore": 28}},
            {"riotId": "EJg#VN2", "team": "CHAOS", "championName": "Lee Sin", "position": "JUNGLE", "level": 3, "isDead": False, "scores": {"kills": 0, "deaths": 0, "assists": 0, "creepScore": 14}},
        ],
        "events": {"Events": []},
    }
    c6 = _live_coach(set())
    tj = c6.step(jg)
    assert any("Rừng Graves" in x for x in tj), tj
    assert any("Trừng Phạt:" in x for x in tj), tj
    assert any("Cấp 3 rồi" in x for x in tj), tj
    assert any("Cua sông ra lúc 2:55" in x for x in tj), tj
    assert any("Mở màn: chọn hướng dọn rừng" in x for x in tj), tj
    assert not any("tập trung last hit" in x for x in tj), tj
    assert not any("rừng địch sắp dọn xong" in x for x in tj), tj
    jg["gameData"]["gameTime"] = 215.0
    tj = c6.step(jg)
    assert any("Ưu tiên gank đường trên" in x and "Garen" in x for x in tj), tj
    assert any("giây ra Rồng" in x and "giữ Trừng Phạt" in x for x in tj), tj

    # enemy jungler dies while Dragon is up (ChampionKill = real live API event name)
    jg["gameData"]["gameTime"] = 400.0
    jg["activePlayer"]["currentGold"] = 1400.0
    jg["allPlayers"][7].update({"isDead": True, "respawnTimer": 12.0})
    jg["allPlayers"][0]["scores"].update({"kills": 1, "creepScore": 15})
    jg["allPlayers"][1]["scores"]["kills"] = 3
    jg["events"]["Events"] = [{"EventID": 1, "EventName": "ChampionKill", "EventTime": 398.0, "KillerName": "Me", "VictimName": "EJg", "Assisters": []}]
    tj = c6.step(jg)
    assert any("Rừng địch Lee Sin vừa chết" in x and "12 giây" in x and "Ăn Rồng ngay" in x for x in tj), tj
    assert any("Dọn nốt bãi gần rồi biến về" in x for x in tj), tj
    assert any("CS rừng đang" in x for x in tj), tj

    # objective events: we take Dragon, enemy takes grubs (3 HordeKill -> spoken once)
    jg["gameData"]["gameTime"] = 520.0
    jg["activePlayer"]["currentGold"] = 0.0
    jg["allPlayers"][7].update({"isDead": False, "respawnTimer": 0.0})
    jg["events"]["Events"] += [
        {"EventID": 2, "EventName": "DragonKill", "EventTime": 430.0, "KillerName": "Me", "DragonType": "Fire", "Stolen": "False"},
        {"EventID": 3, "EventName": "HordeKill", "EventTime": 500.0, "KillerName": "EJg"},
        {"EventID": 4, "EventName": "HordeKill", "EventTime": 502.0, "KillerName": "EJg"},
        {"EventID": 5, "EventName": "HordeKill", "EventTime": 504.0, "KillerName": "EJg"},
        {"EventID": 6, "EventName": "ChampionKill", "EventTime": 515.0, "KillerName": "EAdc", "VictimName": "Adc", "Assisters": ["EJg"]},
    ]
    tj = c6.step(jg)
    assert any("Team mình lấy Rồng" in x and "12:10" in x for x in tj), tj
    assert sum("Địch lấy Bọ Hư Không" in x for x in tj) == 1, tj
    assert any("Rừng địch Lee Sin vừa gank đường dưới" in x and "phía trên" in x for x in tj), tj
    summ_jg = c6.summarize()
    assert "Rừng: mục tiêu (mình-địch) Rồng 1-0, Bọ 0-3" in summ_jg, summ_jg
    assert "Tham gia giao tranh:" in summ_jg, summ_jg
    assert "Nhịp farm rừng chậm" in summ_jg, summ_jg

    # soul point then Elder timer
    c7 = _live_coach(set())
    jg["events"]["Events"] = [
        {"EventID": 10 + i, "EventName": "DragonKill", "EventTime": at, "KillerName": "EJg", "DragonType": "Fire"}
        for i, at in enumerate((300.0, 700.0, 1100.0))
    ]
    jg["gameData"]["gameTime"] = 1325.0
    tj = c7.step(jg)
    assert any("Rồng linh hồn của địch" in x for x in tj), tj
    jg["events"]["Events"].append({"EventID": 20, "EventName": "DragonKill", "EventTime": 1400.0, "KillerName": "EJg", "DragonType": "Fire"})
    jg["gameData"]["gameTime"] = 1690.0
    tj = c7.step(jg)
    assert any("Còn 70 giây ra Rồng Ngàn Tuổi" in x and "cả team" in x for x in tj), tj

    # Attach mid-game: many old events must stay silent, state still updated
    mid = json.loads(json.dumps(jg))
    mid["gameData"]["gameTime"] = 845.0
    mid["activePlayer"]["currentGold"] = 2500.0
    mid["allPlayers"][0]["scores"].update({"kills": 2, "deaths": 3, "assists": 4, "creepScore": 40})
    mid["allPlayers"][4]["scores"]["kills"] = 6
    mid["allPlayers"][7].update({"isDead": False, "respawnTimer": 0.0})
    mid["events"]["Events"] = [
        {"EventID": 0, "EventName": "GameStart", "EventTime": 0.0},
        {"EventID": 1, "EventName": "ChampionKill", "EventTime": 200.0, "KillerName": "EAdc", "VictimName": "Adc", "Assisters": ["EJg"]},
        {"EventID": 2, "EventName": "ChampionKill", "EventTime": 300.0, "KillerName": "ETop", "VictimName": "Me", "Assisters": []},
        {"EventID": 3, "EventName": "ChampionKill", "EventTime": 330.0, "KillerName": "EMid", "VictimName": "Me", "Assisters": []},
        {"EventID": 4, "EventName": "DragonKill", "EventTime": 360.0, "KillerName": "EJg", "DragonType": "Fire"},
        {"EventID": 5, "EventName": "ChampionKill", "EventTime": 500.0, "KillerName": "Me", "VictimName": "EJg", "Assisters": []},
        {"EventID": 6, "EventName": "HordeKill", "EventTime": 520.0, "KillerName": "Me"},
        {"EventID": 7, "EventName": "HordeKill", "EventTime": 522.0, "KillerName": "Me"},
        {"EventID": 8, "EventName": "HordeKill", "EventTime": 524.0, "KillerName": "Me"},
        {"EventID": 9, "EventName": "TurretKilled", "EventTime": 600.0, "TurretKilled": "Turret_T2_R_03_A", "KillerName": "ETop"},
        {"EventID": 10, "EventName": "DragonKill", "EventTime": 700.0, "KillerName": "Me", "DragonType": "Water"},
        {"EventID": 11, "EventName": "ChampionKill", "EventTime": 800.0, "KillerName": "EJg", "VictimName": "Top", "Assisters": []},
        {"EventID": 12, "EventName": "ChampionKill", "EventTime": 838.0, "KillerName": "ETop", "VictimName": "Me", "Assisters": []},
    ]
    c8 = Coach(habits={"mid_death_cluster", "low_kp"})
    t_att = c8.step(mid)
    assert t_att == ["Đã kết nối, trận đang ở phút 14. Sứ Giả ra lúc 15:00."], t_att
    assert c8.obj_taken["mine"] == {"HordeKill": 3, "DragonKill": 1}, c8.obj_taken
    assert c8.obj_taken["theirs"] == {"DragonKill": 1}, c8.obj_taken
    assert c8.enemy_jg_seen == (800.0, "top"), c8.enemy_jg_seen
    assert c8.ejg.confirmed == (800.0, "đường trên", "top"), c8.ejg.confirmed  # tracker seeded silently from history
    assert c8.death_times == [] and c8.prev_deaths == 3, c8.death_times
    assert len(c8.seen_events) == 13 and c8.objective_lost_while_dead == 0
    past = ("Địch lấy", "Team mình lấy", "vừa gank", "vừa chết", "Chết 2 mạng", "Khái niệm macro", "Mở màn",
            "Đầu trận", "Cấp 3", "Cua sông", "Trừng Phạt:", "đã có 6 mạng", "thói quen cũ", "vàng")
    mid["gameData"]["gameTime"] = 850.0
    t_after = c8.step(mid)
    assert not any(k in x for x in t_after for k in past), t_after
    # something new after attach is spoken
    mid["gameData"]["gameTime"] = 860.0
    mid["allPlayers"][7].update({"isDead": True, "respawnTimer": 20.0})
    mid["events"]["Events"].append({"EventID": 13, "EventName": "ChampionKill", "EventTime": 856.0, "KillerName": "Mid", "VictimName": "EJg", "Assisters": ["Me"]})
    t_new = c8.step(mid)
    assert any("Rừng địch Lee Sin vừa chết" in x for x in t_new), t_new
    mid["events"]["Events"].append({"EventID": 14, "EventName": "ChampionKill", "EventTime": 862.0, "KillerName": "EMid", "VictimName": "Me", "Assisters": []})
    mid["allPlayers"][0]["scores"]["deaths"] = 4
    mid["gameData"]["gameTime"] = 865.0
    c8.step(mid)
    assert c8.death_times == [865.0], c8.death_times
    # early first poll (< CATCHUP_MIN_T) keeps normal opening flow
    early = json.loads(json.dumps(jg))
    early["gameData"]["gameTime"] = 40.0
    early["events"]["Events"] = []
    assert any("Mở màn" in x for x in Coach(habits=set()).step(early))
    assert c8.ejg.confirmed == (856.0, "đường giữa", "mid"), c8.ejg.confirmed  # victim jungler -> killer's lane

    run_jungle_extension_tests()
    assert "Ván sau tập trung:" in c.summarize()
    print("SELF-TEST PASSED")


def _jg_game(t: float, gold: float = 0.0, me_cs: int = 30, me_lvl: int = 6, me_champ: str = "Graves") -> dict:
    def pl(rid: str, team: str, champ: str, pos: str, lvl: int, cs: int) -> dict:
        return {"riotId": f"{rid}#VN2", "team": team, "championName": champ, "position": pos, "level": lvl, "isDead": False,
                "scores": {"kills": 0, "deaths": 0, "assists": 0, "creepScore": cs}}
    return {
        "gameData": {"gameTime": t, "gameMode": "CLASSIC", "mapNumber": 11},
        "activePlayer": {"riotId": "Me#VN2", "currentGold": gold},
        "allPlayers": [
            pl("Me", "ORDER", me_champ, "JUNGLE", me_lvl, me_cs),
            pl("Top", "ORDER", "Garen", "TOP", 6, 40), pl("Mid", "ORDER", "Ahri", "MIDDLE", 6, 40),
            pl("Adc", "ORDER", "Jinx", "BOTTOM", 6, 40), pl("Sup", "ORDER", "Lulu", "UTILITY", 5, 5),
            pl("ETop", "CHAOS", "Darius", "TOP", 6, 40), pl("EMid", "CHAOS", "Zed", "MIDDLE", 6, 40),
            pl("EAdc", "CHAOS", "Caitlyn", "BOTTOM", 6, 40), pl("ESup", "CHAOS", "Thresh", "UTILITY", 5, 5),
            pl("EJg", "CHAOS", "Lee Sin", "JUNGLE", 6, 30),
        ],
        "events": {"Events": []},
    }


def run_jungle_extension_tests() -> None:
    ME, TOP, MID, _ADC, _SUP, ETOP, _EMID, _EADC, ESUP, EJG = range(10)

    def say(c: Coach, g: dict) -> list[str]:
        return c.step(g)

    def has(tips: list[str], *parts: str) -> bool:
        return any(all(p in x for p in parts) for x in tips)

    # A) gank cases chosen from live state
    g = _jg_game(400.0)
    g["allPlayers"][MID].update({"level": 7})
    g["allPlayers"][MID]["scores"]["kills"] = 1
    tips = say(_live_coach(set()), g)
    assert has(tips, "Ưu tiên gank đường giữa", "Ahri"), tips
    assert has(tips, "Cấp 6 rồi, nhớ nâng chiêu cuối", "cửa gank"), tips
    g = _jg_game(400.0)
    g["allPlayers"][MID].update({"level": 8})
    g["allPlayers"][MID]["scores"]["kills"] = 3
    assert has(say(_live_coach(set()), g), "Có thể lặn trụ đường giữa"), "dive miss"
    g = _jg_game(400.0)
    g["allPlayers"][ESUP]["isDead"] = True
    assert has(say(_live_coach(set()), g), "Hỗ trợ địch Thresh đang chết", "gank đường dưới"), "bot double-kill window miss"
    g = _jg_game(400.0)
    g["allPlayers"][TOP].update({"isDead": True, "respawnTimer": 8.0})
    assert has(say(_live_coach(set()), g), "Darius đang đẩy vào trụ", "Garen"), "overextended top miss"
    g = _jg_game(400.0)
    g["allPlayers"][TOP]["scores"]["deaths"] = 3
    g["allPlayers"][ETOP]["scores"]["kills"] = 3
    assert has(say(_live_coach(set()), g), "Garen ở đường trên đang thua", "Phục bụi gần trụ nhà"), "counter-gank cover miss"
    # reverse gank: enemy jungler shown bot -> top gank gets the safety note; then failed-gank etiquette
    cg = _live_coach(set())
    g = _jg_game(400.0)
    g["events"]["Events"] = [{"EventID": 1, "EventName": "ChampionKill", "EventTime": 396.0, "KillerName": "EAdc", "VictimName": "Adc", "Assisters": ["EJg"]}]
    tips = say(cg, g)
    assert has(tips, "Rừng địch Lee Sin vừa gank đường dưới", "4 giây trước"), tips
    g["gameData"]["gameTime"] = 405.0
    g["allPlayers"][TOP]["scores"]["kills"] = 2
    tips = say(cg, g)
    assert has(tips, "Ưu tiên gank đường trên", "lần cuối ở đường dưới", "phía này an toàn hơn"), tips
    g["gameData"]["gameTime"] = 455.0
    assert has(say(cg, g), "Nếu gank đường trên vừa rồi không ra mạng", "dọn bãi gần nhất"), "failed gank miss"
    # objective trade -> gank the other side
    g["gameData"]["gameTime"] = 470.0
    g["events"]["Events"].append({"EventID": 2, "EventName": "DragonKill", "EventTime": 466.0, "KillerName": "EJg", "DragonType": "Fire", "Assisters": []})
    assert has(say(cg, g), "Địch lấy Rồng", "gank đường trên lúc này an toàn hơn"), "objective trade gank miss"

    # B) fast clear: first-clear pace, CS checkpoints, back timing, objective back, low HP
    cf = _live_coach(set())
    tips = say(cf, _jg_game(260.0, me_cs=8, me_lvl=3))
    assert has(tips, "Vòng rừng đầu chậm", "mới 8 lính"), tips
    assert has(tips, "lộ trình gợi ý dọn đủ 6 bãi: Đỏ, Đá, Chim, Sói, Xanh, Ếch", "phe xanh"), tips
    assert has(tips, "Kiểu gank đấu sĩ"), tips
    assert has(say(cf, _jg_game(610.0, me_cs=30)), "CS rừng đang", "phút 10 chuẩn khoảng 56"), "cs checkpoint miss"
    assert has(say(_live_coach(set()), _jg_game(500.0, gold=1500.0)), "Đã ở ngoài 8 phút", "biến về"), "back timing miss"
    assert has(say(_live_coach(set()), _jg_game(180.0, gold=1200.0, me_lvl=3)), "Còn 120 giây ra Rồng", "biến về ngay"), "objective back miss"
    g = _jg_game(400.0)
    g["activePlayer"]["championStats"] = {"currentHealth": 100.0, "maxHealth": 1000.0}
    assert has(say(_live_coach(set()), g), "Máu còn 10%", "Đừng gank"), "low hp back miss"
    # a back (gold spent) resets the out-of-base clock
    cb = _live_coach(set())
    say(cb, _jg_game(500.0, gold=900.0))
    say(cb, _jg_game(505.0, gold=100.0))
    assert cb.last_back_t == 505.0, cb.last_back_t

    # enemy jungler tracker: each evidence type -> (where, seconds_ago, confidence)
    ct = _live_coach(set())
    g = _jg_game(400.0)
    evs = g["events"]["Events"]
    say(ct, g)
    cases = [
        ({"EventName": "ChampionKill", "KillerName": "EJg", "VictimName": "Mid", "Assisters": []}, "đường giữa"),
        ({"EventName": "ChampionKill", "KillerName": "Top", "VictimName": "EJg", "Assisters": []}, "đường trên"),
        ({"EventName": "ChampionKill", "KillerName": "EAdc", "VictimName": "Sup", "Assisters": ["EJg"]}, "đường dưới"),
        ({"EventName": "DragonKill", "KillerName": "EAdc", "Assisters": ["EJg"], "DragonType": "Water"}, "hố Rồng"),
        ({"EventName": "HordeKill", "KillerName": "EJg"}, "hố Baron/Sứ Giả"),
        ({"EventName": "TurretKilled", "TurretKilled": "Turret_T1_L_03_A", "KillerName": "Minion_T200L", "Assisters": ["EJg"]}, "trụ đường trên"),
        ({"EventName": "InhibKilled", "InhibKilled": "Barracks_T1_R1", "KillerName": "EAdc", "Assisters": ["EJg"]}, "nhà lính đường dưới"),
    ]
    now = 400.0
    for i, (ev, where) in enumerate(cases):
        now += 10.0
        evs.append(dict(ev, EventID=100 + i, EventTime=now - 3.0))
        g["gameData"]["gameTime"] = now
        tips = say(ct, g)
        ans = ct.ejg.answer(now)
        assert ans == (where, 3, CONF_SURE), (ev["EventName"], ans)
        if ev["EventName"] == "TurretKilled":
            assert has(tips, "Rừng địch Lee Sin vừa lộ ở trụ đường trên, 3 giây trước"), tips
    # respawn -> base, then unknown
    g["allPlayers"][EJG]["isDead"] = True
    g["gameData"]["gameTime"] = now = now + 10.0
    say(ct, g)
    g["allPlayers"][EJG]["isDead"] = False
    g["gameData"]["gameTime"] = now = now + 10.0
    assert has(say(ct, g), "Rừng địch Lee Sin vừa hồi sinh"), "respawn speech miss"
    assert ct.ejg.answer(now)[0] == "căn cứ/gần suối", ct.ejg.answer(now)
    assert ct.ejg.answer(now + 30)[0] == "đã rời căn cứ, chưa rõ phía", ct.ejg.answer(now + 30)
    # CS jump -> farming, side unknown; then a CS stall -> maybe in a lane (weak) + spoken warning
    g["allPlayers"][EJG]["scores"]["creepScore"] = 40
    g["gameData"]["gameTime"] = now = now + 30.0
    say(ct, g)
    assert ct.ejg.answer(now) == ("đang farm rừng, chưa rõ phía", 0, "thấp"), ct.ejg.answer(now)
    g["gameData"]["gameTime"] = now = now + 50.0
    assert has(say(ct, g), "CS rừng địch đứng 50 giây", "khả năng đang ở một đường"), "stall miss"
    assert ct.ejg.answer(now)[0].startswith("có thể đang ở một đường"), ct.ejg.answer(now)
    ans_j = ct.jungle_answer()
    assert ans_j.startswith("Rừng địch Lee Sin:") and "0/0/0, cấp 6" in ans_j, ans_j
    # staleness reminder in a quiet step
    cs_ = _live_coach(set())
    g = _jg_game(700.0, me_cs=100)
    g["events"]["Events"] = [{"EventID": 1, "EventName": "DragonKill", "EventTime": 690.0, "KillerName": "EJg", "DragonType": "Fire", "Assisters": []}]
    say(cs_, g)
    g["gameData"]["gameTime"] = 790.0
    g["allPlayers"][EJG]["scores"]["creepScore"] = 45
    tips = say(cs_, g)
    assert tips and tips[0].startswith("Mất dấu rừng địch 100 giây, lần cuối ở hố Rồng"), tips
    assert len(tips) == 1, tips  # low-priority line is said alone

    # meta path prediction: sides mirror by team, start buff changes the order, unknown falls back
    go, gc = predict_path("Graves", "ORDER"), predict_path("Graves", "CHAOS")
    assert go["end_side"] == "top" and gc["end_side"] == "bot", (go["end_side"], gc["end_side"])
    assert go["order"] == gc["order"] and go["order"][0] == "red"
    am = predict_path("Amumu", "ORDER")
    assert am["order"][0] == "blue" and am["order"] != go["order"] and am["end_side"] == "bot", am["order"]
    unk = predict_path("Zzzz", "CHAOS")
    assert not unk["known"] and unk["order"] == ROUTE_ORDERS[("full", "red")], unk
    assert where_at(go, CAMP_SPAWN + 5.0) == ("bãi Đỏ", "bot"), where_at(go, CAMP_SPAWN + 5.0)
    tips = say(_live_coach(set()), _jg_game(40.0, me_champ="Zzzz"))
    assert has(tips, "Chưa có dữ liệu riêng cho tướng này, dùng lộ trình chung"), tips
    assert has(tips, "Dự đoán theo meta: rừng địch Lee Sin (phe đỏ) thường bắt đầu Đỏ rồi Xanh"), tips
    ci = _live_coach(set())
    say(ci, _jg_game(40.0))
    assert has(say(ci, _jg_game(110.0, me_lvl=1)), "bãi Ếch của địch dự kiến còn nguyên"), "invade window miss"
    # contradicting evidence lowers confidence, a confirmed sighting re-anchors
    ej = EnemyJungle()
    ej.bind({"championName": "Graves", "team": "CHAOS", "scores": {"creepScore": 0}})
    assert ej.meta_conf == 3 and "lúc này có thể đang ở" in ej.meta_now(100.0), ej.meta_now(100.0)
    ej.record(120.0, "đường trên", "top", CONF_SURE, "kill")
    assert ej.meta_conf == 2, ej.meta_conf
    assert ej.meta_now(130.0).startswith("neo theo lần lộ ở đường trên lúc 2:00"), ej.meta_now(130.0)
    ej2 = EnemyJungle()
    p2 = {"championName": "Graves", "team": "CHAOS", "isDead": False, "scores": {"creepScore": 0}}
    ej2.bind(p2)
    for tt in (90.0, 100.0, 125.0, 150.0):
        ej2.observe(tt, p2)
    assert ej2.meta_conf < 3, ej2.meta_conf  # CS far behind the predicted clear

    # death cause + summary habit line
    cd = _live_coach(set())
    g = _jg_game(400.0)
    g["allPlayers"][ME]["scores"]["deaths"] = 3
    g["events"]["Events"] = [{"EventID": 1, "EventName": "ChampionKill", "EventTime": 398.0, "KillerName": "EJg", "VictimName": "Me", "Assisters": []}]
    assert has(say(cd, g), "Nguyên nhân chết: bị rừng địch bắt lẻ"), "death cause miss"
    assert "Thói quen đắt nhất: bị rừng địch bắt lẻ" in cd.summarize(), cd.summarize()

    # game-mode guard: ARAM and unknown modes stay silent
    for gd in ({"gameMode": "ARAM", "mapNumber": 12}, {"gameMode": "CHERRY", "mapNumber": 30}, {"gameMode": "SWIFTPLAY", "mapNumber": 11}):
        cm = Coach(habits=set())
        g = _jg_game(40.0)
        g["gameData"].update(gd)
        assert cm.step(g) == [], gd
        g["gameData"]["gameTime"] = 400.0
        assert cm.step(g) == [], gd
        assert not mode_supported(g)

    # enemy_jungler.txt is written with the answer
    global LOG_DIR, _WRITE_STATUS
    old_dir = LOG_DIR
    LOG_DIR = Path(tempfile.mkdtemp())
    _WRITE_STATUS = True
    try:
        say(_live_coach(set()), _jg_game(300.0))
        txt = (LOG_DIR / "enemy_jungler.txt").read_text(encoding="utf-8")
        assert "Rừng địch Lee Sin" in txt and "API không có vị trí thật" in txt, txt
    finally:
        LOG_DIR, _WRITE_STATUS = old_dir, False


def _console_keys() -> bool:
    # only an interactive Windows console; background/redirected runs never touch msvcrt
    if msvcrt is None or os.name != "nt":
        return False
    try:
        return bool(sys.stdin) and sys.stdin.isatty()
    except (ValueError, OSError):
        return False


def _wait_with_keys(coach: Coach, sec: float, keys_ok: bool) -> bool:
    if not keys_ok or msvcrt is None:
        time.sleep(sec)
        return False
    end = time.monotonic() + sec
    while time.monotonic() < end:
        try:
            while msvcrt.kbhit():
                if msvcrt.getwch().lower() == "j":
                    speak(coach.jungle_answer())
        except OSError:
            time.sleep(max(0.0, end - time.monotonic()))
            return False
        time.sleep(0.1)
    return True


def main() -> None:
    if "--test" in sys.argv:
        run_self_test()
        return

    print("Đang chờ trận Liên Minh Huyền Thoại (Ctrl+C để dừng)...", flush=True)
    coach = Coach()
    in_game = False
    last_pick_tip = ""
    keys_ok = _console_keys()
    if keys_ok:
        print("Bấm phím J để nghe vị trí cuối cùng của rừng địch.", flush=True)

    prev_logs = sorted(LOG_DIR.glob("match_*.txt")) if LOG_DIR.exists() else []
    if prev_logs:
        recap = prev_logs[-1].read_text(encoding="utf-8").strip()
        print("\n=== TRẬN TRƯỚC ===\n" + recap, flush=True)
        speak("Tóm tắt trận trước: " + recap.splitlines()[0])

    try:
        while True:
            data = fetch_game_data()
            if data:
                if not in_game:
                    in_game = True
                    # mid-game attach: coach.step itself says "Đã kết nối, trận đang ở phút X"
                    if mode_supported(data) and float(data.get("gameData", {}).get("gameTime", 0.0)) < CATCHUP_MIN_T:
                        speak("Đã kết nối coach. Chúc bạn đánh tốt.")
                # ponytail: 1 luot poll = 1 cau noi; noi tung tip roi rac lam giong doc thanh list roi, khong lien mach
                tips = coach.step(data)
                if tips:
                    # ponytail: giu 1 cau noi ngan (<=28 tu); tips da xep uu tien san nen cat duoi la mat tip phu
                    line, used = [], 0
                    for t in tips:
                        words = len(t.split())
                        if line and used + words > 28:
                            break
                        line.append(t.rstrip(".") + ".")
                        used += words
                    speak(" ".join(line))
            elif in_game:
                in_game = False
                summary = coach.summarize()
                print("\n=== TỔNG KẾT TRẬN ===\n" + summary, flush=True)
                path = save_report(coach)
                if path:
                    print(f"Đã lưu: {path}", flush=True)
                coach = Coach()
            else:
                pick = champ_select_tip(coach.habits)
                if pick and pick != last_pick_tip:
                    last_pick_tip = pick
                    print("[PICK] " + pick, flush=True)
                    speak(pick)
            keys_ok = _wait_with_keys(coach, POLL_IN_GAME_SEC if in_game else POLL_SEC, keys_ok)
    except KeyboardInterrupt:
        if coach.snapshots:
            print("\n=== TỔNG KẾT TRẬN ===\n" + coach.summarize(), flush=True)
            path = save_report(coach)
            if path:
                print(f"Đã lưu: {path}", flush=True)


if __name__ == "__main__":
    main()
