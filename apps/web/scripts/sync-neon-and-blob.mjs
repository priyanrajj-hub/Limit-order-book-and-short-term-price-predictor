import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { put } from '@vercel/blob';
import { neon } from '@neondatabase/serverless';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const WEB_DIR = path.resolve(__dirname, '..');
const ENV_LOCAL_PATH = path.join(WEB_DIR, '.env.local');
const SCRATCH_ASSETS_DIR =
  'C:\\Users\\PRIYANRAJ J\\.gemini\\antigravity\\brain\\ea27c593-01a1-4df8-9f59-dada966dbdd7\\scratch\\assets';

function loadEnvFile(filePath) {
  if (!fs.existsSync(filePath)) {
    throw new Error(`Missing env file at ${filePath}. Run 'vercel env pull .env.local --yes' first.`);
  }
  const lines = fs.readFileSync(filePath, 'utf8').split(/\r?\n/);
  for (const line of lines) {
    const trimmed = line.trim();
    if (!trimmed || trimmed.startsWith('#')) continue;
    const eqIdx = trimmed.indexOf('=');
    if (eqIdx <= 0) continue;
    const key = trimmed.slice(0, eqIdx).trim();
    let val = trimmed.slice(eqIdx + 1).trim();
    if ((val.startsWith('"') && val.endsWith('"')) || (val.startsWith("'") && val.endsWith("'"))) {
      val = val.slice(1, -1);
    }
    if (!process.env[key]) {
      process.env[key] = val;
    }
  }
}

function queryLocalDbJson(query) {
  const out = execFileSync(
    'docker',
    ['exec', '-i', 'loblab-db', 'psql', '-U', 'loblab', '-d', 'loblab', '-At', '-c', query],
    { encoding: 'utf8', maxBuffer: 64 * 1024 * 1024 }
  ).trim();
  return out ? JSON.parse(out) : [];
}

async function uploadAssets() {
  const specs = [
    {
      slug: 'btc-icon',
      file: 'btc.svg',
      contentType: 'image/svg+xml',
      title: 'Bitcoin (BTC) Official Vector Emblem',
      category: 'asset-icon',
      sourceOrigin: 'https://commons.wikimedia.org/wiki/File:Bitcoin.svg',
      license: 'Public Domain (Geometric Emblem)',
      altText: 'Orange circular Bitcoin emblem with white tilted B symbol',
      width: 64,
      height: 64,
    },
    {
      slug: 'eth-icon',
      file: 'eth.svg',
      contentType: 'image/svg+xml',
      title: 'Ethereum (ETH) Official Vector Emblem',
      category: 'asset-icon',
      sourceOrigin: 'https://commons.wikimedia.org/wiki/File:Ethereum_logo_2014.svg',
      license: 'CC BY 3.0 Ethereum Foundation',
      altText: 'Grayscale faceted octahedron Ethereum diamond logo',
      width: 64,
      height: 64,
    },
    {
      slug: 'usdt-icon',
      file: 'usdt.svg',
      contentType: 'image/svg+xml',
      title: 'Tether (USDT) Quote Asset Vector Emblem',
      category: 'asset-icon',
      sourceOrigin: 'https://commons.wikimedia.org/wiki/File:Tether_Logo.svg',
      license: 'Public Domain (Geometric Emblem)',
      altText: 'Teal hexagonal Tether USD stablecoin symbol',
      width: 64,
      height: 64,
    },
    {
      slug: 'market-terminal',
      file: 'market-terminal.jpg',
      contentType: 'image/jpeg',
      title: 'Real-Time Candlestick & Moving-Average Market Feed',
      category: 'hero-photography',
      sourceOrigin: 'https://images.unsplash.com/photo-1611974789855-9c2a0a7236a3',
      license: 'Unsplash License (Free Commercial & Open Use)',
      altText: 'High-contrast candlestick chart and trend ribbons on dark market monitor',
      width: 1600,
      height: 1067,
    },
    {
      slug: 'server-rack',
      file: 'server-rack.jpg',
      contentType: 'image/jpeg',
      title: 'Colocation Rack & Top-of-Rack Switch Telemetry',
      category: 'infra-photography',
      sourceOrigin: 'https://commons.wikimedia.org/wiki/File:Servers_in_a_Rack.jpg',
      license: 'Wikimedia Commons Open License',
      altText: 'Close-up of enterprise blade servers wired with green and black patch cables',
      width: 1200,
      height: 1800,
    },
    {
      slug: 'exchange-floor',
      file: 'exchange-floor.jpg',
      contentType: 'image/jpeg',
      title: 'Wall Street Exchange Colocation & Microstructure Benchmark',
      category: 'venue-photography',
      sourceOrigin: 'https://commons.wikimedia.org/wiki/File:Wall_Street_-_New_York_Stock_Exchange.jpg',
      license: 'Wikimedia Commons Open License',
      altText: 'Street view of the New York Stock Exchange classical facade and Wall St sign',
      width: 1200,
      height: 900,
    },
  ];

  const uploaded = [];
  for (const spec of specs) {
    const filePath = path.join(SCRATCH_ASSETS_DIR, spec.file);
    if (!fs.existsSync(filePath)) {
      throw new Error(`Missing verified asset file: ${filePath}`);
    }
    const buf = fs.readFileSync(filePath);
    const blob = await put(`assets/${spec.file}`, buf, {
      access: 'public',
      allowOverwrite: true,
      contentType: spec.contentType,
    });
    uploaded.push({
      ...spec,
      blobUrl: blob.url,
      byteSize: buf.length,
    });
    console.log(`Uploaded blob: assets/${spec.file} -> ${blob.url} (${buf.length} bytes)`);
  }
  return uploaded;
}

