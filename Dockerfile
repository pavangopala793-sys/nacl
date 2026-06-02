FROM rust:slim-bookworm AS chef
RUN cargo install cargo-chef
WORKDIR /app

FROM chef AS planner
COPY . .
RUN cargo chef prepare --recipe-path recipe.json

FROM chef AS builder
COPY --from=planner /app/recipe.json recipe.json
RUN cargo chef cook --release --recipe-path recipe.json
COPY . .
RUN cargo build --release --bin nacl-cli

# Create the minimal distroless runtime image to eliminate OS CVEs
FROM gcr.io/distroless/cc-debian12:nonroot

# Copy the compiled binary from the builder stage
COPY --from=builder /app/target/release/nacl-cli /usr/local/bin/nacl-cli

# Distroless :nonroot image already runs as non-root (UID 65532), but we must declare it for SAST tools
USER nonroot

# Basic healthcheck using JSON array syntax (no shell required)
HEALTHCHECK --interval=30s --timeout=3s \
  CMD ["/usr/local/bin/nacl-cli", "--help"]

# Set the binary as the entrypoint
ENTRYPOINT ["/usr/local/bin/nacl-cli"]
