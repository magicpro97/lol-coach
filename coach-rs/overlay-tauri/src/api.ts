// Cầu nối Rust <-> React. Không polling: chỉ sự kiện "tip" / "status" do Rust phát khi có tin.
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export type Kind = "item" | "champion" | "objective" | "spell" | string;

export interface Part {
  text: string;
  kind: Kind | null;
}

export interface Tip {
  id: number;
  when: string;
  /** ms epoch (để dọn tip hết hạn) */
  ts: number;
  text: string;
  parts: Part[];
  category: string;
  high: boolean;
  error: boolean;
  /** engine đã đưa tip cho TTS (chỉ để hiển thị, overlay không đọc lại) */
  spoken: boolean;
  /** ước lượng lúc đọc xong (ms epoch); 0 = không đọc */
  speak_end: number;
}

export interface Status {
  paused: boolean;
  in_game: boolean;
  engine_dead: string | null;
  collapsed: boolean;
  interactive: boolean;
  requires_ctrl: boolean;
  bg_alpha: number;
  font_tip: number;
  font_entity: number;
  hide_after_s: number;
  max_tips: number;
  log_width: number;
  cards_shown: boolean;
  /** số thẻ đang hiện (0..3) = số nút "Chọn lõi" */
  cards_n: number;
  aug_card_w: number;
  aug_gap: number;
  /** nút "Lịch sử": true = các tip gần đây; false = chỉ tip đang đọc */
  show_history: boolean;
  /** hình tròn màu lam tới mốc này (ms epoch): đang OCR / đang đọc */
  busy_until: number;
  /** TTS đang bật */
  tts: boolean;
}

export type Tier = "S+" | "S" | "A" | "B";

/** Dữ liệu một thẻ lõi (EngineEvent::Augments của engine Rust in-process). Tỉ lệ ở dạng 0..1, null = không có. */
export interface AugmentCardData {
  id: string;
  name: string;
  tier: Tier;
  winRate: number | null;
  pickRate: number | null;
  tag: string;
  isBestPick: boolean;
}

export interface CardsPayload {
  cards: AugmentCardData[];
  level: number;
  /** thẻ người chơi vừa xác nhận bằng nút "Chọn lõi" (1-based) -> huy hiệu "Đã chọn"; null = chưa chọn */
  picked: number | null;
}

export interface Snapshot {
  status: Status;
  tips: Tip[];
  cards: CardsPayload;
  /** LOL_COACH_PERF=1 phía Rust: trang tự báo số nút DOM / JS heap (tools/perf_measure.ps1) */
  perf: boolean;
}

export const snapshot = () =>
  invoke<Snapshot>("snapshot").then((s) => {
    if (s.perf) startPerf();
    return s;
  });
export const ttsTest = () => invoke<void>("tts_test").catch((e) => console.warn(e));
export const rerollOcr = () => invoke<void>("reroll_ocr");
export const fitCards = (w: number, h: number, visible: boolean) => invoke<void>("fit_cards", { w, h, visible });

export function onCards(cb: (c: CardsPayload) => void): Promise<UnlistenFn> {
  return listen<CardsPayload>("cards", (e) => cb(e.payload));
}
/** Lệnh engine (Rust đổi thành lol_coach::Command). "pick" = xác nhận thẻ lõi 1-3 (Command::Pick). */
export const engineCmd = (cmd: "ocr" | "pause" | "resume" | "reset" | "pick" | "choose", which?: string) =>
  invoke<void>("engine_cmd", { cmd, which: which ?? null }).catch((e) => console.error(e));
/** Bấm thẻ lõi 1-3: engine ghi nhận Command::Pick + gửi đúng phím 1..3 cho game nếu đang có đề xuất. */
export const pickCard = (index: number) => invoke<void>("pick_card", { index }).catch((e) => console.error(e));
export const adjustAlpha = (delta: number) => invoke<void>("adjust_alpha", { delta });
export const toggleCollapse = () => invoke<void>("toggle_collapse");
export const setHistory = (on: boolean) => invoke<void>("set_history", { on });
export const restartEngine = () => invoke<void>("restart_engine");
export const quitApp = () => invoke<void>("quit_app");
export const fitHeader = (w: number, h: number) => invoke<void>("fit_header", { w, h });
export const fitLog = (w: number, h: number, visible: boolean) => invoke<void>("fit_log", { w, h, visible });

export function onStatus(cb: (s: Status) => void): Promise<UnlistenFn> {
  return listen<Status>("status", (e) => cb(e.payload));
}

export function onTip(cb: (t: Tip) => void): Promise<UnlistenFn> {
  return listen<Tip>("tip", (e) => cb(e.payload));
}

/** Đo phần tử gốc (layout đồng bộ, chạy được cả khi cửa sổ đang ẩn — không cần ResizeObserver/rAF). */
export function measure(el: HTMLElement | null): [number, number] {
  if (!el) return [0, 0];
  const r = el.getBoundingClientRect();
  return [Math.ceil(r.width), Math.ceil(r.height)];
}

// ---- đo hiệu năng (chỉ khi LOL_COACH_PERF=1; bình thường không có timer nào) ----
let perfOn = false;
/** Báo số nút DOM + JS heap của trang này mỗi 5 s (Rust ghi một dòng log ISO "[PERF] page=... nodes=... heap_mb=..."). */
function startPerf() {
  if (perfOn) return;
  perfOn = true;
  const page = location.pathname.replace(/^\/|\.html$/g, "") || "?";
  const report = () => {
    const mem = (performance as Performance & { memory?: { usedJSHeapSize: number } }).memory;
    invoke("perf_report", {
      page,
      nodes: document.getElementsByTagName("*").length,
      heap: mem ? mem.usedJSHeapSize : 0,
      listeners: null,
    }).catch(() => {});
  };
  window.setTimeout(report, 1500);
  window.setInterval(report, 5000);
}
