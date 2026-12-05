// Cửa sổ "header": MỘT hình tròn trạng thái (28 px) là vùng duy nhất nhận chuột trái. Kéo = dời overlay,
// bấm = mở menu nhỏ cùng hàng bên phải (chiều cao cửa sổ không đổi -> log bên dưới không nhảy).
// Menu tự thu lại: rời chuột ~0.9 s, bấm một lệnh, hoặc bấm lại hình tròn. Không có nút nào chiếm chỗ khi đóng.
// Màu hình tròn = trạng thái (xem orbState). Không `title` (tooltip là cửa sổ riêng, KHÔNG được chống capture).
import { StrictMode, useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { getCurrentWindow } from "@tauri-apps/api/window";
import "./index.css";
import {
  adjustAlpha,
  engineCmd,
  fitHeader,
  measure,
  onStatus,
  quitApp,
  rerollOcr,
  restartEngine,
  setHistory,
  snapshot,
  ttsTest,
  type Status,
} from "./api";

/** rời chuột khỏi cửa sổ bấy lâu thì menu tự đóng */
const LEAVE_CLOSE_MS = 900;
/** mở menu mà không đụng tới bấy lâu thì tự đóng (phòng khi Windows không báo mouseleave) */
const IDLE_CLOSE_MS = 8000;
/** kéo quá ngần này px mới tính là kéo (dưới mức = bấm) */
const DRAG_PX = 3;

type OrbKey = "idle" | "coach" | "paused" | "error" | "busy";

/** Thứ tự ưu tiên: lỗi > đang OCR/đọc > tạm dừng > đang coach > chờ trận. */
function orbState(s: Status, now: number): { key: OrbKey; label: string } {
  if (s.engine_dead) return { key: "error", label: "Engine dừng" };
  if (s.busy_until > now) return { key: "busy", label: "Đang đọc" };
  if (s.paused) return { key: "paused", label: "Tạm dừng" };
  if (s.in_game) return { key: "coach", label: "Đang coach" };
  return { key: "idle", label: "Chờ trận" };
}

function Btn(props: { onClick: () => void; children: ReactNode; cls?: string; label?: string; pressed?: boolean }) {
  return (
    <button
      type="button"
      aria-label={props.label}
      aria-pressed={props.pressed}
      className={`mbtn ${props.cls ?? ""}`}
      onClick={props.onClick}
      tabIndex={-1}
    >
      {props.children}
    </button>
  );
}

const Sep = () => <span className="msep" aria-hidden />;

function Header() {
  const [st, setSt] = useState<Status | null>(null);
  const [open, setOpen] = useState(false);
  const [now, setNow] = useState(() => Date.now());
  const root = useRef<HTMLDivElement>(null);
  const last = useRef("");
  const down = useRef<{ x: number; y: number } | null>(null);
  const leaveTimer = useRef(0);
  const idleTimer = useRef(0);

  useEffect(() => {
    let alive = true;
    const un = onStatus((s) => {
      if (!alive) return;
      setSt(s);
      setNow(Date.now());
    });
    snapshot().then((s) => alive && setSt((cur) => cur ?? s.status));
    document.fonts?.ready.then(() => alive && refit(true));
    // chuột phải trên hình tròn: không menu ngữ cảnh của WebView2
    const noCtx = (e: MouseEvent) => e.preventDefault();
    document.addEventListener("contextmenu", noCtx);
    return () => {
      alive = false;
      un.then((f) => f());
      document.removeEventListener("contextmenu", noCtx);
      window.clearTimeout(leaveTimer.current);
      window.clearTimeout(idleTimer.current);
    };
  }, []);

  // màu lam (OCR / đang đọc) hết hạn: MỘT timer tới đúng mốc, không polling
  const busyUntil = st?.busy_until ?? 0;
  useEffect(() => {
    const left = busyUntil - Date.now();
    if (left <= 0) return;
    const id = window.setTimeout(() => setNow(Date.now()), left + 30);
    return () => window.clearTimeout(id);
  }, [busyUntil]);

  const refit = (force = false) => {
    const [w, h] = measure(root.current);
    if (!w || !h) return;
    const key = `${w}x${h}`;
    if (!force && key === last.current) return;
    last.current = key;
    fitHeader(w, h);
  };
  useLayoutEffect(() => refit(), [st, open]);

  const close = () => {
    window.clearTimeout(leaveTimer.current);
    window.clearTimeout(idleTimer.current);
    setOpen(false);
  };
  const touch = () => {
    window.clearTimeout(idleTimer.current);
    idleTimer.current = window.setTimeout(close, IDLE_CLOSE_MS);
  };
  const toggle = () => {
    if (open) return close();
    setOpen(true);
    touch();
  };
  /** lệnh một lần: chạy rồi thu menu */
  const run = (f: () => unknown) => () => {
    f();
    close();
  };
  /** chỉnh tại chỗ (độ đục, lịch sử): giữ menu mở */
  const keep = (f: () => unknown) => () => {
    f();
    touch();
  };

  if (!st) return null;
  const s = orbState(st, now);
  const style = { "--a": Math.max(st.bg_alpha, 0.72), opacity: st.interactive ? 1 : 0.62 } as CSSProperties;
  const picks = st.cards_shown ? Math.min(st.cards_n, 3) : 0;

  return (
    <div
      ref={root}
      className="hdr font-sys"
      style={style}
      onMouseEnter={() => window.clearTimeout(leaveTimer.current)}
      onMouseLeave={() => {
        if (!open) return;
        window.clearTimeout(leaveTimer.current);
        leaveTimer.current = window.setTimeout(close, LEAVE_CLOSE_MS);
      }}
    >
      <div
        role="button"
        aria-label={`${s.label}. Bấm để mở menu, kéo để dời`}
        aria-expanded={open}
        className={`orb orb-${s.key}`}
        onMouseDown={(e) => {
          if (e.button !== 0) return;
          down.current = { x: e.screenX, y: e.screenY };
        }}
        onMouseMove={(e) => {
          const d = down.current;
          if (!d || !(e.buttons & 1)) return;
          if (Math.abs(e.screenX - d.x) + Math.abs(e.screenY - d.y) < DRAG_PX) return;
          down.current = null; // vòng kéo của Windows nuốt mouseup -> không tính là bấm
          getCurrentWindow().startDragging().catch((err) => console.warn(err));
        }}
        onMouseUp={(e) => {
          if (e.button !== 0 || !down.current) return;
          down.current = null;
          toggle();
        }}
      />

      {open && (
        <div className="panel menu" onMouseDown={touch}>
          <span className="mlabel">{st.requires_ctrl && !st.interactive ? "Giữ Ctrl" : s.label}</span>
          <Sep />
          <Btn cls="primary" onClick={run(() => engineCmd("ocr"))} label="Đọc lựa chọn bằng OCR">
            OCR
          </Btn>
          {st.cards_shown && (
            <Btn onClick={run(() => rerollOcr())} label="Bấm sau khi đổi lõi trong game: chờ 350 ms rồi OCR lại">
              Đổi lõi
            </Btn>
          )}
          <Btn onClick={run(() => engineCmd(st.paused ? "resume" : "pause"))}>{st.paused ? "Tiếp tục" : "Tạm dừng"}</Btn>
          {picks > 0 && (
            <>
              <Sep />
              <span className="mlabel">Chọn lõi</span>
              {Array.from({ length: picks }, (_, i) => String(i + 1)).map((n) => (
                <Btn key={n} cls="num" onClick={run(() => engineCmd("pick", n))} label={`Chọn lõi ${n}`}>
                  {n}
                </Btn>
              ))}
            </>
          )}
          <Sep />
          <Btn onClick={run(() => ttsTest())} label="Đọc thử một câu tiếng Việt để kiểm loa">
            Thử giọng
          </Btn>
          <Btn
            cls="toggle"
            pressed={st.show_history}
            onClick={keep(() => setHistory(!st.show_history))}
            label={st.show_history ? "Đang hiện lịch sử tip, bấm để chỉ hiện tip đang đọc" : "Hiện các tip gần đây"}
          >
            Lịch sử
          </Btn>
          <Sep />
          <span className="mlabel">Nền</span>
          <Btn cls="num" onClick={keep(() => adjustAlpha(-0.05))} label="Nền trong hơn">
            −
          </Btn>
          <span className="mval">{Math.round(st.bg_alpha * 100)}%</span>
          <Btn cls="num" onClick={keep(() => adjustAlpha(0.05))} label="Nền đậm hơn">
            +
          </Btn>
          <Sep />
          <Btn onClick={run(() => engineCmd("reset"))}>Đặt lại</Btn>
          {st.engine_dead && (
            <Btn cls="danger" onClick={run(() => restartEngine())}>
              Chạy lại engine
            </Btn>
          )}
          <Btn cls="quiet" onClick={() => quitApp()} label="Đóng overlay">
            Thoát
          </Btn>
        </div>
      )}
    </div>
  );
}

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <Header />
  </StrictMode>,
);
