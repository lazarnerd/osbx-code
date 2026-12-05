# syntax=docker/dockerfile:1.7
# Multi-stage build for the osbx-code-agent Kit v3 mixin.
# Build context must be the repository root so workspace crates are available:
#   docker build -f kits/mixins/osbx-code-agent/osbx-code-agent.dockerfile .

ARG RUST_VERSION=1
ARG TARGETARCH=amd64

FROM rust:${RUST_VERSION}-bookworm AS builder

ARG TARGETARCH

RUN apt-get update && apt-get install -y --no-install-recommends \
        ca-certificates \
        cmake \
        make \
        musl-tools \
        perl \
        pkg-config \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /src

# Copy Rust workspace manifests and sources.
COPY Cargo.toml Cargo.lock* ./
COPY crates ./crates

# Compile a fully static musl binary for the target architecture.
RUN set -eux; \
    case "${TARGETARCH}" in \
        amd64|x86_64) \
            MUSL_TARGET="x86_64-unknown-linux-musl"; \
            export CC_x86_64_unknown_linux_musl="musl-gcc" \
            ;; \
        arm64|aarch64) \
            MUSL_TARGET="aarch64-unknown-linux-musl"; \
            export CC_aarch64_unknown_linux_musl="musl-gcc" \
            ;; \
        *) echo "Unsupported TARGETARCH: ${TARGETARCH}" >&2; exit 1 ;; \
    esac; \
    rustup target add "${MUSL_TARGET}"; \
    cargo build --release --locked --target "${MUSL_TARGET}" --bin osbx-code-agent \
      || cargo build --release --target "${MUSL_TARGET}" --bin osbx-code-agent; \
    cp "target/${MUSL_TARGET}/release/osbx-code-agent" /tmp/osbx-code-agent; \
    strip /tmp/osbx-code-agent || true

# Stage mixin filesystem overlay for Kit v3 composition.
FROM scratch AS mixin

COPY --from=builder --chmod=0755 /tmp/osbx-code-agent /usr/local/bin/osbx-code-agent
COPY --chmod=0755 kits/mixins/osbx-code-agent/startup.sh /usr/local/bin/osbx-code-agent-startup
COPY kits/mixins/osbx-code-agent/osbx-code-agent.yaml /usr/share/sandbox/kit/osbx-code-agent/kit.yaml
