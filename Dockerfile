# reqlo, for `reqlo run` and `reqlo send` in CI: no window, no app data.
#
#   docker run --rm -v "$PWD:/work" ghcr.io/warriors-vn/reqlo run api/ --env-file .env.staging
#
# The collection is a folder Reqlo synced for Git, a Bruno folder, or a
# Reqlo, Postman, Insomnia or OpenAPI file, read from /work.

FROM rust:1-bookworm AS build
RUN apt-get update && apt-get install -y --no-install-recommends \
      clang mold pkg-config libxkbcommon-dev libxkbcommon-x11-dev \
      libwayland-dev libfontconfig-dev libfreetype-dev libx11-dev \
      libx11-xcb-dev libxcb1-dev libvulkan-dev libasound2-dev \
      libglib2.0-dev libssl-dev \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked -p reqlo && cp target/release/reqlo /reqlo

FROM debian:bookworm-slim
# What the binary links against, and the CAs for https.
RUN apt-get update && apt-get install -y --no-install-recommends \
      ca-certificates libxcb1 libxkbcommon0 libxkbcommon-x11-0 \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --create-home reqlo
COPY --from=build /reqlo /usr/local/bin/reqlo
USER reqlo
WORKDIR /work
ENV REQLO_KEYRING=off
ENTRYPOINT ["reqlo"]
CMD ["run", "--help"]
