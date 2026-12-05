// Cửa sổ "log": LUÔN xuyên chuột, co vừa nội dung. Vị trí/ẩn/hiện do Rust (layout::solve): cạnh trái log trùng
// cạnh trái hình tròn trạng thái, cách đáy hình tròn 8 px; chữ bắt đầu đúng trục tâm hình tròn (14 px).
//
// Hai chế độ (nút "Lịch sử" trong menu, lưu overlay_config.json `show_history`):
//  * TẮT (mặc định): chỉ MỘT tip, tip đang được đọc (TTS). Đọc xong vẫn giữ hide_after_s giây rồi mờ dần (200 ms)
//    và ẩn. Không có TTS: tip mới nhất, giữ hide_after_s giây. Tip lỗi luôn được hiện.
//  * BẬT: các tip gần đây, mới nhất ở trên, tối đa max_tips (mặc định 6, trần 30), mỗi tip tối đa 3 dòng.
// Tip trùng nội dung được THAY (đưa lên đầu) chứ không nhân đôi. Không vòng lặp: một setTimeout duy nhất hẹn
// đúng mốc kế tiếp (đọc xong / bắt đầu mờ / ẩn); DOM chỉ đổi khi có sự kiện hoặc tới mốc.
import { StrictMode, memo, useEffect, useLayoutEffect, useRef, useState, type CSSProperties } from "react";
import { createRoot } from "react-dom/client";
import "./index.css";
import { fitLog, measure, onStatus, onTip, snapshot, type Status, type Tip } from "./api";

/** số tip giữ trong state khi chưa biết max_tips (Rust gửi status ngay sau snapshot) */
const KEEP_DEFAULT = 6;
/** mờ dần trước khi ẩn (ms), khớp transition .tip-out trong index.css */
const FADE_MS = 200;
const ENTITY = new Set(["item", "champion", "objective", "spell"]);

function tone(t: Tip): string {
  if (t.error) return "tone-error";
  if (t.high) return "tone-high";
  if (t.category === "mayhem") return "tone-mayhem";
  if (t.category === "system") return "tone-system";
  return "";
}

const TipLine = memo(function TipLine(p: { t: Tip; fresh: boolean; old: boolean; playing: boolean; time: boolean }) {
  const { t } = p;
  return (
    <div className={`tip-row ${tone(t)} ${p.playing ? "playing" : ""} ${p.old ? "old" : ""} ${p.fresh ? "tip-enter" : ""}`}>
      {p.time && <span className="tip-time">{t.when.slice(0, 5)}</span>}
      <span className="tip-text tip-clamp">
        {t.parts.length === 0
          ? t.text
          : t.parts.map((x, i) =>
              x.kind && ENTITY.has(x.kind) ? (
                <span key={i} className={`ent ent-${x.kind}`}>
                  {x.text}
                </span>
              ) : (
                <span key={i}>{x.text}</span>
              ),
            )}
      </span>
    </div>
  );
});

/** thêm tip: bỏ bản trùng nội dung (thay bằng bản mới), mới nhất ở đầu, giữ tối đa `keep` */
function addTip(list: Tip[], t: Tip, keep: number): Tip[] {
  if (list.some((x) => x.id === t.id)) return list;
  return [t, ...list.filter((x) => x.text !== t.text)].slice(0, keep);
}

interface View {
  shown: Tip[];
  /** id tip đang phát TTS (vạch lam bên trái), -1 = không */
  playing: number;
  /** mốc kế tiếp cần vẽ lại (ms epoch), 0 = không có */
  wake: number;
  /** đang mờ dần trước khi ẩn */
  fading: boolean;
}

/** mốc hữu hạn gần nhất sau `now` (0 = không có) */
function nextWake(marks: number[], now: number): number {
  const m = Math.min(...marks.filter((x) => x > now && Number.isFinite(x)));
  return Number.isFinite(m) ? m : 0;
}

