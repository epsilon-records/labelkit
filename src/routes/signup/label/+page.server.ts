import { fail, redirect } from '@sveltejs/kit';
import { SIGNUP_ENABLED } from '$app/env/private';
import { ORG_COOKIE } from '#lib/server/org.js';
import { provisionFirstLabel, labelCreationOpen, labelForm } from '#lib/server/signup.js';
import type { Actions, PageServerLoad } from './$types';

/**
 * Self-serve signup, step 2 (EPSILON-130): a signed-in user with no label names one. Open only while
 * both SIGNUP_ENABLED and the database's label creation switch (labelkit#291) are on; app.create_org
 * checks the database switch again, so the page is not the guard.
 */
export const load: PageServerLoad = async ({ locals }) => {
	if (!locals.user) redirect(303, '/signup');
	if (locals.membership) redirect(303, '/');
	const open = !locals.brand.orgId && SIGNUP_ENABLED && (await locals.db(labelCreationOpen));
	return { open, email: locals.user.email ?? null };
};

const MESSAGES = {
	slug_taken: { field: 'slug', error: 'That address is taken. Pick another.' },
	limit: { field: 'name', error: 'This account already owns the maximum number of labels.' },
	invalid: { field: 'name', error: 'Check the name and the address.' }
} as const;

export const actions: Actions = {
	default: async ({ request, locals, cookies }) => {
		if (!locals.user) redirect(303, '/signup');
		if (locals.membership) redirect(303, '/');
		if (locals.brand.orgId || !SIGNUP_ENABLED) return fail(403, { error: 'Signup is closed.' });

		const data = await request.formData();
		const values = { name: String(data.get('name') ?? ''), slug: String(data.get('slug') ?? '') };
		const parsed = labelForm.safeParse(values);
		if (!parsed.success) {
			const issue = parsed.error.issues[0];
			return fail(400, {
				values,
				field: issue?.path[0] === 'slug' ? 'slug' : 'name',
				error: issue?.message ?? 'Check the form.'
			});
		}

		const result = await locals.db((tx) => provisionFirstLabel(tx, parsed.data));
		if (!result) redirect(303, '/');
		if (!result.ok) {
			if (result.reason === 'closed') return fail(403, { error: 'Signup is closed.' });
			const { field, error } = MESSAGES[result.reason];
			return fail(400, { values, field, error });
		}

		cookies.set(ORG_COOKIE, result.orgId, {
			path: '/',
			httpOnly: true,
			sameSite: 'lax',
			maxAge: 60 * 60 * 24 * 365
		});
		redirect(303, '/onboarding');
	}
};
