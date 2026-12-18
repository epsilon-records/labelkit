import { AUDIOKIT_BASE_URL, AUDIOKIT_CREDENTIALS_KEY } from '$app/env/private';
import type { ClientEnv } from './audiokit-clients.js';

export function audiokitClientEnv(): ClientEnv | undefined {
	if (!AUDIOKIT_BASE_URL) return undefined;
	return { baseUrl: AUDIOKIT_BASE_URL, credentialsKey: AUDIOKIT_CREDENTIALS_KEY };
}
