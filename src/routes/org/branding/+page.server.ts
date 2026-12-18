import { SENDER_SETUP_ENABLED } from '$app/env/private';
import { sql } from 'drizzle-orm';
import { z } from 'zod';
import { error, fail, redirect } from '@sveltejs/kit';
import { senderDomain } from '#lib/server/auth-email/sender-settings.js';
import { clearBrandCache } from '#lib/server/branding.js';
import {
	BrandingError,
	checkIcon,
	type IconChange,
	ICON_MAX_PX,
	ICON_MIN_PX,
	loadBranding,
	parseAccent,
	parseDisplayName,
	saveBranding
} from '#lib/server/branding-settings.js';
import {
	activateDomain,
	beginProvisioning,
	cancelDomainRequest,
	cleanUpRetiredDomains,
	DomainError,
	failDomain,
	hasVerificationRecord,
	isApex,
	lockProvisioning,
	parseDomain,
	removeDomain,
	requestDomain,
	ROUTING,
	txtName,
	txtValue
} from '#lib/server/custom-domain.js';
import { domainProvisioner } from '#lib/server/custom-domain-env.js';
import { requireScope } from '#lib/server/guard.js';
import type { Actions, PageServerLoad } from './$types';

/**
 * Branding for the label's owners: display name, accent colour, tab icon and the label's own
 * domain. The same settings for every label (knowledge labelkit 0034, 0036).
 */
type SenderSettings = {
	revision: string | null;
	active: string | null;
	managed: boolean;
	pending: string | null;
	challenge: string | null;
	expired: boolean;
	phase: 'idle' | 'proof' | 'queued' | 'dns' | 'retry' | 'blocked';
	records: { name: string; type: string; value: string; priority?: number }[];
};

export const load: PageServerLoad = async ({ locals, url }) => {
	const m = requireScope(locals, 'roles:manage');
	const b = await locals.db((tx) => loadBranding(tx, m.orgId));
	if (!b) error(404, 'Label not found.');
	const pending = b.domainRequested && b.domainToken ? b.domainRequested : null;
	return {
		senderSetup: SENDER_SETUP_ENABLED
			? await locals.db(async (tx) => {
					const [row] = (await tx.execute(
						sql`select app.sender_settings(${m.orgId}::uuid) as settings`
					)) as { settings: SenderSettings | null }[];
					return row.settings;
				})
			: null,
		onboarding: !m.onboardedAt,
		orgName: m.orgName,
		orgId: m.orgId,
		ownHost: locals.brand.orgId === m.orgId,
		name: b.name,
		displayName: b.displayName,
		accent: b.accent,
		icon: b.faviconPng ? `data:image/png;base64,${b.faviconPng}` : null,
		iconMin: ICON_MIN_PX,
		iconMax: ICON_MAX_PX,
		domain: {
			active: b.customDomain,
			pending,
			status: b.domainStatus,
			error: b.domainError,
			// What the owner adds at their DNS provider for the pending domain.
			dns: pending
				? {
						txtName: txtName(pending),
						txtValue: txtValue(b.domainToken!),
						apex: isApex(pending),
						cname: ROUTING.cname,
						apexA: ROUTING.apexA
					}
				: null,
			provisioning: domainProvisioner().configured,
			// Domains the label stopped using that are still on Netlify or Supabase Auth.
			retired: b.domainRetired
		},
		saved: url.searchParams.has('saved')
	};
};

const domainFail = (e: unknown) => {
	if (e instanceof DomainError) return fail(e.status, { domainError: e.message });
	throw e;
};

