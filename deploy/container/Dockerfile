# Optional development packaging. No image is published by this file.
FROM rust:1.100.1-bookworm@sha256:ee8a3230f0354f37138a93947f3e75893448215e160623e125340aa2da114b1d AS build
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
