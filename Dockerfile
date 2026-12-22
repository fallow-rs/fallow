FROM debian:bookworm-slim@sha256:e67eeead736ff7bbe258ef088bff683635c561b1fcfefad0806c1df4ab49ce0e AS download

ARG FALLOW_VERSION=3.59.1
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
      sha256="fa7abf009b72f04272348c099d6344da894cab2520bb61301fd5a16513bfcc2e"; \
      ;; \
    arm64) \
      asset="fallow-linux-arm64-musl"; \
      sha256="d114bdbb878e17cb0274c166b346a1d42589b537ad5eb58dc9db8bcd8d59fd2c"; \
      ;; \
    *) \
      echo "unsupported TARGETARCH: ${TARGETARCH}" >&2; \
      exit 1; \
      ;; \
  esac; \
  curl -fsSL --retry 5 --retry-connrefused --retry-delay 2 \
    "https://github.com/fallow-rs/fallow/releases/download/v${FALLOW_VERSION}/${asset}" -o /usr/local/bin/fallow; \
  echo "${sha256}  /usr/local/bin/fallow" | sha256sum -c -; \
  chmod +x /usr/local/bin/fallow

FROM node:26-bookworm-slim@sha256:f17bfa4486587c0d959128f65173bdf7f93bec87814d18c01e9dfd45c8f6d748 AS runtime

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
