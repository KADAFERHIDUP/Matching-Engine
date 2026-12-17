# Tahap 1: build biner rilis. Tidak ada dependensi crate, jadi build tidak butuh internet
# selain image Rust itu sendiri.
FROM rust:1-slim AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --release --bin server --bin replay

# Tahap 2: image kecil, jalan sebagai pengguna non-root.
FROM debian:bookworm-slim
RUN useradd --system --uid 10001 --home /app matching \
 && mkdir -p /data \
 && chown matching /data
WORKDIR /app
COPY --from=build /src/target/release/server /src/target/release/replay /app/
COPY docs /app/docs
ENV PORT=8080 \
    DATA_DIR=/data \
    STATIC_DIR=/app/docs \
    TRUST_PROXY=1
USER matching
EXPOSE 8080
VOLUME ["/data"]
CMD ["/app/server"]
