import base64
import http.client
import json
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

API_URL = "https://127.0.0.1:2999/liveclientdata/allgamedata"
LOG_DIR = Path.home() / "lol_coach_logs"
POLL_SEC = 5
VOICE = "vi-VN-HoaiMyNeural"  # HoaiMy (nu) hoac NamMinh (nam)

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

# ponytail: Riot Live Client API uses a self-signed local cert on 127.0.0.1:2999
_SSL_CTX = ssl.create_default_context()
_SSL_CTX.check_hostname = False
_SSL_CTX.verify_mode = ssl.CERT_NONE

_TTS_QUEUE: queue.Queue[str] = queue.Queue()
_TTS_STARTED = False


def _tts_worker() -> None:
    while True:
        text = _TTS_QUEUE.get()
        mp3 = Path(tempfile.gettempdir()) / f"lol_coach_{time.time_ns()}.mp3"
        try:
            subprocess.run(
                ["edge-tts", "--voice", VOICE, "--rate=+15%", "--text", text, "--write-media", str(mp3)],
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                check=True,
            )
            subprocess.run(
                ["ffplay", "-nodisp", "-autoexit", "-loglevel", "quiet", str(mp3)],
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )
        except (OSError, subprocess.CalledProcessError) as exc:
            # ponytail: silent per-callout TTS failure hid a dead edge-tts for a whole session — say it once per failure
            print(f"[TTS LỖI] {exc.__class__.__name__}: không đọc được câu vừa rồi (kiểm tra `edge-tts` / mạng)", flush=True)
        finally:
            mp3.unlink(missing_ok=True)
            _TTS_QUEUE.task_done()


def speak(text: str) -> None:
    global _TTS_STARTED
    print(f"[COACH] {text}", flush=True)
    if not _TTS_STARTED:
        threading.Thread(target=_tts_worker, daemon=True).start()
        _TTS_STARTED = True
    _TTS_QUEUE.put(text)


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
    "KaiSa": "Đánh KaiSa: ưu tiên nâng cấp Q sớm, chỉ R khi chắc chắn dứt điểm được.",
    "Ezreal": "Đánh Ezreal: xen kẽ đánh thường giữa các Q, giữ E né chiêu khống chế.",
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


_TANKS_N = {_norm(n) for n in TANKS}
_HEALERS_N = {_norm(n) for n in HEALERS}


def pick_advice(enemy_names: list[str]) -> str | None:
    raw = [n for n in enemy_names if n]
    if not raw:
        return None
    tanks = [n for n in raw if _norm(n) in _TANKS_N]
    healers = [n for n in raw if _norm(n) in _HEALERS_N]
    tips: list[str] = []
    if len(tanks) >= 2:
        tips.append("địch nhiều tank, ưu tiên sát thương theo phần trăm máu (Vayne, Fiora, Gwen)")
    if healers:
        tips.append(f"địch có hồi máu ({', '.join(healers[:2])}), chọn tướng có Giảm hồi máu hoặc lên Giảm hồi máu sớm")
    if len(enemy_names) >= 4 and not tanks:
        tips.append("địch toàn tướng mỏng, chọn sát thủ hoặc tướng dồn sát thương nhanh")
    if not tips:
        tips.append("chưa lộ rõ đội hình, giữ tướng tủ thay vì pick lạ")
    return "Chọn tướng: " + "; ".join(tips) + "."


