import {
  computeMicrostructure,
  parseScaled1e8,
  type BookLevel,
  type MicrostructureMetrics,
} from './fixed';

export type SupportedSymbol = 'BTCUSDT' | 'ETHUSDT';

export interface LiveTradeItem {
  id: number;
  price: number;
  qty: number;
  timeMs: number;
  isBuyerMaker: boolean;
}

export interface LiveMarketSnapshot {
  symbol: SupportedSymbol;
  fetchedAt: string;
  lastUpdateId: number;
  bids: BookLevel[];
  asks: BookLevel[];
  metrics: MicrostructureMetrics | null;
  ticker24h: {
    lastPrice: number;
    priceChangePercent: number;
    highPrice: number;
    lowPrice: number;
    volume: number;
    quoteVolume: number;
  };
  recentTrades: LiveTradeItem[];
  rateLimitedUntilMs: number | null;
}

const BINANCE_REST_BASE = 'https://data-api.binance.vision/api/v3';
const CACHE_TTL_MS = 2_000;

const cache = new Map<SupportedSymbol, { expiresAt: number; data: LiveMarketSnapshot }>();
let globalRateLimitUntilMs = 0;

export function normalizeSymbol(raw: string | null | undefined): SupportedSymbol {
  return raw?.toUpperCase() === 'ETHUSDT' ? 'ETHUSDT' : 'BTCUSDT';
}

function parseBookSide(rawLevels: [string, string][]): BookLevel[] {
  let cum = 0;
  const levels: BookLevel[] = [];
  for (const [priceStr, qtyStr] of rawLevels) {
    const qty = Number(qtyStr);
    if (!Number.isFinite(qty) || qty <= 0) continue;
    const price = Number(priceStr);
    cum += qty;
    levels.push({
      priceScaled: parseScaled1e8(priceStr).toString(),
      qtyScaled: parseScaled1e8(qtyStr).toString(),
      price,
      qty,
      cumulativeQty: cum,
    });
  }
  return levels;
}

async function fetchJsonWithRateGuard<T>(url: string): Promise<T> {
  if (Date.now() < globalRateLimitUntilMs) {
    throw new Error(`Binance REST cooldown active until ${new Date(globalRateLimitUntilMs).toISOString()}`);
  }
  const resp = await fetch(url, {
    headers: { 'User-Agent': 'LOBLab-Vercel/0.1' },
    cache: 'no-store',
    signal: AbortSignal.timeout(8_000),
  });
  if (resp.status === 429 || resp.status === 418) {
    const retrySec = Number(resp.headers.get('retry-after') ?? (resp.status === 418 ? '300' : '60'));
    const cooldownMs = Math.max(30, Number.isFinite(retrySec) ? retrySec : 60) * 1_000;
    globalRateLimitUntilMs = Math.max(globalRateLimitUntilMs, Date.now() + cooldownMs);
    throw new Error(`Binance REST HTTP ${resp.status} rate limit; backing off ${cooldownMs / 1000}s`);
  }
  if (!resp.ok) {
    throw new Error(`Binance REST HTTP ${resp.status} on ${url}`);
  }
  return (await resp.json()) as T;
}

interface RawDepth {
  lastUpdateId: number;
  bids: [string, string][];
  asks: [string, string][];
}

interface RawTicker {
  lastPrice: string;
  priceChangePercent: string;
  highPrice: string;
  lowPrice: string;
  volume: string;
  quoteVolume: string;
}

interface RawAggTrade {
  a: number;
  p: string;
  q: string;
  T: number;
  m: boolean;
}

export async function getLiveBinanceSnapshot(symbol: SupportedSymbol): Promise<LiveMarketSnapshot> {
  const now = Date.now();
  const hit = cache.get(symbol);
  if (hit && hit.expiresAt > now) {
    return hit.data;
  }

  const [depth, ticker, aggTrades] = await Promise.all([
    fetchJsonWithRateGuard<RawDepth>(`${BINANCE_REST_BASE}/depth?symbol=${symbol}&limit=50`),
    fetchJsonWithRateGuard<RawTicker>(`${BINANCE_REST_BASE}/ticker/24hr?symbol=${symbol}`),
    fetchJsonWithRateGuard<RawAggTrade[]>(`${BINANCE_REST_BASE}/aggTrades?symbol=${symbol}&limit=30`),
  ]);

  const bids = parseBookSide(depth.bids);
  const asks = parseBookSide(depth.asks);
  const data: LiveMarketSnapshot = {
    symbol,
    fetchedAt: new Date().toISOString(),
    lastUpdateId: depth.lastUpdateId,
    bids,
    asks,
    metrics: computeMicrostructure(bids, asks),
    ticker24h: {
      lastPrice: Number(ticker.lastPrice),
      priceChangePercent: Number(ticker.priceChangePercent),
      highPrice: Number(ticker.highPrice),
      lowPrice: Number(ticker.lowPrice),
      volume: Number(ticker.volume),
      quoteVolume: Number(ticker.quoteVolume),
    },
    recentTrades: aggTrades
      .slice()
      .reverse()
      .map((t) => ({
        id: t.a,
        price: Number(t.p),
        qty: Number(t.q),
        timeMs: t.T,
        isBuyerMaker: t.m,
      })),
    rateLimitedUntilMs: globalRateLimitUntilMs > now ? globalRateLimitUntilMs : null,
  };

  cache.set(symbol, { expiresAt: now + CACHE_TTL_MS, data });
  return data;
}
