# syntax=docker/dockerfile:1
# ── 前端管理后台与账号门户（React + Vite）──────────────────
FROM node:22-bookworm-slim AS ui
WORKDIR /ui
COPY admin/package.json admin/package-lock.json ./
RUN --mount=type=cache,target=/root/.npm npm ci --no-audit --no-fund
COPY admin/index.html admin/vite.config.ts admin/tsconfig.json ./
COPY admin/public ./public
COPY admin/src ./src
RUN npm run build

# ── 构建（Rust）──────────────────────────────────────────
FROM rust:1-slim-bookworm AS builder
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY server ./server
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked -p airhand-server \
 && cp target/release/airhand-server /airhand-server

# ── 运行（distroless，无 shell，以 root 运行）────────────
# 以 root 运行（不用 :nonroot 标签、不设 USER）：挂载进来的 /data 不管属于谁都写得进去。目录不存在时 Docker 替你建的属于 root，
# 自己 mkdir 的属于你的用户，nonroot（65532）都写不进去，服务会因为写不了证书而退出。代价：data/ 里生成的文件在宿主机上属于 root。
FROM gcr.io/distroless/cc-debian12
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
