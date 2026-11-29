# Source context is produced by package_source.py from a frozen working tree.
FROM node:22-bookworm AS web-build
WORKDIR /source
COPY apps/web/dsh-session-build/package.json apps/web/dsh-session-build/package-lock.json ./apps/web/dsh-session-build/
RUN cd apps/web/dsh-session-build && npm ci
COPY apps/web/dsh-session-build/ ./apps/web/dsh-session-build/
COPY apps/web/vendor/dsh/ ./apps/web/vendor/dsh/
COPY Scripts/verify_dsh_vendor.mjs ./Scripts/verify_dsh_vendor.mjs
RUN node Scripts/verify_dsh_vendor.mjs apps/web/vendor/dsh \
    && cmp apps/web/vendor/dsh/boot-facade.js apps/web/dsh-session-build/scripts/templates/boot-facade.js \
    && cd apps/web/dsh-session-build && npm run build:isolated
COPY THIRD_PARTY_NOTICES.md ./THIRD_PARTY_NOTICES.md
RUN cp THIRD_PARTY_NOTICES.md apps/web/public/dsh-session/THIRD_PARTY_NOTICES.md \
    && node Scripts/verify_dsh_vendor.mjs apps/web/public/dsh-session/vendor/dsh \
    && test -s apps/web/public/dsh-session/index.html \
    && test -s apps/web/public/dsh-session/isolated-session.js \
    && test -s apps/web/public/dsh-session/isolated-session.css
COPY apps/web/package.json apps/web/package-lock.json ./apps/web/
RUN cd apps/web && npm ci
COPY apps/web/ ./apps/web/
# The published UI must omit development-only owner/demo affordances.
ENV VITE_PHAROS_PROFILE=production
RUN cd apps/web && npm run build \
    && test -s dist/dsh-session/index.html \
    && test -s dist/dsh-session/isolated-session.js \
    && test -s dist/dsh-session/isolated-session.css \
    && cmp /source/THIRD_PARTY_NOTICES.md dist/dsh-session/THIRD_PARTY_NOTICES.md \
    && cmp /source/apps/web/vendor/dsh/boot-facade.js dist/dsh-session/vendor/dsh/boot-facade.js \
    && cmp /source/apps/web/vendor/dsh/boot-graph.js dist/dsh-session/vendor/dsh/boot-graph.js \
    && node /source/Scripts/verify_dsh_vendor.mjs dist/dsh-session/vendor/dsh

FROM rust:1.95.0-bookworm AS server-build
ARG CARGO_BUILD_JOBS=1
RUN apt-get update && apt-get install -y --no-install-recommends pkg-config libicu-dev libclang-dev clang cmake libssl-dev && rm -rf /var/lib/apt/lists/*
WORKDIR /source
COPY rust/ ./rust/
ENV RUST_ICU_MAJOR_VERSION_NUMBER=72
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    test "$(pkg-config --modversion icu-i18n | cut -d. -f1)" = "$RUST_ICU_MAJOR_VERSION_NUMBER" \
    && cargo build --manifest-path rust/Cargo.toml --locked --release -p pharos-server-host --features worker -j "${CARGO_BUILD_JOBS}"

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates libicu72 libssl3 && rm -rf /var/lib/apt/lists/* && groupadd --gid 10001 pharos && useradd --uid 10001 --gid 10001 --no-create-home --home-dir /nonexistent --shell /usr/sbin/nologin pharos
COPY --from=server-build /source/rust/target/release/pharos-server-host /usr/local/bin/pharos-server-host
COPY --from=web-build /source/apps/web/dist/ /opt/pharos/web/
USER 10001:10001
ENV PHAROS_PUBLIC_ORIGIN=https://pharos.constpi.com
ENTRYPOINT ["/usr/local/bin/pharos-server-host"]
CMD ["serve", "/var/lib/pharos/data", "/opt/pharos/web", "/run/pharos/secret", "127.0.0.1:18791"]
