import { webhookRoute } from '#lib/server/api/webhooks.js';
export const GET = webhookRoute('list');
export const POST = webhookRoute('create');
