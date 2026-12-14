import { NextResponse } from 'next/server';
import { metric } from '@vercel/functions';
import { getLiveBinanceSnapshot, normalizeSymbol } from '@/lib/binance-live';

export const dynamic = 'force-dynamic';

export async function GET(req: Request) {
  const startedAt = performance.now();
  const { searchParams } = new URL(req.url);
  const symbol = normalizeSymbol(searchParams.get('symbol'));

  try {
    const data = await getLiveBinanceSnapshot(symbol);
    metric('loblab.market.requests', 1, { symbol, outcome: 'success' });
    metric('loblab.market.fetch_ms', Math.round(performance.now() - startedAt), { symbol });
    return NextResponse.json(data, {
      headers: { 'Cache-Control': 'no-store' },
    });
  } catch (err) {
    const message = err instanceof Error ? err.message : 'Failed to fetch live Binance book';
    metric('loblab.market.requests', 1, { symbol, outcome: 'error' });
    return NextResponse.json({ error: message, symbol }, { status: 503 });
  }
}
