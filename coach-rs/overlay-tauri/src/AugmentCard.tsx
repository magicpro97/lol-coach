// Một thẻ lõi: CHỈ 4 thứ — huy hiệu bậc, tỉ lệ thắng (+ thanh), tỉ lệ chọn, 1 dòng tag ngắn; nhãn
// "Khuyên Dùng" cho thẻ tốt nhất. BẤM thẻ = chọn lõi: `pick_card` ghi nhận qua engine và gửi đúng phím 1..3
// cho game (xem src-tauri/src/main.rs). Kích thước theo đơn vị --u (= 1% chiều cao màn hình) nên khớp mọi
// độ phân giải và ultrawide. Cùng hệ Apple với header/log: một nền tối trung tính + hairline, không gradient
// trang trí, không bóng đổ, không glow, không animation lặp.
import { memo, type CSSProperties } from "react";
import { pickCard, type AugmentCardData, type Tier } from "./api";

/** Bậc chỉ là nhãn nhỏ, tint nhẹ theo hệ màu đã có trong index.css (không gradient/viền màu). */
const TIER: Record<Tier, { fg: string }> = {
  "S+": { fg: "var(--st-paused)" },
  S: { fg: "#d4a8ff" },
  A: { fg: "#64d2ff" },
  B: { fg: "var(--ink-2)" },
};

const pct = (x: number | null) =>
  x == null ? "—" : `${(x * 100).toLocaleString("vi-VN", { minimumFractionDigits: 1, maximumFractionDigits: 1 })}%`;

/** Màu trạng thái (green / amber / red) đã có trong index.css. */
function wrColor(x: number | null): string {
  if (x == null) return "var(--ink-3)";
  if (x >= 0.52) return "var(--st-coach)";
  if (x >= 0.48) return "var(--st-paused)";
  return "var(--st-error)";
}

export const AugmentCard = memo(function AugmentCard({
  card,
  width,
  index,
  picked = false,
}: {
  card: AugmentCardData;
  width: string;
  index: number;
  picked?: boolean;
}) {
  const t = TIER[card.tier] ?? TIER.B;
  const wr = card.winRate;
  // padding trên/dưới thuộc chính phần tử gốc -> measure()/fit_cards tính luôn huy hiệu nổi + mép chữ,
  // cửa sổ không cắt ở trên (bậc) hay dưới (tag).
  const outer: CSSProperties = {
    width,
    boxSizing: "border-box",
    paddingTop: "calc(var(--u) * 2.8)",
    paddingBottom: "calc(var(--u) * 0.5)",
  };
  return (
    <div className="relative shrink-0" style={outer}>
      {/* huy hiệu bậc nổi trên đầu thẻ: nhãn nhỏ, tint nhẹ, cùng hairline với panel */}
      <div
        className="absolute left-1/2 flex -translate-x-1/2 items-center justify-center font-semibold leading-none"
        style={{
          top: "calc(var(--u) * 0.2)",
          minWidth: "calc(var(--u) * 4.4)",
          height: "calc(var(--u) * 2.3)",
          padding: "0 calc(var(--u) * 0.7)",
          borderRadius: 999,
          background: "rgba(var(--surface), 0.92)",
          border: "1px solid var(--hairline)",
          color: t.fg,
          fontSize: "calc(var(--u) * 1.55)",
          letterSpacing: "0.02em",
        }}
      >
        {card.tier}
      </div>

      <div
        className="aug flex flex-col"
        role="button"
        tabIndex={-1}
        onClick={() => pickCard(index)}
        aria-label={`${card.name}. Bấm (hoặc phím ${index}) để chọn lõi`}
        style={{
          borderRadius: "calc(var(--u) * 0.7)",
          padding: "calc(var(--u) * 0.9) calc(var(--u) * 0.9) calc(var(--u) * 0.7)",
          gap: "calc(var(--u) * 0.4)",
        }}
      >
        {picked && (
          <div
            className="self-center rounded-full font-semibold"
            style={{
              fontSize: "calc(var(--u) * 1.0)",
              padding: "calc(var(--u) * 0.15) calc(var(--u) * 0.7)",
              letterSpacing: "0.08em",
              color: "var(--st-coach)",
              background: "rgba(50, 194, 90, 0.14)",
            }}
          >
            ✓ Đã chọn
          </div>
        )}
        {card.isBestPick && !picked && (
          <div
            className="self-center font-semibold"
            style={{
              fontSize: "calc(var(--u) * 1.0)",
              padding: "calc(var(--u) * 0.15) calc(var(--u) * 0.7)",
              letterSpacing: "0.04em",
              borderRadius: "calc(var(--u) * 0.45)",
              color: "#fff",
              background: "var(--accent-fill)",
            }}
          >
            ★ Khuyên Dùng
          </div>
        )}

        <div className="flex items-center justify-between" style={{ fontSize: "calc(var(--u) * 1.15)" }}>
          <span className="flex items-center" style={{ gap: "calc(var(--u) * 0.4)", color: "var(--ink-2)" }}>
            <span className="aug-key">{index}</span>
            Tỉ lệ thắng
          </span>
          <span className="font-bold" style={{ fontSize: "calc(var(--u) * 1.75)", color: wrColor(wr) }}>
            {pct(wr)}
          </span>
        </div>
        <div className="overflow-hidden rounded-full" style={{ height: "calc(var(--u) * 0.35)", background: "rgba(255, 255, 255, 0.12)" }}>
          <div className="h-full rounded-full" style={{ width: `${Math.round((wr ?? 0) * 100)}%`, background: wrColor(wr) }} />
        </div>

        <div
          className="flex items-baseline justify-between"
          style={{ fontSize: "calc(var(--u) * 1.15)", color: "var(--ink-2)" }}
        >
          <span>Tỉ lệ chọn</span>
          <span className="font-semibold" style={{ fontSize: "calc(var(--u) * 1.4)" }}>
            {pct(card.pickRate)}
          </span>
        </div>

        {card.tag && (
          <div className="truncate text-center" style={{ fontSize: "calc(var(--u) * 1.15)", color: "var(--ink-2)" }} title={card.tag}>
            {card.tag}
          </div>
        )}
      </div>
    </div>
  );
});
