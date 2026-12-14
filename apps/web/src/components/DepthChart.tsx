'use client';

import { useMemo, useState } from 'react';
import type { BookLevel } from '@/lib/fixed';

export function DepthChart({
  bids,
  asks,
  midPrice,
}: {
  bids: BookLevel[];
  asks: BookLevel[];
  midPrice: number | null;
}) {
  const [hoverInfo, setHoverInfo] = useState<{
    side: 'bid' | 'ask';
    price: number;
    cumQty: number;
  } | null>(null);

  const chart = useMemo(() => {
    const bidSlice = bids.slice(0, 20);
    const askSlice = asks.slice(0, 20);
    if (bidSlice.length === 0 || askSlice.length === 0) return null;

    const minPrice = bidSlice[bidSlice.length - 1].price;
    const maxPrice = askSlice[askSlice.length - 1].price;
    const maxCum = Math.max(
      bidSlice[bidSlice.length - 1].cumulativeQty,
      askSlice[askSlice.length - 1].cumulativeQty,
      1e-8
    );

    const W = 720;
    const H = 220;
    const padX = 12;
    const padY = 18;
    const plotW = W - padX * 2;
    const plotH = H - padY * 2;

    const xForPrice = (p: number) =>
      maxPrice > minPrice
        ? padX + ((p - minPrice) / (maxPrice - minPrice)) * plotW
        : padX + plotW / 2;
    const yForCum = (c: number) => padY + plotH - (c / maxCum) * plotH;

    // Bids plotted descending from outer left to inner best bid
    const bidRev = [...bidSlice].reverse();
    const bidPoints = bidRev.map((lvl) => `${xForPrice(lvl.price).toFixed(1)},${yForCum(lvl.cumulativeQty).toFixed(1)}`);
    const bidFirstX = xForPrice(bidRev[0].price).toFixed(1);
    const bidLastX = xForPrice(bidRev[bidRev.length - 1].price).toFixed(1);
    const baseY = (padY + plotH).toFixed(1);
    const bidAreaPath = `M ${bidFirstX},${baseY} L ${bidPoints.join(' L ')} L ${bidLastX},${baseY} Z`;
    const bidLinePath = `M ${bidPoints.join(' L ')}`;

    const askPoints = askSlice.map((lvl) => `${xForPrice(lvl.price).toFixed(1)},${yForCum(lvl.cumulativeQty).toFixed(1)}`);
    const askFirstX = xForPrice(askSlice[0].price).toFixed(1);
    const askLastX = xForPrice(askSlice[askSlice.length - 1].price).toFixed(1);
    const askAreaPath = `M ${askFirstX},${baseY} L ${askPoints.join(' L ')} L ${askLastX},${baseY} Z`;
    const askLinePath = `M ${askPoints.join(' L ')}`;

    const midX = midPrice !== null ? xForPrice(midPrice) : padX + plotW / 2;

    return {
      W,
      H,
      padY,
      plotH,
      minPrice,
      maxPrice,
      maxCum,
      midX,
      bidAreaPath,
      bidLinePath,
      askAreaPath,
      askLinePath,
      bidDots: bidRev.map((lvl) => ({
        x: xForPrice(lvl.price),
        y: yForCum(lvl.cumulativeQty),
        price: lvl.price,
        cumQty: lvl.cumulativeQty,
      })),
      askDots: askSlice.map((lvl) => ({
        x: xForPrice(lvl.price),
        y: yForCum(lvl.cumulativeQty),
        price: lvl.price,
        cumQty: lvl.cumulativeQty,
      })),
    };
  }, [bids, asks, midPrice]);

  if (!chart) {
    return (
      <div className="flex h-[220px] items-center justify-center rounded-xl border border-dashed border-white/10 text-xs text-slate-500">
        Waiting for live L2 bid/ask book levels...
      </div>
    );
  }

  return (
    <div className="relative select-none">
      <div className="mb-2 flex items-center justify-between text-[11px] text-slate-400">
        <span>Cumulative Depth Curve (Top 20 Levels)</span>
        {hoverInfo ? (
          <span
            className={`font-mono ${
              hoverInfo.side === 'bid' ? 'text-emerald-300' : 'text-rose-300'
            }`}
          >
            {hoverInfo.side.toUpperCase()} @ {hoverInfo.price.toFixed(2)} · Cum{' '}
            {hoverInfo.cumQty.toFixed(4)}
          </span>
        ) : (
          <span className="font-mono text-slate-500">
            Max Cum: {chart.maxCum.toFixed(3)}
          </span>
        )}
      </div>

      <svg
        viewBox={`0 0 ${chart.W} ${chart.H}`}
        className="h-[220px] w-full rounded-xl border border-white/[0.06] bg-[#080d17]"
        preserveAspectRatio="none"
      >
        <defs>
          <linearGradient id="bidFill" x1="0" x2="0" y1="0" y2="1">
            <stop offset="0%" stopColor="#10b981" stopOpacity="0.38" />
            <stop offset="100%" stopColor="#10b981" stopOpacity="0.02" />
          </linearGradient>
          <linearGradient id="askFill" x1="0" x2="0" y1="0" y2="1">
            <stop offset="0%" stopColor="#f43f5e" stopOpacity="0.38" />
            <stop offset="100%" stopColor="#f43f5e" stopOpacity="0.02" />
          </linearGradient>
        </defs>

        {/* Horizontal grid lines */}
        {[0.25, 0.5, 0.75].map((ratio) => {
          const y = chart.padY + chart.plotH * ratio;
          return (
            <line
              key={ratio}
              x1="0"
              x2={chart.W}
              y1={y}
              y2={y}
              stroke="rgba(255,255,255,0.05)"
              strokeDasharray="3 3"
            />
          );
        })}

        {/* Mid price line */}
        <line
          x1={chart.midX}
          x2={chart.midX}
          y1={chart.padY}
          y2={chart.padY + chart.plotH}
          stroke="rgba(34,211,238,0.45)"
          strokeDasharray="4 4"
        />

        <path d={chart.bidAreaPath} fill="url(#bidFill)" />
        <path d={chart.bidLinePath} fill="none" stroke="#10b981" strokeWidth="2" />

        <path d={chart.askAreaPath} fill="url(#askFill)" />
        <path d={chart.askLinePath} fill="none" stroke="#f43f5e" strokeWidth="2" />

        {chart.bidDots.map((d) => (
          <circle
            key={`b-${d.price}`}
            cx={d.x}
            cy={d.y}
            r="5"
            fill="transparent"
            className="cursor-crosshair"
            onMouseEnter={() =>
              setHoverInfo({ side: 'bid', price: d.price, cumQty: d.cumQty })
            }
            onMouseLeave={() => setHoverInfo(null)}
          />
        ))}
        {chart.askDots.map((d) => (
          <circle
            key={`a-${d.price}`}
            cx={d.x}
            cy={d.y}
            r="5"
            fill="transparent"
            className="cursor-crosshair"
            onMouseEnter={() =>
              setHoverInfo({ side: 'ask', price: d.price, cumQty: d.cumQty })
            }
            onMouseLeave={() => setHoverInfo(null)}
          />
        ))}
      </svg>

      <div className="mt-1.5 flex justify-between font-mono text-[10px] text-slate-500 tabular-nums">
        <span>{chart.minPrice.toFixed(2)}</span>
        <span className="text-cyan-400">
          Mid {midPrice !== null ? midPrice.toFixed(2) : '--'}
        </span>
        <span>{chart.maxPrice.toFixed(2)}</span>
      </div>
    </div>
  );
}
