# syntax=docker/dockerfile:1
# check=skip=SecretsUsedInArgOrEnv
# AIRHAND_WEB_KEY holds the TLS key file path inside /data, not a secret literal.
# Airhand 网页控制台：控制端跑在容器里，在浏览器里使用。构建上下文是仓库根目录（见 web/docker-compose.yml）。
# ── 控制台界面（React，与桌面版同一份）──────────────────
FROM node:22-bookworm-slim AS ui
WORKDIR /ui
ARG NPM_REGISTRY=
COPY client/package.json client/package-lock.json ./
RUN --mount=type=cache,id=airhand-npm,target=/root/.npm \
    if [ -n "$NPM_REGISTRY" ]; then npm config set registry "$NPM_REGISTRY"; fi \
 && npm ci --no-audit --no-fund
COPY client/index.html client/vite.config.ts client/tsconfig.json ./
COPY client/public ./public
COPY client/scripts/build-riv-web.mjs ./scripts/
COPY client/src-tauri/Cargo.lock ./src-tauri/
COPY client/src ./src
RUN npm run build

# ── 服务（Rust）──────────────────────────────────────
# web/ 是独立的 Cargo 工作区，只用到 crates/ 里的两个库，不需要根目录的工作区和中转服务器
FROM rust:1-slim-bookworm AS builder
WORKDIR /src/web
ARG TARGETARCH
ARG CARGO_PROFILE_RELEASE_LTO=thin
ARG CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16
ARG CARGO_MIRROR_INDEX=
COPY crates /src/crates
COPY web/Cargo.toml web/Cargo.lock ./
COPY web/src ./src
RUN --mount=type=cache,id=airhand-cargo-registry,target=/usr/local/cargo/registry \
    --mount=type=cache,id=airhand-web-target-${TARGETARCH},target=/src/web/target,sharing=locked \
    set -- cargo build --release --locked; \
    if [ -n "$CARGO_MIRROR_INDEX" ]; then \
      set -- "$@" --config 'source.crates-io.replace-with="mirror"' --config "source.mirror.registry=\"$CARGO_MIRROR_INDEX\""; \
    fi; \
    "$@" \
 && cp target/release/airhand-web /airhand-web

# ── 运行（debian:bookworm-slim，以 root 运行）──────────────
# 以 root 运行（不设 USER）：挂载进来的 /data 不管属于谁都写得进去。目录不存在时 Docker 替你建的属于 root，
# 自己 mkdir 的属于你的用户，非 root 用户都写不进去，服务会因为写不了证书而退出。代价：data/ 里生成的文件在宿主机上属于 root。
FROM debian:bookworm-slim
COPY --from=builder /airhand-web /usr/local/bin/airhand-web
COPY --from=ui /ui/dist /usr/share/airhand/www
ENV AIRHAND_WEB_LISTEN=0.0.0.0:8090 \
    AIRHAND_WEB_ROOT=/usr/share/airhand/www \
    AIRHAND_WEB_CERT=/data/cert.pem \
    AIRHAND_WEB_KEY=/data/key.pem \
    AIRHAND_SERVER_TRUST=/data/server-trust.txt \
    AIRHAND_WEB_IDENTITY=/data/controller-key.txt \
    RUST_LOG=info
VOLUME ["/data"]
# HTTP 和 HTTPS 共用这一个端口
EXPOSE 8090/tcp
ENTRYPOINT ["/usr/local/bin/airhand-web"]
