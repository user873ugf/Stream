# Servidor de encontro do Stream. Na raiz do repositório:
#   docker build -f crates/stream-signal/Dockerfile -t stream-signal .
#   docker run -p 47900:47900 stream-signal
FROM rust:1-slim AS build
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p stream-signal

FROM debian:stable-slim
COPY --from=build /src/target/release/stream-signal /usr/local/bin/stream-signal
# Sem administrador dentro do contêiner.
USER 10001:10001
EXPOSE 47900
CMD ["stream-signal", "--porta", "47900"]
