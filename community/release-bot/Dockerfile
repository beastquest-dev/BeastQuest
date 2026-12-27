# bun 1.4.5 on Alpine, pinned by digest (amd64 and arm64).
FROM oven/bun:1.4.5-alpine@sha256:da816670775f4c2b4e990b6b1847cf5540dcdc721a42033dd331ce7a88ba6a3b
WORKDIR /app
COPY --chmod=755 package.json ./
COPY --chmod=755 src ./src
COPY --chmod=755 art ./art
ENV NODE_ENV=production BUN_RUNTIME_TRANSPILER_CACHE_PATH=0
USER 1000:1000
# Touched after every good look at GitHub, which is every 5 minutes.
HEALTHCHECK --interval=60s --timeout=5s --start-period=60s --retries=3 \
  CMD test $(( $(date +%s) - $(stat -c %Y /tmp/alive) )) -lt 900
CMD ["bun", "--no-install", "src/main.ts"]
