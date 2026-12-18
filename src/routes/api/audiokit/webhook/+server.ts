import { text } from '@sveltejs/kit';
import type { RequestHandler } from './$types';

// Legacy callbacks have no client identity. Never verify them with a shared secret.
export const POST: RequestHandler = () => text('Unknown client', { status: 404 });
