FROM rust:1.100.1-slim-bookworm AS builder

WORKDIR /app
RUN apt-get update && apt-get install -y --no-install-recommends \
    build-essential cmake pkg-config ca-certificates \
    && rm -rf /var/lib/apt/lists/*

COPY crates/Cargo.toml crates/Cargo.lock crates/
COPY crates/lob-db/Cargo.toml crates/lob-db/Cargo.toml
COPY crates/lob-engine/Cargo.toml crates/lob-engine/Cargo.toml
COPY crates/lob-engine/build.rs crates/lob-engine/build.rs
COPY crates/lob-engine/c crates/lob-engine/c
COPY crates/lob-ingest/Cargo.toml crates/lob-ingest/Cargo.toml

# Pre-cache dependencies cleanly
RUN mkdir -p crates/lob-db/src crates/lob-engine/src crates/lob-ingest/src && \
    echo "pub fn dummy() {}" > crates/lob-db/src/lib.rs && \
    echo "pub fn dummy() {}" > crates/lob-engine/src/lib.rs && \
    echo "pub fn dummy() {}" > crates/lob-ingest/src/lib.rs && \
    echo "fn main() {}" > crates/lob-ingest/src/main.rs && \
    cargo build --manifest-path crates/Cargo.toml --locked --release -j 4 --bin lob-ingest && \
    rm -rf crates/lob-db/src crates/lob-engine/src crates/lob-ingest/src

COPY db/migrations db/migrations
COPY crates/lob-db crates/lob-db
COPY crates/lob-engine crates/lob-engine
COPY crates/lob-ingest crates/lob-ingest

RUN touch crates/lob-db/src/lib.rs crates/lob-engine/src/lib.rs crates/lob-ingest/src/lib.rs crates/lob-ingest/src/main.rs && \
    cargo build --manifest-path crates/Cargo.toml --locked --release -j 4 --bin lob-ingest && \
    strip crates/target/release/lob-ingest

FROM debian:bookworm-slim AS runtime

RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/* && \
    groupadd --system --gid 10001 loblab && \
    useradd --system --uid 10001 --gid loblab --create-home loblab

COPY --from=builder /app/crates/target/release/lob-ingest /usr/local/bin/lob-ingest

USER loblab
ENTRYPOINT ["lob-ingest"]
CMD ["record"]
