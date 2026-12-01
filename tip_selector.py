"""Score-based tip selector (idea from Beacon prompt-engine/phases, adapted to lol_coach).

Coach.detect() returns every candidate line of a poll. TipSelector keeps them as pending
candidates, scores each one (detector base priority x game-phase weight), and releases at
most one line per turn: the highest score. Anti-repeat: the last HISTORY_MAX spoken lines are
remembered; the same text, or the same kind of reminder, is not repeated inside its window.
Pending lines expire (timers and fight calls fast) so nothing stale is read out late.

Pure stdlib, no I/O, O(pending) per poll: safe to run every 0.5 s without costing game FPS.
"""
from __future__ import annotations

from collections import deque
from dataclasses import dataclass

HISTORY_MAX = 20          # remembered spoken lines (Beacon PROMPT_HISTORY_MAX)
REPEAT_SEC = 300.0        # same text / same reminder kind not again within 5 minutes
TURN_GAP = 4.0            # game seconds between two spoken lines (one TTS line ~3-4 s)
URGENT_SCORE = 85.0       # a line scoring this high may cut the turn gap short...
URGENT_GAP = 1.5          # ...but never closer than this to the previous line
SAME_CATEGORY_FACTOR = 0.7  # Beacon skips a category used last turn; here it only loses rank

# phase boundaries in game seconds (Beacon phases.ts)
PHASES = (("late_game", 1500.0), ("mid_game", 840.0), ("mid_laning", 480.0), ("early_laning", 0.0))

# category weight per phase. Beacon uses 0..2; kept milder (0.4..1.5) so an objective timer
# early in the game never loses to a farming reminder.
PHASE_WEIGHTS: dict[str, dict[str, float]] = {
    "early_laning": {"wave": 1.5, "trading": 1.2, "vision": 0.8, "objectives": 1.0, "macro": 0.8,
                     "reset": 1.2, "map": 1.0, "mental": 1.0, "fight": 1.0, "jungle": 1.2},
    "mid_laning": {"wave": 1.2, "trading": 1.0, "vision": 1.2, "objectives": 1.2, "macro": 1.0,
                   "reset": 1.0, "map": 1.2, "mental": 1.0, "fight": 1.1, "jungle": 1.1},
    "mid_game": {"wave": 0.7, "trading": 0.7, "vision": 1.3, "objectives": 1.5, "macro": 1.5,
                 "reset": 1.0, "map": 1.3, "mental": 1.0, "fight": 1.2, "jungle": 1.0},
    "late_game": {"wave": 0.5, "trading": 0.4, "vision": 1.3, "objectives": 1.5, "macro": 1.5,
                  "reset": 1.3, "map": 1.0, "mental": 1.3, "fight": 1.3, "jungle": 0.8},
}

# kind -> (category, base priority 0..100, kind repeat window seconds, pending ttl seconds).
# Repeat window 0 = event-driven line with its own cooldown/key in Coach: only the exact text
# is blocked. Reminders (gold, cs, vision, map...) get the full REPEAT_SEC.
KINDS: dict[str, tuple[str, float, float, float]] = {
    "connect": ("intro", 100.0, 0.0, 30.0),
    "death": ("mental", 95.0, 0.0, 15.0),
    "teamfight": ("fight", 90.0, 20.0, 8.0),
    "objective_timer": ("objectives", 88.0, 0.0, 6.0),
    "fight_ping": ("fight", 82.0, 60.0, 8.0),
    "objective_taken": ("objectives", 80.0, 0.0, 15.0),
    "jungle_track": ("jungle", 80.0, 0.0, 12.0),
    "gank": ("jungle", 78.0, 0.0, 12.0),
    "low_hp": ("reset", 75.0, 60.0, 8.0),
    "level": ("trading", 72.0, 0.0, 20.0),
    "numbers": ("macro", 70.0, 60.0, 10.0),
    "enemy_item": ("trading", 70.0, 0.0, 30.0),
    "fed_enemy": ("trading", 65.0, 0.0, 30.0),
    "kda": ("mental", 60.0, 0.0, 30.0),
    "phase": ("macro", 60.0, 0.0, 90.0),
    "gold": ("reset", 55.0, 60.0, 20.0),
    "habit": ("mental", 55.0, 0.0, 90.0),
    "ask": ("intro", 55.0, 0.0, 90.0),
    "tip": ("macro", 50.0, 0.0, 60.0),
    "cs": ("wave", 45.0, 120.0, 30.0),
    "jungle_stale": ("jungle", 40.0, 120.0, 20.0),
    "vision": ("vision", 30.0, REPEAT_SEC, 30.0),
    "map": ("map", 25.0, 85.0, 20.0),
    # ARAM Mayhem build advice (aram_mayhem.MayhemAdvisor passes these kinds explicitly; augment-card
    # advice itself is spoken at once, it never waits here)
    "mayhem_item": ("mayhem", 76.0, 0.0, 40.0),     # a confirmed augment needs this item: buy it first
    "mayhem_counter": ("mayhem", 68.0, 0.0, 40.0),  # counter to the enemy team's real items
    "mayhem_elixir": ("reset", 58.0, 0.0, 60.0),    # 500-gold elixir at level 9
    "mayhem_boots": ("reset", 50.0, 0.0, 60.0),     # full build: sell boots
}
DEFAULT_KIND = "tip"

