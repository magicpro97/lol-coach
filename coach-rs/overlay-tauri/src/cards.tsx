// Cửa sổ "cards": dải thẻ lõi đặt đúng phía trên 3 thẻ của game (cửa sổ NHỎ, không toàn màn hình).
// Xuyên chuột khi ẩn; khi dải thẻ hiện thì nhận chuột (Rust đổi theo out.cards) -> bấm thẻ = pick_card.
// Chỉ hiện khi Rust có bộ thẻ (engine gửi "augments" ở màn chọn lõi); ngoài ra ẩn hẳn.
// --u = 1% chiều cao màn hình; vùng UI chọn lõi là 16:9 canh giữa -> bề rộng thẻ tính theo 177.78u (đúng cả ultrawide).
// Lazy: mã thẻ (AugmentCard) là chunk riêng, chỉ tải/parse khi lần đầu có bộ thẻ — cửa sổ này ẩn gần như cả trận.
// Không dùng React.lazy/Suspense: nạp module XONG rồi mới setState, nên lần đo kích thước (useLayoutEffect) luôn
// đo thẻ thật chứ không đo fallback rỗng.
import { StrictMode, useEffect, useLayoutEffect, useRef, useState, type CSSProperties } from "react";
import { createRoot } from "react-dom/client";
import "./index.css";
import { fitCards, measure, onCards, onStatus, snapshot, type CardsPayload, type Status } from "./api";
import type { AugmentCard as AugmentCardT } from "./AugmentCard";

let AugmentCard: typeof AugmentCardT | null = null;
let loading: Promise<unknown> | null = null;
/** nạp chunk thẻ một lần; bộ thẻ rỗng (ẩn) không cần nạp gì */
function withCardModule(c: CardsPayload): Promise<CardsPayload> {
  if (c.cards.length === 0 || AugmentCard) return Promise.resolve(c);
  loading ??= import("./AugmentCard").then((m) => (AugmentCard = m.AugmentCard));
  return loading.then(() => c);
}

function Cards() {
  const [st, setSt] = useState<Status | null>(null);
  const [data, setData] = useState<CardsPayload>({ cards: [], level: 0, picked: null });
  const [gen, setGen] = useState(0);
  /** tăng khi font tải xong: đo lại để cửa sổ không cắt chữ do metrics đổi sau lần đo đầu */
  const [fontTick, setFontTick] = useState(0);
  const root = useRef<HTMLDivElement>(null);
  const last = useRef("");
  /** bộ thẻ đang vẽ (đọc trong callback sự kiện, không phụ thuộc closure) */
  const shown = useRef<CardsPayload>(data);
  shown.current = data;

  useEffect(() => {
    let alive = true;
    const unS = onStatus((s) => alive && setSt(s));
    let seq = 0; // sự kiện tới trong lúc đang nạp chunk: chỉ áp sự kiện MỚI NHẤT (vd. "ẩn" tới sau "hiện")
    const unC = onCards((c) => {
      const my = ++seq;
      withCardModule(c).then((c) => {
        if (!alive || my !== seq) return;
        // cùng bộ thẻ, chỉ thêm huy hiệu "Đã chọn" -> không chạy lại hiệu ứng xuất hiện
        const cur = shown.current;
        const same = cur.cards.length === c.cards.length && cur.cards.every((x, i) => x.id === c.cards[i].id);
        shown.current = c;
        setData(c);
        if (!same) setGen((g) => g + 1); // bộ thẻ mới -> hiệu ứng xuất hiện chạy lại đúng một lần
      });
    });
    snapshot().then((s) => {
      if (!alive) return;
      setSt((cur) => cur ?? s.status);
      const my = seq;
      withCardModule(s.cards).then((c) => alive && my === seq && setData((cur) => (cur.cards.length ? cur : c)));
    });
    // font hệ thống tải xong có thể đổi chiều cao dòng: đo lại đúng một lần
    document.fonts?.ready.then(() => {
      if (!alive) return;
      last.current = "";
      setFontTick((n) => n + 1);
    });
    return () => {
      alive = false;
      unS.then((f) => f());
      unC.then((f) => f());
    };
  }, []);

  useLayoutEffect(() => {
    if (!st) return;
    const show = data.cards.length > 0;
    const [w, h] = measure(root.current);
    const key = `${w}x${h}:${show}:${gen}:${fontTick}`;
    if (key === last.current) return;
    last.current = key;
    fitCards(w, h, show);
  }, [data, st, gen, fontTick]);

  const Card = AugmentCard;
  if (!st || data.cards.length === 0 || !Card) return <div ref={root} />;
  const u = window.screen.height / 100; // px CSS
  const w169 = 177.78; // bề rộng vùng 16:9 theo đơn vị u
  const style = {
    "--u": `${u}px`,
    "--a": Math.max(st.bg_alpha, 0.82), // thẻ cần đọc nhanh: nền đậm hơn log một chút
    gap: `calc(var(--u) * ${(st.aug_gap * w169).toFixed(3)})`,
  } as CSSProperties;
  const cardW = `calc(var(--u) * ${(st.aug_card_w * w169).toFixed(3)})`;

  return (
    <div ref={root} key={gen} className="tip-enter flex items-start px-1 pb-1 font-ui" style={style}>
      {data.cards.map((c, i) => (
        <Card key={c.id} card={c} width={cardW} index={i + 1} picked={data.picked === i + 1} />
      ))}
    </div>
  );
}

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <Cards />
  </StrictMode>,
);
