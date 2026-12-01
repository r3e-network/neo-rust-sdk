FROM rust:latest

# Set the environment to non-interactive (to avoid tzdata prompting for geographic area)
ARG DEBIAN_FRONTEND=noninteractive

# Update the package list and install dependencies
RUN apt-get update \
    && apt-get install -y libssl-dev gcc git make wget \
    && apt-get clean \
    && rm -rf /var/lib/apt/lists/*

# Set your working directory
WORKDIR /workspace

# Install nightly toolchain and the necessary components
RUN rustup default nightly \
    && rustup update \
    && rustup component add cargo clippy rust-analyzer rust-src rustfmt rustc-dev \
    && rustup target add wasm32-unknown-unknown wasm32-wasi