export const actions: Actions = {
	changeSender: async ({ locals, request }) => {
		const m = requireScope(locals, 'roles:manage');
		if (!SENDER_SETUP_ENABLED) error(404);
		const form = await request.formData();
		if (form.get('orgId') !== m.orgId)
			return fail(409, { setupError: 'The active label changed. Reload before continuing.' });
		const op = form.get('operation');
		const revision = form.get('revision');
		if (
			typeof op !== 'string' ||
			!['start', 'check', 'cancel', 'remove'].includes(op) ||
			(revision !== '' && !z.uuid().safeParse(revision).success)
		)
			return fail(400, { setupError: 'Reload the page and try again.' });
		const input = form.get('senderDomain');
		const domain = op === 'start' && typeof input === 'string' ? senderDomain(input) : null;
		if (op === 'start' && !domain)
			return fail(400, { setupError: 'Enter a sender domain such as auth.yourlabel.com.' });
		const changed = await locals.db(async (tx) => {
			const [row] = (await tx.execute(
				sql`select app.change_sender(${m.orgId}::uuid,${revision || null}::uuid,${op},${domain}) as changed`
			)) as { changed: boolean }[];
			return row.changed;
		});
		if (!changed)
			return fail(409, {
				setupError:
					'The request changed or expired, or another request just started. Wait 30 seconds and reload.'
			});
		redirect(303, '/org/branding#sender-setup');
	},
	previewSender: async ({ request, locals }) => {
		const m = requireScope(locals, 'roles:manage');
		const form = await request.formData();
		if (form.get('orgId') !== m.orgId)
			return fail(409, { senderError: 'The active label changed. Reload before previewing.' });
		const input = form.get('senderDomain');
		const domain = typeof input === 'string' && senderDomain(input);
		if (!domain)
			return fail(400, {
				senderError: 'Enter your own domain without an email address, URL or path.'
			});
		return { senderPreview: domain };
	},
	save: async ({ request, locals }) => {
		const m = requireScope(locals, 'roles:manage');
		const form = await request.formData();
		if (form.get('orgId') !== m.orgId)
			return fail(409, {
				error: 'The active label changed. Check the label before saving again.',
				field: null
			});
		const displayNameIn = String(form.get('displayName') ?? '');
		const accentIn = String(form.get('accent') ?? '');
		// What the form showed when it was loaded, to refuse a save made over another owner's change.
		const seenDisplayNameIn = String(form.get('seenDisplayName') ?? '');
		const seenAccentIn = String(form.get('seenAccent') ?? '');
		const seen = { displayName: seenDisplayNameIn || null, accent: seenAccentIn || null };
		const upload = form.get('icon');
		try {
			const displayName = parseDisplayName(displayNameIn);
			const accent = parseAccent(accentIn);
			let icon: IconChange = 'keep';
			if (form.get('removeIcon') === 'on') {
				icon = 'remove';
			} else if (upload instanceof File && upload.size > 0) {
				const bytes = new Uint8Array(await upload.arrayBuffer());
				checkIcon(bytes);
				icon = { png: Buffer.from(bytes).toString('base64') };
			}
			await locals.db((tx) => saveBranding(tx, m.orgId, { displayName, accent, icon, seen }));
			clearBrandCache();
		} catch (e) {
			if (e instanceof BrandingError && e.status === 409) {
				// Another owner saved first: show their version (the page reloads it), not this form's.
				return fail(409, { error: e.message, field: null });
			}
			if (e instanceof BrandingError) {
				return fail(e.status, {
					error: e.message,
					field: e.field ?? null,
					displayName: displayNameIn,
					accent: accentIn,
					seenDisplayName: seenDisplayNameIn,
					seenAccent: seenAccentIn,
					// Keep the owner's "use LabelKit's icon again" choice for the corrected resubmit.
					removeIcon: form.get('removeIcon') === 'on',
					// A browser cannot refill a file input, so the page asks for the icon again.
					iconUploadWasSelected: upload instanceof File && upload.size > 0
				});
			}
			throw e;
		}
		// A fresh request, so the hook resolves the brand again and the header, accent and tab
		// icon show what was just saved (this request's locals.brand predates the save).
		redirect(303, '/org/branding?saved');
	},

	/** Step 1: record the domain and issue the token for its TXT record. */
	requestDomain: async ({ request, locals }) => {
		const m = requireScope(locals, 'roles:manage');
		const input = String((await request.formData()).get('domain') ?? '');
		try {
			const domain = parseDomain(input);
			await locals.db((tx) => requestDomain(tx, m.orgId, domain));
			return { domainRequested: domain };
		} catch (e) {
			if (e instanceof DomainError)
				return fail(e.status, { domainError: e.message, domainInput: input });
			throw e;
		}
	},

	/** Step 2: read the TXT record; if it holds the token, provision the domain and activate it. */
	verifyDomain: async ({ locals }) => {
		const m = requireScope(locals, 'roles:manage');
		const b = await locals.db((tx) => loadBranding(tx, m.orgId));
		const domain = b?.domainRequested;
		const token = b?.domainToken;
		if (!domain || !token) return fail(409, { domainError: 'Add a domain first.' });
		try {
			if (!(await hasVerificationRecord(domain, token))) {
				const reason = `No TXT record ${txtName(domain)} with the expected value yet. DNS changes can take a few minutes, sometimes longer.`;
				await locals.db((tx) => failDomain(tx, m.orgId, domain, reason));
				return fail(409, { domainError: reason });
			}
			const provision = domainProvisioner();
			// Committed first, so a crash while provisioning still leaves the domain retireable.
			await locals.db((tx) => beginProvisioning(tx, m.orgId, domain, token));
			const outcome = await locals.db(async (tx) => {
				await lockProvisioning(tx);
				// Re-checked under the lock: a request cancelled or replaced meanwhile is not provisioned.
				await beginProvisioning(tx, m.orgId, domain, token);
				try {
					await provision.add(domain);
				} catch (e) {
					if (!(e instanceof DomainError)) throw e;
					await failDomain(tx, m.orgId, domain, e.message);
					return { failed: e, waiting: [] as string[] };
				}
				// Activates only the request whose token was just checked; a newer request waits for
				// its own TXT record. A domain this replaces goes on the retired list and is cleaned up.
				await activateDomain(tx, m.orgId, domain, token);
				return { failed: null, waiting: await cleanUpRetiredDomains(tx, m.orgId, provision) };
			});
			if (outcome.failed) {
				return fail(outcome.failed.status, { domainError: outcome.failed.message });
			}
			clearBrandCache();
			return { domainActivated: domain, cleanupWaiting: outcome.waiting };
		} catch (e) {
			return domainFail(e);
		}
	},

	/** Drops a pending request; the label's active domain, if any, stays. */
	cancelDomain: async ({ locals }) => {
		const m = requireScope(locals, 'roles:manage');
		try {
			await locals.db((tx) => cancelDomainRequest(tx, m.orgId));
			return { domainCancelled: true };
		} catch (e) {
			return domainFail(e);
		}
	},

	/**
	 * Removes the label's domain (or a pending request) and takes it off Netlify and Supabase Auth.
	 * If that cleanup fails, or the provisioning tokens are not set, the domain stays on the retired
	 * list and the page offers to retry.
	 */
	removeDomain: async ({ locals }) => {
		const m = requireScope(locals, 'roles:manage');
		try {
			const waiting = await locals.db(async (tx) => {
				await lockProvisioning(tx);
				await removeDomain(tx, m.orgId);
				return cleanUpRetiredDomains(tx, m.orgId, domainProvisioner());
			});
			clearBrandCache();
			return { domainRemoved: true, cleanupWaiting: waiting };
		} catch (e) {
			return domainFail(e);
		}
	},

	/** Retries taking the label's retired domains off Netlify and Supabase Auth. */
	cleanUpDomains: async ({ locals }) => {
		const m = requireScope(locals, 'roles:manage');
		try {
			const waiting = await locals.db(async (tx) => {
				await lockProvisioning(tx);
				return cleanUpRetiredDomains(tx, m.orgId, domainProvisioner());
			});
			return { cleanupWaiting: waiting };
		} catch (e) {
			return domainFail(e);
		}
	}
};
