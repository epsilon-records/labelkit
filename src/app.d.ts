import type { SupabaseClient, User } from '@supabase/supabase-js';
import type { Scoped } from '#lib/server/db/scoped.js';
import type { Membership } from '#lib/server/org.js';

declare global {
	/** Sentry environment: Netlify's build CONTEXT (production, deploy-preview, …), else "development". Set in vite.config.ts. */
	const __SENTRY_ENVIRONMENT__: string;
	/** Sentry release: the commit Netlify built (COMMIT_REF), or null outside Netlify. Set in vite.config.ts. */
	const __SENTRY_RELEASE__: string | null;

	namespace App {
		interface Platform {
			/** Adapter-owned Netlify context; HTTP callers cannot supply this object. */
			context?: { site?: { id?: string } };
		}
		interface Locals {
			supabase: SupabaseClient;
			endLabelSession?: () => Promise<void>;
			/** Verified with Supabase Auth on every request; null when signed out. */
			user: User | null;
			/** The org this request acts in; null if the user belongs to none yet. */
			membership: Membership | null;
			/** Every org the user belongs to, oldest first. */
			memberships: Membership[];
			/** Branding for this request's host (EPSILON-132); LabelKit's unless it is a custom domain. */
			brand: import('#lib/server/branding').Brand;
			/** Set on /v1 requests: the API key that authenticated them (EPSILON-137). */
			apiKey?: {
				id: string;
				actorId?: string;
				scopes: import('#lib/server/api-keys').ApiKeyScope[];
			};
			/** RLS user transaction, or exact metrics boundary execute-only machine role (no identity). */
			db: Scoped;
			/** Request limiter for signed-out forms (labelkit#292): seconds to wait, 0 when allowed. */
			hitRateLimit: import('#lib/server/request-limits.js').HitRateLimit;
			/** Only on an owner's members action. */
			findInviteAccount?: (email: string) => Promise<string | null>;
		}
		interface PageData {
			user?: { id: string; email?: string } | null;
			membership?: App.Locals['membership'];
			memberships?: App.Locals['memberships'];
			brand?: App.Locals['brand'];
		}
	}
}

export {};
