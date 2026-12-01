"""Champion-select (draft) coach for lol_coach.py.

Read-only: this module only ever issues HTTP GET requests to the local League client (LCU)
and to Riot's public Data Dragon CDN. It never sends POST/PATCH/PUT/DELETE, so it can never
pick, ban, lock, swap, trade or reroll anything; the owner clicks.

Usage:
    python draft_coach.py --demo    replay a fake champ select offline (no client, no network)
    python draft_coach.py --once    read the real client once and print advice (no speech)
    python draft_coach.py --test    run the offline tests (same as test_draft_coach.py)

From lol_coach.py: draft_coach.ensure_started(speak) starts one background thread that polls
the client (1 s in champ select, 3 s otherwise) and speaks only while the gameflow phase is
ChampSelect.

Data files (all optional; everything has embedded defaults), in ~/lol_coach_logs/draft/:

  ddragon_championFull_<ver>.json, ddragon_championFull_<ver>_vi_VN.json
      Cached Data Dragon (Riot's official public data). Downloaded once, offline afterwards.
      Provides tags, attack range, spells (cooldowns, ranges, descriptions) and Riot's
      "enemytips"/"allytips" (Vietnamese).

  champion_summary.json
      Cached /lol-game-data/assets/v1/champion-summary.json from the client.

  matchups.json  (optional, written by the owner; never fetched or scraped)
      {
        "patch": "26.23",
        "source": "where the numbers came from",
        "min_games": 200,
        "matchups": {
          "MIDDLE": {                       # TOP / JUNGLE / MIDDLE / BOTTOM / UTILITY
            "Zed": {                        # enemy laner (Data Dragon id or display name)
              "Lissandra": {"winrate": 0.535, "games": 1840},   # MY pick's win rate vs Zed
              "Malzahar":  {"winrate": 0.528, "games": 2210}
            }
          }
        }
      }
      winrate may be 0-1 or 0-100. Entries with fewer than min_games are ignored.

  meta_tiers.json  (optional; same format as META_TIERS_DEFAULT below)
      {"patch": "26.23", "source": "...", "updated": "2026-11-28",
       "tiers": [{"champion": "Ahri", "role": "MIDDLE", "tier": "S+"}, ...]}
      Append champions/roles as you like. Champions not listed simply get no tier (no penalty).
      Tiers are general strength, not matchup-specific.

  last_advice.txt
      Written by the coach: the latest full advice with every candidate and its basis.
"""
from __future__ import annotations

import base64
import itertools
import json
import os
import re
import ssl
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.request
from pathlib import Path

from logutil import log

DRAFT_DIR = Path.home() / "lol_coach_logs" / "draft"
ROLES = ("TOP", "JUNGLE", "MIDDLE", "BOTTOM", "UTILITY")
ROLE_VI = {"TOP": "đường trên", "JUNGLE": "đi rừng", "MIDDLE": "đường giữa", "BOTTOM": "xạ thủ", "UTILITY": "hỗ trợ"}
DEBOUNCE_SEC = 2.0
COOLDOWN_SEC = 8.0
META_PATCH = "26.23"

_SSL_CTX = ssl.create_default_context()
_SSL_CTX.check_hostname = False
_SSL_CTX.verify_mode = ssl.CERT_NONE


def norm(name: str) -> str:
    key = "".join(ch for ch in (name or "") if ch.isalnum()).lower()
    return _ALIASES.get(key, key)


_ALIASES = {"wukong": "monkeyking", "nunuwillump": "nunu", "renataglasc": "renata"}


# ----------------------------------------------------------------------------------------------
# Hand-curated data (patch-dependent; general long-standing knowledge, not live statistics)
# ----------------------------------------------------------------------------------------------

# Default roles per champion, most likely first. T=TOP J=JUNGLE M=MIDDLE B=BOTTOM S=UTILITY.
_ROLE_CODES = {"T": "TOP", "J": "JUNGLE", "M": "MIDDLE", "B": "BOTTOM", "S": "UTILITY"}
_ROLE_TABLE = """
Aatrox:T Ahri:M Akali:MT Akshan:MT Alistar:S Ambessa:TJ Amumu:JS Anivia:M Annie:MS Aphelios:B
Ashe:BS AurelionSol:M Aurora:MT Azir:M Bard:S Belveth:J Blitzcrank:S Brand:SMJ Braum:S Briar:J
Caitlyn:B Camille:T Cassiopeia:MT Chogath:TM Corki:M Darius:T Diana:JM DrMundo:TJ Draven:B
Ekko:JM Elise:J Evelynn:J Ezreal:B Fiddlesticks:JS Fiora:T Fizz:M Galio:MS Gangplank:T Garen:T
Gnar:T Gragas:JTS Graves:J Gwen:TJ Hecarim:J Heimerdinger:MST Hwei:MS Illaoi:T Irelia:TM Ivern:J
Janna:S JarvanIV:J Jax:TJ Jayce:TM Jhin:B Jinx:B KSante:T Kaisa:B Kalista:B Karma:SM Karthus:JM
Kassadin:M Katarina:M Kayle:TM Kayn:J Kennen:T Khazix:J Kindred:J Kled:T KogMaw:B Leblanc:M
LeeSin:J Leona:S Lillia:J Lissandra:M Locke:MJ Lucian:BM Lulu:S Lux:SM Malphite:TS Malzahar:M
Maokai:SJT MasterYi:J Mel:MS Milio:S MissFortune:B MonkeyKing:JT Mordekaiser:T Morgana:SJ
Naafiri:M Nami:S Nasus:T Nautilus:S Neeko:MS Nidalee:J Nilah:B Nocturne:J Nunu:J Olaf:TJ
Orianna:M Ornn:T Pantheon:STM Poppy:STJ Pyke:S Qiyana:MJ Quinn:T Rakan:S Rammus:J RekSai:J
Rell:S Renata:S Renekton:T Rengar:JT Riven:T Rumble:TM Ryze:MT Samira:B Sejuani:J Senna:SB
Seraphine:SB Sett:TS Shaco:JS Shen:TS Shyvana:J Singed:T Sion:T Sivir:B Skarner:JT Smolder:BM
Sona:S Soraka:S Swain:SMB Sylas:MJ Syndra:M TahmKench:TS Taliyah:JM Talon:MJ Taric:S Teemo:T
Thresh:S Tristana:BM Trundle:JT Tryndamere:T TwistedFate:M Twitch:BJ Udyr:JT Urgot:T Varus:BM
Vayne:BT Veigar:MB Velkoz:SM Vex:M Vi:J Viego:J Viktor:M Vladimir:MT Volibear:TJ Warwick:JT
Xayah:B Xerath:SM XinZhao:J Yasuo:MTB Yone:MT Yorick:T Yunara:B Yuumi:S Zaahen:T Zac:JT Zed:MJ
Zeri:B Ziggs:BM Zilean:SM Zoe:M Zyra:SJ
"""
DEFAULT_ROLES: dict[str, list[str]] = {}
for _tok in _ROLE_TABLE.split():
    _n, _codes = _tok.split(":")
    DEFAULT_ROLES[norm(_n)] = [_ROLE_CODES[c] for c in _codes]

