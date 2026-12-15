# Multi-stage Dockerfile for building and deploying a Likha backend app
# Build & run locally:
#   docker build -t likha-student-api .
#   docker run -p 8080:8080 -v likha_data:/app/data likha-student-api

# --- Stage 1: Build Likha compiler/runtime and compile the app binary ---
FROM rust:1-bookworm AS builder

WORKDIR /build
COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY examples/student_api ./app

RUN cargo build --release \
    && cd /build/app \
    && /build/target/release/likha build --emit exe --release -o /build/student-api

# --- Stage 2: Minimal runtime image ---
FROM debian:bookworm-slim AS runtime

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /app
COPY --from=builder /build/student-api /app/student-api
COPY --from=builder /build/app/public /app/public
RUN mkdir -p /app/data

ENV LIKHA_ADDR="0.0.0.0:8080"
ENV LIKHA_DB_URI="sqlite://data/students.db"
EXPOSE 8080

CMD ["/app/student-api"]
