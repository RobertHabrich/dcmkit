# The environment of the fuzz job in .github/workflows/hardening.yml, to run the targets
# locally (README.md, "Running").
#
# The nightly and cargo-fuzz below are that job's pins (`NIGHTLY_TOOLCHAIN` and
# `tool: cargo-fuzz@…`), repeated in README.md: change all of them together.

# The image brings rustup and the C++ compiler that libFuzzer is built with. Its own stable
# toolchain only installs the nightly.
FROM rust:1.95.0-trixie@sha256:f49565f188ee00bc2a18dd418183f2c5f23ef7d6e691890517ed341a598f67c3

RUN rustup toolchain install nightly-2026-10-01 --profile minimal
RUN cargo +nightly-2026-10-01 install cargo-fuzz --version 0.13.2 --locked

# Build output stays out of the mounted repository: faster than a Windows bind mount, and apart
# from the host's own `target/` directories.
ENV CARGO_TARGET_DIR=/target
ENV RUST_BACKTRACE=1

# The repository is mounted at /src.
WORKDIR /src/fuzz
