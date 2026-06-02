FROM rust:slim-bookworm AS builder
WORKDIR /app

# Copy the entire workspace
COPY . .

# Build the nacl-cli binary in release mode
RUN cargo build --release --bin nacl-cli

# Create the minimal runtime image
FROM debian:bookworm-slim
WORKDIR /app

# Install any required runtime dependencies and upgrade packages to clear CVEs
RUN apt-get update && apt-get upgrade -y && apt-get install -y ca-certificates && rm -rf /var/lib/apt/lists/*

# Create a non-root user
RUN useradd -m -s /bin/bash nacl

# Copy the compiled binary from the builder stage
COPY --from=builder /app/target/release/nacl-cli /usr/local/bin/nacl-cli

# Switch to the non-root user
USER nacl

# Add a basic healthcheck
HEALTHCHECK --interval=30s --timeout=3s \
  CMD ["nacl-cli", "--help"] || exit 1

# Set the binary as the entrypoint
ENTRYPOINT ["nacl-cli"]
