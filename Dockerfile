FROM rust:1-bookworm AS builder
WORKDIR /app
COPY Cargo.toml Cargo.lock* ./
COPY src ./src
COPY static ./static
RUN cargo build --release

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates curl ffmpeg chromium nodejs python3 \
    && curl -fsSL https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp -o /usr/local/bin/yt-dlp \
    && chmod +x /usr/local/bin/yt-dlp \
    && yt-dlp --version \
    && rm -rf /var/lib/apt/lists/*
RUN useradd -m -u 1000 user
COPY --from=builder /app/target/release/ipad-hub /usr/local/bin/ipad-hub
USER user
ENV HOME=/home/user PORT=7860 CHROME_PATH=/usr/bin/chromium
EXPOSE 7860
CMD ["/usr/local/bin/ipad-hub"]
