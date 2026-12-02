import { defineEnvVars } from '@sveltejs/kit/env';
import { z } from 'zod';

/**
 * Environment variables, validated when the app starts.
 * Public ones come from `$app/env/public`, private ones from `$app/env/private`.
 */
export const variables = defineEnvVars({
	APP_METRICS_ENABLED: {
		schema: z
			.string()
			.default('false')
			.transform((v) => v === 'true'),
		description: 'First-party performance ingestion; disabled pending review'
	},
	PUBLIC_APP_METRICS_ENABLED: {
		public: true,
		schema: z
			.string()
			.default('false')
			.transform((v) => v === 'true'),
		description: 'First-party performance client; disabled pending review'
	},
	// Cloudflare Web Analytics on public, signed-out pages only (shared 0011, 0016). The site token
	// is public. Unset, or anything but 32 hex characters, loads nothing; so do deploy previews
	// and every host but https://labelkit.co (src/lib/public-analytics.ts).
	PUBLIC_CLOUDFLARE_WEB_ANALYTICS_TOKEN: {
		public: true,
		schema: (value) => value || undefined,
		description:
			'Cloudflare Web Analytics site token for labelkit.co (public); set in the production context only'
	},
	// Self-serve signup (EPSILON-130). Off by default: open it once plans and billing exist. Creating a
	// label also needs the database's label creation switch (app.settings, migration 0043) on.
	SIGNUP_ENABLED: {
		schema: z
			.string()
			.default('false')
			.transform((v) => v === 'true'),
		description: 'Lets anyone create an account and a label from /signup; off unless "true"'
	},
	// Label-only sessions (knowledge labelkit 0051, 0054; epsilon-records/labelkit#258). Off by
	// default: with it off, every host is served exactly as before and /go and /auth/handoff do nothing.
	LABEL_SESSIONS: {
		schema: z
			.string()
			.default('false')
			.transform((v) => v === 'true'),
		description:
			'Sessions on a label\'s own domain reach that label only, entered by a one-time handoff from labelkit.co; off unless "true"'
	},
	PUBLIC_SUPABASE_URL: {
		public: true,
		schema: z.url(),
		description: 'Supabase project URL (project "ERMS")'
	},
	PUBLIC_SUPABASE_PUBLISHABLE_KEY: {
		public: true,
		schema: z.string().min(1),
		description: 'Supabase publishable (anon) key; safe for the browser'
	},
	DATABASE_URL: {
		schema: z.string().startsWith('postgres'),
		description: 'Postgres connection string (server only)'
	},
	// Member invites (EPSILON-87). Server only, and read by one module: src/lib/server/auth-admin.ts.
	// Optional: unset turns invites off (the members page still lists and manages members).
	SUPABASE_SECRET_KEY: {
		schema: (value) => value || undefined,
		description:
			'Supabase secret (service-role) key for the Auth admin API, used only to send member invites'
	},
	// Sign-in email through Supabase's Send Email hook (EPSILON-147, decision 0027). Read by
	// src/routes/api/auth/send-email only. Unset is safe while Supabase still sends over SMTP; once
	// the hook is switched on, a missing one fails every auth email closed (README, "Sign-in email").
	SEND_EMAIL_HOOK_SECRET: {
		schema: (value) => value || undefined,
		description:
			'Send Email hook secret, as generated in Supabase (Authentication -> Auth Hooks); verifies each hook call'
	},
	RESEND_KEY_EPSILON: {
		schema: (value) => value || undefined,
		description:
			'Resend API key limited to auth.epsilonrecords.com: sign-in email for Epsilon staff'
	},
	RESEND_KEY_LABELKIT: {
		schema: (value) => value || undefined,
		description: 'Resend API key limited to auth.labelkit.co: sign-in email for everyone else'
	},
	AUTH_EMAIL_EPSILON_ORG_ID: {
		schema: (value) => value || undefined,
		description:
			"Epsilon's org id; its members (and invites to it) get mail from auth.epsilonrecords.com. Not a secret"
	},
	// Self-serve custom domains (knowledge labelkit 0036): once a label's owner proves control of a
	// domain, the app adds it to this Netlify site (alias and TLS) and to Supabase Auth's redirect
	// allowlist. Unset tokens leave verified domains waiting with a clear error; nothing breaks.
	NETLIFY_API_TOKEN: {
		schema: (value) => value || undefined,
		description:
			'Netlify personal access token, used only to add and remove tenant domain aliases on this site'
	},
	NETLIFY_SITE_ID: {
		schema: (value) => value || undefined,
		description: "This Netlify site's id (Site configuration -> Site details). Not a secret"
	},
	SUPABASE_ACCESS_TOKEN: {
		schema: (value) => value || undefined,
		description:
			"Supabase Management API token, used only to add and remove tenant domains in Auth's redirect allowlist"
	},
	SUPABASE_PROJECT_REF: {
		schema: (value) => value || undefined,
		description: 'The Supabase project ref (the subdomain of its API URL). Not a secret'
	},
	AUDIO_PROVIDER: {
		schema: z.enum(['stub', 'audiokit']).default('stub'),
		description: 'Which AudioProvider implementation the processing worker uses'
	},
	AUDIOKIT_BASE_URL: {
		schema: (value) => value || undefined,
		description: 'AudioKit API base URL (e.g., https://api.audiokit.ai)'
	},
	AUDIOKIT_API_KEY: {
		schema: (value) => value || undefined,
		description:
			"Deployment-wide AudioKit API key (Epsilon's): the fallback for orgs in AUDIOKIT_FALLBACK_ORG_IDS with no client of their own yet, and for polling jobs already submitted with it (EPSILON-102, EPSILON-135)"
	},
	AUDIOKIT_FALLBACK_ORG_IDS: {
		schema: (value) =>
			(value ?? '')
				.split(',')
				.map((id: string) => id.trim())
				.filter(Boolean),
		description:
			'Comma-separated org ids that may submit new jobs with the deployment-wide key while they have no client of their own; unset means none (EPSILON-135)'
	},
	AUDIOKIT_WEBHOOK_SECRET: {
		schema: (value) => value || undefined,
		description:
			"HMAC secret for the deployment-wide key's webhooks (required once AUDIO_PROVIDER=audiokit)"
	},
	// Per-label credentials: AudioKit clients (EPSILON-102), and a label's own auth email sender key
	// (EPSILON-146). Read by the AudioKit routes and the Send Email hook.
	AUDIOKIT_CREDENTIALS_KEY: {
		schema: (value) => value || undefined,
		description:
			'Seals each label\'s AudioKit key and webhook secret, and its own sign-in sender\'s Resend key, in the database: "<id>:<base64 of 32 bytes>", comma-separated, first entry seals. Required once any label has its own client or sender'
	},
	AUDIOKIT_BILLING_URL: {
		schema: (value) => value || undefined,
		description: 'AudioKit billing service base URL (e.g., https://billing.audiokit.ai)'
	},
	LABEL_CLIENTS_ADMIN_TOKEN: {
		schema: (value) => value || undefined,
		description:
			"Bearer token for billing's /v1/admin/label-clients routes; server only, never logged"
	},
	// Plans and billing (EPSILON-136): read from epsilon-billing's /v1/admin/labels routes with
	// AUDIOKIT_BILLING_URL and LABEL_CLIENTS_ADMIN_TOKEN. Off by default: no billing page, no limits.
	PLANS_ENABLED: {
		schema: z
			.string()
			.default('false')
			.transform((v) => v === 'true'),
		description: 'Shows the billing page and enforces plan limits; off unless "true"'
	},
	PLAN_LIMITS_EXEMPT_ORG_IDS: {
		schema: (value) =>
			(value ?? '')
				.split(',')
				.map((id: string) => id.trim())
				.filter(Boolean),
		description:
			"Orgs (orgs.id, comma-separated) that plan limits never apply to, e.g. Epsilon's own label"
	},
	WORKER_SECRET: {
		schema: (value) => value || undefined,
		description: 'Bearer token for the background job worker endpoint'
	},
	// Error monitoring (shared decision 0003). Optional: unset disables Sentry.
	SENTRY_DSN: {
		schema: (value) => value || undefined,
		description: 'Sentry DSN for server-side error monitoring'
	},
	PUBLIC_SENTRY_DSN: {
		public: true,
		schema: (value) => value || undefined,
		description: 'Sentry DSN for browser error monitoring (safe for the browser)'
	},
	// Master uploads (Cloudflare R2, decision 0011). Uploads stay off until all four are set.
	R2_ACCOUNT_ID: {
		schema: (value) => value || undefined,
		description: 'Cloudflare account id; the R2 endpoint is https://<id>.r2.cloudflarestorage.com'
	},
	R2_ACCESS_KEY_ID: {
		schema: (value) => value || undefined,
		description: 'R2 API token access key id, scoped to the masters bucket'
	},
	R2_SECRET_ACCESS_KEY: {
		schema: (value) => value || undefined,
		description: 'R2 API token secret access key (server only)'
	},
	R2_MASTERS_BUCKET: {
		schema: (value) => value || undefined,
		description: 'Name of the private R2 bucket that holds masters'
	},
	// PostHog EU, server-side only (shared 0052): feature flags (EPSILON-133), later usage events.
	// Without the keys, every feature falls back to its default in features.ts.
	POSTHOG_HOST: {
		schema: z.string().url().default('https://eu.i.posthog.com'),
		description: 'PostHog ingestion host; the EU cloud by default'
	},
	POSTHOG_PROJECT_API_KEY: {
		schema: (value) => value || undefined,
		description: 'PostHog project API key (phc_...)'
	},
	POSTHOG_PERSONAL_API_KEY: {
		schema: (value) => value || undefined,
		description:
			'PostHog key for local flag evaluation (phx_ feature-flags read, or phs_); server only'
	}
});
