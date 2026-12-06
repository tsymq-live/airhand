# syntax=docker/dockerfile:1
# check=skip=SecretsUsedInArgOrEnv
# AIRHAND_KEY holds the TLS key file path inside /data, not a secret literal.
# ── 前端管理后台与账号门户（React + Vite）──────────────────
FROM node:22-bookworm-slim AS ui
WORKDIR /ui
ARG NPM_REGISTRY=
COPY admin/package.json admin/package-lock.json ./
RUN --mount=type=cache,id=airhand-npm,target=/root/.npm \
    if [ -n "$NPM_REGISTRY" ]; then npm config set registry "$NPM_REGISTRY"; fi \
 && npm ci --no-audit --no-fund
COPY admin/index.html admin/vite.config.ts admin/tsconfig.json ./
COPY admin/public ./public
COPY admin/src ./src
RUN npm run build

# ── 构建（Rust）──────────────────────────────────────────
FROM rust:1-slim-bookworm AS builder
WORKDIR /src
ARG TARGETARCH
ARG CARGO_PROFILE_RELEASE_LTO=thin
ARG CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16
ARG CARGO_MIRROR_INDEX=
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY server ./server
RUN --mount=type=cache,id=airhand-cargo-registry,target=/usr/local/cargo/registry \
    --mount=type=cache,id=airhand-server-target-${TARGETARCH},target=/src/target,sharing=locked \
    set -- cargo build --release --locked -p airhand-server; \
    if [ -n "$CARGO_MIRROR_INDEX" ]; then \
      set -- "$@" --config 'source.crates-io.replace-with="mirror"' --config "source.mirror.registry=\"$CARGO_MIRROR_INDEX\""; \
    fi; \
    "$@" \
 && cp target/release/airhand-server /airhand-server

# ── 运行（CI 复用 server-linux 预编译二进制，避免重复编译 Rust）──
FROM debian:bookworm-slim AS prebuilt
ARG SERVER_BIN=airhand-server
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/*
COPY ${SERVER_BIN} /usr/local/bin/airhand-server
COPY --from=ui /ui/dist /usr/share/airhand/admin
ENV AIRHAND_LISTEN=0.0.0.0:4433 \
    AIRHAND_HTTP_LISTEN=0.0.0.0:8443 \
    AIRHAND_HTTP_ROOT=/usr/share/airhand/admin \
    AIRHAND_CERT=/data/cert.pem \
    AIRHAND_KEY=/data/key.pem \
    RUST_LOG=info
VOLUME ["/data"]
EXPOSE 4433/udp 8443/tcp
ENTRYPOINT ["/usr/local/bin/airhand-server"]

# ── 运行（debian:bookworm-slim，以 root 运行）──────────────
# 以 root 运行（不设 USER）：挂载进来的 /data 不管属于谁都写得进去。目录不存在时 Docker 替你建的属于 root，
# 自己 mkdir 的属于你的用户，非 root 用户都写不进去，服务会因为写不了证书而退出。代价：data/ 里生成的文件在宿主机上属于 root。
FROM debian:bookworm-slim
# 直接复用 builder 自带的根证书，避免运行阶段再联网 apt-get，同时满足 OAuth 等 HTTPS 外呼校验
COPY --from=builder /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-certificates.crt
COPY --from=builder /airhand-server /usr/local/bin/airhand-server
COPY --from=ui /ui/dist /usr/share/airhand/admin
ENV AIRHAND_LISTEN=0.0.0.0:4433 \
    AIRHAND_HTTP_LISTEN=0.0.0.0:8443 \
    AIRHAND_HTTP_ROOT=/usr/share/airhand/admin \
    AIRHAND_CERT=/data/cert.pem \
    AIRHAND_KEY=/data/key.pem \
    RUST_LOG=info
VOLUME ["/data"]
EXPOSE 4433/udp 8443/tcp
ENTRYPOINT ["/usr/local/bin/airhand-server"]
