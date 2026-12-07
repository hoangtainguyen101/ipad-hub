FROM rust:1-bookworm AS builder
WORKDIR /app
COPY Cargo.toml Cargo.lock* ./
COPY src ./src
COPY static ./static
RUN cargo build --release

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates curl ffmpeg chromium python3 python3-pip unzip \
    && curl -fsSL https://github.com/denoland/deno/releases/latest/download/deno-x86_64-unknown-linux-gnu.zip -o /tmp/deno.zip \
    && unzip -q /tmp/deno.zip -d /usr/local/bin \
    && rm -f /tmp/deno.zip \
    && chmod +x /usr/local/bin/deno \
    && pip3 install --no-cache-dir --break-system-packages "yt-dlp[default]" \
    && deno --version && yt-dlp --version \
    && rm -rf /var/lib/apt/lists/*
RUN useradd -m -u 1000 user
COPY --from=builder /app/target/release/ipad-hub /usr/local/bin/ipad-hub
USER user
ENV HOME=/home/user PORT=7860 CHROME_PATH=/usr/bin/chromium
EXPOSE 7860
CMD ["/usr/local/bin/ipad-hub"]
