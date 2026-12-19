FROM debian:trixie-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates curl xz-utils bzip2 make gcc g++ nasm pkg-config cmake \
    g++-mingw-w64-x86-64-posix && rm -rf /var/lib/apt/lists/*
WORKDIR /build
COPY build.sh sources.lock Dockerfile .dockerignore /scripts/
CMD ["bash", "/scripts/build.sh"]