def champ_select_tip() -> str | None:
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
        return pick_advice([n for n in names if n])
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
        self.snapshots: list[dict] = []

    def step(self, data: dict) -> list[str]:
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

        if not self.announced_matchup:
            self.announced_matchup = True
            enemies = [p for p in players if p.get("team") != my_team]
            lane_opp = next((e for e in enemies if my_pos and e.get("position") == my_pos), None)
            if my_champ in CHAMP_SELF_TIPS:
                tips.append(CHAMP_SELF_TIPS[my_champ])
            if lane_opp and lane_opp.get("championName") in CHAMP_ENEMY_TIPS:
                tips.append(CHAMP_ENEMY_TIPS[lane_opp["championName"]])
            heal_cnt = sum(1 for e in enemies if e.get("championName") in HEALERS)
            if heal_cnt >= 2:
                tips.append("Địch có nhiều hồi máu, nhớ lên Giảm Hồi Máu sớm.")
            tank_cnt = sum(1 for e in enemies if e.get("championName") in TANKS)
            if tank_cnt >= 2:
                tips.append("Địch nhiều chống chịu, nhớ lên Xuyên Giáp từ món thứ ba.")

        if t < 30:
            return tips

        # Phase macro coaching (Opening Vision / Level 3 Gank / Early / Mid / Late)
        if t >= 30 and "macro_lesson" not in self.announced_phases:
            self.announced_phases.add("macro_lesson")
            tips.append("Khái niệm macro: " + random.choice(MACRO_LESSONS))
        if t >= 30 and "vision_0" not in self.announced_phases:
            self.announced_phases.add("vision_0")
            tips.append("Mở màn: cắm mắt bụi sông hoặc bãi chim địch trước 1 phút 20 để dò hướng rừng địch.")
        if t >= 180 and "gank_3" not in self.announced_phases:
            self.announced_phases.add("gank_3")
            tips.append("Phút 3 rồi, rừng địch sắp dọn xong vòng rừng đầu, giữ lính an toàn và cắm mắt sông.")
        if t >= 90 and "early" not in self.announced_phases:
            self.announced_phases.add("early")
            if my_pos == "BOTTOM":
                tips.append("Đầu trận: ưu tiên farm, giữ máu đổi chiêu cùng hỗ trợ, tận dụng cấp 2 sớm.")
            elif is_support:
                tips.append("Đầu trận: giữ lane cho ADC farm, đứng trước mặt ADC, chỉ cắm mắt khi đã đẩy lính xong.")
            else:
                tips.append("Đầu trận: tập trung last hit, không đẩy quá cao khi chưa thấy rừng địch.")
        elif t >= 840 and "mid" not in self.announced_phases:
            self.announced_phases.add("mid")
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
        self.snapshots.append(
            {"t": round(t), "gold": round(gold), "cs": cs, "deaths": deaths, "kills": scores.get("kills", 0), "assists": scores.get("assists", 0), "wardScore": round(ward_score, 1), "pos": my_pos, "teamKills": team_kills, "teamDeaths": team_deaths}
        )

        events = data.get("events", {}).get("Events", [])
        team_names = {p.get(k) for p in players if p.get("team") == my_team for k in ("riotId", "summonerName", "riotIdGameName") if p.get(k)}

        # 1. Death streak check
        if deaths > self.prev_deaths:
            self.death_times.append(t)
            self.prev_deaths = deaths
            traded = any(
                e.get("EventName") == "Kill"
                and float(e.get("EventTime") or 0) >= t - 25
                and e.get("KillerName") in team_names
                for e in events
            )
            if traded:
                tips.append("Vừa ăn mạng xong lại chết ngay. Giao tranh thắng thì lùi ra reset, đừng đứng lại ăn lính hay đuổi.")
            recent = [dt for dt in self.death_times if t - dt <= 180]
            if len(recent) >= 2:
                tips.append("Chết 2 mạng trong 3 phút rồi. Đánh chậm lại, ôm trụ farm.")
                tips.append("Vừa hồi sinh đừng chạy lại chỗ cũ. Hái rừng hoặc đẩy lane khác, chờ đồng đội.")

        # 2. Recall gold threshold (stronger call at 2000+ unspent gold)
        if not me.get("isDead") and gold >= 2000 and (t - self.last_gold_warn >= 60):
            self.last_gold_warn = t
            tips.append(f"Đang ôm {int(gold)} vàng chưa tiêu. Biến về mua đồ ngay kẻo đánh nhau bị thua đồ.")
        elif not me.get("isDead") and gold >= 1300 and (t - self.last_gold_warn >= 90):
            self.last_gold_warn = t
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
            elif cs_min < 6.0:
                tips.append(f"CS đang {cs_min:.1f} mỗi phút. Tập trung last hit.")

        # 4. Dragon timer (first at 300s, respawn 300s after DragonKill)
        dragon_kills = [e["EventTime"] for e in events if e.get("EventName") == "DragonKill"]
        next_dragon = (dragon_kills[-1] + 300.0) if dragon_kills else 300.0
        time_to_dragon = next_dragon - t
        if 30 <= time_to_dragon <= 50 and (t - self.last_dragon_warn >= 60):
            self.last_dragon_warn = t
            tips.append(f"Còn {int(time_to_dragon)} giây ra Rồng. Đẩy lính và cắm mắt sông.")

        # 5. Baron timer (first at 1200s, respawn 360s after BaronKill)
        baron_kills = [e["EventTime"] for e in events if e.get("EventName") == "BaronKill"]
        next_baron = (baron_kills[-1] + 360.0) if baron_kills else 1200.0
        time_to_baron = next_baron - t
        if 30 <= time_to_baron <= 50 and (t - self.last_baron_warn >= 60):
            self.last_baron_warn = t
            tips.append(f"Còn {int(time_to_baron)} giây ra Baron. Đẩy lính rồi cắm mắt quanh hang Baron.")

        # 6. Tactical events: First turret / Baron kill
        for e in events:
            eid = e.get("EventID")
            if eid is None or eid in self.seen_events:
                continue
            self.seen_events.add(eid)
            ename = e.get("EventName")
            if ename == "TurretKilled" and "Turret_T" in str(e.get("TurretKilled", "")) and t >= 480 and "bot_swap" not in self.announced_phases:
                if "_R_" in str(e.get("TurretKilled", "")) and my_pos == "BOTTOM":
                    self.announced_phases.add("bot_swap")
                    tips.append("Trụ bot đã vỡ, chuyển lên đường giữa đẩy lính để kiểm soát mục tiêu.")
            elif ename == "BaronKill":
                killer = e.get("KillerName", "")
                if any((p.get("summonerName") == killer or p.get("riotIdGameName") == killer) and p.get("team") == my_team for p in players):
                    tips.append("Team vừa ăn Baron, tập trung đi chung đẩy trụ, đừng farm lẻ.")
                elif me.get("isDead"):
                    self.objective_lost_while_dead += 1
            elif ename == "DragonKill":
                killer = e.get("KillerName", "")
                if not any((p.get("summonerName") == killer or p.get("riotIdGameName") == killer) and p.get("team") == my_team for p in players) and me.get("isDead"):
                    self.objective_lost_while_dead += 1
            elif ename == "Kill":
                # ponytail: API has no x/y; infer jungler position from kill events only
                names = [e.get("KillerName", "")] + list(e.get("Assisters") or [])
                jg = next(
                    (p for p in players
                     if p.get("team") != my_team
                     and p.get("position") == "JUNGLE"
                     and (p.get("riotId") in names or p.get("summonerName") in names or p.get("riotIdGameName") in names)),
                    None,
                )
                if jg:
                    victim = e.get("VictimName", "")
                    vp = next((p for p in players if p.get("riotId") == victim or p.get("summonerName") == victim or p.get("riotIdGameName") == victim), None)
                    lane = vp.get("position", "") if vp else ""
                    lane_vi = {"TOP": "đường trên", "MIDDLE": "đường giữa", "BOTTOM": "đường dưới", "UTILITY": "đường dưới"}.get(lane, "bản đồ")
                    tips.append(f"Rừng địch {jg.get('championName', '')} vừa gank {lane_vi}. Cẩn thận 30 giây tới.")

        # 6b. Ward score & lane level gap check
        if t >= 600 and ward_score < (t / 60.0) * 0.4 and (t - self.last_ward_warn >= 240):
            self.last_ward_warn = t
            tips.append(f"Điểm tầm nhìn đang thấp ({int(ward_score)}). Nhớ cắm mắt trước khi đẩy cao.")
        lane_opp = next((p for p in players if p.get("team") != my_team and my_pos and p.get("position") == my_pos), None)
        if lane_opp and not is_support and (int(lane_opp.get("level", 1)) - my_level >= 2) and (t - self.last_lvl_warn >= 180):
            self.last_lvl_warn = t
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
        if t >= 600 and (t - self.last_num_adv_warn >= 75):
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
                if e.get("EventName") == "Kill"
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
            if is_support:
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

        return tips

    def summarize(self) -> str:
        if not self.snapshots:
            return "Chưa có dữ liệu trận đấu."
        last = self.snapshots[-1]
        mins = max(last["t"] / 60.0, 1.0)
        cs_min = last["cs"] / mins
        is_support = last.get("pos") == "UTILITY"
        vis_min = float(last.get("wardScore", 0)) / mins
        team_kills = int(last.get("teamKills", 0))
        team_deaths = int(last.get("teamDeaths", 0))
        # ponytail: derive from snapshots so replaying a saved match JSON gives the real list
        death_times, seen = [], 0
        for snap in self.snapshots:
            if snap["deaths"] > seen:
                death_times.append(snap["t"])
                seen = snap["deaths"]
        early_deaths = sum(1 for d in death_times if d <= 900)
        clustered = any(
            sum(1 for d2 in death_times if d1 <= d2 <= d1 + 180) >= 2
            for d1 in death_times
        )
        if self.objective_lost_while_dead >= 1:
            focus = f"Tránh chết trước mục tiêu (mất {self.objective_lost_while_dead} mục tiêu lúc bạn đang đếm số). Biến về sớm 45s."
        elif team_deaths and last["deaths"] <= max(2, team_deaths * 0.25) and team_kills < team_deaths and not is_support and cs_min >= 6.5:
            focus = f"Bạn đánh đủ trách nhiệm ({last['deaths']} mạng trên {team_deaths} mạng của team, {cs_min:.1f} CS/phút). Trận này thua do team — cầm cự, ép trụ chéo và đừng chết theo team."
        elif clustered:
            focus = "Chết dồn cụm. Sau mỗi lần chết chờ 30 giây xem map rồi mới farm lại, đừng lao về chỗ cũ."
        elif last["deaths"] >= 6 or early_deaths >= 3:
            focus = "Giảm số lần chết trước phút 15 (cắm mắt trước khi đẩy cao)."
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


