export const SCALE_1E8 = 100_000_000n;

export interface BookLevel {
  priceScaled: string;
  qtyScaled: string;
  price: number;
  qty: number;
  cumulativeQty: number;
}

export interface MicrostructureMetrics {
  bestBid: number;
  bestAsk: number;
  midPrice: number;
  spread: number;
  spreadBps: number;
  microprice: number;
  obiL1: number;
  obiL3: number;
  obiL5: number;
  obiL10: number;
}

export interface SimFillResult {
  fillPriceScaled: string;
  fillQtyScaled: string;
  feeQuoteScaled: string;
  liquidityRole: 'maker' | 'taker';
}

export interface SimMatchOutcome {
  status: 'open' | 'partial' | 'filled' | 'cancelled' | 'rejected';
  filledQtyScaled: string;
  avgFillPrice: number | null;
  totalFeeQuote: number;
  fills: SimFillResult[];
  reason?: string;
}

/**
 * Parses a decimal string strictly into fixed-point 1e-8 BigInt units without IEEE-754 float drift.
 */
export function parseScaled1e8(input: string): bigint {
  const trimmed = input.trim();
  if (!/^\d+(\.\d+)?$/.test(trimmed)) {
    throw new Error(`Invalid unsigned fixed-point decimal: ${input}`);
  }
  const [whole, fracRaw = ''] = trimmed.split('.');
  if (fracRaw.length > 8) {
    throw new Error(`Precision exceeds 8 decimals: ${input}`);
  }
  const fracPadded = fracRaw.padEnd(8, '0');
  return BigInt(whole) * SCALE_1E8 + BigInt(fracPadded);
}

/**
 * Formats a 1e-8 scaled BigInt/string integer into a clean fixed-decimal string.
 */
export function formatScaled1e8(value: bigint | string | number, decimals = 2): string {
  const raw = typeof value === 'bigint' ? value : BigInt(String(value));
  const negative = raw < 0n;
  const abs = negative ? -raw : raw;
  const whole = abs / SCALE_1E8;
  const frac = (abs % SCALE_1E8).toString().padStart(8, '0').slice(0, Math.min(8, Math.max(0, decimals)));
  const sign = negative ? '-' : '';
  return decimals > 0 ? `${sign}${whole.toString()}.${frac}` : `${sign}${whole.toString()}`;
}

export function scaledToNumber(value: bigint | string | number): number {
  const raw = typeof value === 'bigint' ? value : BigInt(String(value));
  const whole = Number(raw / SCALE_1E8);
  const frac = Number(raw % SCALE_1E8) / 1e8;
  return whole + frac;
}

function sumTopLevels(levels: BookLevel[], count: number): number {
  let acc = 0;
  const lim = Math.min(count, levels.length);
  for (let i = 0; i < lim; i += 1) {
    acc += levels[i].qty;
  }
  return acc;
}

function obiAtDepth(bids: BookLevel[], asks: BookLevel[], depth: number): number {
  const b = sumTopLevels(bids, depth);
  const a = sumTopLevels(asks, depth);
  const total = b + a;
  return total > 0 ? (b - a) / total : 0;
}

/**
 * Computes exact spread, mid, microprice, and L1/L3/L5/L10 order book imbalance from live L2 levels.
 */
export function computeMicrostructure(bids: BookLevel[], asks: BookLevel[]): MicrostructureMetrics | null {
  if (bids.length === 0 || asks.length === 0) return null;
  const bestBid = bids[0].price;
  const bestAsk = asks[0].price;
  const midPrice = (bestBid + bestAsk) / 2;
  const spread = Math.max(0, bestAsk - bestBid);
  const spreadBps = midPrice > 0 ? (spread / midPrice) * 10_000 : 0;
  const bq = bids[0].qty;
  const aq = asks[0].qty;
  const microprice = bq + aq > 0 ? (bestBid * aq + bestAsk * bq) / (bq + aq) : midPrice;

  return {
    bestBid,
    bestAsk,
    midPrice,
    spread,
    spreadBps,
    microprice,
    obiL1: obiAtDepth(bids, asks, 1),
    obiL3: obiAtDepth(bids, asks, 3),
    obiL5: obiAtDepth(bids, asks, 5),
    obiL10: obiAtDepth(bids, asks, 10),
  };
}

/**
 * Simulates matching a paper order against live Binance L2 levels with exact BigInt accounting
 * for Limit, Market, IOC, and FOK execution semantics before atomic Neon Postgres persistence.
 */
