# Build stages run on the official Node slim image; the runtime stage uses a
# minimal Debian with the stripped Node binary + the Next.js standalone output
# only. This keeps npm, npx, corepack, headers and docs out of the image.
FROM node:26-slim@sha256:a74d637856659a6f5bb7e8e815a0c9c0be1901711ae0d0279c1e8a53e8d0c27e AS deps
WORKDIR /app
COPY package.json package-lock.json ./
RUN npm ci

FROM node:26-slim@sha256:a74d637856659a6f5bb7e8e815a0c9c0be1901711ae0d0279c1e8a53e8d0c27e AS builder
WORKDIR /app
COPY --from=deps /app/node_modules ./node_modules
COPY . .
# Heap ceiling for the build (default 2.5 GiB). On this machine the served chat
# model already holds most of the 121 GiB: an unbounded build can push the
# kernel into swapping, and the OOM killer then picks the biggest RSS — that is,
# the model being served, which is forbidden. A bound turns an unbounded risk
# into a bounded build failure. Raise the value (docker build --build-arg
# NODE_HEAP_MB=4096) if the build runs out of memory.
ARG NODE_HEAP_MB=2560
ENV NODE_OPTIONS=--max-old-space-size=${NODE_HEAP_MB}
# Next.js bakes the fallback rewrite to portal-rs at build time, so the address
# must be known here, not only at run time (compose always passes it).
ARG BACKEND_URL=
RUN npm run build \
    && rm -rf .next/standalone/tests .next/standalone/tsconfig.tsbuildinfo \
              .next/standalone/package-lock.json .next/standalone/AGENTS.md

# Strip the Node binary in a throw-away stage (stripping in the runner would
# add a whiteout layer and save nothing).
FROM node:26-slim@sha256:a74d637856659a6f5bb7e8e815a0c9c0be1901711ae0d0279c1e8a53e8d0c27e AS nodebin
RUN apt-get update && apt-get install -y --no-install-recommends binutils \
    && rm -rf /var/lib/apt/lists/* \
    && strip /usr/local/bin/node

# Runtime stage: Debian trixie-slim (same glibc family as node:26-slim), the
# stripped Node binary, the app's own node_modules and the static assets.
FROM debian:trixie-slim@sha256:faa19aad47c2bab02ff384beff2e98af8a452d6a089015a639b502e123d48979 AS runner
WORKDIR /app
ENV NODE_ENV=production
# Node needs the C++ runtime and libatomic in addition to glibc (ldd of the
# official binary); ca-certificates covers outbound TLS from the server.
RUN apt-get update && apt-get install -y --no-install-recommends \
      ca-certificates libstdc++6 libatomic1 \
    && rm -rf /var/lib/apt/lists/* /usr/share/doc /usr/share/man

COPY --from=nodebin /usr/local/bin/node /usr/local/bin/node
COPY --from=builder /app/public ./public
COPY --from=builder --chown=10002:10002 /app/.next/standalone ./
COPY --from=builder --chown=10002:10002 /app/.next/static ./.next/static
USER 10002:10002
EXPOSE 3000
ENV PORT=3000 HOSTNAME=0.0.0.0
CMD ["node", "server.js"]
