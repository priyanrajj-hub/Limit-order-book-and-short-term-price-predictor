'use client';

import { useMemo, useState } from 'react';
import { scaledToNumber } from '@/lib/fixed';

export interface ReplayCandle {
  ts: string;
  open_scaled: string;
  high_scaled: string;
  low_scaled: string;
  close_scaled: string;
  volume_scaled: string;
  taker_buy_base_scaled: string;
  trade_count: number;
}

export function CandleReplayChart({
  candles,
  visibleCount,
}: {
  candles: ReplayCandle[];
  visibleCount: number;
}) {
  const [hoverIdx, setHoverIdx] = useState<number | null>(null);

  const visible = useMemo(
    () => candles.slice(0, Math.max(1, visibleCount)),
    [candles, visibleCount]
  );

  const parsed = useMemo(
    () =>
      visible.map((c) => ({
        ts: c.ts,
        o: scaledToNumber(c.open_scaled),
        h: scaledToNumber(c.high_scaled),
        l: scaledToNumber(c.low_scaled),
        c: scaledToNumber(c.close_scaled),
        v: scaledToNumber(c.volume_scaled),
        tradeCount: c.trade_count,
      })),
    [visible]
  );

  if (parsed.length === 0) {
    return (
      <div className="flex h-[320px] items-center justify-center rounded-xl border border-dashed border-white/10 text-xs text-slate-500">
        No Nov 2026 candles loaded for this window.
      </div>
    );
  }

  const W = 900;
  const H = 300;
  const padL = 12;
  const padR = 12;
  const padT = 16;
  const priceH = 195;
  const volTop = 225;
  const volH = 60;

  let minP = Infinity;
  let maxP = -Infinity;
  let maxV = 0;
  for (const d of parsed) {
    if (d.l < minP) minP = d.l;
    if (d.h > maxP) maxP = d.h;
    if (d.v > maxV) maxV = d.v;
  }
  const priceSpan = Math.max(maxP - minP, 1e-6);
  const slotW = (W - padL - padR) / Math.max(parsed.length, 1);
  const bodyW = Math.max(2, Math.min(10, slotW * 0.65));

  const yPrice = (p: number) => padT + ((maxP - p) / priceSpan) * priceH;
  const active =
    hoverIdx !== null && parsed[hoverIdx] ? parsed[hoverIdx] : parsed[parsed.length - 1];

  return (
    <div className="space-y-2">
      <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-white/[0.06] bg-[#090e19] px-3 py-2 font-mono text-xs tabular-nums">
        <span className="text-slate-400">
          {new Date(active.ts).toISOString().replace('T', ' ').slice(0, 19)} UTC
        </span>
        <div className="flex flex-wrap items-center gap-3">
          <span>O {active.o.toFixed(2)}</span>
          <span>H {active.h.toFixed(2)}</span>
          <span>L {active.l.toFixed(2)}</span>
          <span className={active.c >= active.o ? 'text-emerald-300' : 'text-rose-300'}>
            C {active.c.toFixed(2)}
          </span>
          <span className="text-cyan-300">Vol {active.v.toFixed(3)}</span>
          <span className="text-slate-400">Trades {active.tradeCount.toLocaleString()}</span>
        </div>
      </div>

      <svg
        viewBox={`0 0 ${W} ${H}`}
        className="h-[320px] w-full rounded-xl border border-white/[0.08] bg-[#080d17]"
        preserveAspectRatio="none"
      >
        {[0.25, 0.5, 0.75].map((ratio) => (
          <line
            key={ratio}
            x1={padL}
            x2={W - padR}
            y1={padT + priceH * ratio}
            y2={padT + priceH * ratio}
            stroke="rgba(255,255,255,0.05)"
            strokeDasharray="3 3"
          />
        ))}

        {parsed.map((d, idx) => {
          const x = padL + idx * slotW + slotW / 2;
          const up = d.c >= d.o;
          const color = up ? '#10b981' : '#f43f5e';
          const yTop = yPrice(Math.max(d.o, d.c));
          const yBot = yPrice(Math.min(d.o, d.c));
          const barH = Math.max(1.5, yBot - yTop);
          const vH = maxV > 0 ? (d.v / maxV) * volH : 0;

          return (
            <g
              key={d.ts}
              onMouseEnter={() => setHoverIdx(idx)}
              onMouseLeave={() => setHoverIdx(null)}
              className="cursor-crosshair"
            >
              <rect
                x={x - slotW / 2}
                y={0}
                width={slotW}
                height={H}
                fill={hoverIdx === idx ? 'rgba(34,211,238,0.07)' : 'transparent'}
              />
              <line
                x1={x}
                x2={x}
                y1={yPrice(d.h)}
                y2={yPrice(d.l)}
                stroke={color}
                strokeWidth="1.2"
              />
              <rect
                x={x - bodyW / 2}
                y={yTop}
                width={bodyW}
                height={barH}
                fill={color}
                rx="0.5"
              />
              <rect
                x={x - bodyW / 2}
                y={volTop + (volH - vH)}
                width={bodyW}
                height={Math.max(1, vH)}
                fill={up ? 'rgba(16,185,129,0.45)' : 'rgba(244,63,94,0.45)'}
              />
            </g>
          );
        })}
      </svg>
    </div>
  );
}