export function simulateOrderAgainstBook(params: {
  side: 'buy' | 'sell';
  orderType: 'limit' | 'market' | 'ioc' | 'fok';
  qtyScaled: bigint;
  limitPriceScaled: bigint | null;
  feeBps: number;
  bids: BookLevel[];
  asks: BookLevel[];
}): SimMatchOutcome {
  const { side, orderType, qtyScaled, limitPriceScaled, feeBps, bids, asks } = params;
  if (qtyScaled <= 0n) {
    return {
      status: 'rejected',
      filledQtyScaled: '0',
      avgFillPrice: null,
      totalFeeQuote: 0,
      fills: [],
      reason: 'Order quantity must be positive.',
    };
  }
  if (orderType !== 'market' && (!limitPriceScaled || limitPriceScaled <= 0n)) {
    return {
      status: 'rejected',
      filledQtyScaled: '0',
      avgFillPrice: null,
      totalFeeQuote: 0,
      fills: [],
      reason: 'Limit price must be provided and positive for limit/IOC/FOK orders.',
    };
  }

  const contraBook = side === 'buy' ? asks : bids;
  if (contraBook.length === 0) {
    if (orderType === 'limit') {
      return {
        status: 'open',
        filledQtyScaled: '0',
        avgFillPrice: null,
        totalFeeQuote: 0,
        fills: [],
      };
    }
    return {
      status: 'rejected',
      filledQtyScaled: '0',
      avgFillPrice: null,
      totalFeeQuote: 0,
      fills: [],
      reason: 'No contra-side liquidity in live L2 book.',
    };
  }

  const feeNumerator = BigInt(Math.round(feeBps * 100)); // bps * 100 = 1e-6 ratio
  const fills: SimFillResult[] = [];
  let remaining = qtyScaled;
  let filledTotal = 0n;
  let notional1e16 = 0n;
  let totalFeeScaled = 0n;

  for (const level of contraBook) {
    if (remaining <= 0n) break;
    const lvlPrice = BigInt(level.priceScaled);
    const lvlQty = BigInt(level.qtyScaled);
    if (lvlQty <= 0n) continue;

    if (orderType !== 'market' && limitPriceScaled !== null) {
      if (side === 'buy' && lvlPrice > limitPriceScaled) break;
      if (side === 'sell' && lvlPrice < limitPriceScaled) break;
    }

    const take = remaining < lvlQty ? remaining : lvlQty;
    const fillNotional1e16 = lvlPrice * take;
    // feeQuote is scaled by 1e8: fillNotional1e16 (1e16) * feeNumerator (bps * 100 = ratio * 1e6) / 1e14 = quote * 1e8
    const feeQuote = (fillNotional1e16 * feeNumerator) / 100_000_000_000_000n;

    fills.push({
      fillPriceScaled: lvlPrice.toString(),
      fillQtyScaled: take.toString(),
      feeQuoteScaled: feeQuote.toString(),
      liquidityRole: 'taker',
    });

    remaining -= take;
    filledTotal += take;
    notional1e16 += fillNotional1e16;
    totalFeeScaled += feeQuote;
  }

  if (orderType === 'fok' && remaining > 0n) {
    return {
      status: 'rejected',
      filledQtyScaled: '0',
      avgFillPrice: null,
      totalFeeQuote: 0,
      fills: [],
      reason: 'FOK order could not be 100% filled at or better than limit price across visible L2 levels.',
    };
  }

  if (orderType === 'market' && filledTotal === 0n) {
    return {
      status: 'rejected',
      filledQtyScaled: '0',
      avgFillPrice: null,
      totalFeeQuote: 0,
      fills: [],
      reason: 'Insufficient visible book depth for market order.',
    };
  }

  if (orderType === 'ioc' && filledTotal === 0n) {
    return {
      status: 'cancelled',
      filledQtyScaled: '0',
      avgFillPrice: null,
      totalFeeQuote: 0,
      fills: [],
      reason: 'IOC order cancelled with 0 marketable quantity at limit price.',
    };
  }

  let status: SimMatchOutcome['status'];
  if (remaining === 0n) {
    status = 'filled';
  } else if (orderType === 'ioc') {
    status = 'cancelled';
  } else if (filledTotal > 0n) {
    status = 'partial';
  } else {
    status = 'open';
  }

  const avgFillPrice =
    filledTotal > 0n ? Number(notional1e16 / filledTotal) / 1e8 : null;

  return {
    status,
    filledQtyScaled: filledTotal.toString(),
    avgFillPrice,
    totalFeeQuote: scaledToNumber(totalFeeScaled),
    fills,
  };
}
