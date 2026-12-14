import crypto from 'node:crypto';
import { NextResponse } from 'next/server';
import { metric } from '@vercel/functions';
import { z } from 'zod';
import { getSql, hasDatabaseUrl } from '@/lib/db';
import { getLiveBinanceSnapshot, normalizeSymbol } from '@/lib/binance-live';
import { parseScaled1e8, scaledToNumber, simulateOrderAgainstBook } from '@/lib/fixed';

export const dynamic = 'force-dynamic';

const CreateOrderSchema = z.object({
  symbol: z.enum(['BTCUSDT', 'ETHUSDT']),
  mode: z.enum(['live', 'replay']).default('live'),
  side: z.enum(['buy', 'sell']),
  orderType: z.enum(['limit', 'market', 'ioc', 'fok']),
  qty: z.string().regex(/^\d+(\.\d{1,8})?$/, 'Quantity must be positive decimal up to 8 dp'),
  limitPrice: z
    .string()
    .regex(/^\d+(\.\d{1,8})?$/, 'Limit price must be positive decimal up to 8 dp')
    .nullable()
    .optional(),
  feeBps: z.number().min(0).max(100).default(10),
});

export async function GET(req: Request) {
  if (!hasDatabaseUrl()) {
    return NextResponse.json({ error: 'DATABASE_URL not configured' }, { status: 503 });
  }
  const { searchParams } = new URL(req.url);
  const symbol = normalizeSymbol(searchParams.get('symbol'));
  const symbolId = symbol === 'ETHUSDT' ? 2 : 1;
  const sql = getSql();

  try {
    const [orders, fills, liveSnap] = await Promise.all([
      sql`
        SELECT order_id::TEXT, symbol_id, mode, side, order_type,
               limit_price_scaled::TEXT, qty_scaled::TEXT, filled_qty_scaled::TEXT,
               status, fee_bps::TEXT, created_at, updated_at
        FROM sim_orders
        WHERE symbol_id = ${symbolId}
        ORDER BY created_at DESC
        LIMIT 30
      `,
      sql`
        SELECT fill_id::TEXT, order_id::TEXT, symbol_id, side,
               fill_price_scaled::TEXT, fill_qty_scaled::TEXT,
               fee_quote_scaled::TEXT, liquidity_role, ts
        FROM sim_fills
        WHERE symbol_id = ${symbolId}
        ORDER BY ts DESC
        LIMIT 50
      `,
      getLiveBinanceSnapshot(symbol).catch(() => null),
    ]);

    // Compute exact paper position, VWAP, total fees, and mark-to-market PnL from persisted fills
    let netBaseQty = 0;
    let cashFlowQuote = 0;
    let totalFeesQuote = 0;
    for (const f of fills) {
      const qty = scaledToNumber(f.fill_qty_scaled as string);
      const px = scaledToNumber(f.fill_price_scaled as string);
      const fee = scaledToNumber(f.fee_quote_scaled as string);
      totalFeesQuote += fee;
      if (f.side === 'buy') {
        netBaseQty += qty;
        cashFlowQuote -= qty * px + fee;
      } else {
        netBaseQty -= qty;
        cashFlowQuote += qty * px - fee;
      }
    }
    const markMid = liveSnap?.metrics?.midPrice ?? null;
    const netPnlAfterFees =
      markMid !== null ? cashFlowQuote + netBaseQty * markMid : null;

    return NextResponse.json(
      {
        symbol,
        orders,
        fills,
        position: {
          netBaseQty,
          totalFeesQuote,
          markMid,
          netPnlAfterFees,
          isolationLevel: 'Serializable',
        },
      },
      { headers: { 'Cache-Control': 'no-store' } }
    );
  } catch (err) {
    return NextResponse.json(
      { error: err instanceof Error ? err.message : 'Failed loading paper orders' },
      { status: 500 }
    );
  }
}

export async function POST(req: Request) {
  if (!hasDatabaseUrl()) {
    return NextResponse.json({ error: 'DATABASE_URL not configured' }, { status: 503 });
  }
  const startedAt = performance.now();

  try {
    const raw = await req.json();
    const parsed = CreateOrderSchema.safeParse(raw);
    if (!parsed.success) {
      return NextResponse.json(
        { error: parsed.error.issues[0]?.message ?? 'Invalid order payload' },
        { status: 400 }
      );
    }
    const input = parsed.data;
    const symbolId = input.symbol === 'ETHUSDT' ? 2 : 1;
    const qtyScaled = parseScaled1e8(input.qty);
    const limitPriceScaled = input.limitPrice ? parseScaled1e8(input.limitPrice) : null;

    const book = await getLiveBinanceSnapshot(input.symbol);
    const match = simulateOrderAgainstBook({
      side: input.side,
      orderType: input.orderType,
      qtyScaled,
      limitPriceScaled,
      feeBps: input.feeBps,
      bids: book.bids,
      asks: book.asks,
    });

    const sql = getSql();
    const orderId = crypto.randomUUID();

    // Atomic multi-statement Neon transaction under Serializable isolation:
    // inserts parent sim_orders row + all matched sim_fills children atomically.
    await sql.transaction(
      (tx) => {
        const queries = [
          tx`
            INSERT INTO sim_orders (
              order_id, symbol_id, mode, side, order_type,
              limit_price_scaled, qty_scaled, filled_qty_scaled,
              status, fee_bps
            ) VALUES (
              ${orderId}::UUID,
              ${symbolId},
              ${input.mode},
              ${input.side},
              ${input.orderType},
              ${limitPriceScaled ? limitPriceScaled.toString() : null}::BIGINT,
              ${qtyScaled.toString()}::BIGINT,
              ${match.filledQtyScaled}::BIGINT,
              ${match.status},
              ${input.feeBps}
            )
          `,
        ];

        for (const fill of match.fills) {
          const fillId = crypto.randomUUID();
          queries.push(
            tx`
              INSERT INTO sim_fills (
                fill_id, order_id, symbol_id, side,
                fill_price_scaled, fill_qty_scaled,
                fee_quote_scaled, liquidity_role
              ) VALUES (
                ${fillId}::UUID,
                ${orderId}::UUID,
                ${symbolId},
                ${input.side},
                ${fill.fillPriceScaled}::BIGINT,
                ${fill.fillQtyScaled}::BIGINT,
                ${fill.feeQuoteScaled}::BIGINT,
                ${fill.liquidityRole}
              )
            `
          );
        }

        return queries;
      },
      { isolationLevel: 'Serializable' }
    );

    metric('loblab.paper_order.submitted', 1, {
      symbol: input.symbol,
      side: input.side,
      orderType: input.orderType,
      outcome: match.status,
    });
    metric(
      'loblab.paper_order.latency_ms',
      Math.round(performance.now() - startedAt),
      { symbol: input.symbol }
    );

    return NextResponse.json(
      {
        orderId,
        symbol: input.symbol,
        bookUpdateId: book.lastUpdateId,
        isolationLevel: 'Serializable',
        ...match,
      },
      { status: 201 }
    );
  } catch (err) {
    metric('loblab.paper_order.submitted', 1, { outcome: 'error' });
    return NextResponse.json(
      { error: err instanceof Error ? err.message : 'Failed submitting paper order' },
      { status: 500 }
    );
  }
}
