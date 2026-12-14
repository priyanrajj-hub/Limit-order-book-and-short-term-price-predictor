'use client';

import Image from 'next/image';
import { useCallback, useEffect, useState } from 'react';
import { CheckCircle2, Lock, ShieldAlert, XCircle } from 'lucide-react';
import { BLOB_ASSETS } from '@/lib/assets';
import { formatScaled1e8, parseScaled1e8, simulateOrderAgainstBook } from '@/lib/fixed';
import type { LiveMarketSnapshot, SupportedSymbol } from '@/lib/binance-live';

interface OrdersResponse {
  symbol: SupportedSymbol;
  orders: Array<{
    order_id: string;
    side: 'buy' | 'sell';
    order_type: 'limit' | 'market' | 'ioc' | 'fok';
    limit_price_scaled: string | null;
    qty_scaled: string;
    filled_qty_scaled: string;
    status: string;
    fee_bps: string;
    created_at: string;
  }>;
  fills: Array<{
    fill_id: string;
    order_id: string;
    side: 'buy' | 'sell';
    fill_price_scaled: string;
    fill_qty_scaled: string;
    fee_quote_scaled: string;
    liquidity_role: string;
    ts: string;
  }>;
  position: {
    netBaseQty: number;
    totalFeesQuote: number;
    markMid: number | null;
    netPnlAfterFees: number | null;
    isolationLevel: string;
  };
}

