# LOBLab — Limit Order Book & Short-Term Price Prediction Platform

**Live Web Terminal:** [https://loblab.vercel.app](https://loblab.vercel.app)

LOBLab is an end-to-end financial microstructure engineering platform built for a university capstone spanning **Design & Analysis of Algorithms (DAA)**, **Database Management Systems (DBMS)**, and **Machine Learning (ML)**.

> **Project Sequencing & Integrity Notice**
> Phases 1–2 (PostgreSQL/TimescaleDB schema, live Binance Spot depth recorder, and historical Nov 2026 ingestion) and the Vercel-hosted Web Terminal (`apps/web`) are live. **Phases 3–5** (Rust/C17 LOB matching engine benchmarks and Python/ONNX mid-price ML models) are **not implemented yet** — the UI, APIs, and Quant Copilot report this transparently and never emit synthetic forecasts or fabricated latency numbers. Paper simulation only; no real orders or financial advice.

---

## Architecture

```mermaid
flowchart LR
    BWS["Binance Spot WebSocket\n(wss://data-stream.binance.vision)"] -->|"depth@100ms + aggTrade"| ING["Rust Ingestion Service\n(crates/lob-ingest)"]
    BDV["Binance Historical Archives\n(data.binance.vision, SHA-256 verified)"] -->|"aggTrades + 1m klines"| ING
    BREST["Binance Spot REST API\n(data-api.binance.vision)"] -->|"L2 snapshots (limit 5000)"| ING
    ING -->|"COPY + ON CONFLICT + COPY streams"| TS["PostgreSQL 17 + TimescaleDB 2.32.3\n(Docker: loblab-db)"]
    TS -->|"sync-neon-and-blob.mjs"| NEON["Neon Serverless Postgres\n(Nov 2026 replay + Phase 2 stats + sim_orders)"]
    IMG["Verified Public Assets\n(SVG/JPG)"] --> BLOB["Vercel Blob Storage\n(loblab-assets)"]
    BREST -->|"Live L2 + 24h Ticker"| WEB["Next.js 16.5 App Router\n(apps/web on Vercel)"]
    NEON --> WEB
    BLOB --> WEB
    WEB -->|"AI SDK 7 + Tool Grounding\n(direct telemetry fallback if unverified)"| AIGW["Vercel AI Gateway\n+ Copilot Drawer"]
```

---

## Measured Phase 2 DBMS & Ingestion Telemetry

All metrics below are directly measured on recorded local TimescaleDB (`Intel(R) Core(TM) i7-14650HX`, `NVIDIA GeForce RTX 5060 Laptop GPU`) and synced to Neon Postgres (`ingestion_health_snapshots` & `db_benchmarks`):

- **Historical Load (`2026-11`, SHA-256 verified):** `BTCUSDT-aggTrades-2026-11.zip` (`33,784,026` rows), `ETHUSDT-aggTrades-2026-11.zip` (`22,676,793` rows), `BTCUSDT-1m-2026-11.zip` (`43,200` rows), `ETHUSDT-1m-2026-11.zip` (`43,200` rows).
- **Hypertable Compression:**
  - `agg_trades`: `14,950,277,120 B` -> `837,607,424 B` (**`17.85x`** compression across Nov 2026 historical + live WebSocket trades)
  - `klines_1m`: `16,834,560 B` -> `5,152,768 B` (**`3.27x`** compression)
  - Local TimescaleDB footprint synced to Neon: **`1,378 MB`** (`244,484` BTC + `242,045` ETH live WebSocket depth updates)
- **Live Order Book Synchronisation:** `38` `periodic_verify` level-by-level REST snapshot replays verified via `lob-ingest verify-snapshots` with **`0` overlap mismatches** (`40` periodic captures synced, `43` logged `data_gaps` events).
- **PostgreSQL `EXPLAIN (ANALYZE, BUFFERS)` Indexing Benchmarks (56.46M+ `agg_trades` rows):**
  - Trade-ID point lookup (`idx_agg_trades_symbol_agg_id`): `96,662.1 ms` -> `39.59 ms` (**`2,441.8x`** speedup, shared buffers `304,923` -> `99`)
  - 7-day whale scan (`qty >= 10.0 BTC`, partial covering `idx_agg_trades_whale_qty`): `22,902.0 ms` -> `6.60 ms` (**`3,467.9x`** speedup, shared buffers `533,996` -> `11`)

For the full 12-table Entity-Relationship diagram, 3NF normalization rationale, and fixed-point `BIGINT` (`1e-8`) schema design, see [docs/ER_AND_DBMS.md](docs/ER_AND_DBMS.md).

---

## Web Application (`apps/web`)

Built with **Next.js 16.5.1 (App Router)**, **React 19.3.1**, **TypeScript 6.0.3**, **Tailwind CSS v4**, **`@neondatabase/serverless`**, **`@vercel/blob`**, **`@vercel/functions` (`metric()`)**, and **Vercel AI SDK `7.1.5`**:

- `/` — **Live Order Book & Microstructure:** Live Binance Spot L2 bids/asks ladder, cumulative `DepthChart`, top-of-book spread (`$` and `bps`), volume-weighted microprice, OBI (`L1`, `L3`, `L5`, `L10`), recent trades, BTC/ETH switching, and Vercel Blob market visuals.
- `/replay` — **Historical Nov 2026 Replay:** Replays `BTCUSDT` and `ETHUSDT` `1m` / `5m` OHLCV windows stored in Neon Postgres with Play/Pause playback speed controls.
- `/trade` — **Paper-Trading Simulator:** Fixed-point `1e-8` `BigInt` book matching (`limit`, `market`, `IOC`, `FOK` in `apps/web/src/lib/fixed.ts`) backed by `Serializable` Neon Postgres transactions (`/api/orders`, `/api/orders/[orderId]`).
- `/health` — **System & Ingestion Health:** Displays synced TimescaleDB compression ratios, SHA-256 `ingest_files`, `data_gaps` log, `EXPLAIN (ANALYZE, BUFFERS)` speedup table, and phase roadmap readiness.
- **Quant Copilot Drawer (`/api/chat`):** Streams AI Gateway responses with tool grounding (`getLiveBookMetrics`, `getPhase2IngestionStats`, `getDatabaseBenchmarks`). If AI Gateway billing verification returns HTTP `403`, `/api/chat` automatically executes the live tools directly and streams grounded quantitative telemetry transparently.

---

## Repository Structure

```text
LOBLab/
├── apps/
│   └── web/                  # Next.js 16.5 App Router + API routes + Neon/Blob sync & live verification
│       ├── scripts/          # sync-neon-and-blob.mjs, verify-live.mjs
│       └── src/
│           ├── app/          # Pages (/, /replay, /trade, /health) & Route Handlers (/api/*)
│           ├── components/   # LobShell, DepthChart, CandleReplayChart, CopilotDrawer
│           └── lib/          # fixed.ts (1e-8 BigInt engine), binance-live.ts, db.ts, copilot-fallback.ts
├── crates/
│   ├── lob-db/               # SQLx + TimescaleDB schema queries & copy loaders
│   └── lob-ingest/           # Binance WS depth recorder (100ms + REST verify) & historical zip loader
├── db/
│   ├── init/                 # Postgres initialization SQL
│   └── migrations/           # Versioned SQL migrations (0001-0005)
├── docs/
│   └── ER_AND_DBMS.md        # 12-table ER diagram, 3NF analysis, and EXPLAIN ANALYZE proofs
├── .github/workflows/ci.yml  # Rust workspace + Next.js web CI checks
├── .env.example              # Safe environment variable template
└── docker-compose.yml        # Resource-capped TimescaleDB (1.5 GB) & Rust recorder (256 MB)
```

---

## Local Setup & Verification

### 1. Local Docker + TimescaleDB + Rust Ingestion

1. Copy `.env.example` to `.env` and set `POSTGRES_PASSWORD`.
2. Start TimescaleDB and the live recorder (all persistent Postgres data stays under `D:\LOBLab\data\pgdata` when cloned on `D:`):
   ```powershell
   docker compose up -d
   ```
3. Run the Rust workspace tests:
   ```powershell
   cargo test --manifest-path crates/Cargo.toml --locked --workspace
   ```

### 2. Next.js Web Application (`apps/web`)

1. Install dependencies and pull Vercel / Neon / Blob environment variables into `apps/web/.env.local` (or populate from `apps/web/.env.example`):
   ```powershell
   Set-Location apps\web
   npm install
   ```
2. Run unit tests, typecheck, ESLint, production build, and live deployed API verification:
   ```powershell
   npm test
   npm run typecheck
   npm run lint
   npm run build
   npm run verify:live
   ```

---

## Roadmap Status

| Phase | Scope | Status |
|---|---|---|
| Phase 1 | Docker Compose, versioned schema, live Binance L2 WebSocket recorder & gap logger | Done |
| Phase 2 | Historical Nov 2026 SHA-256 ingestion, TimescaleDB compression, `EXPLAIN ANALYZE` proofs | Done (`ce09380`) |
| Web Terminal | Next.js 16.5 App Router on Vercel + Neon Postgres + Vercel Blob + AI Copilot | Deployed (`https://loblab.vercel.app`) |
| Phase 3 | Rust (`BTreeMap`, lazy heap) + C17 array ladder LOB & FIFO matching engine via FFI + ASan/UBSan | Pending |
| Phase 4 | Microbenchmark harness (`p50`/`p99` latency & throughput across structures) | Pending |
| Phase 5 | O(1) microstructure features (Python/Rust parity test), walk-forward ML + LightGBM ONNX + backtest | Pending |
| Phase 6–7 | Engine/ML wiring into API/UI, model card, 3-minute demo script & interview Q&A hardening | Pending |
