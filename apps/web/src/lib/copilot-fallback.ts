export type CopilotSymbol = 'BTCUSDT' | 'ETHUSDT';

export interface LiveLevelSummary {
  price: number;
  qty: number;
  cumulativeQty: number;
}

export interface LiveBookToolResult {
  symbol: CopilotSymbol;
  fetchedAt: string;
  lastUpdateId: number;
  ticker24h: {
    lastPrice: number;
    priceChangePercent: number;
    highPrice: number;
    lowPrice: number;
    volume: number;
    quoteVolume: number;
  };
  metrics: {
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
  } | null;
  topBids: LiveLevelSummary[];
  topAsks: LiveLevelSummary[];
}

export interface Phase2IngestionToolResult {
  error?: string;
  health?: {
    captured_at?: string;
    db_size_pretty?: string;
    agg_trades_before_bytes?: string | number;
    agg_trades_compressed_bytes?: string | number;
    klines_1m_before_bytes?: string | number;
    klines_1m_compressed_bytes?: string | number;
    btc_depth_rows?: string | number;
    eth_depth_rows?: string | number;
    btc_trade_rows?: string | number;
    eth_trade_rows?: string | number;
    verify_snapshots_checked?: number;
    verify_overlap_mismatches?: number;
    host_cpu_name?: string;
    host_gpu_name?: string;
  } | null;
  files?: Array<{
    file_name: string;
    dataset_type: string;
    csv_row_count: string | number;
    inserted_row_count: string | number;
    checksum_verified: boolean;
  }>;
  gapCounts?: Array<{
    reason: string;
    count: number;
  }>;
}

export interface DbBenchmarkRow {
  benchmark_id: number;
  query_name: string;
  index_name: string | null;
  before_ms: number;
  after_ms: number;
  before_buffers: string | number | null;
  after_buffers: string | number | null;
  speedup_x: number;
}

export interface DatabaseBenchmarksToolResult {
  error?: string;
  benchmarks?: DbBenchmarkRow[];
}

export interface CopilotToolPlan {
  symbols: CopilotSymbol[];
  includeIngestion: boolean;
  includeBenchmarks: boolean;
  asksUnbuiltPhases: boolean;
}

export type GroundedStreamChunk =
  | { type: 'start' }
  | { type: 'start-step' }
  | {
      type: 'tool-input-available';
      toolCallId: string;
      toolName: string;
      input: unknown;
    }
  | {
      type: 'tool-output-available';
      toolCallId: string;
      output: unknown;
    }
  | { type: 'text-start'; id: string }
  | { type: 'text-delta'; id: string; delta: string }
  | { type: 'text-end'; id: string }
  | { type: 'finish-step' }
  | { type: 'finish'; finishReason?: 'stop' };

export interface CopilotChunkWriter {
  write: (chunk: GroundedStreamChunk) => void;
}

export interface CopilotToolExecutors {
  getLiveBookMetrics: (symbol: CopilotSymbol) => Promise<LiveBookToolResult>;
  getPhase2IngestionStats: () => Promise<Phase2IngestionToolResult>;
  getDatabaseBenchmarks: () => Promise<DatabaseBenchmarksToolResult>;
}

/**
 * Extracts the latest user prompt text from an AI SDK UIMessage array.
 */
export function extractLastUserText(
  messages: ReadonlyArray<{
    role?: string;
    content?: unknown;
    parts?: ReadonlyArray<{ type?: string; text?: string }>;
  }>
): string {
  for (let i = messages.length - 1; i >= 0; i -= 1) {
    const msg = messages[i];
    if (msg.role !== 'user') continue;
    if (Array.isArray(msg.parts)) {
      const joined = msg.parts
        .filter((p) => p.type === 'text' && typeof p.text === 'string')
        .map((p) => p.text ?? '')
        .join(' ')
        .trim();
      if (joined) return joined;
    }
    if (typeof msg.content === 'string' && msg.content.trim()) {
      return msg.content.trim();
    }
  }
  return '';
}

/**
 * Maps a natural-language question to the relevant live telemetry tools.
 */
export function selectToolsForPrompt(prompt: string): CopilotToolPlan {
  const lower = prompt.toLowerCase();
  const mentionsBtc = /\bbtc\b|bitcoin|btcusdt/.test(lower);
  const mentionsEth = /\beth\b|ethereum|ethusdt/.test(lower);
  const mentionsCompare = /compar|both|vs\.?|versus/.test(lower);
  const mentionsLiveBook =
    /book|spread|microprice|obi|imbalance|depth|liquidity|bid|ask|price|ticker/.test(lower);
  const mentionsIngestion =
    /phase\s*2|compress|timescale|hypertable|gap|ingest|sha|checksum|snapshot|parity|storage|disk|row/.test(
      lower
    );
  const mentionsBenchmarks =
    /benchmark|explain|analyze|index|buffer|speedup|latency|query|dbms|postgres/.test(lower);
  const asksUnbuiltPhases =
    /predict|forecast|model|onnx|lightgbm|logistic|ml\b|c\+\+|c17|ffi|btreemap|heap|phase\s*[34567]|financial advice|should i (buy|sell)/.test(
      lower
    );

  const symbols: CopilotSymbol[] = [];
  if (mentionsCompare || (mentionsBtc && mentionsEth)) {
    symbols.push('BTCUSDT', 'ETHUSDT');
  } else if (mentionsEth) {
    symbols.push('ETHUSDT');
  } else if (mentionsBtc || mentionsLiveBook || (!mentionsIngestion && !mentionsBenchmarks)) {
    symbols.push('BTCUSDT');
  }

  const fallbackAll = !mentionsLiveBook && !mentionsIngestion && !mentionsBenchmarks;

  return {
    symbols,
    includeIngestion: mentionsIngestion || fallbackAll,
    includeBenchmarks: mentionsBenchmarks || mentionsIngestion || fallbackAll,
    asksUnbuiltPhases,
  };
}

