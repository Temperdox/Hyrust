# Hyrust daemon with the web UI, as one small static image for Linux hosts
# such as a TrueNAS SCALE app. Everything is pure Rust, so the Rust stage
# needs no C toolchain; the binaries link statically against musl through
# rust-lld (see .cargo/config.toml) and run from a bare Alpine base.
#
#   docker build -t hyrust .
#   docker run -v /path/to/library:/library -p 8787:8787 hyrust
#
# See docker-compose.yml for the TrueNAS layout and first-run key creation.

# ---- web app -------------------------------------------------------------
FROM node:22-alpine AS web
WORKDIR /src/apps/web
COPY apps/web/package.json apps/web/package-lock.json ./
RUN npm ci --no-audit --no-fund
COPY apps/web ./
ARG BUILD_ID=docker
ENV BUILD_ID=$BUILD_ID
RUN npm run build

# ---- daemon, CLI and MCP server -----------------------------------------
FROM rust:1-alpine AS build
# The image's own gcc is only the link driver; musl-dev supplies libc for
# the host-side proc-macro dylibs. The repository's .cargo/config.toml is
# deliberately not copied: its rust-lld cross-link setup is for building
# Linux binaries from a Windows host without a C toolchain, and on a musl
# host it would be applied to the proc-macro builds too, which fail.
RUN apk add --no-cache musl-dev
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
RUN cargo build --release --locked -p hyrustd -p hyrust-cli -p hyrust-mcp \
    && mkdir -p /out \
    && cp target/release/hyrustd target/release/hyrust target/release/hyrust-mcp /out/ \
    && (strip /out/* || true)

# ---- runtime -------------------------------------------------------------
FROM alpine:3.21
# ffmpeg (ffmpeg + ffprobe) makes video thumbnails; found on PATH.
RUN apk add --no-cache ca-certificates tini ffmpeg
COPY --from=build /out/hyrustd /out/hyrust /out/hyrust-mcp /usr/local/bin/
COPY --from=web /src/apps/web/dist /app/web
# Not root: a flaw in the daemon then reaches only what this user can.
# /library is created owned by it so an empty named volume starts writable.
RUN addgroup -S -g 10001 hyrust && adduser -S -D -H -u 10001 -G hyrust -s /sbin/nologin hyrust && mkdir -p /library && chown hyrust:hyrust /library
USER 10001:10001
ENV HYRUST_ROOT=/library \
    HYRUST_BIND=0.0.0.0:8787 \
    HYRUST_WEB_DIR=/app/web
VOLUME ["/library"]
EXPOSE 8787
HEALTHCHECK --interval=30s --timeout=5s --start-period=20s \
    CMD wget -qO- http://127.0.0.1:8787/api/v1/version >/dev/null || exit 1
# --init creates the library on an empty volume and opens it otherwise.
ENTRYPOINT ["tini", "--", "hyrustd", "--init"]
