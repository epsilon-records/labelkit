import { fail } from '@sveltejs/kit';
import { sql } from 'drizzle-orm';
import { requireScope } from '#lib/server/guard.js';
import { changeWebhook, webhookEvents } from '#lib/server/api/webhooks.js';
import { ApiError, requireId } from '#lib/server/api/v1.js';
import type { Actions, PageServerLoad } from './$types';

type Subscription = {
	id: string;
	endpoint: string;
	events: string[];
	enabled: boolean;
	revision: string;
};
type Entry = {
	id: string;
	subscription_id: string;
	created_at: Date;
	event_type: string;
	attempts: number;
	state: string;
	status_code: number | null;
};
export const load: PageServerLoad = async ({ locals, setHeaders, request }) => {
	const { orgId, orgName } = requireScope(locals, 'roles:manage');
	if (request.method !== 'POST') setHeaders({ 'cache-control': 'private, no-store' });
	return locals.db(async (tx) => {
		const subscriptions = (await tx.execute(
			sql`select id,endpoint,events,enabled,revision from outbound.subscriptions where org_id=${orgId} order by enabled desc,endpoint,id`
		)) as Subscription[];
		const history = (await tx.execute(sql`select * from outbound.history(${orgId})`)) as Entry[];
		return { orgId, orgName, subscriptions, history, events: webhookEvents };
	});
};

export const actions = {
	default: async ({ locals, request, setHeaders }) => {
		setHeaders({ 'cache-control': 'private, no-store' });
		const { orgId } = requireScope(locals, 'roles:manage');
		const form = await request.formData();
		if (form.get('org') !== orgId)
			return fail(403, { error: 'Reload this label before making changes.' });
		const op = form.get('operation');
		if (op !== 'create' && op !== 'update' && op !== 'disable' && op !== 'rotate' && op !== 'test')
			return fail(400, { error: 'Unknown action.' });
		try {
			return await locals.db(async (tx) => {
				const id = String(form.get('id') ?? '');
				if (op !== 'create') {
					requireId(id, 'Webhook');
					const revision = requireId(String(form.get('revision') ?? ''), 'Webhook');
					if (op === 'test') {
						const [result] = (await tx.execute(
							sql`select outbound.queue_test(${orgId},${id},${revision}) as queued`
						)) as { queued: boolean }[];
						if (!result.queued)
							throw new ApiError(
								409,
								'conflict',
								'Check the subscription and wait one minute between tests.'
							);
						return { message: 'Test event queued. Refresh to check delivery.' };
					}
					const rows = (await tx.execute(
						sql`select id from outbound.subscriptions where org_id=${orgId} and id=${id} and enabled and revision=${revision} for update`
					)) as { id: string }[];
					if (!rows.length)
						throw new ApiError(409, 'conflict', 'This subscription changed. Reload and try again.');
				}
				const result = await changeWebhook(tx, orgId, op, id, {
					endpoint: form.get('endpoint'),
					events: form.getAll('events')
				});
				return {
					message: op === 'disable' ? 'Subscription disabled.' : 'Subscription saved.',
					secret: result.secret
				};
			});
		} catch (error) {
			if (error instanceof ApiError) return fail(error.status, { error: error.message });
			throw error;
		}
	}
} satisfies Actions;