function formatBytesGiB(bytesRaw: string | number | undefined): string {
  const bytes = Number(bytesRaw ?? 0);
  if (!Number.isFinite(bytes) || bytes <= 0) return '0 B';
  if (bytes >= 1024 ** 3) return `${(bytes / 1024 ** 3).toFixed(2)} GiB`;
  if (bytes >= 1024 ** 2) return `${(bytes / 1024 ** 2).toFixed(1)} MiB`;
  return `${bytes.toLocaleString('en-US')} B`;
}

function formatRatio(beforeRaw: string | number | undefined, afterRaw: string | number | undefined): string {
  const before = Number(beforeRaw ?? 0);
  const after = Number(afterRaw ?? 0);
  if (!Number.isFinite(before) || !Number.isFinite(after) || after <= 0) return 'n/a';
  return `${(before / after).toFixed(2)}x`;
}

function formatPct(v: number): string {
  return `${v >= 0 ? '+' : ''}${(v * 100).toFixed(1)}%`;
}

/**
 * Formats a transparent, zero-hallucination quantitative telemetry summary from tool results.
 */
export function buildGroundedFallbackReport(params: {
  gatewayError: string;
  plan: CopilotToolPlan;
  books: LiveBookToolResult[];
  ingestion: Phase2IngestionToolResult | null;
  benchmarks: DatabaseBenchmarksToolResult | null;
}): string {
  const { gatewayError, plan, books, ingestion, benchmarks } = params;
  const lines: string[] = [];

  lines.push(
    `AI Gateway direct fallback active: the remote model gateway returned "${gatewayError}". Instead of guessing, LOBLab executed the live Binance Spot and Neon Postgres tools directly:`
  );

  if (plan.asksUnbuiltPhases) {
    lines.push(
      '',
      'Scope & honesty notice: Phases 3-5 (Rust/C17 order-book matching benchmarks and Python/ONNX ML mid-price predictions) are not implemented yet. Paper simulation only; no price forecasts or financial advice are generated.'
    );
  }

  for (const book of books) {
    const m = book.metrics;
    const bidCum5 = book.topBids.at(-1)?.cumulativeQty ?? 0;
    const askCum5 = book.topAsks.at(-1)?.cumulativeQty ?? 0;
    lines.push('', `Live ${book.symbol} (Binance updateId ${book.lastUpdateId}, ${book.fetchedAt}):`);
    if (m) {
      lines.push(
        `- Top of book: Best Bid $${m.bestBid.toLocaleString('en-US', { minimumFractionDigits: 2, maximumFractionDigits: 2 })} | Best Ask $${m.bestAsk.toLocaleString('en-US', { minimumFractionDigits: 2, maximumFractionDigits: 2 })} | Mid $${m.midPrice.toLocaleString('en-US', { minimumFractionDigits: 2, maximumFractionDigits: 2 })}`,
        `- Spread & Microprice: $${m.spread.toFixed(4)} (${m.spreadBps.toFixed(3)} bps) | Microprice $${m.microprice.toLocaleString('en-US', { minimumFractionDigits: 4, maximumFractionDigits: 4 })}`,
        `- Order Book Imbalance: L1 ${formatPct(m.obiL1)} | L3 ${formatPct(m.obiL3)} | L5 ${formatPct(m.obiL5)} | L10 ${formatPct(m.obiL10)}`,
        `- Top-5 Cumulative Depth: ${bidCum5.toFixed(4)} bids vs ${askCum5.toFixed(4)} asks`
      );
    } else {
      lines.push('- Microstructure metrics unavailable (empty book side).');
    }
    lines.push(
      `- 24h Ticker: Last $${book.ticker24h.lastPrice.toLocaleString('en-US', { minimumFractionDigits: 2, maximumFractionDigits: 2 })} (${book.ticker24h.priceChangePercent >= 0 ? '+' : ''}${book.ticker24h.priceChangePercent.toFixed(2)}%) | 24h Quote Vol $${Math.round(book.ticker24h.quoteVolume).toLocaleString('en-US')}`
    );
  }

  if (ingestion && !ingestion.error && ingestion.health) {
    const h = ingestion.health;
    const totalFiles = ingestion.files?.length ?? 0;
    const verifiedFiles = ingestion.files?.filter((f) => f.checksum_verified).length ?? 0;
    const totalInserted = (ingestion.files ?? []).reduce(
      (acc, f) => acc + Number(f.inserted_row_count || 0),
      0
    );
    const totalGaps = (ingestion.gapCounts ?? []).reduce((acc, g) => acc + g.count, 0);

    lines.push('', `Phase 2 TimescaleDB & Neon Telemetry (captured ${h.captured_at ?? 'latest'}):`);
    lines.push(
      `- Local TimescaleDB size: ${h.db_size_pretty ?? 'n/a'} | Verify parity: ${h.verify_snapshots_checked ?? 0} snapshots, ${h.verify_overlap_mismatches ?? 0} level mismatches`,
      `- Hypertable compression: agg_trades ${formatBytesGiB(h.agg_trades_before_bytes)} -> ${formatBytesGiB(h.agg_trades_compressed_bytes)} (${formatRatio(h.agg_trades_before_bytes, h.agg_trades_compressed_bytes)}); klines_1m ${formatBytesGiB(h.klines_1m_before_bytes)} -> ${formatBytesGiB(h.klines_1m_compressed_bytes)} (${formatRatio(h.klines_1m_before_bytes, h.klines_1m_compressed_bytes)})`,
      `- Historical Nov 2026 load: ${verifiedFiles}/${totalFiles} files SHA-256 verified, ${totalInserted.toLocaleString('en-US')} inserted rows`,
      `- Recorded WS events synced: BTC depth ${Number(h.btc_depth_rows ?? 0).toLocaleString('en-US')} | ETH depth ${Number(h.eth_depth_rows ?? 0).toLocaleString('en-US')} | Logged gaps: ${totalGaps}`
    );
  } else if (ingestion?.error) {
    lines.push('', `Phase 2 database stats unavailable: ${ingestion.error}`);
  }

  if (benchmarks && !benchmarks.error && benchmarks.benchmarks && benchmarks.benchmarks.length > 0) {
    lines.push('', 'PostgreSQL EXPLAIN (ANALYZE, BUFFERS) Indexed Speedups:');
    for (const row of benchmarks.benchmarks) {
      lines.push(
        `- ${row.query_name}: ${row.before_ms.toFixed(1)} ms -> ${row.after_ms.toFixed(2)} ms (${row.speedup_x.toFixed(1)}x speedup via ${row.index_name ?? 'index'}, buffers ${row.before_buffers ?? 'n/a'} -> ${row.after_buffers ?? 'n/a'})`
      );
    }
  } else if (benchmarks?.error) {
    lines.push('', `Database benchmarks unavailable: ${benchmarks.error}`);
  }

  return lines.join('\n');
}

