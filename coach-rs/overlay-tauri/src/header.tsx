// Cửa sổ "header": cửa sổ nhỏ duy nhất nhận chuột (trái: bấm nút / kéo). Vừa khít nội dung.
import { StrictMode, useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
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
  snapshot,
  toggleCollapse,
  ttsTest,
  type Status,
} from "./api";

function Btn(props: { onClick: () => void; children: ReactNode; cls?: string; label?: string }) {
  return (
    <button type="button" aria-label={props.label} className={`hx-btn ${props.cls ?? ""}`} onClick={props.onClick} tabIndex={-1}>
      {props.children}
    </button>
  );
}

const Sep = () => <span className="mx-0.5 h-4 w-px bg-hx-gold/30" />;

function stateOf(s: Status): { label: string; color: string } {
  if (s.engine_dead) return { label: "Engine dừng", color: "#F85149" };
  if (s.paused) return { label: "Tạm dừng", color: "#8B949E" };
  if (s.in_game) return { label: "Trong trận", color: "#3FB950" };
  return { label: "Chờ trận", color: "#A0A8B2" };
}

function Header() {
  const [st, setSt] = useState<Status | null>(null);
  const root = useRef<HTMLDivElement>(null);
  const last = useRef("");

  useEffect(() => {
    let alive = true;
    const un = onStatus((s) => alive && setSt(s));
    snapshot().then((s) => alive && setSt((cur) => cur ?? s.status));
    // phông chữ nạp xong có thể đổi bề rộng -> đo lại một lần
    document.fonts?.ready.then(() => alive && refit(true));
    return () => {
      alive = false;
      un.then((f) => f());
    };
  }, []);

  const refit = (force = false) => {
    const [w, h] = measure(root.current);
    if (!w || !h) return;
    const key = `${w}x${h}`;
    if (!force && key === last.current) return;
    last.current = key;
    fitHeader(w, h);
  };

  // chỉ đo lại khi trạng thái đổi (không vòng lặp)
  useLayoutEffect(() => refit(), [st]);

  if (!st) return null;
  const s = stateOf(st);
  const style = { "--a": st.bg_alpha, opacity: st.interactive ? 1 : 0.62 } as CSSProperties;

  return (
    <div ref={root} className="hx-panel flex items-center gap-1.5 whitespace-nowrap px-2 py-1.5 font-ui" style={style}>
      <div data-tauri-drag-region className="flex cursor-move items-center gap-2 pl-0.5 pr-1">
        <span data-tauri-drag-region className="text-[15px] text-hx-gold">⚔</span>
        <span data-tauri-drag-region className="text-[13px] font-bold tracking-[0.16em] text-hx-goldhi">
          LOL<span data-tauri-drag-region className="text-hx-gold">·</span>COACH
        </span>
        <span
          data-tauri-drag-region
          className="flex items-center gap-1.5 rounded-full border border-white/10 bg-black/30 px-2 py-[1px] text-[12px] text-[#C9D1D9]"
        >
          <span data-tauri-drag-region className="h-2 w-2 rounded-full" style={{ background: s.color }} />
          <span data-tauri-drag-region>{s.label}</span>
        </span>
        {st.requires_ctrl && !st.interactive && (
          <span data-tauri-drag-region className="rounded border border-hx-gold/40 px-1 text-[11px] text-hx-gold">
            giữ Ctrl
          </span>
        )}
      </div>

      {!st.collapsed && (
        <>
          <Sep />
          <Btn cls="primary" onClick={() => engineCmd("ocr")} label="Đọc lựa chọn bằng OCR">
            📷 OCR
          </Btn>
          {st.cards_shown && (
            <Btn onClick={() => rerollOcr()} label="Bấm sau khi đổi lõi trong game: chờ 350 ms rồi OCR lại">
              ↻ Đổi lõi
            </Btn>
          )}
          <Btn onClick={() => engineCmd(st.paused ? "resume" : "pause")}>{st.paused ? "▶ Tiếp tục" : "⏸ Tạm dừng"}</Btn>
          {/* "Chọn lõi n": chỉ khi đang có thẻ lõi (màn chọn lõi ARAM Mayhem) -> Command::Pick */}
          {st.cards_shown && st.cards_n > 0 && (
            <>
              <span className="text-[11px] text-hx-gold/80">Chọn lõi</span>
              {Array.from({ length: Math.min(st.cards_n, 3) }, (_, i) => String(i + 1)).map((n) => (
                <Btn key={n} cls="icon" onClick={() => engineCmd("pick", n)} label={`Chọn lõi ${n}`}>
                  {n}
                </Btn>
              ))}
            </>
          )}
          <Btn onClick={() => engineCmd("reset")}>Đặt lại</Btn>
          <Btn onClick={() => ttsTest()} label="Đọc thử một câu tiếng Việt để kiểm loa và mạng">
            🔊 Thử giọng
          </Btn>
          <Sep />
          <Btn cls="icon" onClick={() => adjustAlpha(-0.05)} label="Nền trong hơn">
            ◐−
          </Btn>
          <span className="w-8 text-center font-mono text-[11px] text-hx-gold/80">{Math.round(st.bg_alpha * 100)}%</span>
          <Btn cls="icon" onClick={() => adjustAlpha(0.05)} label="Nền đậm hơn">
            ◐+
          </Btn>
          {st.engine_dead && (
            <Btn cls="primary" onClick={() => restartEngine()}>
              ⟳ Chạy lại engine
            </Btn>
          )}
        </>
      )}

      <Sep />
      <Btn cls="icon" onClick={() => toggleCollapse()} label={st.collapsed ? "Mở rộng" : "Thu gọn"}>
        {st.collapsed ? "▢" : "—"}
      </Btn>
      <Btn cls="icon" onClick={() => quitApp()} label="Đóng overlay">
        ×
      </Btn>
    </div>
  );
}

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <Header />
  </StrictMode>,
);
