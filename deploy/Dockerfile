# syntax=docker/dockerfile:1.7
#
# edytlab-server for linux/amd64 and linux/arm64, from one Dockerfile.
#
#   docker buildx build -f deploy/Dockerfile --platform linux/arm64 -t edytlab-server:arm64 --load .
#
# The builder always runs on the build machine's own architecture
# ($BUILDPLATFORM) and cross-compiles to $TARGETARCH, because building Rust
# under QEMU emulation is many times slower. Only the server crate is built:
# `cargo build -p web-server`, never the workspace, since a workspace build
# unifies the desktop's features and links the OS keychain back in.

ARG RUST_VERSION=1.90
# Debian 13: the distroless debian12 base lagged Debian's own security
# fixes (Trivy, 23 Dec: 3 HIGH in libc6/libssl3 with fixes out; debian13: 1,
# no fix yet). The binary needs glibc 2.35 at most.
ARG DEBIAN=trixie
# Docker Hub limits anonymous pulls (429); mirror.gcr.io serves the same
# official images. Pass --build-arg HUB=docker.io/library to use the Hub.
ARG HUB=mirror.gcr.io/library

# ---------------------------------------------------------------- builder
FROM --platform=$BUILDPLATFORM ${HUB}/rust:${RUST_VERSION}-${DEBIAN} AS builder
ARG TARGETARCH
WORKDIR /src

# Toolchain and -dev packages for the target. The build scripts of libdbus-sys
# and alsa-sys need the headers and pkg-config; the finished binary links only
# glibc, libm and libgcc_s (checked with ldd). /cross.env holds the variables
# the build step needs; it is empty when build and target are the same.
ARG BUILDARCH
RUN set -eux; \
    case "$TARGETARCH" in \
      amd64) triple=x86_64-unknown-linux-gnu;  gnu=x86_64-linux-gnu;  pkg=x86-64-linux-gnu ;; \
      arm64) triple=aarch64-unknown-linux-gnu; gnu=aarch64-linux-gnu; pkg=aarch64-linux-gnu ;; \
      *) echo "unsupported TARGETARCH $TARGETARCH" >&2; exit 1 ;; \
    esac; \
    dpkg --add-architecture "$TARGETARCH"; \
    apt-get update; \
    extra=""; : > /cross.env; \
    if [ "$TARGETARCH" != "$BUILDARCH" ]; then \
      extra="gcc-$pkg g++-$pkg libc6-dev-$TARGETARCH-cross"; \
      upper=$(echo "$triple" | tr 'a-z-' 'A-Z_'); lower=$(echo "$triple" | tr '-' '_'); \
      printf 'export CARGO_TARGET_%s_LINKER=%s-gcc CC_%s=%s-gcc CXX_%s=%s-g++ PKG_CONFIG_ALLOW_CROSS=1 PKG_CONFIG_SYSROOT_DIR=/ PKG_CONFIG_LIBDIR=/usr/lib/%s/pkgconfig:/usr/share/pkgconfig\n' \
        "$upper" "$gnu" "$lower" "$gnu" "$lower" "$gnu" "$gnu" > /cross.env; \
    fi; \
    apt-get install -y --no-install-recommends pkg-config $extra \
        "libdbus-1-dev:$TARGETARCH" "libasound2-dev:$TARGETARCH"; \
    rm -rf /var/lib/apt/lists/*; \
    echo "$triple" > /triple

# rust-toolchain.toml pins the compiler, so the target is added after the
# copy, to that toolchain.
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    set -eux; . /cross.env; triple=$(cat /triple); \
    rustup target add "$triple"; \
    CARGO_INCREMENTAL=0 cargo build --release --locked -p web-server --target "$triple"; \
    install -D "target/$triple/release/edytlab-server" /out/edytlab-server

# ------------------------------------------------------------ onnxruntime
# ONNX Runtime 1.23.2 from Microsoft's NuGet package, the same pin as
# apps/desktop/src-tauri/ml-runtime.json. The package carries both Linux
# architectures; the desktop manifest pins only linux-x64, so the arm64
# library's digest is pinned here.
FROM --platform=$BUILDPLATFORM ${HUB}/debian:${DEBIAN}-slim AS ort
ARG TARGETARCH
ARG ORT_URL=https://api.nuget.org/v3-flatcontainer/microsoft.ml.onnxruntime/1.23.2/microsoft.ml.onnxruntime.1.23.2.nupkg
ARG ORT_SHA256=25fe172f7fcdf34f2b5b02c8b997f6b88abc282956849d4af4335af23d0c4e4a
RUN set -eux; \
    apt-get update; apt-get install -y --no-install-recommends ca-certificates curl unzip; \
    curl -fsSL --proto =https --tlsv1.2 "$ORT_URL" -o /ort.nupkg; \
    echo "$ORT_SHA256  /ort.nupkg" | sha256sum -c -; \
    case "$TARGETARCH" in \
      amd64) dir=linux-x64;   lib=13ab8084954fa4a47c777880180b90810d6020f021441395712b48a75b74c68b ;; \
      arm64) dir=linux-arm64; lib=648ffa64fbe027ae27139109410900cf776a030dec2dbbac51053318cc44c286 ;; \
    esac; \
    unzip -j /ort.nupkg "runtimes/$dir/native/libonnxruntime.so" LICENSE ThirdPartyNotices.txt -d /out; \
    echo "$lib  /out/libonnxruntime.so" | sha256sum -c -

# ---------------------------------------------------------------- runtime
# Distroless "cc": glibc, libgcc_s, libstdc++ (ONNX Runtime needs it) and CA
# certificates, no shell. It has no RUN step, so building for the other
# architecture needs no emulation. Runs as uid 65532 ("nonroot"); compose
# sets init: true for signal handling. Pinned by digest (the index: amd64 and
# arm64); README "Updating images and packages" says when and how to move it.
FROM gcr.io/distroless/cc-debian13:nonroot@sha256:147226966a55b5d45e282d5c504872f2b0abcc2ef2a3a7eba44f8e175f872bdd
COPY --from=builder /out/edytlab-server /usr/local/bin/edytlab-server
COPY --from=ort /out/libonnxruntime.so /opt/onnxruntime/libonnxruntime.so
COPY --from=ort /out/LICENSE /out/ThirdPartyNotices.txt /opt/onnxruntime/
ENV ORT_DYLIB_PATH=/opt/onnxruntime/libonnxruntime.so
# /data must stay /data on every host: project paths inside it are absolute
# (ADR 0013 §4), so moving hosts copies the folder and keeps this path.
VOLUME ["/data"]
EXPOSE 8787
ENTRYPOINT ["/usr/local/bin/edytlab-server"]
CMD ["--help"]
