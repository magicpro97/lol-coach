// Một thẻ lõi: CHỈ 4 thứ — huy hiệu bậc, tỉ lệ thắng (+ thanh), tỉ lệ chọn, 1 dòng tag ngắn; nhãn "Khuyên Dùng" cho thẻ tốt nhất.
// Kích thước theo đơn vị --u (= 1% chiều cao màn hình, "vh của game") nên khớp mọi độ phân giải và ultrawide.
// Không backdrop-filter/blur, không glow lớn, không animation lặp: "kính" = nền rgba + gradient + viền sáng.
import { memo, type CSSProperties } from "react";
import type { AugmentCardData, Tier } from "./api";

const TIER: Record<Tier, { border: string; badge: string; ink: string }> = {
  "S+": {
    border: "linear-gradient(135deg, #C89B3C 0%, #F0E6D2 50%, #C89B3C 100%)",
    badge: "linear-gradient(180deg, #F0E6D2 0%, #C89B3C 100%)",
    ink: "#1A1408",
  },
  S: {
    border: "linear-gradient(135deg, #B04CFF 0%, #FF5CA8 100%)",
    badge: "linear-gradient(180deg, #D27BFF 0%, #FF5CA8 100%)",
    ink: "#FFFFFF",
  },
  A: {
    border: "linear-gradient(135deg, #0AC8B9 0%, #0397AB 100%)",
    badge: "linear-gradient(180deg, #3FE0D3 0%, #0AC8B9 100%)",
    ink: "#03201E",
  },
  B: {
    border: "linear-gradient(135deg, #5B5A56 0%, #3C3C41 100%)",
    badge: "linear-gradient(180deg, #7A7974 0%, #5B5A56 100%)",
    ink: "#F0E6D2",
  },
};

const pct = (x: number | null) =>
  x == null ? "—" : `${(x * 100).toLocaleString("vi-VN", { minimumFractionDigits: 1, maximumFractionDigits: 1 })}%`;

function wrColor(x: number | null): string {
  if (x == null) return "#5B5A56";
  if (x >= 0.52) return "#3FB950";
  if (x >= 0.48) return "#C89B3C";
  return "#F85149";
}

export const AugmentCard = memo(function AugmentCard({ card, width, picked = false }: { card: AugmentCardData; width: string; picked?: boolean }) {
  const t = TIER[card.tier] ?? TIER.B;
  const wr = card.winRate;
  const outer: CSSProperties = {
    width,
    padding: "calc(var(--u) * 0.22)", // viền gradient theo bậc (lớp ngoài = viền)
    borderRadius: "calc(var(--u) * 1.1)",
    background: t.border,
    marginTop: "calc(var(--u) * 1.9)", // chỗ cho huy hiệu nổi trên đầu
  };
  return (
    <div className="relative shrink-0" style={outer} aria-label={card.name}>
      {/* huy hiệu bậc nổi trên đầu thẻ */}
      <div
        className="absolute left-1/2 flex -translate-x-1/2 items-center justify-center font-extrabold leading-none"
        style={{
          top: "calc(var(--u) * -1.9)",
          minWidth: "calc(var(--u) * 5.2)",
          height: "calc(var(--u) * 3.4)",
          padding: "0 calc(var(--u) * 0.9)",
          borderRadius: "calc(var(--u) * 1.7)",
          background: t.badge,
          color: t.ink,
          fontSize: "calc(var(--u) * 2.1)",
          border: "calc(var(--u) * 0.15) solid rgba(1,10,19,0.85)",
          boxShadow: "0 calc(var(--u) * 0.2) calc(var(--u) * 0.5) rgba(0,0,0,0.55)",
          letterSpacing: "0.02em",
        }}
      >
        {card.tier}
      </div>

      <div
        className="tip-line flex flex-col"
        style={{
          borderRadius: "calc(var(--u) * 0.9)",
          padding: "calc(var(--u) * 2.0) calc(var(--u) * 1.2) calc(var(--u) * 1.0)",
          gap: "calc(var(--u) * 0.55)",
          background:
            "linear-gradient(180deg, rgba(240,230,210,0.08) 0%, rgba(240,230,210,0) 40%), linear-gradient(160deg, rgba(9,20,40,var(--a)) 0%, rgba(1,10,19,var(--a)) 100%)",
          boxShadow: "inset 0 1px 0 rgba(240,230,210,0.14)",
          color: "#F0E6D2",
        }}
      >
        {picked && (
          <div
            className="self-center rounded-full font-bold uppercase"
            style={{
              fontSize: "calc(var(--u) * 1.15)",
              padding: "calc(var(--u) * 0.2) calc(var(--u) * 0.9)",
              letterSpacing: "0.12em",
              color: "#03201E",
              background: "linear-gradient(180deg, #7EF0C2 0%, #3FB950 100%)",
            }}
          >
            ✓ Đã chọn
          </div>
        )}
        {card.isBestPick && !picked && (
          <div
            className="self-center rounded-full font-bold uppercase"
            style={{
              fontSize: "calc(var(--u) * 1.15)",
              padding: "calc(var(--u) * 0.2) calc(var(--u) * 0.9)",
              letterSpacing: "0.12em",
              color: "#1A1408",
              background: "linear-gradient(180deg, #F0E6D2 0%, #C89B3C 100%)",
            }}
          >
            ★ Khuyên Dùng
          </div>
        )}

        <div className="flex items-baseline justify-between" style={{ fontSize: "calc(var(--u) * 1.35)" }}>
          <span className="text-[#A09B8C]">Tỉ lệ thắng</span>
          <span className="font-bold" style={{ fontSize: "calc(var(--u) * 2.0)", color: wrColor(wr) }}>
            {pct(wr)}
          </span>
        </div>
        <div className="overflow-hidden rounded-full bg-white/10" style={{ height: "calc(var(--u) * 0.45)" }}>
          <div className="h-full rounded-full" style={{ width: `${Math.round((wr ?? 0) * 100)}%`, background: wrColor(wr) }} />
        </div>

        <div className="flex items-baseline justify-between" style={{ fontSize: "calc(var(--u) * 1.35)" }}>
          <span className="text-[#A09B8C]">Tỉ lệ chọn</span>
          <span className="font-semibold" style={{ fontSize: "calc(var(--u) * 1.6)" }}>
            {pct(card.pickRate)}
          </span>
        </div>

        {card.tag && (
          <div className="truncate text-center text-[#CDBE91]" style={{ fontSize: "calc(var(--u) * 1.3)" }} title={card.tag}>
            {card.tag}
          </div>
        )}
      </div>
    </div>
  );
});
