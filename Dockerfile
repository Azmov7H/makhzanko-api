# Build Stage
FROM rust:1.80-slim-bullseye AS builder

WORKDIR /usr/src/app

# Install pkg-config and OpenSSL dev libraries required by sqlx and reqwest
RUN apt-get update && apt-get install -y pkg-config libssl-dev

# Copy manifests to cache dependencies
COPY Cargo.toml Cargo.lock ./
# Create a dummy main.rs to build dependencies only
RUN mkdir src && \
    echo "fn main() {println!(\"If you see this, the build broke\");}" > src/main.rs && \
    cargo build --release && \
    rm -rf src/

# Copy the actual source code
COPY . .

# Touch main.rs to invalidate the previous dummy build cache
RUN touch src/main.rs

# Build the release binary
RUN cargo build --release

# Runtime Stage
FROM debian:bullseye-slim

WORKDIR /app

# Install runtime dependencies: OpenSSL and CA certs
RUN apt-get update && \
    apt-get install -y libssl1.1 ca-certificates && \
    rm -rf /var/lib/apt/lists/*

# Copy the compiled binary from the builder stage
COPY --from=builder /usr/src/app/target/release/makhzanko-api /usr/local/bin/

# Set production environment defaults
ENV RUST_ENV=production
ENV API_PORT=8080
ENV DATABASE_MAX_CONNS=100

EXPOSE 8080

ENTRYPOINT ["makhzanko-api"]
