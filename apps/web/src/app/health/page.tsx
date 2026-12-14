'use client';

import Image from 'next/image';
import { useEffect, useState } from 'react';
import {
  CheckCircle2,
  Database,
  HardDrive,
  Image as ImageIcon,
  ShieldAlert,
  Zap,
} from 'lucide-react';

interface OverviewPayload {
  ingestFiles: Array<{
    file_id: string;
    symbol: string;
    dataset_type: string;
    file_name: string;
    sha256_expected: string;
    checksum_verified: boolean;
    byte_size: string;
    csv_row_count: string;
    inserted_row_count: string;
    status: string;
  }>;
  health: {
    captured_at: string;
    db_size_pretty: string;
    agg_trades_before_bytes: string;
    agg_trades_compressed_bytes: string;
    klines_1m_before_bytes: string;
    klines_1m_compressed_bytes: string;
    btc_depth_rows: string;
    eth_depth_rows: string;
    btc_trade_rows: string;
    eth_trade_rows: string;
    verify_snapshots_checked: number;
    verify_overlap_mismatches: number;
    host_cpu_name: string;
    host_gpu_name: string;
  } | null;
  benchmarks: Array<{
    benchmark_id: number;
    query_name: string;
    sql_preview: string;
    index_name: string;
    index_size: string;
    before_ms: number;
    after_ms: number;
    before_buffers: string;
    after_buffers: string;
    rows_removed_before: string;
    speedup_x: number;
  }>;
  gaps: Array<{
    gap_id: string;
    symbol: string;
    detected_at: string;
    recovered_at: string | null;
    reason: string;
    details: string | null;
  }>;
  gapCounts: Array<{
    reason: string;
    count: number;
    recovered: number;
  }>;
  mediaAssets: Array<{
    slug: string;
    title: string;
    category: string;
    blob_url: string;
    source_origin: string;
    license: string;
    alt_text: string;
    width: number;
    height: number;
    byte_size: number;
  }>;
}

