# syntax=docker/dockerfile:1.7

# ---------- Frontend build ----------
FROM node:22-bookworm-slim AS web
WORKDIR /web
COPY web/package.json web/package-lock.json ./
COPY web/app/package.json ./app/
COPY web/markdown/package.json ./markdown/
COPY web/rendering/package.json ./rendering/
# Playwright (browser tests) is not needed for the build.
ENV PLAYWRIGHT_SKIP_BROWSER_DOWNLOAD=1
RUN npm ci --no-audit --no-fund
COPY web ./
RUN npm run build

# ---------- Rust build ----------
FROM rust:1-bookworm AS builder
WORKDIR /src
# Without rust-toolchain.toml: it would download a second compiler beside the one of this image.
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY migrations ./migrations
COPY designs ./designs
# Locked: another build at the same time would put its program here before it is copied.
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,id=axiom-target,target=/src/target,sharing=locked \
    cargo build --release --locked -p axiom && cp target/release/axiom /usr/local/bin/axiom

# ---------- Plugins (WebAssembly) ----------
FROM rust:1-bookworm AS plugins
WORKDIR /plugins
COPY plugins ./
RUN rustup target add wasm32-unknown-unknown \
    && for p in */build.sh; do sh "$p"; done \
    && rm -rf */backend/target

# ---------- Runtime ----------
FROM debian:bookworm-slim AS runtime
ARG AXIOM_VERSION=dev
LABEL org.opencontainers.image.title="AXIOM" \
      org.opencontainers.image.description="Pentest reporting platform" \
      org.opencontainers.image.version="${AXIOM_VERSION}" \
      org.opencontainers.image.source="https://github.com/SECURITY-BUFFOR/AXIOM" \
      org.opencontainers.image.licenses="AGPL-3.0-or-later"
ENV DEBIAN_FRONTEND=noninteractive
# A new value gets the packages anew, such as Chromium. Otherwise Docker keeps those of the first build.
ARG SYSTEM_PACKAGES=
RUN apt-get update && apt-get install -y --no-install-recommends \
        ca-certificates curl tini libssl3 \
        chromium fonts-noto fonts-noto-color-emoji fonts-noto-cjk fontconfig \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --uid 1000 --create-home --shell /bin/bash axiom \
    && mkdir -p /data /app/web /app/plugins && chown axiom:axiom /data

COPY --from=builder /usr/local/bin/axiom /usr/local/bin/axiom
COPY --from=web /web/dist /app/web
COPY --from=web /web/rendering/dist/bundle.js /app/rendering/bundle.js
COPY --from=plugins /plugins /app/plugins

ENV MEDIA_ROOT=/data \
    FRONTEND_DIR=/app/web \
    PDF_RENDER_SCRIPT_PATH=/app/rendering/bundle.js \
    CHROMIUM_EXECUTABLE=/usr/bin/chromium \
    PLUGIN_DIRS=/plugins,/app/plugins \
    BIND_ADDRESS=0.0.0.0:8000 \
    RUST_LOG=info

RUN chmod -R a-w /app && chown -R root:root /app
USER 1000
WORKDIR /app
VOLUME ["/data"]
EXPOSE 8000
ENTRYPOINT ["tini", "--", "axiom"]
CMD ["serve"]