async function ensureNeonSchema(sql) {
  const statements = [
    `CREATE TABLE IF NOT EXISTS symbols (
      symbol_id SMALLINT PRIMARY KEY,
      symbol TEXT UNIQUE NOT NULL,
      base_asset TEXT NOT NULL,
      quote_asset TEXT NOT NULL,
      price_scale BIGINT NOT NULL,
      qty_scale BIGINT NOT NULL,
      tick_size_scaled BIGINT NOT NULL,
      step_size_scaled BIGINT NOT NULL,
      is_active BOOLEAN NOT NULL DEFAULT TRUE
    )`,
    `CREATE TABLE IF NOT EXISTS ingest_files (
      file_id BIGINT PRIMARY KEY,
      symbol_id SMALLINT NOT NULL REFERENCES symbols(symbol_id),
      dataset_type TEXT NOT NULL,
      file_name TEXT UNIQUE NOT NULL,
      source_url TEXT NOT NULL,
      sha256_expected CHAR(64) NOT NULL,
      sha256_actual CHAR(64) NOT NULL,
      checksum_verified BOOLEAN NOT NULL,
      byte_size BIGINT NOT NULL,
      csv_row_count BIGINT NOT NULL,
      inserted_row_count BIGINT NOT NULL,
      status TEXT NOT NULL,
      loaded_at TIMESTAMPTZ NOT NULL
    )`,
    `CREATE TABLE IF NOT EXISTS klines_1m (
      symbol_id SMALLINT NOT NULL REFERENCES symbols(symbol_id),
      open_time TIMESTAMPTZ NOT NULL,
      close_time TIMESTAMPTZ NOT NULL,
      open_scaled BIGINT NOT NULL,
      high_scaled BIGINT NOT NULL,
      low_scaled BIGINT NOT NULL,
      close_scaled BIGINT NOT NULL,
      volume_scaled BIGINT NOT NULL,
      quote_volume NUMERIC(24,8) NOT NULL,
      trade_count INTEGER NOT NULL,
      taker_buy_base_scaled BIGINT NOT NULL,
      taker_buy_quote NUMERIC(24,8) NOT NULL,
      PRIMARY KEY (symbol_id, open_time)
    )`,
    `CREATE TABLE IF NOT EXISTS klines_5m (
      symbol_id SMALLINT NOT NULL REFERENCES symbols(symbol_id),
      bucket TIMESTAMPTZ NOT NULL,
      open_scaled BIGINT NOT NULL,
      high_scaled BIGINT NOT NULL,
      low_scaled BIGINT NOT NULL,
      close_scaled BIGINT NOT NULL,
      volume_scaled BIGINT NOT NULL,
      trade_count BIGINT NOT NULL,
      PRIMARY KEY (symbol_id, bucket)
    )`,
    `CREATE TABLE IF NOT EXISTS data_gaps (
      gap_id BIGINT PRIMARY KEY,
      symbol_id SMALLINT NOT NULL REFERENCES symbols(symbol_id),
      detected_at TIMESTAMPTZ NOT NULL,
      recovered_at TIMESTAMPTZ,
      expected_next_id BIGINT,
      received_first_id BIGINT,
      reason TEXT NOT NULL,
      details TEXT
    )`,
    `CREATE TABLE IF NOT EXISTS book_snapshots (
      symbol_id SMALLINT NOT NULL REFERENCES symbols(symbol_id),
      ts TIMESTAMPTZ NOT NULL,
      last_update_id BIGINT NOT NULL,
      snapshot_kind TEXT NOT NULL,
      bid_prices_scaled BIGINT[] NOT NULL,
      bid_qtys_scaled BIGINT[] NOT NULL,
      ask_prices_scaled BIGINT[] NOT NULL,
      ask_qtys_scaled BIGINT[] NOT NULL,
      PRIMARY KEY (symbol_id, ts, last_update_id)
    )`,
    `CREATE TABLE IF NOT EXISTS ingestion_health_snapshots (
      snapshot_id INTEGER PRIMARY KEY,
      captured_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
      db_size_pretty TEXT NOT NULL,
      db_bytes BIGINT NOT NULL,
      agg_trades_before_bytes BIGINT NOT NULL,
      agg_trades_compressed_bytes BIGINT NOT NULL,
      klines_1m_before_bytes BIGINT NOT NULL,
      klines_1m_compressed_bytes BIGINT NOT NULL,
      btc_depth_rows BIGINT NOT NULL,
      eth_depth_rows BIGINT NOT NULL,
      btc_trade_rows BIGINT NOT NULL,
      eth_trade_rows BIGINT NOT NULL,
      verify_snapshots_checked INTEGER NOT NULL,
      verify_overlap_mismatches INTEGER NOT NULL,
      host_cpu_name TEXT NOT NULL,
      host_gpu_name TEXT NOT NULL
    )`,
    `CREATE TABLE IF NOT EXISTS db_benchmarks (
      benchmark_id SMALLINT PRIMARY KEY,
      query_name TEXT NOT NULL,
      sql_preview TEXT NOT NULL,
      index_name TEXT NOT NULL,
      index_size TEXT NOT NULL,
      before_ms DOUBLE PRECISION NOT NULL,
      after_ms DOUBLE PRECISION NOT NULL,
      before_buffers BIGINT NOT NULL,
      after_buffers BIGINT NOT NULL,
      rows_removed_before BIGINT NOT NULL,
      speedup_x DOUBLE PRECISION NOT NULL
    )`,
    `CREATE TABLE IF NOT EXISTS media_assets (
      slug TEXT PRIMARY KEY,
      title TEXT NOT NULL,
      category TEXT NOT NULL,
      blob_url TEXT NOT NULL,
      source_origin TEXT NOT NULL,
      license TEXT NOT NULL,
      alt_text TEXT NOT NULL,
      width INTEGER NOT NULL,
      height INTEGER NOT NULL,
      byte_size INTEGER NOT NULL,
      uploaded_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
    )`,
    `CREATE TABLE IF NOT EXISTS sim_orders (
      order_id UUID PRIMARY KEY,
      symbol_id SMALLINT NOT NULL REFERENCES symbols(symbol_id),
      mode TEXT NOT NULL CHECK (mode IN ('live', 'replay')),
      side TEXT NOT NULL CHECK (side IN ('buy', 'sell')),
      order_type TEXT NOT NULL CHECK (order_type IN ('limit', 'market', 'ioc', 'fok')),
      limit_price_scaled BIGINT,
      qty_scaled BIGINT NOT NULL CHECK (qty_scaled > 0),
      filled_qty_scaled BIGINT NOT NULL CHECK (filled_qty_scaled >= 0 AND filled_qty_scaled <= qty_scaled),
      status TEXT NOT NULL CHECK (status IN ('open', 'partial', 'filled', 'cancelled', 'rejected')),
      fee_bps NUMERIC(8,4) NOT NULL,
      created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
      updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
    )`,
    `CREATE TABLE IF NOT EXISTS sim_fills (
      fill_id UUID PRIMARY KEY,
      order_id UUID NOT NULL REFERENCES sim_orders(order_id) ON DELETE CASCADE,
      symbol_id SMALLINT NOT NULL REFERENCES symbols(symbol_id),
      side TEXT NOT NULL CHECK (side IN ('buy', 'sell')),
      fill_price_scaled BIGINT NOT NULL CHECK (fill_price_scaled > 0),
      fill_qty_scaled BIGINT NOT NULL CHECK (fill_qty_scaled > 0),
      fee_quote_scaled BIGINT NOT NULL CHECK (fee_quote_scaled >= 0),
      liquidity_role TEXT NOT NULL CHECK (liquidity_role IN ('maker', 'taker')),
      ts TIMESTAMPTZ NOT NULL DEFAULT NOW()
    )`,
    `CREATE INDEX IF NOT EXISTS idx_klines_1m_symbol_open ON klines_1m (symbol_id, open_time DESC)`,
    `CREATE INDEX IF NOT EXISTS idx_klines_5m_symbol_bucket ON klines_5m (symbol_id, bucket DESC)`,
    `CREATE INDEX IF NOT EXISTS idx_sim_fills_ts ON sim_fills (symbol_id, ts DESC)`,
  ];

  for (const stmt of statements) {
    await sql.query(stmt);
  }
}

