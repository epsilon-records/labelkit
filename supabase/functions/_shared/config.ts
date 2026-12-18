/** Settings for the Promote functions, read from the function's environment (Supabase secrets). */
import type { AppConfig } from './promote.ts';

export interface Env {
	get(name: string): string | undefined;
}

export function appConfig(env: Env): AppConfig {
	const url = must(env, 'SUPABASE_URL');
	return {
		instagramClientId: env.get('PROMOTE_INSTAGRAM_CLIENT_ID'),
		instagramClientSecret: env.get('PROMOTE_INSTAGRAM_CLIENT_SECRET'),
		tiktokClientKey: env.get('PROMOTE_TIKTOK_CLIENT_KEY'),
		tiktokClientSecret: env.get('PROMOTE_TIKTOK_CLIENT_SECRET'),
		redirectUri: `${url}/functions/v1/promote-connect/callback`,
		tiktokAudited: env.get('PROMOTE_TIKTOK_AUDITED') === 'true'
	};
}

export function must(env: Env, name: string): string {
	const value = env.get(name);
	if (!value) throw new Error(`${name} is not set`);
	return value;
}

/** The service role key, whichever name this project gives it. */
export function serviceKey(env: Env): string {
	return env.get('SUPABASE_SECRET_KEY') ?? must(env, 'SUPABASE_SERVICE_ROLE_KEY');
}

/** The publishable key, whichever name this project gives it. */
export function publishableKey(env: Env): string {
	return env.get('SUPABASE_PUBLISHABLE_KEY') ?? must(env, 'SUPABASE_ANON_KEY');
}
