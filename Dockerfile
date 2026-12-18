# syntax=docker/dockerfile:1

FROM rust:1.94-bookworm AS builder
WORKDIR /build

COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --release --locked --bin ferricache

FROM debian:bookworm-slim

RUN groupadd --system ferricache \
    && useradd --system --gid ferricache --home-dir /nonexistent --no-create-home ferricache \
    && mkdir -p /data/public \
    && chown -R ferricache:ferricache /data

COPY --from=builder /build/target/release/ferricache /usr/local/bin/ferricache
COPY ferricache.toml /etc/ferricache/ferricache.toml

WORKDIR /data
USER ferricache
EXPOSE 8080

ENTRYPOINT ["/usr/local/bin/ferricache"]
CMD ["--config", "/etc/ferricache/ferricache.toml"]