/**
 * Executes real LOBLab tools directly and emits valid AI SDK UIMessage chunks on the stream.
 */
export async function emitFallbackToWriter(params: {
  writer: CopilotChunkWriter;
  prompt: string;
  gatewayError: string;
  executors: CopilotToolExecutors;
  includeStreamEnvelope?: boolean;
}): Promise<void> {
  const { writer, prompt, gatewayError, executors, includeStreamEnvelope = true } = params;
  const plan = selectToolsForPrompt(prompt);

  if (includeStreamEnvelope) {
    writer.write({ type: 'start' });
    writer.write({ type: 'start-step' });
  }

  const [books, ingestion, benchmarks] = await Promise.all([
    Promise.all(
      plan.symbols.map(async (symbol, index) => {
        const toolCallId = `fallback_book_${index}_${symbol}`;
        writer.write({
          type: 'tool-input-available',
          toolCallId,
          toolName: 'getLiveBookMetrics',
          input: { symbol },
        });
        const output = await executors.getLiveBookMetrics(symbol);
        writer.write({
          type: 'tool-output-available',
          toolCallId,
          output,
        });
        return output;
      })
    ),
    plan.includeIngestion
      ? (async () => {
          const toolCallId = 'fallback_phase2_stats';
          writer.write({
            type: 'tool-input-available',
            toolCallId,
            toolName: 'getPhase2IngestionStats',
            input: {},
          });
          const output = await executors.getPhase2IngestionStats();
          writer.write({
            type: 'tool-output-available',
            toolCallId,
            output,
          });
          return output;
        })()
      : Promise.resolve(null),
    plan.includeBenchmarks
      ? (async () => {
          const toolCallId = 'fallback_db_benchmarks';
          writer.write({
            type: 'tool-input-available',
            toolCallId,
            toolName: 'getDatabaseBenchmarks',
            input: {},
          });
          const output = await executors.getDatabaseBenchmarks();
          writer.write({
            type: 'tool-output-available',
            toolCallId,
            output,
          });
          return output;
        })()
      : Promise.resolve(null),
  ]);

  const text = buildGroundedFallbackReport({
    gatewayError,
    plan,
    books,
    ingestion,
    benchmarks,
  });

  const textId = 'fallback_text_1';
  writer.write({ type: 'text-start', id: textId });
  writer.write({ type: 'text-delta', id: textId, delta: text });
  writer.write({ type: 'text-end', id: textId });
  writer.write({ type: 'finish-step' });
  writer.write({ type: 'finish', finishReason: 'stop' });
}
