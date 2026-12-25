FROM rust:1.100.1-slim-trixie@sha256:ad7ede69a91f2774ba938f9beeb7971568f056854f269b7be7b27cfb4d72062e AS builder

RUN apt-get update \
    && apt-get install -y --no-install-recommends build-essential cmake perl pkg-config \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /build
ARG CARGO_BUILD_JOBS=6
COPY Cargo.toml Cargo.lock ./
RUN mkdir src && printf 'fn main() {}\n' > src/main.rs \
    && cp Cargo.toml Cargo.toml.original \
    && printf '\n[lints.cargo]\nunused_dependencies = "allow"\n' >> Cargo.toml \
    && cargo build --release --locked --jobs "$CARGO_BUILD_JOBS" \
    && cargo clean --release --package rust-telegram-file-to-link-bot \
    && mv Cargo.toml.original Cargo.toml \
    && rm src/main.rs

COPY src/ src/
COPY templates/ templates/
COPY static/ static/
RUN cargo build --release --frozen --jobs "$CARGO_BUILD_JOBS" --bin rust-telegram-file-to-link-bot

FROM debian:trixie-slim@sha256:faa19aad47c2bab02ff384beff2e98af8a452d6a089015a639b502e123d48979

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl gosu \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --gid 10001 bot \
    && useradd --uid 10001 --gid bot --create-home --shell /usr/sbin/nologin bot \
    && install -d -m 0700 -o bot -g bot /app/uploads

WORKDIR /app
COPY LICENSE NOTICE /usr/share/doc/rust-telegram-file-to-link-bot/
COPY --from=builder /build/target/release/rust-telegram-file-to-link-bot /usr/local/bin/

ENV HOME=/home/bot PORT=8000 SHUTDOWN_GRACE_SECONDS=60
STOPSIGNAL SIGTERM
EXPOSE 8000
HEALTHCHECK --interval=30s --timeout=5s --start-period=60s --retries=3 \
    CMD curl -fsS --noproxy '*' --max-time 3 "http://127.0.0.1:${PORT:-8000}/ready" > /dev/null || exit 1

ENTRYPOINT ["/bin/sh", "-ec", "if [ \"$(id -u)\" = 0 ]; then chown 10001:10001 /app/uploads && chmod u+rwx /app/uploads || exit 1; exec gosu bot \"$@\"; fi; exec \"$@\"", "entrypoint"]
CMD ["/usr/local/bin/rust-telegram-file-to-link-bot"]
