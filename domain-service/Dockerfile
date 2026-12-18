FROM node:24-alpine
WORKDIR /app
COPY src/lib/server/domain-provider.ts src/lib/server/
COPY domain-service/service.mjs domain-service/
USER node
CMD ["node", "domain-service/service.mjs"]
