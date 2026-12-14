import { NextResponse } from 'next/server';
import { metric } from '@vercel/functions';
import {
  convertToModelMessages,
  createUIMessageStream,
  createUIMessageStreamResponse,
  isStepCount,
  streamText,
  tool,
  toUIMessageStream,
  type InferUIMessageChunk,
  type UIMessage,
} from 'ai';
import { z } from 'zod';
import { getLiveBinanceSnapshot, normalizeSymbol } from '@/lib/binance-live';
import {
  emitFallbackToWriter,
  extractLastUserText,
  type CopilotSymbol,
  type CopilotToolExecutors,
  type DatabaseBenchmarksToolResult,
  type LiveBookToolResult,
  type Phase2IngestionToolResult,
} from '@/lib/copilot-fallback';
import { getSql, hasDatabaseUrl } from '@/lib/db';

export const maxDuration = 60;

function extractGatewayErrorMessage(err: unknown): string {
  if (err instanceof Error && err.message.trim()) {
    return err.message.trim();
  }
  if (typeof err === 'object' && err !== null) {
    const maybeMessage = (err as { message?: unknown }).message;
    if (typeof maybeMessage === 'string' && maybeMessage.trim()) {
      return maybeMessage.trim();
    }
  }
  return 'AI Gateway unavailable';
}

const liveExecutors: CopilotToolExecutors = {
  getLiveBookMetrics: async (symbol: CopilotSymbol): Promise<LiveBookToolResult> => {
    const snap = await getLiveBinanceSnapshot(normalizeSymbol(symbol));
    return {
      symbol: snap.symbol,
      fetchedAt: snap.fetchedAt,
      lastUpdateId: snap.lastUpdateId,
      ticker24h: snap.ticker24h,
      metrics: snap.metrics,
      topBids: snap.bids.slice(0, 5),
      topAsks: snap.asks.slice(0, 5),
    };
  },
  getPhase2IngestionStats: async (): Promise<Phase2IngestionToolResult> => {
    if (!hasDatabaseUrl()) {
      return { error: 'DATABASE_URL not configured' };
    }
    const sql = getSql();
    const [health, files, gapCounts] = await Promise.all([
      sql`SELECT * FROM ingestion_health_snapshots WHERE snapshot_id = 1`,
      sql`SELECT file_name, dataset_type, csv_row_count::TEXT, inserted_row_count::TEXT, checksum_verified FROM ingest_files ORDER BY file_id`,
      sql`SELECT reason, COUNT(*)::INT AS count FROM data_gaps GROUP BY reason ORDER BY count DESC`,
    ]);
    return {
      health: (health[0] as Phase2IngestionToolResult['health']) ?? null,
      files: files as Phase2IngestionToolResult['files'],
      gapCounts: gapCounts as Phase2IngestionToolResult['gapCounts'],
    };
  },
  getDatabaseBenchmarks: async (): Promise<DatabaseBenchmarksToolResult> => {
    if (!hasDatabaseUrl()) {
      return { error: 'DATABASE_URL not configured' };
    }
    const sql = getSql();
    const rows = await sql`SELECT * FROM db_benchmarks ORDER BY benchmark_id`;
    return {
      benchmarks: rows as DatabaseBenchmarksToolResult['benchmarks'],
    };
  },
};