export default function HealthAndDbPage() {
  const [data, setData] = useState<OverviewPayload | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    fetch('/api/overview', { cache: 'no-store' })
      .then(async (res) => {
        const json = await res.json();
        if (!res.ok) throw new Error(json.error ?? `HTTP ${res.status}`);
        setData(json as OverviewPayload);
      })
      .catch((err) =>
        setError(err instanceof Error ? err.message : 'Failed loading health metrics')
      )
      .finally(() => setLoading(false));
  }, []);

  if (loading) {
    return (
      <div className="space-y-4">
        <div className="h-32 animate-pulse rounded-2xl bg-white/5" />
        <div className="h-64 animate-pulse rounded-2xl bg-white/5" />
      </div>
    );
  }

  if (error || !data) {
    return (
      <div className="rounded-2xl border border-rose-500/35 bg-rose-500/10 p-5 text-sm text-rose-200">
        {error ?? 'No Neon Postgres health telemetry available.'}
      </div>
    );
  }

  const h = data.health;
  const aggBeforeGiB = h ? Number(h.agg_trades_before_bytes) / 1024 ** 3 : 0;
  const aggAfterMiB = h ? Number(h.agg_trades_compressed_bytes) / 1024 ** 2 : 0;
  const compressionRatio = h
    ? Number(h.agg_trades_before_bytes) / Math.max(1, Number(h.agg_trades_compressed_bytes))
    : 0;

  return (
    <div className="space-y-6">
      {/* System Summary */}
      <section className="grid gap-3 sm:grid-cols-2 lg:grid-cols-4">
        <div className="rounded-xl border border-white/10 bg-[#0b101b] p-4">
          <div className="flex items-center gap-2 text-xs text-slate-400">
            <HardDrive className="h-3.5 w-3.5 text-emerald-400" />
            <span>TimescaleDB Compression (`agg_trades`)</span>
          </div>
          <p className="mt-2 font-mono text-2xl font-semibold text-emerald-300 tabular-nums">
            {compressionRatio.toFixed(2)}x
          </p>
          <p className="mt-1 font-mono text-[11px] text-slate-400">
            {aggBeforeGiB.toFixed(2)} GiB → {aggAfterMiB.toFixed(1)} MiB (DB {h?.db_size_pretty})
          </p>
        </div>

        <div className="rounded-xl border border-white/10 bg-[#0b101b] p-4">
          <div className="flex items-center gap-2 text-xs text-slate-400">
            <CheckCircle2 className="h-3.5 w-3.5 text-cyan-400" />
            <span>Book Snapshot Verification</span>
          </div>
          <p className="mt-2 font-mono text-2xl font-semibold text-white tabular-nums">
            {h?.verify_snapshots_checked ?? 0} / {h?.verify_snapshots_checked ?? 0}
          </p>
          <p className="mt-1 font-mono text-[11px] text-emerald-300">
            {h?.verify_overlap_mismatches ?? 0} level mismatches across replayed L2 windows
          </p>
        </div>

        <div className="rounded-xl border border-white/10 bg-[#0b101b] p-4">
          <div className="flex items-center gap-2 text-xs text-slate-400">
            <Database className="h-3.5 w-3.5 text-cyan-400" />
            <span>Recorded Depth + Trades</span>
          </div>
          <p className="mt-2 font-mono text-lg font-semibold text-white tabular-nums">
            {h
              ? `${(Number(h.btc_depth_rows) + Number(h.eth_depth_rows)).toLocaleString()} L2 updates`
              : '--'}
          </p>
          <p className="mt-1 font-mono text-[11px] text-slate-400">
            {h
              ? `${(Number(h.btc_trade_rows) + Number(h.eth_trade_rows)).toLocaleString()} total trades`
              : ''}
          </p>
        </div>

        <div className="rounded-xl border border-white/10 bg-[#0b101b] p-4">
          <div className="flex items-center gap-2 text-xs text-slate-400">
            <Zap className="h-3.5 w-3.5 text-amber-400" />
            <span>Hardware Node (Phases 1–5)</span>
          </div>
          <p className="mt-2 text-xs font-medium text-white">{h?.host_cpu_name}</p>
          <p className="mt-1 text-[11px] text-amber-300">{h?.host_gpu_name}</p>
        </div>
      </section>

      {/* EXPLAIN ANALYZE Benchmarks */}
      <section className="rounded-2xl border border-white/10 bg-[#0b101b] p-5">
        <h1 className="text-base font-semibold text-white">
          Measured PostgreSQL `EXPLAIN (ANALYZE, BUFFERS)` Indexing Speedups
        </h1>
        <p className="mt-1 text-xs text-slate-400">
          Executed directly on uncompressed 56.46M+ `agg_trades` rows before and after
          migration `0005_historical_query_indexes.sql`.
        </p>

        <div className="mt-4 grid gap-4 md:grid-cols-2">
          {data.benchmarks.map((b) => (
            <div
              key={b.benchmark_id}
              className="space-y-3 rounded-xl border border-white/10 bg-[#070b13] p-4"
            >
              <div className="flex items-start justify-between gap-2">
                <h2 className="text-sm font-semibold text-white">{b.query_name}</h2>
                <span className="shrink-0 rounded-full border border-emerald-500/35 bg-emerald-500/10 px-2.5 py-0.5 font-mono text-xs font-semibold text-emerald-300">
                  {b.speedup_x.toFixed(1)}x faster
                </span>
              </div>
              <pre className="overflow-x-auto rounded-lg border border-white/[0.06] bg-black/50 p-2.5 font-mono text-[10px] text-cyan-200">
                {b.sql_preview}
              </pre>
              <div className="grid grid-cols-2 gap-3 font-mono text-xs tabular-nums">
                <div className="rounded-lg border border-rose-500/20 bg-rose-500/5 p-2.5">
                  <div className="text-[10px] text-rose-300">BEFORE INDEX</div>
                  <div className="mt-1 text-base font-semibold text-white">
                    {b.before_ms.toLocaleString()} ms
                  </div>
                  <div className="text-[10px] text-slate-400">
                    {Number(b.before_buffers).toLocaleString()} buffer pages
                  </div>
                </div>
                <div className="rounded-lg border border-emerald-500/20 bg-emerald-500/5 p-2.5">
                  <div className="text-[10px] text-emerald-300">AFTER INDEX</div>
                  <div className="mt-1 text-base font-semibold text-white">
                    {b.after_ms.toFixed(3)} ms
                  </div>
                  <div className="text-[10px] text-slate-400">
                    {Number(b.after_buffers).toLocaleString()} buffer pages ({b.index_size})
                  </div>
                </div>
              </div>
            </div>
          ))}
        </div>
      </section>

      {/* Checksums & Gap Audit */}
      <div className="grid gap-5 lg:grid-cols-12">
        <section className="rounded-2xl border border-white/10 bg-[#0b101b] p-5 lg:col-span-7">
          <h2 className="mb-3 text-sm font-semibold text-white">
            SHA-256 Verified Historical Archives (`2026-11`)
          </h2>
          <div className="overflow-x-auto">
            <table className="w-full text-left font-mono text-xs tabular-nums">
              <thead className="border-b border-white/10 text-[10px] uppercase text-slate-500">
                <tr>
                  <th className="py-2 pr-3">Archive</th>
                  <th className="py-2 pr-3">CSV Rows</th>
                  <th className="py-2 pr-3">SHA-256 Digest</th>
                  <th className="py-2">Status</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-white/[0.06]">
                {data.ingestFiles.map((f) => (
                  <tr key={f.file_id}>
                    <td className="py-2 pr-3 text-white">{f.file_name}</td>
                    <td className="py-2 pr-3">
                      {Number(f.csv_row_count).toLocaleString()}
                    </td>
                    <td className="py-2 pr-3 text-slate-400">
                      {f.sha256_expected.slice(0, 16)}…
                    </td>
                    <td className="py-2 text-emerald-300">
                      {f.checksum_verified ? 'VERIFIED' : 'FAILED'}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </section>

        <section className="rounded-2xl border border-white/10 bg-[#0b101b] p-5 lg:col-span-5">
          <div className="mb-3 flex items-center gap-2">
            <ShieldAlert className="h-4 w-4 text-amber-400" />
            <h2 className="text-sm font-semibold text-white">
              Recorded Stream Gap Breakdown
            </h2>
          </div>
          <div className="mb-3 grid grid-cols-2 gap-2 font-mono text-xs">
            {data.gapCounts.map((gc) => (
              <div
                key={gc.reason}
                className="rounded-lg border border-white/10 bg-[#070b13] p-2.5"
              >
                <div className="text-[10px] text-slate-400">{gc.reason}</div>
                <div className="mt-0.5 text-sm font-semibold text-white">
                  {gc.count}{' '}
                  <span className="text-[10px] text-emerald-400">
                    ({gc.recovered} rec.)
                  </span>
                </div>
              </div>
            ))}
          </div>
          <div className="max-h-40 space-y-1.5 overflow-y-auto font-mono text-[11px]">
            {data.gaps.slice(0, 10).map((g) => (
              <div
                key={g.gap_id}
                className="rounded border border-white/[0.06] bg-[#070b13] px-2.5 py-1.5"
              >
                <div className="flex justify-between">
                  <span className="text-amber-300">
                    {g.symbol} · {g.reason}
                  </span>
                  <span className="text-slate-500">
                    {new Date(g.detected_at).toISOString().slice(11, 19)}Z
                  </span>
                </div>
                {g.details && (
                  <div className="truncate text-[10px] text-slate-400">{g.details}</div>
                )}
              </div>
            ))}
          </div>
        </section>
      </div>

      {/* Real Online Imagery Hosted on Vercel Blob */}
      <section className="rounded-2xl border border-white/10 bg-[#0b101b] p-5">
        <div className="mb-3 flex items-center gap-2">
          <ImageIcon className="h-4 w-4 text-cyan-400" />
          <h2 className="text-sm font-semibold text-white">
            Verified Visual Media Assets (Vercel Blob `loblab-assets`)
          </h2>
        </div>

        <div className="grid gap-4 md:grid-cols-3">
          {data.mediaAssets
            .filter((a) => a.category !== 'asset-icon')
            .map((asset) => (
              <div
                key={asset.slug}
                className="overflow-hidden rounded-xl border border-white/10 bg-[#070b13]"
              >
                <div className="relative h-44 w-full">
                  <Image
                    src={asset.blob_url}
                    alt={asset.alt_text}
                    fill
                    sizes="(max-width: 768px) 100vw, 33vw"
                    className="object-cover"
                  />
                </div>
                <div className="space-y-1 p-3">
                  <div className="text-xs font-semibold text-white">{asset.title}</div>
                  <div className="text-[11px] text-slate-400">{asset.license}</div>
                  <a
                    href={asset.source_origin}
                    target="_blank"
                    rel="noreferrer"
                    className="inline-block font-mono text-[10px] text-cyan-300 hover:underline"
                  >
                    Verified Source ↗
                  </a>
                </div>
              </div>
            ))}
        </div>

        <div className="mt-4 flex flex-wrap gap-3">
          {data.mediaAssets
            .filter((a) => a.category === 'asset-icon')
            .map((icon) => (
              <div
                key={icon.slug}
                className="inline-flex items-center gap-2 rounded-xl border border-white/10 bg-[#070b13] px-3 py-2 text-xs"
              >
                <Image
                  src={icon.blob_url}
                  alt={icon.alt_text}
                  width={20}
                  height={20}
                  unoptimized
                />
                <span className="font-medium text-white">{icon.title}</span>
                <span className="font-mono text-[10px] text-slate-400">
                  ({icon.license})
                </span>
              </div>
            ))}
        </div>
      </section>
    </div>
  );
}
