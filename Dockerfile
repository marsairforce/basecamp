# syntax=docker/dockerfile:1
# Two images from one file (fleet pattern):
#   docker build --target api -t basecamp-api .   Rust API, seeds itself on first start
#   docker build --target web -t basecamp-web .   nginx + SvelteKit build, proxies /api
# `docker compose up --build` builds and wires both.

FROM rust:1-bookworm AS api-build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
RUN mkdir src && echo 'fn main() {}' > src/main.rs && cargo build --release && rm -rf src
COPY migrations ./migrations
COPY data ./data
COPY src ./src
RUN touch src/main.rs && cargo build --release

FROM debian:bookworm-slim AS api
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --create-home --home-dir /app app \
    && mkdir -p /app/db /app/data && chown -R app /app
WORKDIR /app
COPY --from=api-build /src/target/release/basecamp /usr/local/bin/basecamp
COPY data ./data
USER app
ENV BIND_ADDR=0.0.0.0:3000 \
    DATABASE_URL=sqlite:///app/db/basecamp.db?mode=rwc \
    DATA_DIR=/app/data
EXPOSE 3000
VOLUME /app/db
ENTRYPOINT ["basecamp"]

FROM node:24-alpine AS web-build
WORKDIR /web
COPY web/package.json web/package-lock.json ./
RUN npm ci
COPY web ./
RUN npm run build

FROM nginx:1.27-alpine AS web
COPY docker/nginx.conf /etc/nginx/conf.d/default.conf
COPY --from=web-build /web/build /usr/share/nginx/html
EXPOSE 80
