# Reproducible Zero-WASI QuickJS-NG Guest Build
#
# Pins exact upstream release tarballs + SHA-256 checksums for both:
#   - WebAssembly/wasi-sdk (wasi-sdk-35.0)
#   - quickjs-ng/quickjs (v0.18.0)
#
# Fails closed if ANY `wasi_snapshot_preview1` import survives into the final
# `quickjs_guest.wasm` module.

FROM debian:bookworm-slim@sha256:98f4b71de414932439ac6ac690d7060df1f27161073c5036a7553723881bffbe AS builder

ARG TARGETARCH
ARG WASI_SDK_VER=35
ARG WASI_SDK_FULL=35.0
ARG WASI_SDK_SHA256_ARM64=9f80f1cf1a9fcbcd205a9ac1f0a73b3e979b1f21a91838969429a4fd6401c76d
ARG WASI_SDK_SHA256_AMD64=92848e3c1e3ba924d88489232ab916af7e7ff143ae9dd5f0e437ee0ba4e88d72
ARG QUICKJS_VER=v0.18.0
ARG QUICKJS_SHA256=28bcd89aa3683fd2a946537e5ce3f11cc46b5cbf3383c7561aaef3df5ff9f1dd

RUN apt-get update && apt-get install -y --no-install-recommends \
        ca-certificates curl tar xz-utils \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /build

RUN set -eu; \
    case "${TARGETARCH:-$(dpkg --print-architecture)}" in \
        arm64) WASI_ARCH="arm64-linux"; WASI_SHA="${WASI_SDK_SHA256_ARM64}" ;; \
        amd64) WASI_ARCH="x86_64-linux"; WASI_SHA="${WASI_SDK_SHA256_AMD64}" ;; \
        *) echo "Unsupported arch: ${TARGETARCH}" >&2; exit 1 ;; \
    esac; \
    curl -fsSL "https://github.com/WebAssembly/wasi-sdk/releases/download/wasi-sdk-${WASI_SDK_VER}/wasi-sdk-${WASI_SDK_FULL}-${WASI_ARCH}.tar.gz" -o wasi-sdk.tar.gz; \
    echo "${WASI_SHA}  wasi-sdk.tar.gz" | sha256sum -c -; \
    mkdir -p /opt/wasi-sdk && tar -xzf wasi-sdk.tar.gz --strip-components=1 -C /opt/wasi-sdk; \
    rm -f wasi-sdk.tar.gz

RUN set -eu; \
    curl -fsSL "https://github.com/quickjs-ng/quickjs/archive/refs/tags/${QUICKJS_VER}.tar.gz" -o quickjs.tar.gz; \
    echo "${QUICKJS_SHA256}  quickjs.tar.gz" | sha256sum -c -; \
    mkdir -p /build/quickjs && tar -xzf quickjs.tar.gz --strip-components=1 -C /build/quickjs; \
    rm -f quickjs.tar.gz

COPY bridge.c no_wasi_stubs.c /build/src/

RUN set -eu; \
    CC="/opt/wasi-sdk/bin/clang"; \
    CFLAGS="-Oz -mcpu=mvp -DNDEBUG -D_GNU_SOURCE -D_WASI_EMULATED_PROCESS_CLOCKS -D_WASI_EMULATED_SIGNAL -mno-bulk-memory -fno-builtin-memcpy -fno-builtin-memmove -fno-builtin-memset -ffunction-sections -fdata-sections -fno-exceptions -fdebug-prefix-map=/build=. -I/build/quickjs"; \
    "$CC" $CFLAGS -c /build/quickjs/dtoa.c -o /build/dtoa.o; \
    "$CC" $CFLAGS -c /build/quickjs/libregexp.c -o /build/libregexp.o; \
    "$CC" $CFLAGS -c /build/quickjs/libunicode.c -o /build/libunicode.o; \
    "$CC" $CFLAGS -c /build/quickjs/quickjs.c -o /build/quickjs.o; \
    "$CC" $CFLAGS -Wall -Wextra -Werror -c /build/src/no_wasi_stubs.c -o /build/no_wasi_stubs.o; \
    "$CC" $CFLAGS -Wall -Wextra -Werror -c /build/src/bridge.c -o /build/bridge.o; \
    "$CC" -Oz -mcpu=mvp -mno-bulk-memory -mexec-model=reactor \
        -Wl,--allow-multiple-definition \
        -Wl,--gc-sections \
        -Wl,--strip-all \
        -Wl,--stack-first \
        -Wl,-z,stack-size=1048576 \
        -Wl,--max-memory=16777216 \
        -Wl,--export=guest_alloc \
        -Wl,--export=guest_free \
        -Wl,--export=guest_run \
        -Wl,--export-memory \
        /build/bridge.o \
        /build/no_wasi_stubs.o \
        /build/quickjs.o \
        /build/dtoa.o \
        /build/libregexp.o \
        /build/libunicode.o \
        -lm \
        -o /build/quickjs_guest.wasm; \
    if grep -a -q "wasi_snapshot_preview1" /build/quickjs_guest.wasm; then \
        echo "FATAL: wasi_snapshot_preview1 import leaked into quickjs_guest.wasm!" >&2; \
        exit 1; \
    fi; \
    sha256sum /build/quickjs_guest.wasm > /build/quickjs_guest.wasm.sha256; \
    cat /build/quickjs_guest.wasm.sha256

FROM scratch AS artifact
COPY --from=builder /build/quickjs_guest.wasm /quickjs_guest.wasm
COPY --from=builder /build/quickjs_guest.wasm.sha256 /quickjs_guest.wasm.sha256
