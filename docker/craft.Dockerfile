# The Craft sidecar image: the supervisor, the pinned Cosign and the native Craft tree, in a
# read-only distroless runtime that checks its own signed inventory at startup.
#
#   docker build -f docker/craft.Dockerfile --build-arg NATIVE_TREE=<image> .
#
# NATIVE_TREE names an image whose root holds the built Craft CLIs and fonts (/usr/lib/katwork-craft,
# /usr/share/fonts/katwork). It has no default, so a build without one fails instead of shipping an
# image with no CLIs. The locked native build stages that produce it are a separate slice.
# Only plain Dockerfile syntax is used, so the legacy builder and BuildKit both build it.
ARG NATIVE_TREE

FROM ${NATIVE_TREE} AS native-tree

FROM rust:bookworm@sha256:e8e9a26557403bec5a37ba8b0c3f57ec0992f984ade7dee820071ab418a86b85 AS supervisor-build
WORKDIR /build
COPY . .
RUN cargo build --locked --release -p katwork-craft

# The verifier runs exactly this Cosign: crates/katwork-craft/src/verify.rs compares its SHA-256
# (the v3.1.6 release asset, listed in that release's cosign_checksums.txt) before every run.
FROM debian:bookworm-slim@sha256:e67eeead736ff7bbe258ef088bff683635c561b1fcfefad0806c1df4ab49ce0e AS cosign-fetch
ADD https://github.com/sigstore/cosign/releases/download/v3.1.6/cosign-linux-amd64 /cosign
RUN echo "318a99ade4156a0c4113aa983b46c0a0830fa7896a096c63121ee47b610a94c6  /cosign" | sha256sum -c - \
    && chmod 0755 /cosign

FROM gcr.io/distroless/cc-debian12:nonroot@sha256:9dac0a79194e45a7da0158a9c6da57b217585af0786db3845d1f0ec1a0dd182f AS runtime-tree
COPY --from=native-tree / /
COPY --from=supervisor-build /build/target/release/katwork-craft /usr/local/bin/katwork-craft
COPY --from=cosign-fetch /cosign /usr/local/bin/cosign

# The inventory is made from the assembled tree in a stage that has a shell; the distroless
# runtime has none. The list is the last layer, so it cannot change what it describes.
FROM debian:bookworm-slim@sha256:e67eeead736ff7bbe258ef088bff683635c561b1fcfefad0806c1df4ab49ce0e AS hashes
COPY --from=runtime-tree / /tree
COPY docker/craft-hashes.sh /usr/local/bin/craft-hashes.sh
RUN bash /usr/local/bin/craft-hashes.sh /tree > /BUILD-HASHES.txt

FROM runtime-tree AS runtime
COPY --from=hashes /BUILD-HASHES.txt /usr/share/katwork-craft/BUILD-HASHES.txt
# The supervisor starts as root (distroless's /root is 0700, so the startup walk needs it) and
# drops each job to a fresh UID; the capability set is the one Docker grants at run time.
USER 0:0
ENTRYPOINT ["/usr/local/bin/katwork-craft"]
CMD ["serve"]
