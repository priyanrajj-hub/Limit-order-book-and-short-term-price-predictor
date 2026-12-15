import assert from 'node:assert/strict';
import test from 'node:test';
import {
  buildGroundedFallbackReport,
  emitFallbackToWriter,
  extractLastUserText,
  selectToolsForPrompt,
  type GroundedStreamChunk,
} from './copilot-fallback.ts';

test('extractLastUserText reads UIMessage text parts from the latest user message', () => {
  const prompt = extractLastUserText([
    { role: 'user', parts: [{ type: 'text', text: 'First question' }] },
    { role: 'assistant', parts: [{ type: 'text', text: 'First answer' }] },
    { role: 'user', parts: [{ type: 'text', text: 'Compare BTCUSDT and ETHUSDT depth' }] },
  ]);
  assert.equal(prompt, 'Compare BTCUSDT and ETHUSDT depth');
});

test('selectToolsForPrompt routes comparison, ingestion, and unbuilt phase questions', () => {
  const cmpPlan = selectToolsForPrompt('Compare current BTCUSDT and ETHUSDT top-of-book liquidity depth.');
  assert.deepEqual(cmpPlan.symbols, ['BTCUSDT', 'ETHUSDT']);
  assert.equal(cmpPlan.includeIngestion, false);

  const dbPlan = selectToolsForPrompt('Summarize Phase 2 TimescaleDB compression and EXPLAIN ANALYZE speedups.');
  assert.equal(dbPlan.includeIngestion, true);
  assert.equal(dbPlan.includeBenchmarks, true);
  assert.equal(dbPlan.symbols.length, 0);

  const mlPlan = selectToolsForPrompt('What is your BTCUSDT 10s ML prediction?');
  assert.equal(mlPlan.asksUnbuiltPhases, true);
});

test('emitFallbackToWriter streams real tool chunks and formats ingestion + benchmark telemetry', async () => {
  const chunks: GroundedStreamChunk[] = [];
  await emitFallbackToWriter({
    writer: {
      write: (chunk) => chunks.push(chunk),
    },
    prompt: 'Compare BTCUSDT and ETHUSDT depth, Phase 2 compression, EXPLAIN ANALYZE speedups, and give 5s ONNX prediction',
    gatewayError: 'customer_verification_required',
    executors: {
      getLiveBookMetrics: async (symbol) => ({
        symbol,
        fetchedAt: '2026-12-15T01:00:00.000Z',
        lastUpdateId: symbol === 'BTCUSDT' ? 1001 : 2002,
        ticker24h: {
          lastPrice: symbol === 'BTCUSDT' ? 70000 : 2100,
          priceChangePercent: 1.5,
          highPrice: symbol === 'BTCUSDT' ? 71000 : 2150,
          lowPrice: symbol === 'BTCUSDT' ? 69000 : 2050,
          volume: 1000,
          quoteVolume: 50_000_000,
        },
        metrics: {
          bestBid: symbol === 'BTCUSDT' ? 70000 : 2100,
          bestAsk: symbol === 'BTCUSDT' ? 70000.01 : 2100.01,
          midPrice: symbol === 'BTCUSDT' ? 70000.005 : 2100.005,
          spread: 0.01,
          spreadBps: 0.001,
          microprice: symbol === 'BTCUSDT' ? 70000.006 : 2100.004,
          obiL1: 0.25,
          obiL3: 0.12,
          obiL5: -0.05,
          obiL10: 0.03,
        },
        topBids: [{ price: 70000, qty: 2, cumulativeQty: 5 }],
        topAsks: [{ price: 70000.01, qty: 1, cumulativeQty: 4 }],
      }),
      getPhase2IngestionStats: async () => ({
        health: {
          captured_at: '2026-12-15T01:00:00.000Z',
          db_size_pretty: '1354 MB',
          agg_trades_before_bytes: '14940413952',
          agg_trades_compressed_bytes: '836943872',
          klines_1m_before_bytes: '16834560',
          klines_1m_compressed_bytes: '5152768',
          btc_depth_rows: '234000',
          eth_depth_rows: '231000',
          verify_snapshots_checked: 38,
          verify_overlap_mismatches: 0,
        },
        files: [
          {
            file_name: 'BTCUSDT-aggTrades-2026-11.zip',
            dataset_type: 'aggTrades',
            csv_row_count: '33784026',
            inserted_row_count: '33784026',
            checksum_verified: true,
          },
        ],
        gapCounts: [{ reason: 'ws_disconnect', count: 10 }],
      }),
      getDatabaseBenchmarks: async () => ({
        benchmarks: [
          {
            benchmark_id: 1,
            query_name: 'Trade-ID Point Lookup',
            index_name: 'idx_agg_trades_symbol_agg_id',
            before_ms: 96662.072,
            after_ms: 39.586,
            before_buffers: '304923',
            after_buffers: '99',
            speedup_x: 2441.8,
          },
        ],
      }),
    },
  });

  assert.equal(chunks[0]?.type, 'start');
  assert.equal(chunks.filter((c) => c.type === 'tool-input-available').length, 4);
  assert.equal(chunks.filter((c) => c.type === 'tool-output-available').length, 4);
  const deltaChunk = chunks.find((c) => c.type === 'text-delta');
  assert.ok(deltaChunk && deltaChunk.type === 'text-delta');
  assert.match(deltaChunk.delta, /customer_verification_required/);
  assert.match(deltaChunk.delta, /Phases 3-5 .* not implemented yet/);
  assert.match(deltaChunk.delta, /1354 MB/);
  assert.match(deltaChunk.delta, /38 snapshots, 0 level mismatches/);
  assert.match(deltaChunk.delta, /2441\.8x speedup/);

  const report = buildGroundedFallbackReport({
    gatewayError: '403',
    plan: { symbols: [], includeIngestion: true, includeBenchmarks: true, asksUnbuiltPhases: true },
    books: [],
    ingestion: { error: 'DATABASE_URL not configured' },
    benchmarks: { error: 'DATABASE_URL not configured' },
  });
  assert.match(report, /Phases 3-5/);
  assert.match(report, /Phase 2 database stats unavailable/);
});
