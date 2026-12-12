# Optional development packaging. No image is published by this file.
FROM rust:1.100.0-bookworm@sha256:75d26c23c24cc6ea1cdabf0714a6bff8fd7bf3248716043fd7ae86dac7f41b94 AS build
WORKDIR /build
COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY .cargo .cargo
COPY crates crates
COPY src src
# Workspace member; only its manifest is read, the release build skips it.
COPY xtask xtask
COPY resources resources
RUN cargo build --locked --release

FROM debian:bookworm-slim@sha256:e67eeead736ff7bbe258ef088bff683635c561b1fcfefad0806c1df4ab49ce0e
COPY --from=build /build/target/release/modelprepper /usr/local/bin/modelprepper
COPY LICENSE /usr/share/licenses/modelprepper/LICENSE
USER 65532:65532
ENTRYPOINT ["/usr/local/bin/modelprepper"]
CMD ["--help"]