async function syncAll(sql, assets) {
  // 1. Symbols
  const symbols = queryLocalDbJson(
    `SELECT json_agg(t ORDER BY symbol_id) FROM (SELECT symbol_id, symbol, base_asset, quote_asset, price_scale, qty_scale, tick_size_scaled, step_size_scaled, is_active FROM symbols) t`
  );
  for (const s of symbols) {
    await sql.query(
      `INSERT INTO symbols (symbol_id, symbol, base_asset, quote_asset, price_scale, qty_scale, tick_size_scaled, step_size_scaled, is_active)
       VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)
       ON CONFLICT (symbol_id) DO UPDATE SET symbol=EXCLUDED.symbol, is_active=EXCLUDED.is_active`,
      [s.symbol_id, s.symbol, s.base_asset, s.quote_asset, s.price_scale, s.qty_scale, s.tick_size_scaled, s.step_size_scaled, s.is_active]
    );
  }
  console.log(`Synced symbols: ${symbols.length}`);

  // 2. ingest_files
  const files = queryLocalDbJson(
    `SELECT json_agg(t ORDER BY file_id) FROM (SELECT file_id, symbol_id, dataset_type, file_name, source_url, sha256_expected, sha256_actual, checksum_verified, byte_size, csv_row_count, inserted_row_count, status, loaded_at FROM ingest_files) t`
  );
  for (const f of files) {
    await sql.query(
      `INSERT INTO ingest_files (file_id, symbol_id, dataset_type, file_name, source_url, sha256_expected, sha256_actual, checksum_verified, byte_size, csv_row_count, inserted_row_count, status, loaded_at)
       VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13)
       ON CONFLICT (file_id) DO UPDATE SET inserted_row_count=EXCLUDED.inserted_row_count, status=EXCLUDED.status, loaded_at=EXCLUDED.loaded_at`,
      [f.file_id, f.symbol_id, f.dataset_type, f.file_name, f.source_url, f.sha256_expected, f.sha256_actual, f.checksum_verified, f.byte_size, f.csv_row_count, f.inserted_row_count, f.status, f.loaded_at]
    );
  }
  console.log(`Synced ingest_files: ${files.length}`);

  // 3. klines_5m (17,280 real 2026-11 5m candles)
  const k5 = queryLocalDbJson(
    `SELECT COALESCE(json_agg(t ORDER BY symbol_id, bucket), '[]'::json) FROM (SELECT symbol_id, bucket, open_scaled, high_scaled, low_scaled, close_scaled, volume_scaled, trade_count FROM klines_5m_cagg WHERE bucket >= '2026-11-01' AND bucket < '2026-12-01') t`
  );
  for (let i = 0; i < k5.length; i += 2000) {
    const chunk = k5.slice(i, i + 2000);
    await sql.query(
      `INSERT INTO klines_5m (symbol_id, bucket, open_scaled, high_scaled, low_scaled, close_scaled, volume_scaled, trade_count)
       SELECT * FROM UNNEST($1::SMALLINT[], $2::TIMESTAMPTZ[], $3::BIGINT[], $4::BIGINT[], $5::BIGINT[], $6::BIGINT[], $7::BIGINT[], $8::BIGINT[])
       ON CONFLICT (symbol_id, bucket) DO NOTHING`,
      [
        chunk.map((r) => r.symbol_id),
        chunk.map((r) => r.bucket),
        chunk.map((r) => r.open_scaled),
        chunk.map((r) => r.high_scaled),
        chunk.map((r) => r.low_scaled),
        chunk.map((r) => r.close_scaled),
        chunk.map((r) => r.volume_scaled),
        chunk.map((r) => r.trade_count),
      ]
    );
  }
  console.log(`Synced klines_5m: ${k5.length}`);

  // 4. klines_1m (86,400 real 2026-11 1m candles)
  const k1 = queryLocalDbJson(
    `SELECT COALESCE(json_agg(t ORDER BY symbol_id, open_time), '[]'::json) FROM (SELECT symbol_id, open_time, close_time, open_scaled, high_scaled, low_scaled, close_scaled, volume_scaled, quote_volume::TEXT, trade_count, taker_buy_base_scaled, taker_buy_quote::TEXT FROM klines_1m WHERE open_time >= '2026-11-01' AND open_time < '2026-12-01') t`
  );
  for (let i = 0; i < k1.length; i += 2500) {
    const chunk = k1.slice(i, i + 2500);
    await sql.query(
      `INSERT INTO klines_1m (symbol_id, open_time, close_time, open_scaled, high_scaled, low_scaled, close_scaled, volume_scaled, quote_volume, trade_count, taker_buy_base_scaled, taker_buy_quote)
       SELECT * FROM UNNEST($1::SMALLINT[], $2::TIMESTAMPTZ[], $3::TIMESTAMPTZ[], $4::BIGINT[], $5::BIGINT[], $6::BIGINT[], $7::BIGINT[], $8::BIGINT[], $9::NUMERIC[], $10::INTEGER[], $11::BIGINT[], $12::NUMERIC[])
       ON CONFLICT (symbol_id, open_time) DO NOTHING`,
      [
        chunk.map((r) => r.symbol_id),
        chunk.map((r) => r.open_time),
        chunk.map((r) => r.close_time),
        chunk.map((r) => r.open_scaled),
        chunk.map((r) => r.high_scaled),
        chunk.map((r) => r.low_scaled),
        chunk.map((r) => r.close_scaled),
        chunk.map((r) => r.volume_scaled),
        chunk.map((r) => r.quote_volume),
        chunk.map((r) => r.trade_count),
        chunk.map((r) => r.taker_buy_base_scaled),
        chunk.map((r) => r.taker_buy_quote),
      ]
    );
  }
  console.log(`Synced klines_1m: ${k1.length}`);

  // 5. data_gaps
  const gaps = queryLocalDbJson(
    `SELECT COALESCE(json_agg(t ORDER BY gap_id), '[]'::json) FROM (SELECT gap_id, symbol_id, detected_at, recovered_at, expected_next_id, received_first_id, reason, details FROM data_gaps ORDER BY gap_id DESC LIMIT 200) t`
  );
  for (const g of gaps) {
    await sql.query(
      `INSERT INTO data_gaps (gap_id, symbol_id, detected_at, recovered_at, expected_next_id, received_first_id, reason, details)
       VALUES ($1,$2,$3,$4,$5,$6,$7,$8)
       ON CONFLICT (gap_id) DO UPDATE SET recovered_at=EXCLUDED.recovered_at`,
      [g.gap_id, g.symbol_id, g.detected_at, g.recovered_at, g.expected_next_id, g.received_first_id, g.reason, g.details]
    );
  }
  console.log(`Synced data_gaps: ${gaps.length}`);

  // 6. Latest 4 book_snapshots (top 100 levels per side so lightweight in Neon)
  const snaps = queryLocalDbJson(
    `SELECT COALESCE(json_agg(t), '[]'::json) FROM (
      SELECT DISTINCT ON (symbol_id, snapshot_kind)
        symbol_id, ts, last_update_id, snapshot_kind,
        bid_prices_scaled[1:100] AS bid_prices_scaled,
        bid_qtys_scaled[1:100] AS bid_qtys_scaled,
        ask_prices_scaled[1:100] AS ask_prices_scaled,
        ask_qtys_scaled[1:100] AS ask_qtys_scaled
      FROM book_snapshots
      WHERE snapshot_kind IN ('sync_init', 'periodic_verify')
      ORDER BY symbol_id, snapshot_kind, ts DESC
    ) t`
  );
  for (const s of snaps) {
    await sql.query(
      `INSERT INTO book_snapshots (symbol_id, ts, last_update_id, snapshot_kind, bid_prices_scaled, bid_qtys_scaled, ask_prices_scaled, ask_qtys_scaled)
       VALUES ($1,$2,$3,$4,$5,$6,$7,$8)
       ON CONFLICT (symbol_id, ts, last_update_id) DO NOTHING`,
      [s.symbol_id, s.ts, s.last_update_id, s.snapshot_kind, s.bid_prices_scaled, s.bid_qtys_scaled, s.ask_prices_scaled, s.ask_qtys_scaled]
    );
  }
  console.log(`Synced book_snapshots samples: ${snaps.length}`);

  // 7. Live ingestion telemetry snapshot
  const telemetry = queryLocalDbJson(
    `SELECT json_build_object(
      'db_size_pretty', pg_size_pretty(pg_database_size('loblab')),
      'db_bytes', pg_database_size('loblab'),
      'agg_trades_before_bytes', (SELECT before_compression_total_bytes FROM hypertable_compression_stats('agg_trades')),
      'agg_trades_compressed_bytes', (SELECT after_compression_total_bytes FROM hypertable_compression_stats('agg_trades')),
      'klines_1m_before_bytes', (SELECT before_compression_total_bytes FROM hypertable_compression_stats('klines_1m')),
      'klines_1m_compressed_bytes', (SELECT after_compression_total_bytes FROM hypertable_compression_stats('klines_1m')),
      'btc_depth_rows', (SELECT COUNT(*) FROM depth_updates WHERE symbol_id = 1),
      'eth_depth_rows', (SELECT COUNT(*) FROM depth_updates WHERE symbol_id = 2),
      'btc_trade_rows', (SELECT csv_row_count FROM ingest_files WHERE symbol_id = 1 AND dataset_type = 'aggTrades') + (SELECT COUNT(*) FROM agg_trades WHERE symbol_id = 1 AND ts >= '2026-12-01'),
      'eth_trade_rows', (SELECT csv_row_count FROM ingest_files WHERE symbol_id = 2 AND dataset_type = 'aggTrades') + (SELECT COUNT(*) FROM agg_trades WHERE symbol_id = 2 AND ts >= '2026-12-01'),
      'verify_snapshots_checked', (SELECT COUNT(*) FROM book_snapshots WHERE snapshot_kind = 'periodic_verify')
    )`
  );
  const mismatchArg = process.argv.find((a) => a.startsWith('--overlap-mismatches='));
  const overlapMismatches = mismatchArg ? Number(mismatchArg.split('=')[1]) : 0;
  if (!Number.isInteger(overlapMismatches) || overlapMismatches < 0) {
    throw new Error(`Invalid --overlap-mismatches value: ${mismatchArg}`);
  }
  await sql.query(
    `INSERT INTO ingestion_health_snapshots (
      snapshot_id, captured_at, db_size_pretty, db_bytes,
      agg_trades_before_bytes, agg_trades_compressed_bytes,
      klines_1m_before_bytes, klines_1m_compressed_bytes,
      btc_depth_rows, eth_depth_rows, btc_trade_rows, eth_trade_rows,
      verify_snapshots_checked, verify_overlap_mismatches,
      host_cpu_name, host_gpu_name
    ) VALUES (1, NOW(), $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, 'Intel(R) Core(TM) i7-14650HX (16C/24T)', 'NVIDIA GeForce RTX 5060 Laptop GPU (8151 MiB)')
    ON CONFLICT (snapshot_id) DO UPDATE SET
      captured_at = NOW(),
      db_size_pretty = EXCLUDED.db_size_pretty,
      db_bytes = EXCLUDED.db_bytes,
      agg_trades_before_bytes = EXCLUDED.agg_trades_before_bytes,
      agg_trades_compressed_bytes = EXCLUDED.agg_trades_compressed_bytes,
      klines_1m_before_bytes = EXCLUDED.klines_1m_before_bytes,
      klines_1m_compressed_bytes = EXCLUDED.klines_1m_compressed_bytes,
      btc_depth_rows = EXCLUDED.btc_depth_rows,
      eth_depth_rows = EXCLUDED.eth_depth_rows,
      btc_trade_rows = EXCLUDED.btc_trade_rows,
      eth_trade_rows = EXCLUDED.eth_trade_rows,
      verify_snapshots_checked = EXCLUDED.verify_snapshots_checked,
      verify_overlap_mismatches = EXCLUDED.verify_overlap_mismatches`,
    [
      telemetry.db_size_pretty,
      telemetry.db_bytes,
      telemetry.agg_trades_before_bytes,
      telemetry.agg_trades_compressed_bytes,
      telemetry.klines_1m_before_bytes,
      telemetry.klines_1m_compressed_bytes,
      telemetry.btc_depth_rows,
      telemetry.eth_depth_rows,
      telemetry.btc_trade_rows,
      telemetry.eth_trade_rows,
      telemetry.verify_snapshots_checked,
      overlapMismatches,
    ]
  );

  // 8. Measured 0005 EXPLAIN (ANALYZE, BUFFERS) benchmarks
  const benchmarks = [
    {
      id: 1,
      query_name: 'Trade-ID Point Lookup (56.46M rows, no timestamp predicate)',
      sql_preview: 'SELECT agg_trade_id, ts, price_scaled, qty_scaled, is_buyer_maker FROM agg_trades WHERE symbol_id = 1 AND agg_trade_id = 4118713051',
      index_name: 'idx_agg_trades_symbol_agg_id (symbol_id, agg_trade_id)',
      index_size: '1713 MB (uncompressed)',
      before_ms: 96662.072,
      after_ms: 39.586,
      before_buffers: 304923,
      after_buffers: 99,
      rows_removed_before: 396750,
      speedup_x: 2441.8,
    },
    {
      id: 2,
      query_name: '7-Day Whale/Block Trade Scan (qty >= 10.0 BTC, DESC LIMIT 20)',
      sql_preview: "SELECT ts, agg_trade_id, price_scaled, qty_scaled FROM agg_trades WHERE symbol_id = 1 AND ts >= '2026-11-10' AND ts < '2026-11-17' AND qty_scaled >= 1000000000 ORDER BY ts DESC LIMIT 20",
      index_name: 'idx_agg_trades_whale_qty partial covering INCLUDE (agg_trade_id, price_scaled)',
      index_size: '8032 kB',
      before_ms: 22902.007,
      after_ms: 6.604,
      before_buffers: 533996,
      after_buffers: 11,
      rows_removed_before: 4250407,
      speedup_x: 3467.9,
    },
  ];
  for (const b of benchmarks) {
    await sql.query(
      `INSERT INTO db_benchmarks (benchmark_id, query_name, sql_preview, index_name, index_size, before_ms, after_ms, before_buffers, after_buffers, rows_removed_before, speedup_x)
       VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)
       ON CONFLICT (benchmark_id) DO UPDATE SET after_ms=EXCLUDED.after_ms, speedup_x=EXCLUDED.speedup_x`,
      [b.id, b.query_name, b.sql_preview, b.index_name, b.index_size, b.before_ms, b.after_ms, b.before_buffers, b.after_buffers, b.rows_removed_before, b.speedup_x]
    );
  }

  // 9. Uploaded Blob assets
  for (const a of assets) {
    await sql.query(
      `INSERT INTO media_assets (slug, title, category, blob_url, source_origin, license, alt_text, width, height, byte_size)
       VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)
       ON CONFLICT (slug) DO UPDATE SET blob_url=EXCLUDED.blob_url, byte_size=EXCLUDED.byte_size, uploaded_at=NOW()`,
      [a.slug, a.title, a.category, a.blobUrl, a.sourceOrigin, a.license, a.altText, a.width, a.height, a.byteSize]
    );
  }
  console.log(`Synced media_assets: ${assets.length}`);
}

async function main() {
  loadEnvFile(ENV_LOCAL_PATH);
  if (!process.env.BLOB_READ_WRITE_TOKEN) throw new Error('Missing BLOB_READ_WRITE_TOKEN');
  if (!process.env.DATABASE_URL) throw new Error('Missing DATABASE_URL');

  const assets = await uploadAssets();
  const sql = neon(process.env.DATABASE_URL);
  await ensureNeonSchema(sql);
  await syncAll(sql, assets);
  console.log('Cloud sync completed successfully.');
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
