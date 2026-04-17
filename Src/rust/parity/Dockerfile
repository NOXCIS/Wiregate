# Byte-parity CI image for the Go -> Rust port.
#
# Builds both implementations of traffic-weir + torflux + healthcheck, drops
# the tc_shim in place of /sbin/tc, then runs diff_runner over the scenario
# corpus. The image exits non-zero on any divergence.
#
#     docker build -f Src/rust/parity/Dockerfile -t wiregate-parity .
#     docker run --rm wiregate-parity

FROM golang:1.25-alpine AS go-builder
WORKDIR /src
COPY Src/traffic_weir /src/traffic_weir
COPY Src/torflux      /src/torflux
COPY Src/healthcheck  /src/healthcheck
RUN apk add --no-cache build-base git
ENV CGO_ENABLED=0
RUN set -eux; \
    (cd /src/traffic_weir && go build -trimpath -ldflags='-s -w' -o /out/traffic-weir-go .); \
    (cd /src/torflux      && go build -trimpath -ldflags='-s -w' -o /out/torflux-go      .); \
    (cd /src/healthcheck  && go build -trimpath -ldflags='-s -w' -o /out/healthcheck-go  .)

FROM rust:1.90-alpine AS rust-builder
WORKDIR /src
RUN apk add --no-cache musl-dev build-base pkgconfig openssl-dev
COPY Src/rust /src/rust
WORKDIR /src/rust
RUN cargo build --release \
    --bin traffic-weir --bin torflux --bin healthcheck \
    --bin tc_shim --bin diff_runner

FROM alpine:3.20
RUN apk add --no-cache iproute2 tini
COPY --from=go-builder  /out/traffic-weir-go   /app/traffic-weir-go
COPY --from=go-builder  /out/torflux-go        /app/torflux-go
COPY --from=go-builder  /out/healthcheck-go    /app/healthcheck-go
COPY --from=rust-builder /src/rust/target/release/traffic-weir  /app/traffic-weir-rust
COPY --from=rust-builder /src/rust/target/release/torflux       /app/torflux-rust
COPY --from=rust-builder /src/rust/target/release/healthcheck   /app/healthcheck-rust
COPY --from=rust-builder /src/rust/target/release/tc_shim       /app/tc_shim
COPY --from=rust-builder /src/rust/target/release/diff_runner   /app/diff_runner
COPY Src/rust/parity/corpora /app/corpora
# Shim the real tc so both binaries call our recorder.
RUN mv /sbin/tc /sbin/tc.real 2>/dev/null || true; ln -sf /app/tc_shim /sbin/tc
WORKDIR /work
ENTRYPOINT ["/sbin/tini","--","/app/diff_runner", \
    "--go","/app/traffic-weir-go", \
    "--rust","/app/traffic-weir-rust", \
    "--corpus","/app/corpora/traffic_weir", \
    "--fixtures","/app/corpora/tc_fixtures", \
    "--workdir","/work/out"]