# text -> kind for lines Coach did not tag explicitly. First match wins, so specific rules first.
RULES: tuple[tuple[tuple[str, ...], str], ...] = (
    (("Đã kết nối",), "connect"),
    (("Chưa rõ bạn", "Chưa rõ tướng"), "ask"),
    (("thói quen cũ",), "habit"),
    (("Khái niệm macro", "Mở màn", "Đầu trận", "Giữa trận", "Cuối trận", "Phút 3"), "phase"),
    (("Dự đoán theo meta", "Cướp được bãi", "Bạn là ", "Kiểu gank", "Cửa roam", "đang có trên bản đồ", "chưa tham gia giao tranh"), "tip"),
    (("Nguyên nhân chết", "lại chết ngay", "Chết 2 mạng", "Vừa hồi sinh", "Bình tĩnh"), "death"),
    (("Thắng giao tranh", "Thua giao tranh"), "teamfight"),
    (("Team đang đánh nhau",), "fight_ping"),
    (("giây ra ",), "objective_timer"),
    (("Team mình lấy", "Địch lấy", "Team vừa ăn Baron"), "objective_taken"),
    (("Mất dấu rừng địch", "Chưa thấy rừng địch"), "jungle_stale"),
    (("Ưu tiên gank", "lặn trụ", "gank vừa rồi", "Có mạng rồi", "đang đẩy vào trụ", "Phục bụi"), "gank"),
    (("đang chết", "Đồng đội chết"), "numbers"),
    (("Rừng địch", "rừng địch"), "jungle_track"),
    (("Máu còn",), "low_hp"),
    (("Cấp ",), "level"),
    (("vừa xong", "món hoàn chỉnh"), "enemy_item"),
    (("Đang 0/", "chơi an toàn"), "kda"),
    (("mạng. Giữ vị trí",), "fed_enemy"),
    (("vàng",), "gold"),
    (("CS ", "lính", "farm"), "cs"),
    (("bản đồ nhỏ", "Bấm Tab"), "map"),
    (("tầm nhìn", "Tầm nhìn", "mắt"), "vision"),
)


def phase_of(t: float) -> str:
    return next(name for name, at in PHASES if t >= at)


def classify(text: str) -> str:
    for keys, kind in RULES:
        if any(k in text for k in keys):
            return kind
    return DEFAULT_KIND


@dataclass
class _Cand:
    text: str
    kind: str
    seq: int
    expires: float


class TipSelector:
    def __init__(self, history_max: int = HISTORY_MAX, repeat_sec: float = REPEAT_SEC,
                 turn_gap: float = TURN_GAP, kinds: dict[str, tuple[str, float, float, float]] | None = None) -> None:
        self.repeat_sec = repeat_sec
        self.turn_gap = turn_gap
        self.kinds = dict(KINDS, **(kinds or {}))
        self.history: deque[tuple[str, str, float]] = deque(maxlen=history_max)  # (text, kind, t)
        self.pending: dict[str, _Cand] = {}
        self.last_said = -1e9
        self.last_category: str | None = None
        self._seq = 0

    def _meta(self, kind: str) -> tuple[str, float, float, float]:
        return self.kinds.get(kind) or self.kinds[DEFAULT_KIND]

    def score(self, kind: str, t: float) -> float:
        cat, base, _, _ = self._meta(kind)
        s = base * PHASE_WEIGHTS[phase_of(t)].get(cat, 1.0)
        if cat == self.last_category:
            s *= SAME_CATEGORY_FACTOR
        return s

    def blocked(self, text: str, kind: str, t: float) -> bool:
        window = self._meta(kind)[2]
        kind_window = min(window, self.repeat_sec) if window else 0.0
        for h_text, h_kind, h_t in self.history:
            age = t - h_t
            if h_text == text and age < self.repeat_sec:
                return True
            if kind_window and h_kind == kind and age < kind_window:
                return True
        return False

    def offer(self, text: str, t: float, kind: str | None = None) -> None:
        if not text or text in self.pending:
            return
        kind = kind or classify(text)
        self._seq += 1
        self.pending[text] = _Cand(text, kind, self._seq, t + self._meta(kind)[3])

    def select(self, tips: list[str], t: float, kinds: dict[str, str] | None = None) -> list[str]:
        """Add this poll's candidates, return at most one line to speak now."""
        for text in tips:
            self.offer(text, t, (kinds or {}).get(text))
        # expire stale lines and drop ones the repeat rules forbid
        for text, c in list(self.pending.items()):
            if c.expires < t or self.blocked(text, c.kind, t):
                del self.pending[text]
        if not self.pending:
            return []
        best = max(self.pending.values(), key=lambda c: (self.score(c.kind, t), -c.seq))
        gap = t - self.last_said
        if gap < self.turn_gap and not (self.score(best.kind, t) >= URGENT_SCORE and gap >= URGENT_GAP):
            return []
        del self.pending[best.text]
        self.history.append((best.text, best.kind, t))
        self.last_said = t
        self.last_category = self._meta(best.kind)[0]
        return [best.text]


def word_count(text: str) -> int:
    return len(text.split())
