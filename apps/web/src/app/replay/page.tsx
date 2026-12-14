'use client';

import Image from 'next/image';
import { useEffect, useMemo, useState } from 'react';
import { Pause, Play, RotateCcw } from 'lucide-react';
import {
  CandleReplayChart,
  type ReplayCandle,
} from '@/components/CandleReplayChart';
import { BLOB_ASSETS } from '@/lib/assets';
import { formatScaled1e8, scaledToNumber } from '@/lib/fixed';
import type { SupportedSymbol } from '@/lib/binance-live';

interface ReplaySnapshot {
  ts: string;
  last_update_id: string;
  snapshot_kind: string;
  bid_prices_scaled: string[];
  bid_qtys_scaled: string[];
  ask_prices_scaled: string[];
  ask_qtys_scaled: string[];
}

export default function HistoricalReplayPage() {
  const [symbol, setSymbol] = useState<SupportedSymbol>('BTCUSDT');
  const [interval, setIntervalMode] = useState<'1m' | '5m'>('5m');
  const [day, setDay] = useState('2026-11-15');
  const [speed, setSpeed] = useState<1 | 5 | 20 | 60>(5);
  const [playing, setPlaying] = useState(false);

  const [candles, setCandles] = useState<ReplayCandle[]>([]);
  const [snapshots, setSnapshots] = useState<ReplaySnapshot[]>([]);
  const [cursor, setCursor] = useState(60);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    const limit = interval === '1m' ? 360 : 288;
    fetch(`/api/replay?symbol=${symbol}&interval=${interval}&day=${day}&limit=${limit}`, {
      cache: 'no-store',
    })
      .then(async (res) => {
        const data = await res.json();
        if (!res.ok) throw new Error(data.error ?? `HTTP ${res.status}`);
        return data;
      })
      .then((data) => {
        if (cancelled) return;
        const list = (data.candles ?? []) as ReplayCandle[];
        setCandles(list);
        setSnapshots((data.snapshots ?? []) as ReplaySnapshot[]);
        setCursor(Math.min(48, list.length));
        setError(null);
      })
      .catch((err) => {
        if (!cancelled) {
          setError(err instanceof Error ? err.message : 'Failed loading historical data');
        }
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [symbol, interval, day]);

  useEffect(() => {
    if (!playing || candles.length === 0) return;
    const stepMs = Math.max(40, Math.round(600 / speed));
    const timer = setInterval(() => {
      setCursor((prev) => {
        if (prev >= candles.length) {
          setPlaying(false);
          return prev;
        }
        return prev + 1;
      });
    }, stepMs);
    return () => clearInterval(timer);
  }, [playing, speed, candles.length]);

  const stats = useMemo(() => {
    const slice = candles.slice(0, Math.max(1, cursor));
    if (slice.length === 0) return null;
    const firstOpen = scaledToNumber(slice[0].open_scaled);
    const lastClose = scaledToNumber(slice[slice.length - 1].close_scaled);
    let totalVol = 0;
    let totalTrades = 0;
    for (const c of slice) {
      totalVol += scaledToNumber(c.volume_scaled);
      totalTrades += c.trade_count;
    }
    const pct = firstOpen > 0 ? ((lastClose - firstOpen) / firstOpen) * 100 : 0;
    return { firstOpen, lastClose, totalVol, totalTrades, pct };
  }, [candles, cursor]);

  return (
    <div className="space-y-5">
      <div className="flex flex-wrap items-center justify-between gap-4 rounded-2xl border border-white/10 bg-[#0b101b] p-5">
        <div className="space-y-1">
          <h1 className="text-xl font-semibold text-white">
            November 2026 Historical Replay
          </h1>
          <p className="text-xs text-slate-400">
            Replaying real Binance Spot archives stored in Neon Postgres (`86,400` 1m
            bars & `17,280` 5m continuous aggregate buckets, SHA-256 verified).
          </p>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          {(['BTCUSDT', 'ETHUSDT'] as SupportedSymbol[]).map((sym) => (
            <button
              key={sym}
              type="button"
              onClick={() => {
                setPlaying(false);
                setLoading(true);
                setSymbol(sym);
              }}
              className={`inline-flex items-center gap-1.5 rounded-lg border px-3 py-1.5 text-xs font-medium ${
                symbol === sym
                  ? 'border-cyan-400/50 bg-cyan-500/15 text-white'
                  : 'border-white/10 bg-[#070b12] text-slate-300'
              }`}
            >
              <Image
                src={sym === 'BTCUSDT' ? BLOB_ASSETS.btcIcon : BLOB_ASSETS.ethIcon}
                alt={sym}
                width={14}
                height={14}
                unoptimized
              />
              {sym}
            </button>
          ))}

          <select
            value={interval}
            onChange={(e) => {
              setPlaying(false);
              setLoading(true);
              setIntervalMode(e.target.value as '1m' | '5m');
            }}
            aria-label="Candle interval"
            className="rounded-lg border border-white/15 bg-[#070b12] px-2.5 py-1.5 font-mono text-xs text-white outline-none"
          >
            <option value="5m">5m (Full Day)</option>
            <option value="1m">1m (First 6h)</option>
          </select>

          <input
            type="date"
            min="2026-11-01"
            max="2026-11-30"
            value={day}
            onChange={(e) => {
              setPlaying(false);
              setLoading(true);
              setDay(e.target.value);
            }}
            aria-label="November 2026 date"
            className="rounded-lg border border-white/15 bg-[#070b12] px-2.5 py-1.5 font-mono text-xs text-white outline-none"
          />
        </div>
      </div>

      {error && (
        <div className="rounded-xl border border-rose-500/35 bg-rose-500/10 p-3.5 text-xs text-rose-200">
          {error}
        </div>
      )}

      {/* Playback controls & KPI summary */}
      <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-white/10 bg-[#0b101b] p-3.5">
        <div className="flex items-center gap-2">
          <button
            type="button"
            onClick={() => setPlaying((p) => !p)}
            disabled={loading || candles.length === 0}
            className="inline-flex items-center gap-1.5 rounded-lg bg-emerald-500/20 px-3 py-1.5 text-xs font-semibold text-emerald-200 transition hover:bg-emerald-500/30 disabled:opacity-40"
          >
            {playing ? <Pause className="h-3.5 w-3.5" /> : <Play className="h-3.5 w-3.5" />}
            {playing ? 'Pause' : 'Play'}
          </button>

          <button
            type="button"
            onClick={() => {
              setPlaying(false);
              setCursor(Math.min(24, candles.length));
            }}
            className="inline-flex items-center gap-1 rounded-lg border border-white/10 bg-white/[0.04] px-2.5 py-1.5 text-xs text-slate-300 hover:bg-white/[0.08]"
          >
            <RotateCcw className="h-3.5 w-3.5" />
            Reset
          </button>

          <div className="ml-2 flex items-center gap-1">
            {([1, 5, 20, 60] as const).map((s) => (
              <button
                key={s}
                type="button"
                onClick={() => setSpeed(s)}
                className={`rounded px-2 py-1 font-mono text-[11px] ${
                  speed === s
                    ? 'bg-cyan-500/20 text-cyan-200'
                    : 'text-slate-400 hover:bg-white/5'
                }`}
              >
                {s}x
              </button>
            ))}
          </div>
        </div>

        <div className="flex flex-wrap items-center gap-4 font-mono text-xs tabular-nums">
          <span className="text-slate-400">
            Bars: {cursor} / {candles.length}
          </span>
          {stats && (
            <>
              <span>Close ${stats.lastClose.toFixed(2)}</span>
              <span className={stats.pct >= 0 ? 'text-emerald-300' : 'text-rose-300'}>
                Window {stats.pct >= 0 ? '+' : ''}
                {stats.pct.toFixed(2)}%
              </span>
              <span className="text-cyan-300">
                Vol {stats.totalVol.toFixed(2)} ({stats.totalTrades.toLocaleString()}{' '}
                trades)
              </span>
            </>
          )}
        </div>
      </div>

      {/* Interactive Chart */}
      <div className="rounded-2xl border border-white/10 bg-[#0b101b] p-4 space-y-3">
        {loading ? (
          <div className="h-[320px] animate-pulse rounded-xl bg-white/5" />
        ) : (
          <CandleReplayChart candles={candles} visibleCount={cursor} />
        )}

        <input
          type="range"
          min={1}
          max={Math.max(1, candles.length)}
          value={cursor}
          onChange={(e) => {
            setPlaying(false);
            setCursor(Number(e.target.value));
          }}
          aria-label="Replay bar cursor"
          className="w-full accent-cyan-400"
        />
      </div>

      {/* Synced L2 Verification Snapshot */}
      <div className="rounded-2xl border border-white/10 bg-[#0b101b] p-4">
        <h2 className="mb-2 text-sm font-semibold text-white">
          Recorded Order Book Verification Snapshots ({symbol})
        </h2>
        <p className="mb-3 text-xs text-slate-400">
          Live depth recording started 2026-12-13 (Binance historical archives omit L2
          depth; top 15 levels of the latest synced `sync_init`/`periodic_verify`
          snapshots from `loblab-db` are displayed below).
        </p>

        {snapshots.length === 0 ? (
          <div className="rounded-xl border border-dashed border-white/10 p-4 text-xs text-slate-500">
            No synced snapshot samples found in Neon yet.
          </div>
        ) : (
          <div className="grid gap-4 md:grid-cols-2">
            {snapshots.map((snap) => (
              <div
                key={`${snap.snapshot_kind}-${snap.last_update_id}`}
                className="rounded-xl border border-white/10 bg-[#070b13] p-3"
              >
                <div className="mb-2 flex items-center justify-between font-mono text-[11px]">
                  <span className="rounded bg-cyan-500/15 px-2 py-0.5 text-cyan-200">
                    {snap.snapshot_kind}
                  </span>
                  <span className="text-slate-400">u={snap.last_update_id}</span>
                </div>
                <div className="grid grid-cols-2 gap-3 font-mono text-[11px] tabular-nums">
                  <div>
                    <div className="mb-1 text-emerald-400">Top Bids</div>
                    {snap.bid_prices_scaled.slice(0, 6).map((p, idx) => (
                      <div key={`${p}-${idx}`} className="flex justify-between">
                        <span>{formatScaled1e8(p, 2)}</span>
                        <span className="text-slate-400">
                          {formatScaled1e8(snap.bid_qtys_scaled[idx] ?? '0', 4)}
                        </span>
                      </div>
                    ))}
                  </div>
                  <div>
                    <div className="mb-1 text-rose-400">Top Asks</div>
                    {snap.ask_prices_scaled.slice(0, 6).map((p, idx) => (
                      <div key={`${p}-${idx}`} className="flex justify-between">
                        <span>{formatScaled1e8(p, 2)}</span>
                        <span className="text-slate-400">
                          {formatScaled1e8(snap.ask_qtys_scaled[idx] ?? '0', 4)}
                        </span>
                      </div>
                    ))}
                  </div>
                </div>
              </div>
            ))}
          </div>
        )}
      </div>
    </div>
  );
}