# Same-lane counters: "ROLE Enemy: Counter = why; Counter = why".
# Confidence: medium. Patch-dependent (written for the 2025-2026 meta from long-standing
# community knowledge, not live statistics). Each "why" is one short Vietnamese line.
_COUNTER_TABLE = """
TOP Darius: Vayne = thả diều tầm xa, Darius khó áp sát để cộng dồn; Quinn = cấu tầm xa, E đẩy lùi phá nhịp kéo E; Kennen = đánh từ xa, không cho Darius đổi máu dài; Gnar = tầm xa dạng nhỏ, né được đòn kéo
TOP Garen: Vayne = thả diều và sát thương chuẩn, Garen không chạm được; Teemo = mù đánh thường, cấu máu liên tục; Kennen = đánh từ xa, khống chế ngắt E xoay; Quinn = tầm xa, không cho Garen đổi máu
TOP Fiora: Malphite = giảm tốc đánh, khống chế chặn nhịp đâm điểm yếu; Poppy = W chặn lướt, giáp dày; Pantheon = choáng điểm và mạnh đầu game; Kennen = tầm xa, choáng diện rộng
TOP Camille: Jax = E né đánh thường, mạnh khi Camille vào; Renekton = mạnh đầu, ép trước khi Camille mạnh lên; Poppy = W chặn E bám tường
TOP Irelia: Malphite = giáp và giảm tốc đánh, R khống chế; Warwick = hồi máu, đấu dài thắng; Volibear = chịu đòn tốt, khống chế khi Irelia lao vào
TOP Jax: Malphite = giảm tốc đánh vô hiệu nội tại Jax; Pantheon = mạnh sớm, choáng điểm; Teemo = mù đánh thường, thả diều
TOP Riven: Renekton = W choáng ngắt combo, mạnh hơn đầu game; Poppy = W chặn lướt; Malphite = giáp dày, Riven khó đổi máu
TOP Yasuo: Malphite = giáp dày và R khống chế, Yasuo khó đổi máu; Renekton = mạnh đầu, choáng ngắt; Pantheon = khiên E chặn đòn trước mặt, cấu W
TOP Yone: Malphite = giáp dày, giảm tốc đánh; Renekton = ép sớm, choáng ngắt; Pantheon = khiên E và mạnh đầu game
TOP Aatrox: Fiora = W đỡ được Q hất tung, đâm điểm yếu xuyên giáp; Irelia = lướt né vùng Q ngọt; Vayne = thả diều, sát thương chuẩn
TOP Malphite: Mordekaiser = sát thương phép xuyên giáp Malphite; Kennen = tầm xa, sát thương phép; Gwen = sát thương phép và theo phần trăm máu
TOP Ornn: Fiora = đâm điểm yếu sát thương chuẩn theo máu; Vayne = sát thương chuẩn theo máu; Gwen = phần trăm máu, W chặn khống chế từ xa
TOP Sion: Fiora = sát thương theo phần trăm máu; Vayne = sát thương chuẩn, thả diều Q; Trundle = R hút giáp và máu của tank
TOP Mordekaiser: Fiora = W đỡ Q và R, đổi máu nhanh; Vayne = thả diều, sát thương chuẩn; Olaf = R miễn khống chế, đấu tay đôi tốt
TOP Nasus: Teemo = mù đánh thường, không cho Nasus tích Q; Darius = ép rất mạnh đầu game; Quinn = tầm xa, cấu máu khi Nasus farm
TOP Teemo: Pantheon = W choáng điểm, sát thương sớm; Jayce = tầm xa hơn, cấu Q; Gnar = tầm xa, chịu đòn tốt hơn
TOP Sett: Vayne = thả diều, sát thương chuẩn; Quinn = tầm xa, đẩy lùi; Teemo = mù đánh thường, cấu máu
TOP Gnar: Irelia = lướt qua lính áp sát; Jayce = tầm xa hơn, cấu Q; Kennen = cơ động, sát thương phép
TOP Kennen: Jayce = tầm xa hơn và cấu mạnh; Gnar = tầm xa, chịu đòn tốt; Irelia = lướt qua lính áp sát
TOP Jayce: Irelia = lướt áp sát khi Jayce hết E; Pantheon = mạnh sớm, choáng điểm; Renekton = áp sát và chịu đòn tốt
TOP Renekton: Quinn = tầm xa, Renekton khó áp sát; Vayne = sát thương chuẩn, lật kèo khi giữa trận; Malphite = giáp dày, Renekton mất sức mạnh nhanh
TOP Gwen: Jayce = tầm xa, cấu máu ngoài vùng W; Kennen = tầm xa, sát thương phép; Pantheon = ép sớm, choáng
TOP Tryndamere: Malphite = giảm tốc đánh và giáp, R khống chế; Teemo = mù đánh thường; Pantheon = choáng điểm, mạnh sớm
TOP KSante: Vayne = sát thương chuẩn theo máu; Fiora = đâm điểm yếu theo máu; Gwen = phần trăm máu
TOP Illaoi: Fiora = cơ động né E, đổi máu nhanh; Vayne = thả diều ngoài vòi; Quinn = tầm xa, cơ động
TOP Volibear: Vayne = thả diều, sát thương chuẩn; Quinn = tầm xa, E đẩy lùi; Kennen = đánh từ xa
TOP Urgot: Fiora = né được kéo, đâm điểm yếu; Vayne = thả diều; Kennen = tầm xa, sát thương phép
TOP Shen: Gwen = phần trăm máu, đấu dài tốt; Vayne = sát thương chuẩn; Mordekaiser = sát thương phép, R cô lập Shen
TOP Kayle: Darius = ép rất mạnh khi Kayle còn yếu; Renekton = áp sát sớm; Pantheon = ép sớm, choáng điểm
JUNGLE LeeSin: Rammus = gai phản sát thương, khống chế; Warwick = hồi máu, bám đuổi; Volibear = chịu đòn, khống chế khi Lee lao vào
JUNGLE MasterYi: Rammus = khiêu khích và phản sát thương; Poppy = khống chế, chịu đòn; Amumu = trói diện rộng bắt Yi
JUNGLE Graves: Rammus = giáp dày, khống chế; Warwick = hồi máu, đấu bãi tốt; Nocturne = R tắt tầm nhìn, áp sát
JUNGLE Khazix: Warwick = bám đuổi và hồi máu; LeeSin = mạnh sớm, xâm lấn; Rammus = giáp, khống chế
JUNGLE Kayn: Elise = mạnh sớm trước khi Kayn chuyển dạng; LeeSin = xâm lấn sớm; Nidalee = cướp rừng, ép tốc độ farm
JUNGLE Hecarim: Poppy = W chặn lướt lao vào; Elise = choáng kén, mạnh sớm; Rammus = giáp, khiêu khích
JUNGLE Viego: Warwick = đấu dài, hồi máu; Elise = ép sớm; Rammus = phản sát thương
JUNGLE Evelynn: LeeSin = xâm lấn khi Evelynn còn yếu trước 6; Warwick = bám đuổi; Nidalee = cướp rừng sớm
JUNGLE Vi: Poppy = W chặn lướt; Elise = mạnh sớm, choáng; LeeSin = đổi máu sớm tốt
JUNGLE JarvanIV: Poppy = W chặn EQ; Elise = mạnh sớm; Warwick = hồi máu, đấu dài
JUNGLE Amumu: Nidalee = cướp rừng, Amumu dọn rừng chậm; Kindred = xâm lấn, ép dấu ấn; Graves = đánh sớm, dọn nhanh
JUNGLE Sejuani: Graves = xâm lấn, dọn nhanh; Kindred = ép rừng sớm; Nidalee = cướp rừng
JUNGLE Nocturne: LeeSin = xâm lấn sớm; Elise = ép sớm; Warwick = đấu bãi tốt
JUNGLE Rammus: Nidalee = sát thương phép, cướp rừng; Kindred = tầm xa, ép rừng; Elise = sát thương phép, choáng
JUNGLE Warwick: Kindred = R ngăn chết, thả diều; Nidalee = cướp rừng, cấu Q; Graves = mạnh sớm
JUNGLE Elise: Warwick = hồi máu, chịu đòn; LeeSin = đổi máu sớm; Rammus = phản sát thương
JUNGLE Shaco: Warwick = ngửi được máu thấp, bám đuổi; Rammus = giáp, khống chế; Elise = choáng, mạnh sớm
JUNGLE Briar: Poppy = khống chế, chặn lướt; Rammus = khiêu khích; Elise = thả diều, choáng
JUNGLE Nidalee: LeeSin = xâm lấn sớm; Rammus = giáp dày; Warwick = hồi máu, đuổi theo
JUNGLE Lillia: LeeSin = đánh sớm; Rammus = bám đuổi, giáp dày
MIDDLE Zed: Lissandra = R tự đóng băng, khống chế khi Zed lao vào; Malzahar = R áp chế, khiên nội tại; Vex = nội tại làm sợ hãi khi Zed lướt
MIDDLE Yasuo: Annie = choáng, sát thương dồn từ xa; Vex = phạt lướt bằng sợ hãi; Malzahar = R áp chế, đẩy lính tốt
MIDDLE Yone: Vex = phạt lướt bằng sợ hãi; Malzahar = R áp chế, khiên nội tại; Annie = choáng ngắt E
MIDDLE Ahri: Galio = kháng phép, khiêu khích; Kassadin = kháng phép, nhảy theo R
MIDDLE Katarina: Malzahar = R áp chế ngắt R Katarina; Vex = sợ hãi khi Katarina lướt; Galio = kháng phép, khiêu khích
MIDDLE Akali: Galio = kháng phép, khiêu khích; Malzahar = R áp chế; Vex = phạt lướt
MIDDLE Fizz: Lissandra = khống chế, R tự cứu; Vex = phạt lướt; Galio = chịu đòn phép
MIDDLE Leblanc: Malzahar = khiên nội tại chặn dồn sát thương; Kassadin = kháng phép, mạnh sau 6; Galio = kháng phép
MIDDLE Syndra: Fizz = E né chiêu, áp sát; Yasuo = W chặn chiêu; Kassadin = kháng phép
MIDDLE Orianna: Fizz = áp sát, né bóng; Zed = áp sát, đẩy lính; Kassadin = kháng phép, cơ động
MIDDLE Veigar: Yasuo = W chặn chiêu; Kassadin = nhảy ra khỏi lồng; Fizz = E né
MIDDLE Lux: Zed = áp sát, né Q; Yasuo = W chặn Q và R; Fizz = E né chiêu
MIDDLE Xerath: Fizz = áp sát nhanh; Zed = áp sát, Xerath không thoát; Kassadin = nhảy liên tục
MIDDLE Viktor: Yasuo = W chặn chiêu; Fizz = áp sát; Kassadin = kháng phép
MIDDLE TwistedFate: Zed = ép đường; Talon = ép đường và đi theo khi TF dùng R; Fizz = áp sát
MIDDLE Annie: Xerath = tầm xa hơn hẳn; Lux = tầm xa; Kassadin = kháng phép
MIDDLE Malzahar: Kassadin = kháng phép; Ekko = đổi máu và tránh R bằng R; Fizz = E né
MIDDLE Kassadin: Talon = ép đường trước cấp 6; Pantheon = mạnh sớm; Zed = ép đường
MIDDLE Talon: Malzahar = áp chế, khiên; Lissandra = khống chế; Vex = phạt lướt
MIDDLE Qiyana: Vex = phạt lướt; Lissandra = khống chế; Malzahar = áp chế
MIDDLE Ekko: Vex = phạt lướt; Malzahar = áp chế; Lissandra = khống chế
MIDDLE Irelia: Annie = choáng ngắt; Malzahar = áp chế
MIDDLE Diana: Vex = phạt lướt; Malzahar = áp chế
BOTTOM Draven: Caitlyn = tầm xa hơn, cấu an toàn; Ezreal = E né, an toàn
BOTTOM Vayne: Caitlyn = tầm xa ép sớm; Draven = ép đầu game mạnh; Lucian = mạnh sớm
BOTTOM Jinx: Draven = ép sớm; Lucian = mạnh sớm; Caitlyn = tầm xa
BOTTOM KogMaw: Draven = ép sớm; Lucian = mạnh sớm, cơ động; Caitlyn = tầm xa
BOTTOM Aphelios: Lucian = mạnh sớm; Draven = ép sớm; Caitlyn = tầm xa
BOTTOM Kaisa: Caitlyn = tầm xa ép sớm; Draven = mạnh đầu game
BOTTOM Ezreal: Draven = ép sớm; Lucian = áp sát
BOTTOM Twitch: Caitlyn = tầm xa; Draven = ép sớm; Lucian = mạnh sớm
BOTTOM Samira: Ashe = khống chế, thả diều; Caitlyn = tầm xa; Jhin = W trói từ xa
BOTTOM Jhin: Samira = áp sát; Draven = ép sớm
BOTTOM Nilah: Caitlyn = tầm xa; Ashe = thả diều; Ziggs = đẩy lính, cấu từ xa
BOTTOM Smolder: Draven = ép trước khi Smolder cộng dồn; Caitlyn = tầm xa; Lucian = mạnh sớm
UTILITY Blitzcrank: Morgana = khiên đen chặn kéo; Braum = E chặn Q, chịu đòn
UTILITY Thresh: Morgana = khiên đen chặn kéo; Braum = E chặn Q
UTILITY Pyke: Morgana = khiên đen chặn kéo; Braum = chặn Q; Leona = chịu đòn, khống chế
UTILITY Leona: Morgana = khiên đen chặn khống chế; Janna = đẩy lùi khi Leona lao vào; Braum = chặn và chịu đòn
UTILITY Nautilus: Morgana = khiên đen; Janna = đẩy lùi; Braum = chặn chiêu
UTILITY Alistar: Janna = đẩy lùi, khiên; Morgana = khiên đen
UTILITY Rakan: Leona = khống chế khi Rakan lao vào; Nautilus = bắt Rakan; Morgana = khiên đen
UTILITY Soraka: Leona = khống chế cứng, áp sát; Blitzcrank = kéo bắt Soraka; Pyke = dồn sát thương
UTILITY Yuumi: Leona = ép xạ thủ đi kèm; Nautilus = khống chế; Pyke = dồn sát thương
UTILITY Lulu: Nautilus = khống chế cứng; Leona = áp sát
UTILITY Janna: Xerath = cấu tầm xa; Lux = cấu tầm xa; Brand = cấu và sát thương
UTILITY Sona: Leona = áp sát, Sona mỏng; Nautilus = khống chế; Blitzcrank = kéo bắt
UTILITY Lux: Blitzcrank = kéo bắt; Pyke = dồn sát thương; Leona = áp sát
UTILITY Xerath: Leona = áp sát; Nautilus = khống chế; Blitzcrank = kéo
UTILITY Brand: Leona = áp sát; Blitzcrank = kéo; Nautilus = khống chế
UTILITY Senna: Leona = áp sát; Nautilus = khống chế; Blitzcrank = kéo
UTILITY Milio: Blitzcrank = kéo; Leona = áp sát
UTILITY Zyra: Blitzcrank = kéo; Leona = áp sát
"""
COUNTERS: dict[tuple[str, str], list[tuple[str, str]]] = {}
for _line in _COUNTER_TABLE.strip().splitlines():
    _head, _rest = _line.split(":", 1)
    _role, _enemy = _head.split()
    COUNTERS[(_role, norm(_enemy))] = [
        (norm(p.split("=", 1)[0].strip()), p.split("=", 1)[1].strip()) for p in _rest.split(";")
    ]

