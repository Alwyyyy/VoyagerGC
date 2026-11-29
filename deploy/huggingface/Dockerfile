FROM rust:1.83-slim AS builder
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
COPY crates/voyager-relay crates/voyager-relay
COPY crates/voyager-protocol crates/voyager-protocol
COPY crates/voyager-transport crates/voyager-transport
COPY crates/voyager-host/Cargo.toml crates/voyager-host/Cargo.toml
COPY crates/voyager-client-core/Cargo.toml crates/voyager-client-core/Cargo.toml
RUN mkdir -p crates/voyager-host/src crates/voyager-client-core/src && \
    echo "fn main() {}" > crates/voyager-host/src/main.rs && \
    echo "" > crates/voyager-client-core/src/lib.rs && \
    echo "fn main() {}" > crates/voyager-client-core/src/main.rs && \
    cargo build --release -p voyager-relay

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y ca-certificates && rm -rf /var/lib/apt/lists/*
COPY --from=builder /app/target/release/voyager-relay /usr/local/bin/voyager-relay
ENV PORT=7860
EXPOSE 7860
CMD ["voyager-relay"]
