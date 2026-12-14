import { NextResponse } from 'next/server';
import { metric } from '@vercel/functions';
import { getSql, hasDatabaseUrl } from '@/lib/db';
import { normalizeSymbol } from '@/lib/binance-live';

export const dynamic = 'force-dynamic';

export async function GET(req: Request) {
  if (!hasDatabaseUrl()) {
    return NextResponse.json({ error: 'DATABASE_URL not configured' }, { status: 503 });
  }
  const startedAt = performance.now();
  const { searchParams } = new URL(req.url);
  const symbol = normalizeSymbol(searchParams.get('symbol'));
  const interval = searchParams.get('interval') === '1m' ? '1m' : '5m';
  const day = searchParams.get('day') ?? '2026-11-15';
  const limitRaw = Number(searchParams.get('limit') ?? (interval === '1m' ? '360' : '288'));
  const limit = Math.min(720, Math.max(24, Number.isFinite(limitRaw) ? Math.floor(limitRaw) : 288));

  if (!/^2026-11-(0[1-9]|[12]\d|30)$/.test(day)) {
    return NextResponse.json(
      { error: 'Historical replay currently spans verified archive 2026-11-01 to 2026-11-30.' },
      { status: 400 }
    );
  }

  const symbolId = symbol === 'ETHUSDT' ? 2 : 1;
  const startIso = `${day}T00:00:00Z`;
  const sql = getSql();

  try {
    const [candles, snapshots] = await Promise.all([
      interval === '1m'
        ? sql`
            SELECT open_time AS ts,
                   open_scaled::TEXT,
                   high_scaled::TEXT,
                   low_scaled::TEXT,
                   close_scaled::TEXT,
                   volume_scaled::TEXT,
                   taker_buy_base_scaled::TEXT,
                   trade_count
            FROM klines_1m
            WHERE symbol_id = ${symbolId}
              AND open_time >= ${startIso}::TIMESTAMPTZ
            ORDER BY open_time ASC
            LIMIT ${limit}
          `
        : sql`
            SELECT bucket AS ts,
                   open_scaled::TEXT,
                   high_scaled::TEXT,
                   low_scaled::TEXT,
                   close_scaled::TEXT,
                   volume_scaled::TEXT,
                   0::TEXT AS taker_buy_base_scaled,
                   trade_count::INT
            FROM klines_5m
            WHERE symbol_id = ${symbolId}
              AND bucket >= ${startIso}::TIMESTAMPTZ
            ORDER BY bucket ASC
            LIMIT ${limit}
          `,
      sql`
        SELECT ts, last_update_id::TEXT, snapshot_kind,
               bid_prices_scaled[1:15]::TEXT[] AS bid_prices_scaled,
               bid_qtys_scaled[1:15]::TEXT[] AS bid_qtys_scaled,
               ask_prices_scaled[1:15]::TEXT[] AS ask_prices_scaled,
               ask_qtys_scaled[1:15]::TEXT[] AS ask_qtys_scaled
        FROM book_snapshots
        WHERE symbol_id = ${symbolId}
        ORDER BY ts DESC
        LIMIT 2
      `,
    ]);

    metric('loblab.replay.requests', 1, { symbol, interval, outcome: 'success' });
    metric('loblab.replay.query_ms', Math.round(performance.now() - startedAt), { interval });

    return NextResponse.json(
      { symbol, interval, day, candles, snapshots },
      { headers: { 'Cache-Control': 'no-store' } }
    );
  } catch (err) {
    metric('loblab.replay.requests', 1, { symbol, interval, outcome: 'error' });
    return NextResponse.json(
      { error: err instanceof Error ? err.message : 'Replay query failed' },
      { status: 500 }
    );
  }
}
