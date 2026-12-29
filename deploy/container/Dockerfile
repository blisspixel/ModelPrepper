# Optional development packaging. No image is published by this file.
FROM rust:1.101.0-bookworm@sha256:2c873f08f668851095c2df73442a1a3097ba696d5a3ad46b05b52b69cf6b2e19 AS build
WORKDIR /build
COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY .cargo .cargo
COPY crates crates
COPY src src
# Workspace member; only its manifest is read, the release build skips it.
COPY xtask xtask
COPY resources resources
RUN cargo build --locked --release

FROM debian:bookworm-slim@sha256:8fc23199a66929a35c183c2592c022cd5a99f07fd512fc0e1b9cee4b7329fe2c
COPY --from=build /build/target/release/modelprepper /usr/local/bin/modelprepper
COPY LICENSE /usr/share/licenses/modelprepper/LICENSE
USER 65532:65532
ENTRYPOINT ["/usr/local/bin/modelprepper"]
CMD ["--help"]
