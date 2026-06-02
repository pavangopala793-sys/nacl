FROM rust:1.75-slim-bookworm AS builder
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

# Copy the compiled binary from the builder stage
COPY --from=builder /app/target/release/nacl-cli /usr/local/bin/nacl-cli

# Set the binary as the entrypoint
ENTRYPOINT ["nacl-cli"]
