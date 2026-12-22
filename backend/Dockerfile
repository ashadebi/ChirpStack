FROM rust:1-slim AS build
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY static ./static
RUN cargo build --release --locked

FROM debian:bookworm-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates tzdata \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --no-create-home appuser
ENV TZ=Asia/Jakarta
COPY --from=build /app/target/release/debit-air-backend /usr/local/bin/debit-air-backend
USER appuser
EXPOSE 8081
ENTRYPOINT ["/usr/local/bin/debit-air-backend"]