export default function PaperTradePage() {
  const [symbol, setSymbol] = useState<SupportedSymbol>('BTCUSDT');
  const [side, setSide] = useState<'buy' | 'sell'>('buy');
  const [orderType, setOrderType] = useState<'limit' | 'market' | 'ioc' | 'fok'>('limit');
  const [qty, setQty] = useState('0.05');
  const [limitPrice, setLimitPrice] = useState('');
  const [feeBps, setFeeBps] = useState('10');

  const [market, setMarket] = useState<LiveMarketSnapshot | null>(null);
  const [ledger, setLedger] = useState<OrdersResponse | null>(null);
  const [submitting, setSubmitting] = useState(false);
  const [banner, setBanner] = useState<{ kind: 'ok' | 'err'; text: string } | null>(null);

  const loadData = useCallback(async (sym: SupportedSymbol) => {
    const [mRes, oRes] = await Promise.all([
      fetch(`/api/market?symbol=${sym}`, { cache: 'no-store' }),
      fetch(`/api/orders?symbol=${sym}`, { cache: 'no-store' }),
    ]);
    if (mRes.ok) {
      const mData = (await mRes.json()) as LiveMarketSnapshot;
      setMarket(mData);
      setLimitPrice((prev) =>
        prev ? prev : mData.metrics ? mData.metrics.bestAsk.toFixed(2) : ''
      );
    }
    if (oRes.ok) {
      setLedger((await oRes.json()) as OrdersResponse);
    }
  }, []);

  useEffect(() => {
    let cancelled = false;
    Promise.all([
      fetch(`/api/market?symbol=${symbol}`, { cache: 'no-store' }),
      fetch(`/api/orders?symbol=${symbol}`, { cache: 'no-store' }),
    ])
      .then(async ([mRes, oRes]) => {
        if (cancelled) return;
        if (mRes.ok) {
          const mData = (await mRes.json()) as LiveMarketSnapshot;
          setMarket(mData);
          setLimitPrice((prev) =>
            prev ? prev : mData.metrics ? mData.metrics.bestAsk.toFixed(2) : ''
          );
        }
        if (oRes.ok) {
          setLedger((await oRes.json()) as OrdersResponse);
        }
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [symbol]);

  const preview = (() => {
    if (!market) return null;
    try {
      const qScaled = parseScaled1e8(qty);
      const limScaled =
        orderType === 'market' || !limitPrice ? null : parseScaled1e8(limitPrice);
      return simulateOrderAgainstBook({
        side,
        orderType,
        qtyScaled: qScaled,
        limitPriceScaled: limScaled,
        feeBps: Number(feeBps) || 0,
        bids: market.bids,
        asks: market.asks,
      });
    } catch {
      return null;
    }
  })();

  async function handleSubmit(e: React.FormEvent) {
    e.preventDefault();
    setSubmitting(true);
    setBanner(null);
    try {
      const res = await fetch('/api/orders', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          symbol,
          mode: 'live',
          side,
          orderType,
          qty,
          limitPrice: orderType === 'market' ? null : limitPrice || null,
          feeBps: Number(feeBps) || 10,
        }),
      });
      const data = await res.json();
      if (!res.ok) throw new Error(data.error ?? `HTTP ${res.status}`);
      setBanner({
        kind: 'ok',
        text: `Order ${data.orderId.slice(0, 8)} committed (${data.status}, ${data.fills.length} fills) under Neon ${data.isolationLevel} isolation at book u=${data.bookUpdateId}.`,
      });
      await loadData(symbol);
    } catch (err) {
      setBanner({
        kind: 'err',
        text: err instanceof Error ? err.message : 'Order submission failed',
      });
    } finally {
      setSubmitting(false);
    }
  }

  async function handleCancel(orderId: string) {
    const res = await fetch(`/api/orders/${orderId}`, { method: 'PATCH' });
    if (res.ok) {
      await loadData(symbol);
    }
  }

  return (
    <div className="space-y-5">
      <div className="flex flex-wrap items-center justify-between gap-3 rounded-2xl border border-amber-500/25 bg-amber-500/5 px-4 py-3 text-xs text-amber-200">
        <div className="flex items-center gap-2">
          <ShieldAlert className="h-4 w-4 shrink-0 text-amber-400" />
          <span>
            <strong>Paper Trading Simulation Only:</strong> No real exchange orders or
            API keys. Orders match against live Binance L2 depth and commit atomically into
            Neon Postgres (`sim_orders` + `sim_fills`).
          </span>
        </div>
        <span className="inline-flex items-center gap-1 rounded border border-cyan-500/30 bg-cyan-500/10 px-2 py-0.5 font-mono text-[10px] text-cyan-200">
          <Lock className="h-3 w-3" /> ISOLATION: SERIALIZABLE
        </span>
      </div>

      {banner && (
        <div
          className={`flex items-center gap-2 rounded-xl border p-3 text-xs ${
            banner.kind === 'ok'
              ? 'border-emerald-500/35 bg-emerald-500/10 text-emerald-200'
              : 'border-rose-500/35 bg-rose-500/10 text-rose-200'
          }`}
        >
          {banner.kind === 'ok' ? (
            <CheckCircle2 className="h-4 w-4 shrink-0 text-emerald-400" />
          ) : (
            <XCircle className="h-4 w-4 shrink-0 text-rose-400" />
          )}
          <span>{banner.text}</span>
        </div>
      )}

      <div className="grid gap-5 lg:grid-cols-12">
        {/* Order Ticket */}
        <form
          onSubmit={handleSubmit}
          className="space-y-4 rounded-2xl border border-white/10 bg-[#0b101b] p-5 lg:col-span-4"
        >
          <div className="flex items-center justify-between">
            <h1 className="text-base font-semibold text-white">Paper Order Ticket</h1>
            <div className="flex gap-1.5">
              {(['BTCUSDT', 'ETHUSDT'] as SupportedSymbol[]).map((sym) => (
                <button
                  key={sym}
                  type="button"
                  onClick={() => {
                    setLimitPrice('');
                    setSymbol(sym);
                  }}
                  className={`inline-flex items-center gap-1 rounded-lg border px-2.5 py-1 text-xs font-medium ${
                    symbol === sym
                      ? 'border-cyan-400/50 bg-cyan-500/15 text-white'
                      : 'border-white/10 bg-[#070b12] text-slate-400'
                  }`}
                >
                  <Image
                    src={sym === 'BTCUSDT' ? BLOB_ASSETS.btcIcon : BLOB_ASSETS.ethIcon}
                    alt={sym}
                    width={13}
                    height={13}
                    unoptimized
                  />
                  {sym.replace('USDT', '')}
                </button>
              ))}
            </div>
          </div>

          <div className="grid grid-cols-2 gap-2">
            <button
              type="button"
              onClick={() => setSide('buy')}
              className={`rounded-xl py-2 text-xs font-semibold transition ${
                side === 'buy'
                  ? 'bg-emerald-500 text-slate-950'
                  : 'border border-white/10 bg-[#070b12] text-slate-300'
              }`}
            >
              BUY
            </button>
            <button
              type="button"
              onClick={() => setSide('sell')}
              className={`rounded-xl py-2 text-xs font-semibold transition ${
                side === 'sell'
                  ? 'bg-rose-500 text-white'
                  : 'border border-white/10 bg-[#070b12] text-slate-300'
              }`}
            >
              SELL
            </button>
          </div>

          <div className="space-y-1.5">
            <label className="text-[11px] uppercase tracking-wider text-slate-400">
              Order Type
            </label>
            <div className="grid grid-cols-4 gap-1.5">
              {(['limit', 'market', 'ioc', 'fok'] as const).map((t) => (
                <button
                  key={t}
                  type="button"
                  onClick={() => setOrderType(t)}
                  className={`rounded-lg border py-1.5 font-mono text-xs uppercase ${
                    orderType === t
                      ? 'border-cyan-400/50 bg-cyan-500/15 text-cyan-200'
                      : 'border-white/10 bg-[#070b12] text-slate-400'
                  }`}
                >
                  {t}
                </button>
              ))}
            </div>
          </div>

          <div className="space-y-1.5">
            <label className="text-[11px] uppercase tracking-wider text-slate-400">
              Quantity ({symbol.replace('USDT', '')})
            </label>
            <input
              type="text"
              value={qty}
              onChange={(e) => setQty(e.target.value)}
              className="w-full rounded-xl border border-white/15 bg-[#06090f] px-3 py-2 font-mono text-sm text-white outline-none focus:border-cyan-400/60"
            />
          </div>

          {orderType !== 'market' && (
            <div className="space-y-1.5">
              <div className="flex items-center justify-between text-[11px] text-slate-400">
                <span className="uppercase tracking-wider">Limit Price (USDT)</span>
                {market?.metrics && (
                  <div className="flex gap-1.5 font-mono">
                    <button
                      type="button"
                      onClick={() => setLimitPrice(market.metrics!.bestBid.toFixed(2))}
                      className="text-emerald-300 hover:underline"
                    >
                      Bid
                    </button>
                    <button
                      type="button"
                      onClick={() => setLimitPrice(market.metrics!.bestAsk.toFixed(2))}
                      className="text-rose-300 hover:underline"
                    >
                      Ask
                    </button>
                  </div>
                )}
              </div>
              <input
                type="text"
                value={limitPrice}
                onChange={(e) => setLimitPrice(e.target.value)}
                placeholder={market?.metrics ? market.metrics.midPrice.toFixed(2) : '0.00'}
                className="w-full rounded-xl border border-white/15 bg-[#06090f] px-3 py-2 font-mono text-sm text-white outline-none focus:border-cyan-400/60"
              />
            </div>
          )}

          <div className="space-y-1.5">
            <label className="text-[11px] uppercase tracking-wider text-slate-400">
              Taker Fee (bps)
            </label>
            <input
              type="text"
              value={feeBps}
              onChange={(e) => setFeeBps(e.target.value)}
              className="w-full rounded-xl border border-white/15 bg-[#06090f] px-3 py-2 font-mono text-sm text-white outline-none focus:border-cyan-400/60"
            />
          </div>

          {preview && (
            <div className="space-y-1 rounded-xl border border-white/10 bg-[#070b13] p-3 font-mono text-xs tabular-nums">
              <div className="flex justify-between">
                <span className="text-slate-400">Est. Outcome</span>
                <span className="uppercase text-cyan-300">{preview.status}</span>
              </div>
              <div className="flex justify-between">
                <span className="text-slate-400">Est. Filled Qty</span>
                <span>{formatScaled1e8(preview.filledQtyScaled, 5)}</span>
              </div>
              <div className="flex justify-between">
                <span className="text-slate-400">Est. Avg Price</span>
                <span>
                  {preview.avgFillPrice ? `$${preview.avgFillPrice.toFixed(2)}` : 'Resting'}
                </span>
              </div>
              <div className="flex justify-between">
                <span className="text-slate-400">Est. Fee</span>
                <span>${preview.totalFeeQuote.toFixed(4)}</span>
              </div>
              {preview.reason && (
                <p className="pt-1 font-sans text-[11px] text-amber-300">
                  {preview.reason}
                </p>
              )}
            </div>
          )}

          <button
            type="submit"
            disabled={submitting || !market}
            className="w-full rounded-xl bg-cyan-400 py-2.5 text-xs font-semibold text-slate-950 transition hover:bg-cyan-300 disabled:opacity-40"
          >
            {submitting ? 'Committing Serializable Tx...' : `Submit Paper ${side.toUpperCase()}`}
          </button>
        </form>

        {/* Position & Ledgers */}
        <div className="space-y-4 lg:col-span-8">
          <div className="grid gap-3 sm:grid-cols-3">
            <div className="rounded-xl border border-white/10 bg-[#0b101b] p-4">
              <p className="text-[11px] uppercase tracking-wider text-slate-400">
                Net Paper Position ({symbol.replace('USDT', '')})
              </p>
              <p className="mt-1 font-mono text-xl font-semibold text-white tabular-nums">
                {ledger ? ledger.position.netBaseQty.toFixed(5) : '--'}
              </p>
            </div>
            <div className="rounded-xl border border-white/10 bg-[#0b101b] p-4">
              <p className="text-[11px] uppercase tracking-wider text-slate-400">
                Total Fees Paid (USDT)
              </p>
              <p className="mt-1 font-mono text-xl font-semibold text-amber-300 tabular-nums">
                ${ledger ? ledger.position.totalFeesQuote.toFixed(4) : '--'}
              </p>
            </div>
            <div className="rounded-xl border border-white/10 bg-[#0b101b] p-4">
              <p className="text-[11px] uppercase tracking-wider text-slate-400">
                Mark-to-Market PnL (After Fees)
              </p>
              <p
                className={`mt-1 font-mono text-xl font-semibold tabular-nums ${
                  (ledger?.position.netPnlAfterFees ?? 0) >= 0
                    ? 'text-emerald-300'
                    : 'text-rose-300'
                }`}
              >
                {ledger?.position.netPnlAfterFees !== null &&
                ledger?.position.netPnlAfterFees !== undefined
                  ? `$${ledger.position.netPnlAfterFees.toFixed(4)}`
                  : '--'}
              </p>
            </div>
          </div>

          {/* Orders */}
          <div className="rounded-2xl border border-white/10 bg-[#0b101b] p-4">
            <h2 className="mb-3 text-sm font-semibold text-white">Simulated Orders</h2>
            {!ledger || ledger.orders.length === 0 ? (
              <p className="rounded-xl border border-dashed border-white/10 p-4 text-xs text-slate-500">
                No simulated orders for {symbol} yet. Submit a paper limit, market, IOC,
                or FOK order on the left to observe atomic Neon transaction fills.
              </p>
            ) : (
              <div className="overflow-x-auto">
                <table className="w-full text-left font-mono text-xs tabular-nums">
                  <thead className="border-b border-white/10 text-[10px] uppercase text-slate-500">
                    <tr>
                      <th className="py-2 pr-3">Side / Type</th>
                      <th className="py-2 pr-3">Qty</th>
                      <th className="py-2 pr-3">Filled</th>
                      <th className="py-2 pr-3">Limit</th>
                      <th className="py-2 pr-3">Status</th>
                      <th className="py-2 text-right">Action</th>
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-white/[0.06]">
                    {ledger.orders.map((o) => (
                      <tr key={o.order_id}>
                        <td className="py-2 pr-3">
                          <span
                            className={
                              o.side === 'buy' ? 'text-emerald-400' : 'text-rose-400'
                            }
                          >
                            {o.side.toUpperCase()}
                          </span>{' '}
                          <span className="text-slate-400">{o.order_type.toUpperCase()}</span>
                        </td>
                        <td className="py-2 pr-3">{formatScaled1e8(o.qty_scaled, 5)}</td>
                        <td className="py-2 pr-3">{formatScaled1e8(o.filled_qty_scaled, 5)}</td>
                        <td className="py-2 pr-3">
                          {o.limit_price_scaled
                            ? `$${formatScaled1e8(o.limit_price_scaled, 2)}`
                            : 'MKT'}
                        </td>
                        <td className="py-2 pr-3 uppercase text-cyan-300">{o.status}</td>
                        <td className="py-2 text-right">
                          {(o.status === 'open' || o.status === 'partial') && (
                            <button
                              type="button"
                              onClick={() => handleCancel(o.order_id)}
                              className="rounded border border-white/15 px-2 py-0.5 text-[10px] text-slate-300 hover:bg-white/10"
                            >
                              Cancel
                            </button>
                          )}
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
          </div>

          {/* Fills */}
          <div className="rounded-2xl border border-white/10 bg-[#0b101b] p-4">
            <h2 className="mb-3 text-sm font-semibold text-white">Executed Paper Fills</h2>
            {!ledger || ledger.fills.length === 0 ? (
              <p className="text-xs text-slate-500">No fills executed yet.</p>
            ) : (
              <div className="overflow-x-auto">
                <table className="w-full text-left font-mono text-xs tabular-nums">
                  <thead className="border-b border-white/10 text-[10px] uppercase text-slate-500">
                    <tr>
                      <th className="py-2 pr-3">Side</th>
                      <th className="py-2 pr-3">Fill Price</th>
                      <th className="py-2 pr-3">Fill Qty</th>
                      <th className="py-2 pr-3">Fee (USDT)</th>
                      <th className="py-2">Time UTC</th>
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-white/[0.06]">
                    {ledger.fills.slice(0, 15).map((f) => (
                      <tr key={f.fill_id}>
                        <td
                          className={`py-1.5 pr-3 ${
                            f.side === 'buy' ? 'text-emerald-400' : 'text-rose-400'
                          }`}
                        >
                          {f.side.toUpperCase()}
                        </td>
                        <td className="py-1.5 pr-3">${formatScaled1e8(f.fill_price_scaled, 2)}</td>
                        <td className="py-1.5 pr-3">{formatScaled1e8(f.fill_qty_scaled, 5)}</td>
                        <td className="py-1.5 pr-3">${formatScaled1e8(f.fee_quote_scaled, 4)}</td>
                        <td className="py-1.5 text-slate-400">
                          {new Date(f.ts).toISOString().replace('T', ' ').slice(0, 19)}
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}
