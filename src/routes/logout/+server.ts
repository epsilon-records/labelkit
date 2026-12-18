import { redirect } from '@sveltejs/kit';
import type { RequestHandler } from './$types';

export const POST: RequestHandler = async ({ locals }) => {
	if (locals.endLabelSession) await locals.endLabelSession();
	else await locals.supabase.auth.signOut();
	redirect(303, '/login');
};
