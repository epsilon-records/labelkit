import { redirect } from '@sveltejs/kit';
import type { RequestHandler } from './$types';

export const POST: RequestHandler = async ({ locals }) => {
	if (locals.endLabelSession) {
		await locals.endLabelSession();
		// Do not send an existing central session straight back through /login?start.
		redirect(303, 'https://labelkit.co/?signed-out', { external: ['https://labelkit.co'] });
	}
	await locals.supabase.auth.signOut();
	redirect(303, '/login');
};
