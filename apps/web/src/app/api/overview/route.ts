import { NextResponse } from 'next/server';
import { metric } from '@vercel/functions';
import { getSql, hasDatabaseUrl } from '@/lib/db';

export const dynamic = 'force-dynamic';

export async function GET() {
  if (!hasDatabaseUrl()) {
    return NextResponse.json(
      { error: 'DATABASE_URL not configured' },
      { status: 503 }
    );
  }
  const startedAt = performance.now();
  const sql = getSql();

  try {
    const [
      symbols,
      ingestFiles,
      healthRows,
      benchmarks,
      gaps,
      gapCounts,
      mediaAssets,
      snapshotMeta,
    ] = await Promise.all([
      sql`SELECT symbol_id, symbol, base_asset, quote_asset, price_scale::TEXT, qty_scale::TEXT, tick_size_scaled::TEXT, step_size_scaled::TEXT FROM symbols ORDER BY symbol_id`,
      sql`SELECT f.file_id::TEXT, s.symbol, f.dataset_type, f.file_name, f.sha256_expected, f.checksum_verified, f.byte_size::TEXT, f.csv_row_count::TEXT, f.inserted_row_count::TEXT, f.status, f.loaded_at FROM ingest_files f JOIN symbols s USING(symbol_id) ORDER BY f.file_id`,
      sql`SELECT captured_at, db_size_pretty, db_bytes::TEXT, agg_trades_before_bytes::TEXT, agg_trades_compressed_bytes::TEXT, klines_1m_before_bytes::TEXT, klines_1m_compressed_bytes::TEXT, btc_depth_rows::TEXT, eth_depth_rows::TEXT, btc_trade_rows::TEXT, eth_trade_rows::TEXT, verify_snapshots_checked, verify_overlap_mismatches, host_cpu_name, host_gpu_name FROM ingestion_health_snapshots WHERE snapshot_id = 1`,
      sql`SELECT benchmark_id, query_name, sql_preview, index_name, index_size, before_ms, after_ms, before_buffers::TEXT, after_buffers::TEXT, rows_removed_before::TEXT, speedup_x FROM db_benchmarks ORDER BY benchmark_id`,
      sql`SELECT g.gap_id::TEXT, s.symbol, g.detected_at, g.recovered_at, g.expected_next_id::TEXT, g.received_first_id::TEXT, g.reason, g.details FROM data_gaps g JOIN symbols s USING(symbol_id) ORDER BY g.detected_at DESC LIMIT 40`,
      sql`SELECT reason, COUNT(*)::INT AS count, COUNT(*) FILTER (WHERE recovered_at IS NOT NULL)::INT AS recovered FROM data_gaps GROUP BY reason ORDER BY count DESC`,
      sql`SELECT slug, title, category, blob_url, source_origin, license, alt_text, width, height, byte_size FROM media_assets ORDER BY category, slug`,
      sql`SELECT s.symbol, b.snapshot_kind, b.ts, b.last_update_id::TEXT, array_length(b.bid_prices_scaled, 1) AS bid_levels, array_length(b.ask_prices_scaled, 1) AS ask_levels FROM book_snapshots b JOIN symbols s USING(symbol_id) ORDER BY b.ts DESC`,
    ]);

    metric('loblab.overview.requests', 1, { outcome: 'success' });
    metric('loblab.neon.query_ms', Math.round(performance.now() - startedAt), { route: 'overview' });

    return NextResponse.json(
      {
        symbols,
        ingestFiles,
        health: healthRows[0] ?? null,
        benchmarks,
        gaps,
        gapCounts,
        mediaAssets,
        snapshotMeta,
      },
      { headers: { 'Cache-Control': 'no-store' } }
    );
  } catch (err) {
    metric('loblab.overview.requests', 1, { outcome: 'error' });
    return NextResponse.json(
      { error: err instanceof Error ? err.message : 'Overview query failed' },
      { status: 500 }
    );
  }
}
