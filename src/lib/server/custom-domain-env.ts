import {
	DOMAIN_SERVICE_ORIGIN,
	DOMAIN_SERVICE_KEY,
	NETLIFY_API_TOKEN,
	NETLIFY_SITE_ID,
	SUPABASE_ACCESS_TOKEN,
	SUPABASE_PROJECT_REF
} from '$app/env/private';
import { provisioner } from './domain-provider.js';
import { remoteProvisioner } from './domain-client.js';

/** The custom-domain provisioner, configured from the environment (see custom-domain.ts). */
export function domainProvisioner() {
	// Never downgrade to local provider credentials on partial configuration or failure.
	if (DOMAIN_SERVICE_ORIGIN || DOMAIN_SERVICE_KEY)
		return remoteProvisioner(DOMAIN_SERVICE_ORIGIN, DOMAIN_SERVICE_KEY);
	return provisioner({
		netlifyToken: NETLIFY_API_TOKEN,
		netlifySiteId: NETLIFY_SITE_ID,
		supabaseToken: SUPABASE_ACCESS_TOKEN,
		supabaseProjectRef: SUPABASE_PROJECT_REF
	});
}