# Combos: "A + B | mechanic | cách phối hợp". Confidence: high for mechanics (they come from the
# kits), medium for how often they matter. Patch-independent mostly.
_COMBO_TABLE = """
Yasuo + Malphite | chuỗi hất tung | Malphite R hất tung cả nhóm, Yasuo R ngay sau đó giữ họ trên không.
Yasuo + Alistar | chuỗi hất tung | Alistar W rồi Q hất tung, Yasuo R nối dài khống chế.
Yasuo + Gragas | hất văng | Gragas E hoặc R hất văng địch, Yasuo R bắt mục tiêu đang bay.
Yasuo + Diana | gom rồi lốc | Diana R kéo gom địch, Yasuo Q3 lốc trúng nhiều người rồi R.
Yasuo + Janna | hất tung | Janna Q lốc hất tung, Yasuo R theo ngay; Janna còn khiên cho Yasuo.
Yasuo + Rakan | hất tung | Rakan W lao vào hất tung, Yasuo R nối cùng lúc.
Yasuo + Nautilus | hất tung | Nautilus R hất tung dọc đường, Yasuo R mục tiêu chính.
Yasuo + MonkeyKing | hất tung diện rộng | Wukong R xoay hất tung nhiều lần, Yasuo R khi nhiều người bay.
Yasuo + Ornn | hất tung | Ornn R húc hất tung cả hàng, Yasuo R nối.
Yasuo + Rell | hất tung | Rell W đè hất tung, Yasuo R ngay sau.
Yasuo + JarvanIV | hất tung | Jarvan E Q hất tung, Yasuo R; Jarvan R nhốt giữ địch.
Yasuo + Zac | hất tung | Zac E bật nhảy hất tung, Yasuo R theo.
Yasuo + Gnar | hất văng | Gnar R đập tường, Yasuo R nối khống chế.
Yone + Malphite | chuỗi hất tung | Malphite R trước, Yone R nối dài thời gian khống chế cả nhóm.
Yone + Rakan | hất tung | Rakan W vào trước, Yone R kéo thêm người.
Yone + Orianna | gom | Orianna R kéo gom, Yone R xuyên cả nhóm.
Yone + Diana | gom | Diana R kéo gom, Yone R xuyên nhiều người.
Orianna + Malphite | lao vào + bóng | Đặt bóng lên Malphite bằng E, Malphite R lao vào thì Orianna R kéo gom.
Orianna + JarvanIV | lao vào + bóng | Bóng trên Jarvan, Jarvan E Q và R nhốt, Orianna R trúng cả lồng.
Orianna + Amumu | trói + bóng | Bóng trên Amumu, Amumu R trói diện rộng, Orianna R.
Orianna + Sejuani | choáng + bóng | Bóng trên Sejuani, Sejuani R choáng, Orianna R gom.
Orianna + Kennen | lao vào + bóng | Bóng trên Kennen, Kennen R vào giữa, Orianna R.
Orianna + Ashe | choáng từ xa | Ashe R choáng mở giao tranh, Orianna R khu vực đó.
Orianna + Hecarim | lao vào + bóng | Bóng trên Hecarim khi R lao vào làm sợ hãi, Orianna R.
Orianna + Rakan | lao vào + bóng | Bóng trên Rakan, Rakan R mị hoặc, Orianna R.
Orianna + MonkeyKing | lao vào + bóng | Bóng trên Wukong, Wukong R xoay, Orianna R.
Orianna + Vi | lao vào + bóng | Bóng trên Vi khi R lao vào, Orianna R cả nhóm phía sau.
MissFortune + Amumu | trói + mưa đạn | Amumu R trói cả nhóm, Miss Fortune R bắn trọn.
MissFortune + Leona | choáng + mưa đạn | Leona R choáng khu vực, Miss Fortune R.
MissFortune + Malphite | hất tung + mưa đạn | Malphite R hất tung, Miss Fortune R vào chỗ đó.
MissFortune + Rell | hất tung + mưa đạn | Rell W hất tung rồi R gom, Miss Fortune R.
MissFortune + Galio | khiêu khích + mưa đạn | Galio E W khiêu khích cả nhóm, Miss Fortune R.
MissFortune + Sejuani | choáng + mưa đạn | Sejuani R choáng diện rộng, Miss Fortune R.
Kennen + Galio | cùng lao vào | Galio R bay vào cùng lúc Kennen R, khiêu khích giữ địch trong bão.
Kennen + Gragas | hất về bão | Gragas R hất địch dồn về phía Kennen R.
Galio + TwistedFate | cùng đi gank | TF R tới đường, Galio R bay theo, hai người khống chế liên tiếp.
Galio + Nocturne | cùng đi gank | Nocturne R tắt tầm nhìn lao vào, Galio R bay theo bảo vệ.
Lulu + Twitch | bảo vệ xạ thủ | Lulu W tăng tốc cho Twitch tàng hình, R hất tung địch lao vào.
Lulu + KogMaw | bảo vệ xạ thủ | Lulu W tốc đánh và khiên cho Kog'Maw, R khi bị lao vào.
Lulu + Jinx | bảo vệ xạ thủ | Lulu giữ Jinx sống tới khi kích hoạt nội tại.
Lulu + Vayne | bảo vệ xạ thủ | Lulu khiên và R, Vayne đánh tay đôi muộn trận rất mạnh.
Janna + Jinx | bảo vệ xạ thủ | Janna đẩy lùi kẻ lao vào, khiên tăng sát thương cho Jinx.
Janna + KogMaw | bảo vệ xạ thủ | Janna đẩy lùi và R hồi máu, Kog'Maw đứng yên xả đòn.
Kalista + Alistar | ném tank | Kalista R ném Alistar vào, Alistar W Q hất tung cả nhóm.
Kalista + Thresh | ném tank | Kalista R ném Thresh vào, Thresh hất và đèn lồng rút ra.
Kalista + Blitzcrank | kéo + ném | Blitz kéo mục tiêu, Kalista R ném Blitz vào đánh tiếp.
Taric + MasterYi | bất tử | Taric R bất tử cho Master Yi xả đòn giữa giao tranh.
Xayah + Rakan | cặp đôi | Rakan lao vào mị hoặc, Xayah E thu lông trói cả nhóm.
Karthus + Amumu | trói + vùng chết | Amumu R trói, Karthus E và R dọn trận.
Rumble + Amumu | trói + thảm lửa | Amumu R trói, Rumble R thảm lửa trúng cả nhóm.
Seraphine + Amumu | trói + mị hoặc | Amumu R trói, Seraphine R mị hoặc nối dài.
Jhin + Morgana | trói nối trói | Morgana Q trói, Jhin W trói tiếp và bắn trọn R.
Jhin + Zyra | trói nối trói | Zyra E trói, Jhin W trói tiếp.
Draven + Leona | ép đường | Leona mở giao tranh cấp 2, Draven dồn sát thương cực lớn.
Draven + Nautilus | ép đường | Nautilus Q kéo, Draven bắt trọn rìu.
Lucian + Braum | cộng dồn choáng | Lucian bắn nhiều phát nhanh cộng dồn nội tại Braum gây choáng.
Lucian + Nami | tăng sức mạnh | Nami E lên Lucian, mỗi phát bắn làm chậm thêm.
Samira + Rell | khống chế + R | Rell khống chế cả nhóm, Samira E vào và R xoay.
Samira + Leona | khống chế + R | Leona R choáng, Samira nối hạng S rồi R.
Kaisa + Nautilus | đánh dấu + lao vào | Nautilus khống chế kích nội tại Kai'Sa, Kai'Sa R lướt tới mục tiêu bị đánh dấu.
Kaisa + Alistar | khống chế + lao vào | Alistar hất tung, Kai'Sa cộng dồn nội tại rồi R vào.
TwistedFate + Nocturne | cùng đi gank | Nocturne R tắt tầm nhìn, TF R tới cùng lúc khoá mục tiêu.
"""
COMBOS: list[tuple[str, str, str, str]] = []
for _line in _COMBO_TABLE.strip().splitlines():
    _pair, _mech, _how = (x.strip() for x in _line.split("|"))
    _a, _b = (norm(x.strip()) for x in _pair.split("+"))
    COMBOS.append((_a, _b, _mech, _how))


def _set(s: str) -> set[str]:
    return {norm(x) for x in s.split()}


# Curated trait sets (authoritative over Data Dragon keyword parsing).
KNOCKUP = _set("Malphite Alistar Gragas Janna Rakan Rell Ornn Nautilus Yone MonkeyKing Vi Zac JarvanIV "
               "Kalista Poppy Chogath Sion XinZhao Taliyah Blitzcrank Gnar LeeSin Thresh Nami Ziggs KSante "
               "Hecarim Zyra Orianna Yasuo Aurora")
KNOCKUP_USERS = _set("Yasuo Yone Samira")  # want allies' displacement / CC
ENGAGE = _set("Malphite Amumu Leona Nautilus Alistar Rakan Rell Sejuani JarvanIV Zac Gragas Kennen Galio "
              "Ornn Vi Hecarim Rammus Maokai Sion Diana MonkeyKing Lissandra Nocturne Skarner Poppy Thresh "
              "Blitzcrank Pyke Volibear Shen Sett KSante Annie Seraphine Ashe Varus Lillia Camille")
AOE = _set("Orianna MissFortune Kennen Yasuo Yone Seraphine Brand Annie Galio Karthus Samira Fiddlesticks "
           "Amumu Diana Gragas Sona Ziggs Hwei Zyra Rumble Neeko Swain Malphite MonkeyKing Cassiopeia Lux "
           "AurelionSol Taliyah Sett Lillia Viktor Morgana Vex Mel Kaisa")
PEEL = _set("Lulu Janna Braum Taric Milio Yuumi Karma Soraka Nami Renata Zilean Thresh Sona Seraphine "
            "Alistar Bard Rell")
HYPERCARRY = _set("Jinx Vayne KogMaw Twitch Kaisa Aphelios Zeri Kayle MasterYi Smolder Yunara Xayah Kassadin")
TANK_KILLERS = _set("Vayne Fiora Gwen KogMaw Brand Cassiopeia Camille Mordekaiser Lillia Varus Trundle Kaisa "
                    "Kayle Garen MasterYi Viego Ryze Aatrox Darius Kassadin Azir Zeri Aphelios Vex")
HEALERS = _set("Aatrox Soraka DrMundo Vladimir Sylas Warwick Swain Briar Yuumi Zac Fiddlesticks Illaoi Nasus "
               "Olaf Sona Nami Milio Udyr Volibear Renekton Trundle Yorick Maokai Kayn Gwen Fiora")
BURST = _set("Zed Talon Leblanc Syndra Annie Veigar Khazix Rengar Qiyana Fizz Katarina Akali Evelynn Brand "
             "Lux Pyke Naafiri Diana Ahri Kassadin Nocturne Elise Viktor Xerath Draven")
DISENGAGE = _set("Janna Lulu Anivia Poppy Gragas Braum Thresh Alistar Taric Renata Milio Zilean Morgana "
                 "Trundle Vayne Gnar Azir")
DIVE = _set("Hecarim Vi JarvanIV Camille Irelia Diana Kayn Rengar Khazix Nocturne MonkeyKing Zac Malphite "
            "Yone Yasuo Ekko Akali Zed Talon Leblanc Fizz Katarina Qiyana Elise Rammus Volibear Kled Riven "
            "XinZhao LeeSin Pantheon Briar Nilah Samira Rell Leona Nautilus Amumu Sejuani")
POKE = _set("Xerath Velkoz Ziggs Jayce Varus Ezreal Lux Zoe Hwei Corki Caitlyn Jhin Nidalee Karma Mel "
            "Brand Viktor Kennen Teemo Quinn")
TANKS = _set("Malphite Rammus Ornn KSante Leona Nautilus Alistar Braum Maokai Sejuani Sion TahmKench Amumu "
             "Zac Chogath Poppy Shen Galio Rell Taric Skarner Nunu Thresh DrMundo Volibear Sett Gragas Garen "
             "JarvanIV Udyr Singed")
AD_OVERRIDE = _set("Kaisa Corki Shyvana Ezreal Varus Kayn")  # hybrid champs counted as AD
AP_OVERRIDE = _set("Katarina Kayle Akali Diana Ekko Evelynn Fizz Kassadin Elise Nidalee Gwen Mordekaiser "
                   "Sylas Lillia Amumu Fiddlesticks Rumble Kennen Teemo Singed Gragas Malphite Sejuani Zac "
                   "Maokai Nunu Galio Ornn")

# Meta tiers: owner's paste from metasrc.com, patch 26.23, partial list (30 champions). Only what
# the owner gave; never fetched or scraped. General strength, NOT matchup-specific.
META_TIERS_DEFAULT = {
    "patch": "26.23",
    "source": "metasrc.com (do chủ sở hữu cung cấp)",
    "updated": "2026-11-28",
    "tiers": [
        {"champion": c, "role": r, "tier": t}
        for t, pairs in (
            ("S+", [("Ahri", "MIDDLE"), ("Lux", "UTILITY"), ("Kai'Sa", "BOTTOM"), ("Lee Sin", "JUNGLE"), ("Sett", "TOP")]),
            ("S", [("Malphite", "TOP"), ("Lulu", "UTILITY"), ("Jarvan IV", "JUNGLE"), ("Jinx", "BOTTOM"), ("Zed", "MIDDLE")]),
            ("A", [("Alistar", "UTILITY"), ("Nasus", "TOP"), ("Amumu", "JUNGLE"), ("LeBlanc", "MIDDLE"), ("Tristana", "BOTTOM")]),
            ("B", [("Jayce", "JUNGLE"), ("Tahm Kench", "TOP"), ("Vayne", "BOTTOM"), ("Annie", "MIDDLE"), ("Bard", "UTILITY")]),
            ("C", [("Skarner", "JUNGLE"), ("Taric", "UTILITY"), ("Pantheon", "MIDDLE"), ("Quinn", "TOP"), ("Veigar", "BOTTOM")]),
            ("D", [("Shen", "JUNGLE"), ("Katarina", "BOTTOM"), ("Fiddlesticks", "UTILITY"), ("Riven", "MIDDLE"), ("Anivia", "TOP")]),
        )
        for c, r in pairs
    ],
}
TIER_BONUS = {"S+": 0.6, "S": 0.5, "A": 0.35, "B": 0.2, "C": 0.1, "D": 0.0}


def load_meta_tiers(path: Path | None = None) -> dict:
    """Embedded defaults, overlaid by ~/lol_coach_logs/draft/meta_tiers.json when present."""
    data = META_TIERS_DEFAULT
    p = path if path is not None else DRAFT_DIR / "meta_tiers.json"
    try:
        loaded = json.loads(p.read_text(encoding="utf-8"))
        if isinstance(loaded, dict) and isinstance(loaded.get("tiers"), list):
            data = loaded
    except (OSError, ValueError):
        pass
    table: dict[tuple[str, str], str] = {}
    for row in data.get("tiers", []):
        try:
            t = str(row["tier"]).upper()
            if t in TIER_BONUS:
                table[(norm(row["champion"]), str(row["role"]).upper())] = t
        except (KeyError, TypeError):
            continue
    return {"patch": str(data.get("patch", META_PATCH)), "source": data.get("source", ""), "table": table}