def run_self_test() -> None:
    c = Coach(habits={"mid_death_cluster", "mid_cs_drop", "low_kp"})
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
    c3 = Coach(habits=set())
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
    tips_gank = Coach(habits=set()).step(gank)
    assert any("Rừng địch LeeSin" in x and "đường trên" in x for x in tips_gank), tips_gank

    deny["gameData"]["gameTime"] = 780.0
    deny["allPlayers"][0]["scores"]["deaths"] = 3
    c3.step(deny)
    summ3 = c3.summarize()
    assert "Chết ở phút:" in summ3, summ3
    assert "Chết dồn cụm" in summ3, summ3

    cs = Coach(habits=set())
    cs.snapshots = [
        {"t": 600, "cs": 100, "gold": 500, "deaths": 0, "kills": 0, "assists": 0, "wardScore": 0},
        {"t": 899, "cs": 120, "gold": 500, "deaths": 0, "kills": 0, "assists": 0, "wardScore": 0},
    ]
    assert "4.0 lính/phút" in cs.summarize(), cs.summarize()

    over = {
        "gameData": {"gameTime": 800.0},
        "activePlayer": {"riotId": "Me#VN2", "currentGold": 0.0},
        "allPlayers": [
            {"riotId": "Me#VN2", "team": "ORDER", "championName": "Jhin", "position": "BOTTOM", "level": 9, "isDead": True, "scores": {"kills": 3, "deaths": 1, "assists": 2, "creepScore": 70}},
            {"riotId": "Ally#VN2", "team": "ORDER", "championName": "Lulu", "position": "UTILITY", "level": 8, "isDead": False, "scores": {"kills": 1, "deaths": 0, "assists": 4, "creepScore": 6}},
        ],
        "events": {"Events": [{"EventID": 1, "EventName": "Kill", "EventTime": 790.0, "KillerName": "Me#VN2", "VictimName": "Opp#VN2", "Assisters": []}]},
    }
    tips_over = Coach(habits=set()).step(over)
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
    c5 = Coach(habits=set())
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
    c4 = Coach(habits=set())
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

    assert "Ván sau tập trung:" in c.summarize()
    print("SELF-TEST PASSED")


