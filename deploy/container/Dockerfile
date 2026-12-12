# Optional development packaging. No image is published by this file.
FROM rust:1.100.1-bookworm@sha256:e8e9a26557403bec5a37ba8b0c3f57ec0992f984ade7dee820071ab418a86b85 AS build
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
