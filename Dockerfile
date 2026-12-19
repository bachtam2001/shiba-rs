FROM rust:alpine AS builder
WORKDIR /build

RUN apk update && apk add git cmake make musl-dev

COPY Cargo.toml Cargo.lock ./
COPY turto-macros ./turto-macros
COPY src ./src
# The migrations are compiled in with `sqlx::migrate!()`.
COPY migrations ./migrations
# The fonts, memes and the Vietnamese help and templates are compiled in with `include_*!`.
COPY assets ./assets
RUN cargo build --release

FROM alpine:latest
WORKDIR /app

# ffmpeg carries the audio effects and the raw PCM a filter chain hands over, so the image
# needs it for `/filter` and for every restart through the chain.
RUN apk add --no-cache ca-certificates libstdc++ libgcc ffmpeg

# copy bot binary
COPY --from=builder /build/target/release/shiba .

# The database lives here, with its `-wal` and `-shm` beside it, so the mount is a directory
# and not a single file.
VOLUME /app/data

ENTRYPOINT ["/app/shiba"]