/** Chế độ TẮT lịch sử: chọn đúng một tip. */
function current(tips: Tip[], st: Status, now: number): View {
  const ttl = st.hide_after_s * 1000;
  const marks: number[] = [];
  // tip đang đọc = tip được đọc CŨ nhất chưa đọc xong (các tip sau đang xếp hàng)
  let playing: Tip | undefined;
  for (const t of tips) if (t.spoken && t.speak_end > now) playing = t;
  if (playing) marks.push(playing.speak_end);
  let pick: Tip | undefined = playing;
  if (playing) {
    // tip lỗi mới hơn tip đang đọc thì hiện lỗi (không được im lặng)
    const err = tips.find((t) => t.error);
    if (err && err.ts > playing.ts) pick = err;
  } else {
    // không câu nào đang đọc: tip được đọc / tip lỗi mới nhất (không có TTS: tip mới nhất), giữ hide_after_s
    pick = tips.find((t) => (st.tts ? t.spoken || t.error : true));
  }
  if (!pick) return { shown: [], playing: -1, wake: 0, fading: false };
  const end = Math.max(pick.speak_end, pick.ts);
  const hideAt = ttl <= 0 ? Infinity : end + ttl;
  if (hideAt <= now) return { shown: [], playing: -1, wake: nextWake(marks, now), fading: false };
  const fadeAt = hideAt - FADE_MS;
  marks.push(fadeAt, hideAt);
  return { shown: [pick], playing: pick === playing ? pick.id : -1, wake: nextWake(marks, now), fading: now >= fadeAt };
}

/** Chế độ BẬT lịch sử: max_tips tip mới nhất (không hết hạn; tắt "Lịch sử" để ẩn). */
function history(tips: Tip[], st: Status, now: number): View {
  const shown = tips.slice(0, Math.max(1, st.max_tips));
  let playing: Tip | undefined;
  for (const t of shown) if (t.spoken && t.speak_end > now) playing = t;
  return { shown, playing: playing?.id ?? -1, wake: playing?.speak_end ?? 0, fading: false };
}

function Log() {
  const [st, setSt] = useState<Status | null>(null);
  const [tips, setTips] = useState<Tip[]>([]);
  const [now, setNow] = useState(() => Date.now());
  const [freshId, setFreshId] = useState(-1);
  const root = useRef<HTMLDivElement>(null);
  const last = useRef("");
  const keep = useRef(KEEP_DEFAULT);

  useEffect(() => {
    let on = true;
    const setStatus = (s: Status) => {
      keep.current = Math.max(KEEP_DEFAULT, s.max_tips);
      setSt(s);
      setNow(Date.now());
    };
    const unS = onStatus((s) => on && setStatus(s));
    const unT = onTip((t) => {
      if (!on) return;
      setTips((cur) => addTip(cur, t, keep.current));
      setFreshId(t.id);
      setNow(Date.now());
    });
    snapshot().then((s) => {
      if (!on) return;
      setSt((cur) => {
        if (cur) return cur;
        keep.current = Math.max(KEEP_DEFAULT, s.status.max_tips);
        return s.status;
      });
      setTips((cur) => [...s.tips].reverse().reduce((l, t) => addTip(l, t, keep.current), cur));
      setNow(Date.now());
    });
    return () => {
      on = false;
      unS.then((f) => f());
      unT.then((f) => f());
    };
  }, []);

  const view: View = st ? (st.show_history ? history(tips, st, now) : current(tips, st, now)) : { shown: [], playing: -1, wake: 0, fading: false };

  // một timer duy nhất tới mốc kế tiếp (đọc xong / mờ dần / ẩn) -> không polling
  useEffect(() => {
    if (!view.wake) return;
    const id = window.setTimeout(() => setNow(Date.now()), Math.max(16, view.wake - Date.now() + 10));
    return () => window.clearTimeout(id);
  }, [view.wake, now]);

  // đo đồng bộ sau mỗi lần DOM đổi -> Rust xếp vị trí/hiện/ẩn (bỏ qua nếu không đổi)
  useLayoutEffect(() => {
    if (!st) return;
    const show = view.shown.length > 0 && !st.collapsed;
    const [w, h] = measure(root.current);
    const key = `${w}x${h}:${show}`;
    if (key === last.current) return;
    last.current = key;
    fitLog(w, h, show);
  });

  if (!st) return null;
  if (view.shown.length === 0) return <div ref={root} />;
  const hist = st.show_history;
  const style = {
    "--a": st.bg_alpha,
    "--fs-tip": `${st.font_tip}px`,
    "--fs-entity": `${st.font_entity}px`,
    // lịch sử: bề rộng cố định (danh sách không nhảy ngang); một tip: co theo chữ, tối đa log_width
    width: hist ? `${st.log_width}px` : undefined,
    maxWidth: `${st.log_width}px`,
  } as CSSProperties;

  return (
    <div ref={root} className={`panel log font-sys ${view.fading ? "tip-out" : ""}`} style={style}>
      {view.shown.map((t, i) => (
        <TipLine key={t.id} t={t} fresh={t.id === freshId && i === 0} old={hist && i > 0} playing={t.id === view.playing} time={hist} />
      ))}
    </div>
  );
}

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <Log />
  </StrictMode>,
);
