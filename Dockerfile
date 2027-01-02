FROM debian:bookworm-slim@sha256:8fc23199a66929a35c183c2592c022cd5a99f07fd512fc0e1b9cee4b7329fe2c AS download

ARG FALLOW_VERSION=4.3.0
ARG TARGETARCH

RUN apt-get update \
  && apt-get install -y --no-install-recommends ca-certificates curl \
  && rm -rf /var/lib/apt/lists/*

# The sha256 pins below are bound to FALLOW_VERSION above; bump both together.
# The release flow refreshes the version and pins with
# .github/scripts/update-dockerfile-pins.mjs.
RUN set -eux; \
  case "${TARGETARCH}" in \
    amd64) \
      asset="fallow-linux-x64-musl"; \
      sha256="1be5d9334dcf86a88328e5c318271efa2d090cc9d0d9c886e16f7cf4602af275"; \
      ;; \
    arm64) \
      asset="fallow-linux-arm64-musl"; \
      sha256="96a35d96f728603f0bd20704ab1e2bacf7846fd06d76749f26f982f51699be26"; \
      ;; \
    *) \
      echo "unsupported TARGETARCH: ${TARGETARCH}" >&2; \
      exit 1; \
      ;; \
  esac; \
  curl --proto '=https' --tlsv1.2 -fsSL --retry 5 --retry-connrefused --retry-delay 2 \
    "https://github.com/fallow-rs/fallow/releases/download/v${FALLOW_VERSION}/${asset}" -o /usr/local/bin/fallow; \
  echo "${sha256}  /usr/local/bin/fallow" | sha256sum -c -; \
  chmod +x /usr/local/bin/fallow

FROM node:26-bookworm-slim@sha256:91800df00693b328158b9ed5ed77eb28d63afdba500fed37789eed57dc17e214 AS runtime

# tools/corepack/package-lock.json pins the corepack version and its hash.
COPY tools/corepack/package.json tools/corepack/package-lock.json /opt/corepack/

RUN apt-get update \
  && apt-get install -y --no-install-recommends ca-certificates git \
  && npm ci --prefix /opt/corepack --ignore-scripts --no-audit --no-fund \
  && ln -sf /opt/corepack/node_modules/corepack/dist/corepack.js /usr/local/bin/corepack \
  && corepack enable --install-directory /usr/local/bin \
  && npm cache clean --force \
  && rm -rf /var/lib/apt/lists/*

COPY --from=download /usr/local/bin/fallow /usr/local/bin/fallow

# The image runs as root. On a Linux host, run it as the owner of the checkout,
# or Git refuses the repository. That user has no home directory in the image,
# so set HOME to a directory that it can write, for the Corepack cache:
#   docker run --rm --user "$(id -u):$(id -g)" -e HOME=/tmp \
#     -v "$PWD:/workspace" fallow audit
WORKDIR /workspace
ENTRYPOINT ["fallow"]
CMD ["--help"]