def load_matchups(path: Path | None = None) -> dict:
    p = path if path is not None else DRAFT_DIR / "matchups.json"
    try:
        data = json.loads(p.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return {}
    out: dict[tuple[str, str, str], tuple[float, int]] = {}
    min_games = int(data.get("min_games", 200)) if isinstance(data, dict) else 200
    for role, enemies in (data.get("matchups") or {}).items() if isinstance(data, dict) else []:
        for enemy, mine in (enemies or {}).items():
            for cand, row in (mine or {}).items():
                try:
                    wr = float(row["winrate"])
                    games = int(row.get("games", 0))
                except (KeyError, TypeError, ValueError):
                    continue
                if wr > 1.0:
                    wr /= 100.0
                if games >= min_games:
                    out[(role.upper(), norm(enemy), norm(cand))] = (wr, games)
    return {"source": data.get("source", ""), "table": out}


def patch_note(game_version: str | None, meta_patch: str = META_PATCH) -> str | None:
    """Warn when the game's patch differs from the tier list's major.minor.

    Riot's 2026 patch names are year-based (26.23) while the client reports 16.23.x; 16 maps to 26.
    """
    if not game_version:
        return None
    m = re.match(r"(\d+)\.(\d+)", str(game_version))
    mp = re.match(r"(\d+)\.(\d+)", meta_patch)
    if not m or not mp:
        return None
    major, minor = int(m.group(1)), int(m.group(2))
    if major < 20:
        major += 10
    if (major, minor) != (int(mp.group(1)), int(mp.group(2))):
        return (f"Lưu ý: bảng tier là của bản {meta_patch}, game đang ở bản {major}.{minor} "
                f"({game_version}); tier có thể đã lỗi thời.")
    return None


# ----------------------------------------------------------------------------------------------
# Champion database (Data Dragon + LCU champion-summary, cached; embedded mini fallback)
# ----------------------------------------------------------------------------------------------

_HARD_CC = re.compile(r"\b(stun|root|knock|airborne|charm|fear|flee|taunt|suppress|sleep|polymorph|pull|"
                      r"immobiliz|snare|silence|berserk|drowsy)", re.I)
_MOBILITY = re.compile(r"\b(dash|blink|leap|lunge|teleport|jump|vault|charges? forward)", re.I)
_HEAL = re.compile(r"\b(heal|restores? .{0,20}health|omnivamp|life steal|lifesteal)", re.I)
_SHIELD = re.compile(r"\bshield", re.I)
_EXECUTE = re.compile(r"\b(execute|missing health)", re.I)
_TAG_RE = re.compile(r"<[^>]+>")


class Champ:
    __slots__ = ("key", "cid", "name", "tags", "range", "ap", "hardcc", "mobility", "heal", "shield",
                 "execute", "defense", "max_range", "avg_cd", "enemytips", "allytips")

    def __init__(self, key: str, cid: int, name: str, tags: list[str], range_: int = 0, ap: bool = False,
                 hardcc: int = 0, mobility: int = 0, heal: bool = False, shield: bool = False,
                 execute: bool = False, defense: int = 5, max_range: int = 0, avg_cd: float = 0.0,
                 enemytips: list[str] | None = None, allytips: list[str] | None = None):
        self.key, self.cid, self.name, self.tags = key, cid, name, tags
        self.range, self.ap, self.hardcc, self.mobility = range_, ap, hardcc, mobility
        self.heal, self.shield, self.execute, self.defense = heal, shield, execute, defense
        self.max_range, self.avg_cd = max_range, avg_cd
        self.enemytips, self.allytips = enemytips or [], allytips or []

    @property
    def ranged(self) -> bool:
        return self.range >= 300 if self.range else any(t in ("Marksman", "Mage") for t in self.tags)

    @property
    def frontline(self) -> bool:
        return self.key in TANKS or "Tank" in self.tags[:1] or ("Fighter" in self.tags and self.defense >= 7)

    @property
    def is_ap(self) -> bool:
        if self.key in AD_OVERRIDE:
            return False
        return self.key in AP_OVERRIDE or self.ap


def _champ_from_ddragon(v: dict, vi: dict | None = None) -> Champ:
    spells = v.get("spells") or []
    texts = [_TAG_RE.sub(" ", (s.get("description") or "") + " " + (s.get("tooltip") or "")) for s in spells]
    passive = _TAG_RE.sub(" ", (v.get("passive") or {}).get("description") or "")
    hardcc = sum(1 for t in texts if _HARD_CC.search(t))
    mobility = sum(1 for t in texts if _MOBILITY.search(t))
    alltext = " ".join(texts) + " " + passive
    ranges, cds = [], []
    for s in spells[:3]:
        r = [x for x in (s.get("range") or []) if isinstance(x, (int, float)) and x < 25000]
        if r:
            ranges.append(max(r))
        c = [x for x in (s.get("cooldown") or []) if isinstance(x, (int, float))]
        if c:
            cds.append(sum(c) / len(c))
    info = v.get("info") or {}
    src = vi or v
    return Champ(
        key=norm(v["id"]), cid=int(v.get("key") or 0), name=(vi or {}).get("name") or v.get("name") or v["id"],
        tags=list(v.get("tags") or []), range_=int((v.get("stats") or {}).get("attackrange") or 0),
        ap=int(info.get("magic", 0)) > int(info.get("attack", 0)), hardcc=hardcc, mobility=mobility,
        heal=bool(_HEAL.search(alltext)), shield=bool(_SHIELD.search(alltext)), execute=bool(_EXECUTE.search(alltext)),
        defense=int(info.get("defense", 5)), max_range=int(max(ranges) if ranges else 0),
        avg_cd=round(sum(cds) / len(cds), 1) if cds else 0.0,
        enemytips=list(src.get("enemytips") or v.get("enemytips") or []),
        allytips=list(src.get("allytips") or v.get("allytips") or []),
    )


# Embedded fallback for demo/tests/offline first run: key,id,name,tags,range,ap,hardcc,mobility,
# heal,defense. Generated from Data Dragon 16.23.1 (see _mini_line); used only when no cache exists.
_MINI_DB = """
Ahri|103|Ahri|Mage,Assassin|550|1|1|1|1|3
Alistar|12|Alistar|Tank,Support|125|1|3|1|1|9
Amumu|32|Amumu|Tank,Support|125|1|2|1|0|6
Annie|1|Annie|Mage|625|1|0|0|0|3
Ashe|22|Ashe|Marksman,Support|600|0|1|0|0|3
Braum|201|Braum|Support,Tank|125|0|1|1|0|9
Caitlyn|51|Caitlyn|Marksman|650|0|1|1|0|2
Darius|122|Darius|Fighter,Tank|175|0|1|0|1|5
Diana|131|Diana|Fighter,Mage|150|1|1|1|0|6
Draven|119|Draven|Marksman|550|0|1|0|0|3
Fiora|114|Fiora|Fighter,Assassin|150|0|1|1|1|4
Galio|3|Galio|Tank,Mage|150|1|3|1|0|7
Garen|86|Garen|Fighter,Tank|175|0|1|0|1|7
Gragas|79|Gragas|Fighter,Mage|125|1|2|1|1|7
Gwen|887|Gwen|Fighter,Assassin|150|1|0|1|1|4
Janna|40|Janna|Support,Mage|550|1|2|0|1|5
JarvanIV|59|Jarvan IV|Tank,Fighter|175|0|2|1|0|8
Jinx|222|Jinx|Marksman|525|0|1|0|0|2
Kassadin|38|Kassadin|Assassin,Mage|150|1|1|1|0|5
Kennen|85|Kennen|Mage|550|1|1|1|0|4
Leona|89|Leona|Tank,Support|125|0|3|1|0|8
LeeSin|64|Lee Sin|Fighter,Assassin|125|0|2|2|1|5
Lissandra|127|Lissandra|Mage|550|1|3|1|0|5
Lulu|117|Lulu|Support,Mage|550|1|2|0|0|5
Lux|99|Lux|Mage,Support|550|1|1|0|0|4
Malphite|54|Malphite|Tank,Mage|125|1|1|1|0|9
Malzahar|90|Malzahar|Mage|500|1|2|0|0|2
MissFortune|21|Miss Fortune|Marksman|550|0|0|0|0|2
Mordekaiser|82|Mordekaiser|Fighter,Mage|175|1|1|0|1|6
Morgana|25|Morgana|Mage,Support|450|1|1|0|1|6
Nautilus|111|Nautilus|Tank,Support|175|0|4|1|0|6
Orianna|61|Orianna|Mage|525|1|1|0|0|3
Ornn|516|Ornn|Tank,Fighter|175|1|3|1|0|9
Quinn|133|Quinn|Marksman,Assassin|525|0|1|1|0|4
Rammus|33|Rammus|Tank|125|1|2|1|0|10
Sejuani|113|Sejuani|Tank|150|1|2|1|0|7
Sion|14|Sion|Tank,Fighter|175|0|2|1|1|9
Soraka|16|Soraka|Support,Mage|550|1|1|0|1|5
Teemo|17|Teemo|Marksman,Assassin|500|1|1|0|0|3
Thresh|412|Thresh|Support,Tank|450|0|3|1|1|6
Vayne|67|Vayne|Marksman,Assassin|550|0|1|1|0|1
Vex|711|Vex|Mage|550|1|1|1|0|4
Warwick|19|Warwick|Fighter,Tank|125|0|2|1|1|5
Yasuo|157|Yasuo|Fighter,Assassin|175|0|1|1|0|4
Yone|777|Yone|Assassin,Fighter|175|0|1|2|0|4
Zed|238|Zed|Assassin|125|0|0|1|0|2
Galio|3|Galio|Tank,Mage|150|1|3|1|0|7
Kaisa|145|Kai'Sa|Marksman|525|0|0|1|0|5
Leblanc|7|LeBlanc|Assassin,Mage|525|1|1|1|0|4
Sett|875|Sett|Fighter,Tank|125|0|1|0|1|5
Nasus|75|Nasus|Fighter,Tank|125|0|0|0|1|5
TahmKench|223|Tahm Kench|Support,Tank|175|1|2|1|1|9
Lucian|236|Lucian|Marksman|500|0|0|1|0|5
Seraphine|147|Seraphine|Mage,Support|525|1|2|0|1|4
Rakan|497|Rakan|Support|300|1|2|2|1|4
Rell|526|Rell|Tank,Support|175|1|3|1|0|0
Samira|360|Samira|Marksman|500|0|1|1|0|5
Kalista|429|Kalista|Marksman|525|0|1|1|0|2
"""


def _mini_champs() -> dict[str, Champ]:
    out: dict[str, Champ] = {}
    for line in _MINI_DB.strip().splitlines():
        k, cid, name, tags, rng, ap, cc, mob, heal, dfn = line.split("|")
        out[norm(k)] = Champ(norm(k), int(cid), name, tags.split(","), int(rng), ap == "1", int(cc), int(mob),
                             heal == "1", defense=int(dfn))
    return out


class ChampDB:
    def __init__(self, champs: dict[str, Champ], source: str):
        self.champs = champs
        self.by_id = {c.cid: c for c in champs.values() if c.cid}
        self.source = source
        self._by_name = {norm(c.name): c for c in champs.values()}

    def get(self, name_or_id) -> Champ | None:
        if isinstance(name_or_id, int):
            return self.by_id.get(name_or_id)
        k = norm(str(name_or_id))
        return self.champs.get(k) or self._by_name.get(k)

    def name(self, key: str) -> str:
        c = self.champs.get(key)
        return c.name if c else key

    def roles(self, key: str) -> list[str]:
        if key in DEFAULT_ROLES:
            return DEFAULT_ROLES[key]
        c = self.champs.get(key)
        tags = c.tags if c else []
        guess = {"Marksman": ["BOTTOM"], "Support": ["UTILITY"], "Mage": ["MIDDLE", "UTILITY"],
                 "Assassin": ["MIDDLE", "JUNGLE"], "Tank": ["TOP", "UTILITY"], "Fighter": ["TOP", "JUNGLE"]}
        return guess.get(tags[0], ["MIDDLE"]) if tags else ["MIDDLE"]

    @classmethod
    def mini(cls) -> "ChampDB":
        return cls(_mini_champs(), "embedded mini table (58 champions)")

    @classmethod
    def load(cls, lcu: "LcuClient | None" = None, allow_download: bool = True, folder: Path | None = None) -> "ChampDB":
        folder = folder or DRAFT_DIR
        en, vi, ver = _load_ddragon_cache(folder)
        if en is None and allow_download:
            en, vi, ver = _download_ddragon(folder)
        champs: dict[str, Champ] = {}
        source = ""
        if en:
            for k, v in en.items():
                c = _champ_from_ddragon(v, (vi or {}).get(k))
                champs[c.key] = c
            source = f"Data Dragon {ver}" + (" (vi_VN mẹo chính thức)" if vi else "")
        summary = None
        if lcu is not None:
            summary = lcu.get("/lol-game-data/assets/v1/champion-summary.json")
            if isinstance(summary, list):
                _save_json(folder / "champion_summary.json", summary)
        if summary is None:
            try:
                summary = json.loads((folder / "champion_summary.json").read_text(encoding="utf-8"))
            except (OSError, ValueError):
                summary = None
        if isinstance(summary, list):
            for row in summary:
                cid, alias = row.get("id"), row.get("alias") or row.get("name")
                if not isinstance(cid, int) or not 0 < cid < 1000 or not alias:  # >=1000: TFT/arena skins like Jade_Annie
                    continue
                k = norm(alias)
                if k in champs:
                    champs[k].cid = cid
                else:  # champion newer than the cached Data Dragon
                    roles = [r.capitalize() for r in row.get("roles") or []]
                    champs[k] = Champ(k, cid, row.get("name") or alias, roles or ["Fighter"])
            source += " + LCU champion-summary"
        if not champs:
            return cls.mini()
        return cls(champs, source.strip(" +"))


def _save_json(path: Path, obj) -> None:
    try:
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(json.dumps(obj, ensure_ascii=False), encoding="utf-8")
    except OSError:
        pass


def _ver_key(p: Path) -> tuple:
    m = re.search(r"_(\d+)\.(\d+)\.(\d+)", p.name)
    return tuple(int(x) for x in m.groups()) if m else (0, 0, 0)


def _load_ddragon_cache(folder: Path):
    try:
        files = sorted((p for p in folder.glob("ddragon_championFull_*.json") if "_vi_VN" not in p.name),
                       key=_ver_key, reverse=True)
    except OSError:
        files = []
    for p in files:
        try:
            en = json.loads(p.read_text(encoding="utf-8"))["data"]
        except (OSError, ValueError, KeyError):
            continue
        ver = ".".join(str(x) for x in _ver_key(p))
        vi = None
        vp = p.with_name(p.stem + "_vi_VN.json")
        try:
            vi = json.loads(vp.read_text(encoding="utf-8"))["data"]
        except (OSError, ValueError, KeyError):
            pass
        return en, vi, ver
    return None, None, None


def _http_get_json(url: str, timeout: float = 15.0):
    req = urllib.request.Request(url, method="GET")
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        return json.loads(resp.read().decode("utf-8"))


def _download_ddragon(folder: Path):
    """Riot's public Data Dragon CDN (official, allowed). One file per locale with all champions."""
    try:
        ver = _http_get_json("https://ddragon.leagueoflegends.com/api/versions.json")[0]
        en = _http_get_json(f"https://ddragon.leagueoflegends.com/cdn/{ver}/data/en_US/championFull.json")
        _save_json(folder / f"ddragon_championFull_{ver}.json", en)
        vi = None
        try:
            vi = _http_get_json(f"https://ddragon.leagueoflegends.com/cdn/{ver}/data/vi_VN/championFull.json")
            _save_json(folder / f"ddragon_championFull_{ver}_vi_VN.json", vi)
        except (OSError, ValueError, urllib.error.URLError):
            pass
        return en["data"], (vi or {}).get("data"), ver
    except (OSError, ValueError, KeyError, IndexError, urllib.error.URLError):
        return None, None, None


# ----------------------------------------------------------------------------------------------
# LCU discovery and read-only client
# ----------------------------------------------------------------------------------------------

LOCKFILE_CANDIDATES = [
    Path(r"F:\Game\Riot Games\League of Legends\lockfile"),
    Path(r"F:\Games\Riot Games\League of Legends\lockfile"),
    Path(r"C:\Riot Games\League of Legends\lockfile"),
    Path(r"D:\Riot Games\League of Legends\lockfile"),
    Path(r"E:\Riot Games\League of Legends\lockfile"),
    Path(r"C:\Program Files\Riot Games\League of Legends\lockfile"),
    Path(r"D:\Garena\Games\32787\LeagueClient\lockfile"),
]


class LcuClient:
    """The only HTTP client for the League client. It can only GET; there is no other verb."""

    ALLOWED_METHOD = "GET"

    def __init__(self, port: str, token: str, source: str = "", opener=None):
        self.port, self.source = str(port), source
        self._auth = "Basic " + base64.b64encode(f"riot:{token}".encode()).decode()
        self._opener = opener or (lambda req, timeout: urllib.request.urlopen(req, context=_SSL_CTX, timeout=timeout))

    def get(self, path: str, timeout: float = 2.0):
        req = urllib.request.Request(f"https://127.0.0.1:{self.port}{path}", method=self.ALLOWED_METHOD)
        req.add_header("Authorization", self._auth)
        req.add_header("Accept", "application/json")
        assert req.get_method() == "GET"
        try:
            with self._opener(req, timeout) as resp:
                return json.loads(resp.read().decode("utf-8"))
        except (urllib.error.URLError, TimeoutError, ValueError, OSError):
            return None

    @classmethod
    def discover(cls, extra_lockfiles: list[Path] | None = None) -> "LcuClient | None":
        for port, token, src in discover_credentials(extra_lockfiles):
            c = cls(port, token, src)
            if c.get("/lol-gameflow/v1/gameflow-phase") is not None:
                return c
        return None


def _parse_cmdline(cmd: str) -> tuple[str, str] | None:
    port = re.search(r"--app-port=\"?(\d+)", cmd or "")
    tok = re.search(r"--remoting-auth-token=\"?([\w\-]+)", cmd or "")
    return (port.group(1), tok.group(1)) if port and tok else None


def _process_cmdlines() -> list[str]:
    if os.name != "nt":
        return []
    flags = getattr(subprocess, "CREATE_NO_WINDOW", 0)
    cmds = [
        ["powershell", "-NoProfile", "-NonInteractive", "-Command",
         "Get-CimInstance Win32_Process -Filter \"name='LeagueClientUx.exe'\" | ForEach-Object { $_.CommandLine }"],
        ["wmic", "process", "where", "name='LeagueClientUx.exe'", "get", "commandline"],
    ]
    for cmd in cmds:
        try:
            out = subprocess.run(cmd, capture_output=True, text=True, timeout=8, creationflags=flags).stdout
        except (OSError, subprocess.SubprocessError):
            continue
        lines = [ln for ln in out.splitlines() if "--app-port" in ln]
        if lines:
            return lines
    return []


def _install_dirs_from_riot_metadata() -> list[Path]:
    out: list[Path] = []
    p = Path(os.environ.get("PROGRAMDATA", r"C:\ProgramData")) / "Riot Games" / "RiotClientInstalls.json"
    try:
        data = json.loads(p.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return out
    for key in (data.get("associated_client") or {}):
        d = Path(key.replace("/", os.sep))
        if "teamfight" not in str(d).lower():
            out.append(d.resolve() / "lockfile" if d.exists() else d / "lockfile")
    return out


def discover_credentials(extra_lockfiles: list[Path] | None = None) -> list[tuple[str, str, str]]:
    found: list[tuple[str, str, str]] = []
    for cmd in _process_cmdlines():
        pt = _parse_cmdline(cmd)
        if pt:
            found.append((pt[0], pt[1], "LeagueClientUx command line"))
    seen: set[str] = set()
    for lf in (extra_lockfiles or []) + _install_dirs_from_riot_metadata() + LOCKFILE_CANDIDATES:
        if str(lf).lower() in seen:
            continue
        seen.add(str(lf).lower())
        try:
            parts = lf.read_text(encoding="utf-8").strip().split(":")
        except OSError:
            continue
        if len(parts) >= 5:
            found.append((parts[2], parts[3], f"lockfile {lf}"))
    return found


# ----------------------------------------------------------------------------------------------
# Session model
# ----------------------------------------------------------------------------------------------

class Member:
    __slots__ = ("cell", "key", "locked", "hover", "role", "role_known", "is_me", "spells")

    def __init__(self, cell: int, key: str | None, locked: bool, hover: bool, role: str | None,
                 is_me: bool = False, spells: tuple = ()):
        self.cell, self.key, self.locked, self.hover = cell, key, locked, hover
        self.role, self.role_known, self.is_me, self.spells = role, bool(role), is_me, spells


class Draft:
    def __init__(self):
        self.key = None
        self.me: Member | None = None
        self.allies: list[Member] = []
        self.enemies: list[Member] = []
        self.bans: set[str] = set()
        self.timer_phase = ""
        self.time_left = None
        self.my_action: dict | None = None  # {"id","type","inProgress"}
        self.is_aram = False
        self.bench: list[str] = []
        self.blind = False
        self.pickable: set[str] | None = None
        self.patch: str | None = None


def _pos(p) -> str | None:
    p = (p or "").upper()
    return {"SUPPORT": "UTILITY", "MID": "MIDDLE", "ADC": "BOTTOM", "BOT": "BOTTOM"}.get(p, p) if p in (
        "TOP", "JUNGLE", "MIDDLE", "BOTTOM", "UTILITY", "SUPPORT", "MID", "ADC", "BOT") else None


def parse_session(session: dict, db: ChampDB, pickable_ids=None, queue: dict | None = None) -> Draft:
    d = Draft()
    d.key = (session.get("gameId"), (session.get("chatDetails") or {}).get("multiUserChatId")
             or (session.get("chatDetails") or {}).get("chatRoomName"))
    me_cell = session.get("localPlayerCellId")
    actions = [a for group in (session.get("actions") or []) for a in (group or [])]
    locked_cells: dict[int, int] = {}
    progress_cells: dict[int, int] = {}
    for a in actions:
        if a.get("type") == "pick" and a.get("championId"):
            (locked_cells if a.get("completed") else progress_cells)[a.get("actorCellId")] = a["championId"]
        if a.get("type") == "ban" and a.get("completed") and a.get("championId"):
            c = db.get(int(a["championId"]))
            if c:
                d.bans.add(c.key)
    bans = session.get("bans") or {}
    for cid in (bans.get("myTeamBans") or []) + (bans.get("theirTeamBans") or []):
        c = db.get(int(cid)) if cid else None
        if c:
            d.bans.add(c.key)
    # my current action: the first not-completed action of mine that is in progress
    for a in actions:
        if a.get("actorCellId") == me_cell and not a.get("completed") and a.get("isInProgress"):
            d.my_action = {"id": a.get("id"), "type": a.get("type"), "inProgress": True}
            break
    timer = session.get("timer") or {}
    d.timer_phase = timer.get("phase") or ""
    tl = timer.get("adjustedTimeLeftInPhase")
    d.time_left = round(tl / 1000.0) if isinstance(tl, (int, float)) and tl > 0 else None
    d.is_aram = bool(session.get("benchEnabled")) or (queue or {}).get("gameMode") in ("ARAM", "KIWI")
    d.bench = [c.key for c in (db.get(int(b.get("championId") or 0)) for b in session.get("benchChampions") or []) if c]

    def member(row: dict, mine: bool) -> Member:
        cell = row.get("cellId")
        cid = int(row.get("championId") or 0)
        intent = int(row.get("championPickIntent") or 0)
        locked = cell in locked_cells or (cid != 0 and d.is_aram)
        hover = False
        if not cid:
            cid = progress_cells.get(cell) or intent
            hover = bool(cid)
        elif cell not in locked_cells and not d.is_aram:
            # championId present but no completed pick action: blind pick lock or a hover
            locked = not actions or d.timer_phase == "FINALIZATION"
            hover = not locked
        c = db.get(cid) if cid else None
        spells = (row.get("spell1Id"), row.get("spell2Id"))
        return Member(cell, c.key if c else None, locked and bool(c), hover and bool(c),
                      _pos(row.get("assignedPosition")), mine and cell == me_cell, spells)

    d.allies = [member(r, True) for r in session.get("myTeam") or []]
    d.enemies = [member(r, False) for r in session.get("theirTeam") or []]
    d.me = next((m for m in d.allies if m.is_me), None)
    d.blind = not (bans.get("numBans") or any(a.get("type") == "ban" for a in actions)) and not d.is_aram \
        and not any(e.key for e in d.enemies)
    if pickable_ids:
        d.pickable = {c.key for c in (db.get(int(i)) for i in pickable_ids) if c}
    infer_roles(d, db)
    return d


def infer_roles(d: Draft, db: ChampDB) -> None:
    """Fill missing roles: allies/enemies whose assignedPosition is blank get the best assignment
    of their champions' default roles to the roles still unclaimed on that team."""
    for team in (d.allies, d.enemies):
        known = {m.role for m in team if m.role_known}
        open_roles = [r for r in ROLES if r not in known]
        todo = [m for m in team if not m.role_known and m.key]
        if not todo or not open_roles:
            continue
        def pref(m: Member, r: str) -> float:
            if m.spells and 11 in m.spells:  # Smite
                return 4.0 if r == "JUNGLE" else -2.0
            rl = db.roles(m.key)
            return (3.0 - rl.index(r) * 0.8) if r in rl else 0.0
        best, best_score = None, -1e9
        k = min(len(todo), len(open_roles))
        for roles_perm in itertools.permutations(open_roles, k):
            score = sum(pref(m, r) for m, r in zip(todo, roles_perm))
            if score > best_score:
                best, best_score = roles_perm, score
        for m, r in zip(todo, best or ()):
            if pref(m, r) > 0:
                m.role = r


# ----------------------------------------------------------------------------------------------
# Analysis
# ----------------------------------------------------------------------------------------------

class Suggestion:
    def __init__(self, key: str, score: float, basis: list[str], reasons: list[str], tier: str | None):
        self.key, self.score, self.basis, self.reasons, self.tier = key, score, basis, reasons, tier


BASIS_TABLE, BASIS_RIOT, BASIS_HEUR, BASIS_LOCAL = "theo bảng tay", "theo mẹo chính thức của Riot", "theo heuristic", "theo dữ liệu cục bộ"

_TIP_KEYWORDS = {
    "cc": ("khống chế", "choáng", "trói", "hất", "làm chậm", "ngắt", "câm lặng", "áp chế"),
    "ranged": ("tầm xa", "khoảng cách", "giữ khoảng", "từ xa", "tầm đánh"),
    "burst": ("dồn", "sát thương", "giết", "hạ gục"),
    "armor": ("giáp",), "mr": ("kháng phép",),
    "heal": ("hồi máu", "giảm hồi máu", "vết thương sâu"),
    "mobile": ("lướt", "di chuyển", "né", "tốc độ"),
    "shield": ("khiên",),
}


def best_enemytip(enemy: Champ | None, cand: Champ | None) -> str | None:
    """Riot's official enemytip for the enemy laner most relevant to what the candidate brings."""
    if not enemy or not enemy.enemytips:
        return None
    want = {"burst"}
    if cand:
        if cand.hardcc >= 2:
            want.add("cc")
        if cand.ranged:
            want.add("ranged")
        if cand.mobility >= 1:
            want.add("mobile")
        if not cand.is_ap:
            want.add("armor")
        if cand.frontline:
            want.update(("armor", "mr"))
    if enemy.key in HEALERS:
        want.add("heal")

    def score(tip: str) -> int:
        t = tip.lower()
        return sum(2 if g != "burst" else 1 for g in want for kw in _TIP_KEYWORDS[g] if kw in t)
    return max(enemy.enemytips, key=lambda t: (score(t), -len(t)))


class Analysis:
    def __init__(self):
        self.my_role: str | None = None
        self.laner: Member | None = None
        self.laner_inferred = False
        self.counters: list[Suggestion] = []
        self.synergy: list[tuple[Suggestion, str]] = []
        self.bans: list[tuple[str, str]] = []
        self.gaps: list[str] = []
        self.threats: list[str] = []
        self.identity = ""
        self.bench_line: str | None = None
        self.lock_line: str | None = None
        self.notes: list[str] = []


class Analyzer:
    def __init__(self, db: ChampDB, tiers: dict | None = None, matchups: dict | None = None):
        self.db = db
        self.tiers = tiers if tiers is not None else load_meta_tiers()
        self.matchups = matchups if matchups is not None else load_matchups()

    # -- helpers --
    def tier(self, key: str, role: str | None) -> str | None:
        return self.tiers.get("table", {}).get((key, role)) if role else None

    def tier_bonus(self, key: str, role: str | None) -> float:
        t = self.tier(key, role)
        return TIER_BONUS.get(t, 0.0) if t else 0.0

    def n(self, key: str | None) -> str:
        return self.db.name(key) if key else "?"

    def _champs(self, members: list[Member]) -> list[Champ]:
        return [c for c in (self.db.champs.get(m.key) for m in members if m.key) if c]

    def unavailable(self, d: Draft) -> set[str]:
        out = set(d.bans)
        for m in d.allies + d.enemies:
            if m.key and not m.is_me:
                out.add(m.key)
        return out

    def pool(self, d: Draft, role: str | None) -> list[str]:
        blocked = self.unavailable(d)
        base = d.pickable if d.pickable else set(self.db.champs)
        out = [k for k in base if k not in blocked and k in self.db.champs]
        if role:
            out = [k for k in out if role in self.db.roles(k)]
        return out

    # -- heuristics (transparent; each rule adds a reason) --
    def heuristic(self, cand: Champ, laner: Champ | None, enemies: list[Champ], role: str | None):
        score, why = 0.0, []
        lane_role = role in ("TOP", "MIDDLE", "BOTTOM")
        if laner and lane_role:
            if cand.ranged and not laner.ranged:
                gain = 1.5 if laner.mobility < 2 else 0.8
                score += gain
                why.append(f"tầm xa cấu máu {laner.name} cận chiến")
            elif not cand.ranged and laner.ranged and cand.mobility == 0 and cand.key not in TANKS:
                score -= 1.0
                why.append(f"cận chiến không lướt, dễ bị {laner.name} thả diều")
            if laner.key in HEALERS and (cand.key in BURST or cand.execute):
                score += 1.0
                why.append(f"dồn sát thương trước khi {laner.name} hồi máu, nên lên Giảm hồi máu")
            if laner.mobility >= 2 and cand.hardcc >= 2:
                score += 0.6
                why.append(f"nhiều khống chế bắt {laner.name} cơ động")
            if laner.key in BURST and (cand.shield or cand.frontline or cand.hardcc >= 3):
                score += 0.5
                why.append(f"chịu được dồn sát thương của {laner.name}")
        if laner and role == "JUNGLE" and cand.key in TANKS and laner.key in BURST:
            score += 0.5
            why.append(f"đỡ đòn tốt trước {laner.name}")
        tanks = sum(1 for e in enemies if e.frontline)
        if tanks >= 2 and cand.key in TANK_KILLERS:
            score += 2.0 if tanks >= 3 else 1.5
            why.append(f"địch {tanks} tướng đỡ đòn, cần sát thương theo phần trăm máu")
        squishy = sum(1 for e in enemies if not e.frontline)
        if len(enemies) >= 4 and squishy >= 4 and ("Assassin" in cand.tags or cand.key in BURST):
            score += 1.0
            why.append("địch nhiều mục tiêu mỏng")
        healers = [e for e in enemies if e.key in HEALERS]
        if len(healers) >= 2 and (cand.key in BURST or cand.execute):
            score += 0.5
            why.append("địch nhiều hồi máu, dồn sát thương nhanh và lên Giảm hồi máu")
        dive = sum(1 for e in enemies if e.key in DIVE)
        if dive >= 3 and (cand.key in DISENGAGE or cand.key in PEEL):
            score += 1.2
            why.append("địch nhiều lao vào, tướng này phản giao tranh tốt")
        poke = sum(1 for e in enemies if e.key in POKE)
        if poke >= 2 and (cand.key in ENGAGE or cand.mobility >= 2):
            score += 0.8
            why.append("địch cấu rỉa, cần lao vào nhanh")
        return min(score, 2.5), why

    def synergy_score(self, cand: Champ, allies: list[Champ]):
        score, why, combo_line = 0.0, [], None
        ally_keys = {a.key for a in allies}
        hits = 0
        for a, b, mech, how in COMBOS:
            if (cand.key == a and b in ally_keys) or (cand.key == b and a in ally_keys):
                other = b if cand.key == a else a
                if hits < 2:
                    score += 2.5
                    why.append(f"{mech} với {self.n(other)} (theo bảng tay)")
                    combo_line = combo_line or f"{self.n(other)}: {how}"
                hits += 1
        if hits == 0:
            if cand.key in KNOCKUP_USERS:
                ups = [a for a in allies if a.key in KNOCKUP]
                if ups:
                    score += 1.5
                    why.append(f"nối hất tung của {ups[0].name} (theo heuristic)")
                    combo_line = f"{ups[0].name}: hất tung trước, {cand.name} R hoặc dồn sát thương ngay sau."
            elif cand.key in KNOCKUP:
                users = [a for a in allies if a.key in KNOCKUP_USERS]
                if users:
                    score += 1.5
                    why.append(f"hất tung cho {users[0].name} R (theo heuristic)")
                    combo_line = f"{users[0].name}: {cand.name} hất tung trước, {users[0].name} R nối ngay."
        if len(allies) >= 2:
            if not any(a.frontline for a in allies) and cand.frontline:
                score += 1.5
                why.append("đội thiếu đỡ đòn")
            ap = sum(1 for a in allies if a.is_ap)
            if ap == 0 and cand.is_ap:
                score += 1.2
                why.append("đội thiếu sát thương phép")
            elif ap == len(allies) and not cand.is_ap:
                score += 1.2
                why.append("đội thiếu sát thương vật lý")
            if not any(a.key in ENGAGE for a in allies) and cand.key in ENGAGE:
                score += 1.2
                why.append("đội thiếu người mở giao tranh")
        if any(a.key in ENGAGE for a in allies) and cand.key in AOE and not combo_line:
            eng = next(a for a in allies if a.key in ENGAGE)
            score += 0.8
            why.append(f"nối sát thương diện rộng sau khi {eng.name} mở giao tranh")
            combo_line = f"{eng.name}: chờ {eng.name} mở giao tranh rồi tung chiêu diện rộng vào nhóm bị khống chế."
        if any(a.key in AOE for a in allies) and cand.key in ENGAGE and not combo_line:
            aoe = next(a for a in allies if a.key in AOE)
            score += 0.8
            why.append(f"mở giao tranh cho {aoe.name} dồn sát thương diện rộng")
            combo_line = f"{aoe.name}: mở giao tranh vào chỗ đông người để {aoe.name} tung chiêu diện rộng."
        carries = [a for a in allies if a.key in HYPERCARRY]
        if carries and cand.key in PEEL:
            score += 1.0
            why.append(f"bảo vệ {carries[0].name}")
            combo_line = combo_line or f"{carries[0].name}: đứng cạnh {carries[0].name}, giữ chiêu bảo vệ cho kẻ lao vào."
        return score, why, combo_line

    def team_gaps(self, allies: list[Champ]) -> list[str]:
        if len(allies) < 2:
            return []
        gaps = []
        if not any(a.frontline for a in allies):
            gaps.append("tướng đỡ đòn")
        if not any(a.is_ap for a in allies):
            gaps.append("sát thương phép")
        if all(a.is_ap for a in allies):
            gaps.append("sát thương vật lý")
        if not any(a.key in ENGAGE for a in allies):
            gaps.append("tướng khống chế mở giao tranh")
        if sum(a.hardcc for a in allies) < len(allies):
            gaps.append("khống chế")
        return gaps

    def identity(self, allies: list[Champ]) -> str:
        if len(allies) < 3:
            return ""
        counts = {
            "cấu rỉa / công thành": sum(a.key in POKE for a in allies),
            "lao vào / giao tranh tổng": sum(a.key in ENGAGE or a.key in DIVE for a in allies),
            "bắt lẻ": sum(a.key in BURST for a in allies),
            "bảo vệ xạ thủ": sum(a.key in PEEL or a.key in HYPERCARRY for a in allies),
        }
        best = max(counts, key=counts.get)
        return best if counts[best] >= 2 else "cân bằng"

    def threats(self, enemies: list[Champ]) -> list[str]:
        if len(enemies) < 2:
            return []
        out = []
        ap = sum(1 for e in enemies if e.is_ap)
        if ap >= 3 and len(enemies) - ap <= 1:
            out.append("địch nặng sát thương phép, nên cân nhắc kháng phép sớm")
        if len(enemies) - ap >= 4:
            out.append("địch gần như toàn sát thương vật lý, giáp rất có giá trị")
        heal = [e.name for e in enemies if e.key in HEALERS]
        if len(heal) >= 2 or any(e.key in ("soraka", "yuumi") for e in enemies):
            out.append(f"địch có hồi máu ({', '.join(heal[:3])}), cần Giảm hồi máu")
        assassins = [e.name for e in enemies if "Assassin" in e.tags[:1] or e.key in BURST and "Assassin" in e.tags]
        if len(assassins) >= 2:
            out.append(f"địch nhiều sát thủ ({', '.join(assassins[:3])}), tuyến sau cần giữ vị trí")
        if sum(1 for e in enemies if e.key in ENGAGE) >= 3:
            out.append("địch nhiều mở giao tranh, đừng đứng dồn cụm")
        return out

    # -- main entry --
    def analyze(self, d: Draft) -> Analysis:
        an = Analysis()
        me = d.me
        allies = self._champs([m for m in d.allies if not m.is_me])
        enemies = self._champs(d.enemies)
        my_role = me.role if me else None
        if me and not my_role and me.key:
            my_role = self.db.roles(me.key)[0]
        an.my_role = my_role
        an.gaps = self.team_gaps(allies)
        an.identity = self.identity(allies + self._champs([me] if me and me.key else []))
        an.threats = self.threats(enemies)
        if d.patch:
            note = patch_note(d.patch, self.tiers.get("patch", META_PATCH))
            if note:
                an.notes.append(note)
        if d.is_aram:
            an.bench_line = self.aram(d, allies)
            return an
        # enemy laner
        if my_role:
            laner = next((e for e in d.enemies if e.key and e.role == my_role and e.role_known), None)
            if laner is None:
                laner = next((e for e in d.enemies if e.key and e.role == my_role), None)
                an.laner_inferred = laner is not None
            an.laner = laner
        laner_c = self.db.champs.get(an.laner.key) if an.laner else None
        pool = self.pool(d, my_role)
        sugg: list[Suggestion] = []
        for k in pool:
            c = self.db.champs[k]
            score, basis, reasons = 0.0, [], []
            if laner_c and my_role:
                entry = COUNTERS.get((my_role, laner_c.key)) or []
                for i, (ck, why) in enumerate(entry):
                    if ck == k:
                        score += 3.0 + (0.4 if i == 0 else 0.2 if i == 1 else 0.0)
                        basis.append(BASIS_TABLE)
                        reasons.append(why)
                lm = self.matchups.get("table", {}).get((my_role, laner_c.key, k))
                if lm:
                    wr, games = lm
                    score += max(-2.0, min(2.0, (wr - 0.5) * 40))
                    basis.append(BASIS_LOCAL)
                    reasons.append(f"tỉ lệ thắng {wr * 100:.1f}% trên {games} trận")
            h, hw = self.heuristic(c, laner_c, enemies, my_role)
            if h > 0 and hw:
                score += h
                basis.append(BASIS_HEUR)
                reasons.extend(hw)
            elif h < 0:
                score += h
            if score <= 0:
                continue
            tb = self.tier_bonus(k, my_role)
            sugg.append(Suggestion(k, score + tb, basis, reasons, self.tier(k, my_role)))
        sugg.sort(key=lambda s: (-s.score, self.n(s.key)))
        an.counters = sugg[:3]
        # synergy picks (my role)
        syn: list[tuple[Suggestion, str]] = []
        if allies:
            for k in pool:
                c = self.db.champs[k]
                s, why, line = self.synergy_score(c, allies)
                if s <= 0:
                    continue
                syn.append((Suggestion(k, s + self.tier_bonus(k, my_role), [BASIS_TABLE if "(theo bảng tay)" in " ".join(why) else BASIS_HEUR],
                                       why, self.tier(k, my_role)), line or ""))
            syn.sort(key=lambda x: (-x[0].score, self.n(x[0].key)))
        an.synergy = syn[:3]
        an.bans = self.ban_hints(d, my_role)
        if me and me.key and me.locked:
            an.lock_line = self.lock_line(me.key, laner_c, allies, enemies, my_role)
        return an

    def ban_hints(self, d: Draft, role: str | None) -> list[tuple[str, str]]:
        if not role:
            return []
        me = d.me
        mine = me.key if me and me.key else None
        out: list[tuple[str, float, str]] = []
        blocked = self.unavailable(d) | ({mine} if mine else set())
        if mine:  # champions listed as counters to MY champion in my lane are the ban candidates
            for ck, why in COUNTERS.get((role, mine), []):
                if ck not in blocked:
                    out.append((ck, 3.0 + self.tier_bonus(ck, role), f"{self.n(ck)} khắc chế {self.n(mine)}: {why}"))
        for (k, r), t in self.tiers.get("table", {}).items():
            if r == role and t in ("S+", "S") and k not in blocked and k != mine and all(k != o[0] for o in out):
                out.append((k, 1.0 + TIER_BONUS[t], f"{self.n(k)} đang {t} ở {ROLE_VI[role]} bản {self.tiers.get('patch')}"))
        out.sort(key=lambda x: -x[1])
        return [(k, why) for k, _, why in out[:2]]

    def lock_line(self, mine: str, laner: Champ | None, allies: list[Champ], enemies: list[Champ], role: str | None) -> str:
        me = self.db.champs.get(mine)
        parts = [f"Bạn đã chốt {self.n(mine)}"]
        if laner:
            why = next((w for ck, w in COUNTERS.get((role, laner.key), []) if ck == mine), None)
            if why:
                parts[0] += f", đối đầu {laner.name}: hợp vì {why}"
            else:
                h, hw = self.heuristic(me, laner, enemies, role) if me else (0, [])
                if hw:
                    parts[0] += f", đối đầu {laner.name}: {hw[0]}"
                else:
                    tip = best_enemytip(laner, me)
                    parts[0] += f", đối đầu {laner.name}" + (f". Mẹo Riot: {tip}" if tip else "")
        if me and allies:
            _, _, combo = self.synergy_score(me, allies)
            if combo:
                parts.append(f"Phối hợp với {combo}")
        if laner and role in ("TOP", "MIDDLE") and laner.key in HEALERS:
            parts.append("Phép bổ trợ: nên mang Thiêu đốt để giảm hồi máu")
        elif any(e.key in HEALERS for e in enemies) and len([e for e in enemies if e.key in HEALERS]) >= 2:
            parts.append("Trang bị: nên có Giảm hồi máu sớm")
        return ". ".join(x.rstrip(". ") for x in parts) + "."

    def aram(self, d: Draft, allies: list[Champ]) -> str | None:
        me = d.me
        if not me or not me.key:
            return None
        def fit(k: str) -> tuple[float, list[str]]:
            c = self.db.champs.get(k)
            if not c:
                return 0.0, []
            s, why, _ = self.synergy_score(c, allies)
            if c.key in POKE:
                s += 0.5
                why.append("cấu rỉa tốt trên cầu ARAM")
            return s, why
        mine, _ = fit(me.key)
        best = None
        for k in d.bench:
            if k in self.unavailable(d):
                continue
            s, why = fit(k)
            if s >= mine + 1.0 and (best is None or s > best[1]):
                best = (k, s, why)
        if not best:
            return None
        return f"Ghế dự bị có {self.n(best[0])}, hợp đội hơn {self.n(me.key)} vì {', '.join(best[2][:2])}; nên cân nhắc đổi."


# ----------------------------------------------------------------------------------------------
# Speech text
# ----------------------------------------------------------------------------------------------

def _clean(s: str) -> str:
    return re.sub(r"\s*\((theo bảng tay|theo heuristic)\)", "", s)


def counter_text(an: Analysis, az: Analyzer, short: bool = False) -> str | None:
    if not an.counters or not an.laner or not an.laner.key:
        return None
    ln = az.n(an.laner.key)
    top = an.counters[0]
    if short:
        return f"{az.n(top.key)} khắc {ln}."
    reason = top.reasons[0] if top.reasons else ""
    where = ROLE_VI.get(an.my_role or "", "")
    guess = " (đoán theo tướng)" if an.laner_inferred else ""
    line = f"Địch có {ln} {where}{guess}. Nên cân nhắc {az.n(top.key)}, {top.basis[0]}: {reason}"
    if len(an.counters) > 1:
        line += f"; hoặc {', '.join(az.n(s.key) for s in an.counters[1:3])}"
    if top.tier:
        line += f". {az.n(top.key)} đang {top.tier} ở bản {az.tiers.get('patch')}"
    return line + "."


def synergy_text(an: Analysis, az: Analyzer) -> str | None:
    if not an.synergy:
        return None
    s, combo = an.synergy[0]
    if combo:
        return f"Hợp đội: {az.n(s.key)}, {_clean(s.reasons[0])}. {combo}"
    return f"Hợp đội: {az.n(s.key)} hợp vì {', '.join(_clean(r) for r in s.reasons[:2])}."


def gaps_text(an: Analysis) -> str | None:
    if not an.gaps:
        return None
    return "Đội đang thiếu " + " và ".join(an.gaps[:2]) + "."


def render_full(d: Draft, an: Analysis, az: Analyzer) -> str:
    L = [f"Cập nhật: {time.strftime('%Y-%m-%d %H:%M:%S')}", f"Dữ liệu tướng: {az.db.source}"]
    if d.is_aram:
        L.append("Chế độ: ARAM (ngẫu nhiên / ghế dự bị); chỉ gợi ý đổi theo độ hợp đội, không tự đổi.")
    elif d.blind:
        L.append("Chế độ: chọn ẩn (không thấy tướng địch); chỉ gợi ý theo đội mình.")
    me = d.me
    L.append(f"Bạn: vai trò {an.my_role or '?'}, tướng {az.n(me.key) if me and me.key else '-'}"
             f"{' (đã chốt)' if me and me.locked else ' (đang chọn)' if me and me.key else ''}")
    L.append("Đồng đội: " + (", ".join(f"{az.n(m.key)} [{m.role or '?'}{'' if m.role_known else ' đoán'}]"
                                         for m in d.allies if m.key and not m.is_me) or "-"))
    L.append("Đối thủ: " + (", ".join(f"{az.n(m.key)} [{m.role or '?'}{'' if m.role_known else ' đoán'}]"
                                       for m in d.enemies if m.key) or "-"))
    L.append("Đã cấm: " + (", ".join(az.n(k) for k in sorted(d.bans)) or "-"))
    if an.laner:
        L.append(f"Đối thủ cùng đường: {az.n(an.laner.key)}{' (suy đoán)' if an.laner_inferred else ''}")
        tip = best_enemytip(az.db.champs.get(an.laner.key), az.db.champs.get(an.counters[0].key) if an.counters else None)
        if tip:
            L.append(f"  Mẹo chính thức của Riot khi đánh {az.n(an.laner.key)}: {tip}")
    L.append("")
    L.append("KHẮC CHẾ CÙNG ĐƯỜNG (tối đa 3):")
    for s in an.counters:
        t = f" | tier {s.tier} bản {az.tiers.get('patch')}" if s.tier else ""
        L.append(f"  - {az.n(s.key)} [{s.score:.1f}] ({', '.join(dict.fromkeys(s.basis))}){t}: {'; '.join(s.reasons)}")
    if not an.counters:
        L.append("  (chưa có: chưa thấy đối thủ cùng đường hoặc chưa rõ vai trò)")
    L.append("HỢP ĐỘI:")
    for s, combo in an.synergy:
        t = f" | tier {s.tier}" if s.tier else ""
        L.append(f"  - {az.n(s.key)} [{s.score:.1f}] ({s.basis[0]}){t}: {'; '.join(s.reasons)}" + (f" -> {combo}" if combo else ""))
    if not an.synergy:
        L.append("  (chưa có đồng đội đã chọn)")
    if an.bans:
        L.append("GỢI Ý CẤM (thông tin): " + " | ".join(w for _, w in an.bans))
    if an.gaps:
        L.append("Đội thiếu: " + ", ".join(an.gaps))
    if an.identity:
        L.append("Lối chơi đội: " + an.identity)
    if an.threats:
        L.append("Mối nguy từ địch: " + "; ".join(an.threats))
    if an.bench_line:
        L.append("ARAM: " + an.bench_line)
    if an.lock_line:
        L.append("Sau khi chốt: " + an.lock_line)
    L.append("")
    L.append(f"Ghi chú: tier lấy từ danh sách chủ sở hữu dán (metasrc.com, bản {az.tiers.get('patch')}, chỉ một phần, "
             "không theo từng cặp đấu). Bảng khắc chế và bảng combo là bảng tay, phụ thuộc phiên bản.")
    L.extend(an.notes)
    return "\n".join(L) + "\n"


# ----------------------------------------------------------------------------------------------
# Speech state machine (debounce, cooldown, dedupe, phase changes)
# ----------------------------------------------------------------------------------------------

class DraftCoach:
    def __init__(self, analyzer: Analyzer, speak=None, clock=time.monotonic, out_dir: Path | None = DRAFT_DIR,
                 printer=print):
        self.az = analyzer
        self._speak = speak or (lambda t: None)
        self.clock = clock
        self.out_dir = out_dir
        self.printer = printer
        self.reset()

    def reset(self) -> None:
        self.session_key = None
        self.spoken: set[str] = set()
        self.last_spoken_at = -1e9
        self.enemy_sig = None
        self.enemy_changed_at = None
        self.enemy_spoken_sig = None
        self.turn_spoken: set = set()
        self.ban_spoken = False
        self.lock_spoken = False
        self.bench_sig = None
        self.bench_changed_at = None
        self.last_full = ""
        self.active = False

    def say(self, text: str, urgent: bool = False) -> bool:
        if not text or text in self.spoken:
            return False
        now = self.clock()
        if not urgent and now - self.last_spoken_at < COOLDOWN_SEC:
            return False
        self.spoken.add(text)
        self.last_spoken_at = now
        self.printer(f"[PICK] {text}")
        try:
            self._speak(text, priority="high" if urgent else "low", category="draft", ttl=15.0)
        except TypeError:
            self._speak(text)
        return True

    def _write(self, full: str) -> None:
        if full == self.last_full or self.out_dir is None:
            return
        self.last_full = full
        try:
            self.out_dir.mkdir(parents=True, exist_ok=True)
            (self.out_dir / "last_advice.txt").write_text(full, encoding="utf-8")
        except OSError:
            pass

    def feed(self, phase: str | None, d: Draft | None) -> list[str]:
        """One poll. Returns what was spoken. Silent outside ChampSelect."""
        if phase != "ChampSelect" or d is None:
            if self.active:
                self.reset()
            return []
        if d.key != self.session_key:
            self.reset()
            self.session_key = d.key
        self.active = True
        an = self.az.analyze(d)
        full = render_full(d, an, self.az)
        self._write(full.split("\n", 1)[1])  # skip timestamp line in the change check
        out: list[str] = []

        def say(t, urgent=False):
            if self.say(t, urgent):
                out.append(t)

        now = self.clock()
        me = d.me
        act = d.my_action or {}
        # ARAM: bench advice, debounced on bench changes
        if d.is_aram:
            sig = tuple(sorted(d.bench)) + ((me.key,) if me else ())
            if sig != self.bench_sig:
                self.bench_sig, self.bench_changed_at = sig, now
            if an.bench_line and self.bench_changed_at is not None and now - self.bench_changed_at >= DEBOUNCE_SEC:
                say(an.bench_line)
            return out
        # ban turn (or ban phase before my pick)
        if not self.ban_spoken and an.bans and (act.get("type") == "ban" or d.timer_phase == "PLANNING"):
            names = " hoặc ".join(self.az.n(k) for k, _ in an.bans)
            line = f"Gợi ý cấm: {names}. {an.bans[0][1]}."
            if act.get("type") == "ban" or not (me and me.key):
                if self.say(line, urgent=True):
                    out.append(line)
                    self.ban_spoken = True
        # my pick turn
        if act.get("type") == "pick" and act.get("id") not in self.turn_spoken and not (me and me.locked):
            self.turn_spoken.add(act.get("id"))
            tl = d.time_left
            if tl is not None and tl < 10:
                c = counter_text(an, self.az, short=True)
                line = f"Còn {tl} giây. " + (c or (f"{self.az.n(an.synergy[0][0].key)} hợp đội." if an.synergy else "Giữ tướng tủ."))
            else:
                bits = ["Đến lượt bạn chọn" + (f", còn {tl} giây" if tl is not None and tl < 20 else "") + "."]
                c = counter_text(an, self.az)
                s = synergy_text(an, self.az)
                if c:
                    bits.append(c)
                if s:
                    bits.append(s)
                if not c and not s:
                    g = gaps_text(an)
                    bits.append(g or "Chưa lộ đội hình, tướng tủ là an toàn nhất.")
                line = " ".join(bits)
            say(line, urgent=True)
        # after I lock
        if me and me.locked and not self.lock_spoken and an.lock_line:
            self.lock_spoken = True
            say(an.lock_line, urgent=True)
        # enemy picks / hovers changed -> debounce, re-evaluate once
        sig = tuple(sorted((e.key or "", e.locked) for e in d.enemies if e.key))
        if sig != self.enemy_sig:
            self.enemy_sig, self.enemy_changed_at = sig, now
        if (sig and sig != self.enemy_spoken_sig and self.enemy_changed_at is not None and now - self.enemy_changed_at >= DEBOUNCE_SEC
                and not (me and me.locked)):
            c = counter_text(an, self.az)
            if c is None and an.threats:
                c = "Đội địch: " + an.threats[0] + "."
            if c and self.say(c):
                out.append(c)
                self.enemy_spoken_sig = sig
            elif c is None or c in self.spoken:
                self.enemy_spoken_sig = sig
        return out


# ----------------------------------------------------------------------------------------------
# Live loop (background thread) and CLI
# ----------------------------------------------------------------------------------------------

_THREAD: threading.Thread | None = None
_STOP = threading.Event()


def _read_state(lcu: LcuClient, db: ChampDB, cache: dict):
    phase = lcu.get("/lol-gameflow/v1/gameflow-phase")
    if phase is None:
        return None, None
    if phase != "ChampSelect":
        cache.clear()
        return phase, None
    session = lcu.get("/lol-champ-select/v1/session")
    if not isinstance(session, dict):
        return phase, None
    now = time.monotonic()
    if "pickable" not in cache or now - cache.get("pickable_at", 0) > 15:
        ids = lcu.get("/lol-champ-select/v1/pickable-champion-ids")
        if not isinstance(ids, list) or not ids:
            owned = lcu.get("/lol-champions/v1/owned-champions-minimal")
            ids = [c.get("id") for c in owned if isinstance(c, dict) and c.get("id")] if isinstance(owned, list) else None
        cache["pickable"], cache["pickable_at"] = ids, now
    if "queue" not in cache:
        gs = lcu.get("/lol-gameflow/v1/session")
        cache["queue"] = ((gs or {}).get("gameData") or {}).get("queue") if isinstance(gs, dict) else None
        v = lcu.get("/lol-patch/v1/game-version")
        cache["patch"] = v if isinstance(v, str) else None
    d = parse_session(session, db, cache.get("pickable"), cache.get("queue"))
    d.patch = cache.get("patch")
    return phase, d


def run_loop(speak, stop: threading.Event = _STOP) -> None:
    lcu = None
    coach = None
    cache: dict = {}
    while not stop.is_set():
        try:
            if lcu is None:
                lcu = LcuClient.discover()
                if lcu is None:
                    if coach:
                        coach.feed(None, None)
                    stop.wait(5.0)
                    continue
                if coach is None:
                    db = ChampDB.load(lcu)
                    coach = DraftCoach(Analyzer(db), speak)
            phase, d = _read_state(lcu, coach.az.db, cache)
            if phase is None:
                lcu = None
                coach.feed(None, None)
                continue
            coach.feed(phase, d)
            stop.wait(1.0 if phase == "ChampSelect" else 3.0)
        except Exception as exc:  # never kill the voice coach
            log(f"[PICK] lỗi draft coach: {exc}")
            stop.wait(3.0)


def ensure_started(speak) -> bool:
    """Start the background draft coach once. True while it is running."""
    global _THREAD
    if _THREAD is not None and _THREAD.is_alive():
        return True
    _STOP.clear()
    _THREAD = threading.Thread(target=run_loop, args=(speak,), name="draft_coach", daemon=True)
    _THREAD.start()
    return _THREAD.is_alive()


def once() -> int:
    creds = discover_credentials()
    print(f"Tìm client: {len(creds)} nguồn ({', '.join(sorted({c[2].split(' ')[0] for c in creds})) or 'không có'})")
    lcu = LcuClient.discover()
    if lcu is None:
        print("Không kết nối được League client (client chưa mở?). Chỉ đọc, không gửi gì.")
        return 1
    print(f"Đã kết nối LCU qua {lcu.source}, cổng {lcu.port}.")
    db = ChampDB.load(lcu)
    print(f"Dữ liệu tướng: {db.source}, {len(db.champs)} tướng.")
    phase, d = _read_state(lcu, db, {})
    print(f"Gameflow phase: {phase}")
    if d is None:
        print("Không ở màn chọn tướng; không có lời khuyên.")
        return 0
    az = Analyzer(db)
    an = az.analyze(d)
    text = render_full(d, an, az)
    print(text)
    try:
        DRAFT_DIR.mkdir(parents=True, exist_ok=True)
        (DRAFT_DIR / "last_advice.txt").write_text(text, encoding="utf-8")
    except OSError:
        pass
    for line in filter(None, [counter_text(an, az), synergy_text(an, az), gaps_text(an), an.lock_line]):
        log("[PICK] " + line)
    return 0


# -- demo fixtures (also used by tests) --

def fx_session(my_team, their_team, actions=None, me=0, phase="BAN_PICK", time_left_ms=25000, bans=None,
               bench=None, game_id=1):
    def row(cell, cid=0, pos="", intent=0, spells=(0, 0)):
        return {"cellId": cell, "championId": cid, "championPickIntent": intent, "assignedPosition": pos,
                "summonerId": 1000 + cell, "spell1Id": spells[0], "spell2Id": spells[1]}
    return {
        "gameId": game_id, "localPlayerCellId": me,
        "myTeam": [row(*r) for r in my_team], "theirTeam": [row(*r) for r in their_team],
        "actions": actions or [], "bans": bans or {"myTeamBans": [], "theirTeamBans": [], "numBans": 0},
        "timer": {"phase": phase, "adjustedTimeLeftInPhase": time_left_ms},
        "benchEnabled": bench is not None, "benchChampions": [{"championId": c} for c in (bench or [])],
        "chatDetails": {"multiUserChatId": f"room{game_id}"},
    }


def act(aid, cell, typ, cid=0, done=False, now=False):
    return {"id": aid, "actorCellId": cell, "type": typ, "championId": cid, "completed": done, "isInProgress": now}


def demo() -> None:
    db = ChampDB.load(allow_download=False)
    t = [0.0]
    clock = lambda: t[0]
    spoken: list[str] = []
    coach = DraftCoach(Analyzer(db), speak=lambda s, **k: spoken.append(s), clock=clock,
                       out_dir=None, printer=lambda s: print(f"  t={t[0]:5.1f}s {s}"))
    ids = {k: db.get(k).cid for k in ("zed", "malphite", "yasuo", "lissandra", "leona", "jinx", "soraka", "ahri", "amumu", "lux")}
    my = [(0, 0, "middle"), (1, 0, "top"), (2, 0, "jungle"), (3, 0, "bottom"), (4, 0, "utility")]
    th = [(5,), (6,), (7,), (8,), (9,)]
    steps = []
    # ban phase, my ban in progress
    steps.append((0, fx_session(my, th, [[act(1, 0, "ban", 0, False, True)]], phase="BAN_PICK", time_left_ms=27000)))
    # enemy locks Zed (will be my laner), malphite ally top locked
    my2 = [(0, 0, "middle"), (1, ids["malphite"], "top"), (2, 0, "jungle"), (3, 0, "bottom"), (4, 0, "utility")]
    th2 = [(5, ids["zed"]), (6,), (7,), (8,), (9, ids["soraka"])]
    a2 = [[act(1, 0, "ban", ids["lux"], True)], [act(2, 1, "pick", ids["malphite"], True)], [act(3, 5, "pick", ids["zed"], True), act(4, 9, "pick", ids["soraka"], True)]]
    steps.append((3, fx_session(my2, th2, a2, phase="BAN_PICK", bans={"myTeamBans": [ids["lux"]], "theirTeamBans": [], "numBans": 6})))
    steps.append((4, fx_session(my2, th2, a2, phase="BAN_PICK", bans={"myTeamBans": [ids["lux"]], "theirTeamBans": [], "numBans": 6})))
    steps.append((6, fx_session(my2, th2, a2, phase="BAN_PICK", bans={"myTeamBans": [ids["lux"]], "theirTeamBans": [], "numBans": 6})))
    # my pick turn, 15 s left
    a3 = a2 + [[act(5, 0, "pick", 0, False, True)]]
    steps.append((14, fx_session(my2, th2, a3, phase="BAN_PICK", time_left_ms=15000, bans={"myTeamBans": [ids["lux"]], "theirTeamBans": [], "numBans": 6})))
    # I lock Yasuo
    my4 = [(0, ids["yasuo"], "middle")] + my2[1:]
    a4 = a2 + [[act(5, 0, "pick", ids["yasuo"], True)]]
    steps.append((20, fx_session(my4, th2, a4, phase="BAN_PICK", bans={"myTeamBans": [ids["lux"]], "theirTeamBans": [], "numBans": 6})))
    steps.append((40, fx_session(my4, th2, a4, phase="FINALIZATION")))
    print("== DEMO: chọn tướng giả lập (offline, không gửi gì tới client) ==")
    print(f"Dữ liệu tướng: {db.source}")
    for when, sess in steps:
        t[0] = float(when)
        coach.feed("ChampSelect", parse_session(sess, db))
    t[0] = 60.0
    coach.feed("InProgress", None)
    print(f"  t={t[0]:5.1f}s (vào trận: im lặng, trạng thái đã xoá: active={coach.active})")
    print("== HẾT DEMO ==")


def main(argv: list[str]) -> int:
    if "--demo" in argv:
        demo()
        return 0
    if "--once" in argv:
        return once()
    if "--test" in argv:
        import test_draft_coach
        return test_draft_coach.main()
    print(__doc__)
    return 0


if __name__ == "__main__":
    try:
        sys.stdout.reconfigure(encoding="utf-8")
    except (AttributeError, ValueError):
        pass
    sys.exit(main(sys.argv[1:]))