export async function POST(req: Request) {
  const startedAt = performance.now();

  try {
    const body = (await req.json()) as { messages?: UIMessage[] };
    const messages = Array.isArray(body.messages) ? body.messages : [];
    if (messages.length === 0) {
      return NextResponse.json({ error: 'messages array is required' }, { status: 400 });
    }

    const modelId = process.env.AI_GATEWAY_MODEL || 'google/gemini-2.5-flash-lite';
    const prompt = extractLastUserText(messages);
    const modelMessages = await convertToModelMessages(messages);

    const stream = createUIMessageStream<UIMessage>({
      onError: extractGatewayErrorMessage,
      execute: async ({ writer }) => {
        let bufferedStartChunks: Array<InferUIMessageChunk<UIMessage>> = [];
        let emittedRealContent = false;
        let gatewayErrorText: string | null = null;

        try {
          const result = streamText({
            model: modelId,
            system: [
              'You are the LOBLab Microstructure & Engineering Copilot inside a university DAA/DBMS/ML Limit Order Book capstone.',
              'Strict honesty rules:',
              '1. Always call tools before citing live market metrics, Phase 2 ingestion counts, or database benchmark numbers.',
              '2. Never invent prices, predictions, ML scores, or benchmarks. Phase 3 (Rust/C++ engine), Phase 4 (benchmarks), and Phase 5 (ML/ONNX) are not implemented yet — state that explicitly if asked for predictions or C++ engine numbers.',
              '3. Paper simulation only. Never provide personalized financial or trading advice.',
              '4. Keep responses concise, quantitative, and grounded in tool output.',
            ].join('\n'),
            messages: modelMessages,
            stopWhen: isStepCount(5),
            tools: {
              getLiveBookMetrics: tool({
                description:
                  'Fetch live Binance Spot L2 depth top-of-book, 24h ticker, spread bps, microprice, and order book imbalance (OBI L1/L3/L5/L10) for BTCUSDT or ETHUSDT.',
                inputSchema: z.object({
                  symbol: z.enum(['BTCUSDT', 'ETHUSDT']),
                }),
                execute: async ({ symbol }) => liveExecutors.getLiveBookMetrics(symbol),
              }),
              getPhase2IngestionStats: tool({
                description:
                  'Fetch verified Phase 2 database ingestion health, compression ratios, SHA-256 archived files, and data gap counts from Neon Postgres.',
                inputSchema: z.object({}),
                execute: async () => liveExecutors.getPhase2IngestionStats(),
              }),
              getDatabaseBenchmarks: tool({
                description:
                  'Fetch measured PostgreSQL EXPLAIN (ANALYZE, BUFFERS) before/after indexing latencies for 56.46M+ agg_trades rows.',
                inputSchema: z.object({}),
                execute: async () => liveExecutors.getDatabaseBenchmarks(),
              }),
            },
            onFinish: () => {
              metric('loblab.ai_copilot.requests', 1, { model: modelId, outcome: 'success' });
              metric(
                'loblab.ai_copilot.latency_ms',
                Math.round(performance.now() - startedAt),
                { model: modelId }
              );
            },
          });

          const gatewayStream = toUIMessageStream({
            stream: result.stream,
            onError: extractGatewayErrorMessage,
          });

          for await (const chunk of gatewayStream) {
            if (!emittedRealContent) {
              if (chunk.type === 'start' || chunk.type === 'start-step') {
                bufferedStartChunks.push(chunk);
                continue;
              }
              if (chunk.type === 'error') {
                gatewayErrorText = chunk.errorText;
                break;
              }
              if (chunk.type === 'finish' || chunk.type === 'finish-step' || chunk.type === 'abort') {
                continue;
              }
              for (const buffered of bufferedStartChunks) {
                writer.write(buffered);
              }
              bufferedStartChunks = [];
              emittedRealContent = true;
              writer.write(chunk);
            } else {
              writer.write(chunk);
            }
          }
        } catch (err) {
          if (!emittedRealContent) {
            gatewayErrorText = extractGatewayErrorMessage(err);
          } else {
            throw err;
          }
        }

        if (!emittedRealContent) {
          metric('loblab.ai_copilot.requests', 1, {
            model: modelId,
            outcome: 'gateway_fallback',
          });
          await emitFallbackToWriter({
            writer,
            prompt,
            gatewayError: gatewayErrorText ?? 'AI Gateway returned an empty stream',
            executors: liveExecutors,
            includeStreamEnvelope: true,
          });
          metric(
            'loblab.ai_copilot.latency_ms',
            Math.round(performance.now() - startedAt),
            { model: modelId }
          );
        }
      },
    });

    return createUIMessageStreamResponse({ stream });
  } catch (err) {
    metric('loblab.ai_copilot.requests', 1, { outcome: 'error' });
    const message = err instanceof Error ? err.message : 'AI Gateway request failed';
    return NextResponse.json({ error: message }, { status: 502 });
  }
}
