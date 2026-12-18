FROM node:24-bookworm-slim
WORKDIR /worker
COPY package.json pnpm-lock.yaml pnpm-workspace.yaml ./
RUN corepack enable && pnpm install --frozen-lockfile --ignore-scripts --prod=false
COPY scripts/sender-service.ts scripts/sender-schedule.ts scripts/sender-worker.ts ./scripts/
COPY src/lib/server/audiokit-credentials.ts src/lib/server/domain-provider.ts ./src/lib/server/
COPY src/lib/server/auth-email/sender-worker.ts src/lib/server/auth-email/sender-settings.ts src/lib/server/auth-email/sender.ts src/lib/server/auth-email/branding.ts ./src/lib/server/auth-email/
USER node
CMD ["node", "--import", "tsx", "scripts/sender-service.ts"]