def main() -> None:
    if "--test" in sys.argv:
        run_self_test()
        return

    print("Đang chờ trận Liên Minh Huyền Thoại (Ctrl+C để dừng)...", flush=True)
    coach = Coach()
    in_game = False
    last_pick_tip = ""

    try:
        while True:
            data = fetch_game_data()
            if data:
                if not in_game:
                    in_game = True
                    speak("Đã kết nối coach. Chúc bạn đánh tốt.")
                for tip in coach.step(data):
                    speak(tip)
            elif in_game:
                in_game = False
                summary = coach.summarize()
                print("\n=== TỔNG KẾT TRẬN ===\n" + summary, flush=True)
                path = save_report(coach)
                if path:
                    print(f"Đã lưu: {path}", flush=True)
                coach = Coach()
            else:
                pick = champ_select_tip()
                if pick and pick != last_pick_tip:
                    last_pick_tip = pick
                    print("[PICK] " + pick, flush=True)
                    speak(pick)
            time.sleep(POLL_SEC)
    except KeyboardInterrupt:
        if coach.snapshots:
            print("\n=== TỔNG KẾT TRẬN ===\n" + coach.summarize(), flush=True)
            path = save_report(coach)
            if path:
                print(f"Đã lưu: {path}", flush=True)


if __name__ == "__main__":
    main()
