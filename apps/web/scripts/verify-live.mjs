import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { neon } from '@neondatabase/serverless';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const ENV_LOCAL_PATH = path.resolve(__dirname, '..', '.env.local');
const BASE_URL = (process.env.LOBLAB_BASE_URL || 'https://loblab.vercel.app').replace(/\/$/, '');
const RUN_ORDER_ROUNDTRIP = process.argv.includes('--with-orders');

function loadEnvIfPresent(filePath) {
  if (!fs.existsSync(filePath)) return;
  for (const line of fs.readFileSync(filePath, 'utf8').split(/\r?\n/)) {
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

async function fetchJson(route, init) {
  const res = await fetch(`${BASE_URL}${route}`, init);
  const body = await res.json();
  return { status: res.status, headers: res.headers, body };
}

async function main() {
  loadEnvIfPresent(ENV_LOCAL_PATH);

  // 1. Verify all 4 App Router SSR pages render HTTP 200 HTML
  for (const pagePath of ['/', '/replay', '/trade', '/health']) {
    const res = await fetch(`${BASE_URL}${pagePath}`);
    const html = await res.text();
    assert.equal(res.status, 200, `Expected HTTP 200 for page ${pagePath}, got ${res.status}`);
    assert.match(html, /LOBLab/, `Expected LOBLab shell marker on ${pagePath}`);
  }
  console.log('PASS: All 4 Next.js routes (/, /replay, /trade, /health) return HTTP 200');

  // 2. Live market snapshots + microstructure invariants
  for (const symbol of ['BTCUSDT', 'ETHUSDT']) {
    const { status, body } = await fetchJson(`/api/market?symbol=${symbol}`);
    assert.equal(status, 200, `/api/market?symbol=${symbol} failed with ${status}`);
    assert.ok(Array.isArray(body.bids) && body.bids.length > 0, `${symbol} bids empty`);
    assert.ok(Array.isArray(body.asks) && body.asks.length > 0, `${symbol} asks empty`);
    const m = body.metrics;
    assert.ok(m && m.bestBid < m.bestAsk, `${symbol} book crossed: ${m?.bestBid} >= ${m?.bestAsk}`);
    assert.ok(m.spread >= 0 && m.spreadBps >= 0, `${symbol} negative spread`);
    assert.ok(
      m.microprice >= m.bestBid && m.microprice <= m.bestAsk,
      `${symbol} microprice out of [bestBid, bestAsk]`
    );
    assert.ok(m.obiL1 >= -1 && m.obiL1 <= 1 && m.obiL10 >= -1 && m.obiL10 <= 1);
  }
  console.log('PASS: /api/market live L2 order books & microstructure invariants (BTCUSDT, ETHUSDT)');

  // 3. Overview telemetry + all 6 Vercel Blob image assets
  const overview = await fetchJson('/api/overview');
  assert.equal(overview.status, 200, '/api/overview failed');
  assert.equal(overview.body.symbols?.length, 2);
  assert.equal(overview.body.ingestFiles?.length, 4);
  assert.ok(overview.body.ingestFiles.every((f) => f.checksum_verified === true));
  assert.ok((overview.body.benchmarks?.length ?? 0) >= 2);
  assert.equal(overview.body.mediaAssets?.length, 6);

  const blobStatuses = await Promise.all(
    overview.body.mediaAssets.map(async (asset) => {
      const res = await fetch(asset.blob_url, { method: 'HEAD' });
      assert.equal(res.status, 200, `Blob asset ${asset.slug} returned ${res.status}`);
      assert.match(res.headers.get('content-type') || '', /^image\//);
      return asset.slug;
    })
  );
  console.log(`PASS: /api/overview & ${blobStatuses.length} Vercel Blob assets verified (HTTP 200)`);

  // 4. Historical replay API
  for (const symbol of ['BTCUSDT', 'ETHUSDT']) {
    const replay = await fetchJson(`/api/replay?symbol=${symbol}&interval=5m&day=2026-11-15`);
    assert.equal(replay.status, 200, `/api/replay ${symbol} failed`);
    assert.equal(replay.body.candles?.length, 288, `Expected 288 5m candles for ${symbol}`);
    let prevTs = 0;
    for (const c of replay.body.candles) {
      const ts = Date.parse(c.ts);
      assert.ok(Number.isFinite(ts) && ts > prevTs, `${symbol} candle timestamp invalid/unsorted: ${c.ts}`);
      prevTs = ts;
      const open = BigInt(c.open_scaled);
      const high = BigInt(c.high_scaled);
      const low = BigInt(c.low_scaled);
      const close = BigInt(c.close_scaled);
      assert.ok(low <= open && low <= close && high >= open && high >= close);
    }
  }
  console.log('PASS: /api/replay Nov 2026 5m candles (BTCUSDT & ETHUSDT: 288 candles each)');

  // 5. Validation + transactional order roundtrip check
  const invalidRes = await fetchJson('/api/orders', {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ symbol: 'BTCUSDT', side: 'buy', orderType: 'limit', qty: '-1' }),
  });
  assert.equal(invalidRes.status, 400, 'Expected HTTP 400 for negative quantity');

  if (RUN_ORDER_ROUNDTRIP) {
    assert.ok(process.env.DATABASE_URL, 'DATABASE_URL required to clean up --with-orders test row');
    const created = await fetchJson('/api/orders', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        symbol: 'BTCUSDT',
        mode: 'live',
        side: 'buy',
        orderType: 'limit',
        qty: '0.001',
        limitPrice: '10000.00',
        feeBps: 10,
      }),
    });
    assert.equal(created.status, 201, `POST /api/orders failed: ${JSON.stringify(created.body)}`);
    assert.equal(created.body.status, 'open');
    assert.equal(created.body.isolationLevel, 'Serializable');
    const orderId = created.body.orderId;

    const cancelled = await fetchJson(`/api/orders/${orderId}`, { method: 'PATCH' });
    assert.equal(cancelled.status, 200);
    assert.equal(cancelled.body.status, 'cancelled');

    const sql = neon(process.env.DATABASE_URL);
    await sql.query('DELETE FROM sim_fills WHERE order_id = $1::uuid', [orderId]);
    await sql.query('DELETE FROM sim_orders WHERE order_id = $1::uuid', [orderId]);
    console.log(`PASS: Serializable POST + PATCH cancel lifecycle verified and cleaned (${orderId})`);
  } else {
    console.log('PASS: /api/orders validation check (run with --with-orders for write+cancel roundtrip)');
  }

  // 6. Quant Copilot streaming SSE contract + Phase 3-5 honesty guard
  const chatRes = await fetch(`${BASE_URL}/api/chat`, {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({
      messages: [
        {
          id: 'verify_live_1',
          role: 'user',
          parts: [
            {
              type: 'text',
              text: 'Compare BTCUSDT depth and summarize Phase 2 speedups and 5s ML prediction.',
            },
          ],
        },
      ],
    }),
  });
  assert.equal(chatRes.status, 200, `/api/chat returned ${chatRes.status}`);
  const sseBody = await chatRes.text();
  assert.match(sseBody, /"type":"start"/);
  assert.match(sseBody, /"type":"tool-output-available"/);
  assert.match(sseBody, /Phases 3-5/);
  assert.match(sseBody, /\[DONE\]/);
  assert.ok(!sseBody.includes('"errorText":"An error occurred."'), 'Masked chat error chunk detected');
  console.log('PASS: /api/chat SSE tool stream & Phase 3-5 honesty verified');
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
