// Cửa sổ "log": LUÔN xuyên chuột, co vừa nội dung. Vị trí/ẩn/hiện do Rust (layout::solve) quyết, không bao giờ đè
// header hay thẻ lõi. Tip: mới nhất ở trên, tối đa max_tips, mỗi tip tối đa 3 dòng, tip trùng nội dung được THAY
// (đưa lên đầu) chứ không nhân đôi, tip quá hide_after_s giây bị dọn khỏi danh sách. Không vòng lặp: một setTimeout
// duy nhất hẹn đúng lần hết hạn kế tiếp; DOM chỉ đổi khi có sự kiện.
// "DOM density" (học từ dbx docs/performance/dom-density-audit.md): không giữ lịch sử — cả state JS lẫn DOM chỉ
// giữ tối đa max_tips tip (mặc định 6, trần 30), mỗi TipLine memo theo khoá id ổn định nên tip mới chỉ thêm 1 nút
// cha và render lại đúng dòng vừa đổi trạng thái (fresh/old), không render lại cả danh sách.
import { StrictMode, memo, useEffect, useLayoutEffect, useRef, useState, type CSSProperties } from "react";
import { createRoot } from "react-dom/client";
import "./index.css";
import { fitLog, measure, onStatus, onTip, snapshot, type Status, type Tip } from "./api";

/** số tip giữ trong state khi chưa biết max_tips (Rust gửi status ngay sau snapshot) */
const KEEP_DEFAULT = 6;
const ENTITY = new Set(["item", "champion", "objective", "spell"]);

function baseColor(t: Tip): string {
  if (t.error) return "#F85149";
  if (t.high) return "#FFA657";
  if (t.category === "mayhem") return "#D2A8FF";
  if (t.category === "system") return "#A0A8B2";
  return "#EBF0F5";
}

const TipLine = memo(function TipLine({ t, fresh, old }: { t: Tip; fresh: boolean; old: boolean }) {
  const accent = t.error ? "#F85149" : t.high ? "#FFA657" : t.category === "mayhem" ? "#D2A8FF" : "rgba(200,170,110,0.55)";
  return (
    <div
      className={`tip-line flex items-baseline gap-2 border-l-2 py-[3px] pl-2 ${fresh ? "tip-enter" : ""}`}
      style={{ borderColor: accent, color: baseColor(t), opacity: old ? 0.82 : 1 }}
    >
      <span className="shrink-0 font-mono text-[12px] text-[#828A95]">{t.when}</span>
      <span className="tip-clamp min-w-0 break-words leading-snug" style={{ fontSize: "var(--fs-tip)" }}>
        {t.parts.length === 0
          ? t.text
          : t.parts.map((p, i) =>
              p.kind && ENTITY.has(p.kind) ? (
                <span key={i} className={`ent ent-${p.kind}`}>
                  {p.text}
                </span>
              ) : (
                <span key={i}>{p.text}</span>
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

function alive(list: Tip[], ttlS: number, now: number): Tip[] {
  if (ttlS <= 0) return list;
  const cut = now - ttlS * 1000;
  return list.filter((t) => t.ts >= cut);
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
      keep.current = Math.max(1, s.max_tips);
      setSt(s);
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
        keep.current = Math.max(1, s.status.max_tips);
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

  const ttl = st?.hide_after_s ?? 30;
  const live = alive(tips, ttl, now);
  const shown = st ? live.slice(0, st.max_tips) : [];

  // một timer duy nhất tới lần hết hạn kế tiếp -> dọn tip cũ (không polling)
  useEffect(() => {
    if (ttl <= 0 || live.length === 0) return;
    const next = Math.min(...live.map((t) => t.ts)) + ttl * 1000 - Date.now();
    const id = window.setTimeout(() => setNow(Date.now()), Math.max(50, next + 20));
    return () => window.clearTimeout(id);
  }, [live.length, ttl, now]);

  // đo đồng bộ sau mỗi lần DOM đổi -> Rust xếp vị trí/hiện/ẩn (bỏ qua nếu không đổi)
  useLayoutEffect(() => {
    if (!st) return;
    const show = shown.length > 0 && !st.collapsed;
    const [w, h] = measure(root.current);
    const key = `${w}x${h}:${show}`;
    if (key === last.current) return;
    last.current = key;
    fitLog(w, h, show);
  });

  if (!st) return null;
  const style = {
    "--a": st.bg_alpha,
    "--fs-tip": `${st.font_tip}px`,
    "--fs-entity": `${st.font_entity}px`,
    width: `${st.log_width}px`,
  } as CSSProperties;

  if (shown.length === 0) return <div ref={root} style={{ width: `${st.log_width}px` }} />;
  return (
    <div ref={root} className="hx-panel flex flex-col gap-0.5 px-2.5 py-2 font-ui" style={style}>
      {shown.map((t, i) => (
        <TipLine key={t.id} t={t} fresh={t.id === freshId && i === 0} old={i > 0} />
      ))}
    </div>
  );
}

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <Log />
  </StrictMode>,
);
