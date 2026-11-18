# syntax=docker/dockerfile:1

FROM rust:1.100-slim-trixie AS base
WORKDIR /app

# Dépendances de dev compilées une fois (couche mise en cache tant que Cargo.* ne change pas).
# Un projet factice suffit : seules les dépendances déclarées dans Cargo.toml sont compilées.
FROM base AS dev-deps
COPY Cargo.toml Cargo.lock ./
RUN mkdir src && echo 'fn main() {}' > src/main.rs && touch src/lib.rs \
    && cargo build --locked \
    && rm -rf src

# Développement : `docker compose watch` synchronise src/ et redémarre le conteneur,
# `cargo run` ne recompile alors que le code du service.
FROM dev-deps AS development
COPY . .
RUN touch src/main.rs src/lib.rs
EXPOSE 3002
CMD ["cargo", "run", "--locked"]

# Dépendances de production, même principe que dev-deps
FROM base AS build-deps
COPY Cargo.toml Cargo.lock ./
RUN mkdir src && echo 'fn main() {}' > src/main.rs && touch src/lib.rs \
    && cargo build --locked --release \
    && rm -rf src

# Build de production. `touch` force la recompilation du service à la place du projet factice.
FROM build-deps AS build
COPY src ./src
RUN touch src/main.rs src/lib.rs && cargo build --locked --release

# Production : image minimale (binaire + libc + certificats), sans shell, utilisateur non root
FROM gcr.io/distroless/cc-debian13:nonroot AS production
COPY --from=build /app/target/release/delivery /usr/local/bin/delivery
ENV PORT=3002
EXPOSE 3002
USER nonroot
CMD ["delivery"]
