import { randomBytes, randomUUID } from 'node:crypto';
import { isIP } from 'node:net';
import { AUDIOKIT_CREDENTIALS_KEY } from '$app/env/private';
import { sql } from 'drizzle-orm';
import { z } from 'zod';
import { parseKeyRing, sealWithAad } from '../audiokit-credentials';
import type { Database } from '../audit';
import { ApiError, pageParams, requireId, v1 } from './v1';

export const webhookEvents = [
	'release.created',
	'release.updated',
	'track.created',
	'track.updated',
	'recording.created',
	'recording.updated',
	'artist.created',
	'artist.updated'
] as const;

// Only canonical DNS destinations. Delivery must separately validate and pin DNS answers.
export function endpoint(value: string) {
	try {
		const url = new URL(value);
		const host = url.hostname;
		if (
			url.protocol !== 'https:' ||
			url.port ||
			url.username ||
			url.password ||
			/[?#\\\s]/.test(value) ||
			url.href.length > 2048 ||
			!host.includes('.') ||
			isIP(host) ||
			host.endsWith('.localhost') ||
			!host.split('.').every((part) => /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/.test(part))
		)
			return null;
		return url.href;
	} catch {
		return null;
	}
}

const settings = z.strictObject({
	endpoint: z.string().max(2048),
	events: z.array(z.enum(webhookEvents)).min(1).max(8)
});
export const webhookAad = (org: string, id: string) =>
	Buffer.from('labelkit:outbound:' + org + ':' + id);
type Operation = 'create' | 'update' | 'rotate' | 'disable';
type Subscription = { id: string; endpoint: string; events: string[]; enabled: boolean };
const columns = sql`id,endpoint,events,enabled`;

export async function changeWebhook(
	tx: Database,
	org: string,
	op: Operation,
	target: string,
	input: unknown,
	ring = AUDIOKIT_CREDENTIALS_KEY
) {
	const id = op === 'create' ? randomUUID() : requireId(target, 'Webhook').toLowerCase();
	let statement;
	let secret: string | undefined;
	let sealed: string | undefined;
	if (op === 'create' || op === 'rotate') {
		secret = randomBytes(32).toString('base64url');
		try {
			sealed = sealWithAad(parseKeyRing(ring), secret, webhookAad(org, id));
		} catch {
			throw new ApiError(503, 'unavailable', 'Signing keys unavailable.');
		}
	}
	if (op === 'create' || op === 'update') {
		const parsed = settings.safeParse(input);
		const url = parsed.success && endpoint(parsed.data.endpoint);
		if (!parsed.success || !url || new Set(parsed.data.events).size !== parsed.data.events.length)
			throw new ApiError(
				400,
				'invalid_request',
				'Provide a public HTTPS endpoint and distinct catalogue events.'
			);
		const events = sql`${'{' + parsed.data.events.join(',') + '}'}::text[]`;
		statement =
			op === 'create'
				? sql`insert into outbound.subscriptions(id,org_id,endpoint,events,sealed_secret) values(${id},${org},${url},${events},${sealed})`
				: sql`update outbound.subscriptions set endpoint=${url},events=${events},revision=gen_random_uuid()`;
	} else {
		statement =
			op === 'rotate'
				? sql`update outbound.subscriptions set sealed_secret=${sealed},revision=gen_random_uuid()`
				: sql`update outbound.subscriptions set enabled=false,revision=gen_random_uuid()`;
	}
	if (op !== 'create') statement.append(sql` where org_id=${org} and id=${id} and enabled`);
	const [subscription] = (await tx.execute(
		statement.append(sql` returning ${columns}`)
	)) as Subscription[];
	if (!subscription) throw new ApiError(404, 'not_found', 'Active webhook not found.');
	return secret ? { subscription, secret } : { subscription };
}

type Event = { locals: App.Locals; url: URL; request: Request; params: Record<string, string> };
export function webhookRoute(op: Operation | 'list') {
	return v1<Event>(
		'webhooks:manage',
		async ({ url, params, request }, { db, orgId }) => {
			if (op === 'list') {
				const { limit, after } = pageParams(url);
				return db(async (tx) => {
					const rows = (await tx.execute(
						sql`select ${columns} from outbound.subscriptions where org_id=${orgId} ${after ? sql`and id>${after}` : sql.empty()} order by id limit ${limit + 1}`
					)) as Subscription[];
					return {
						data: rows.slice(0, limit),
						next_cursor: rows.length > limit ? rows[limit - 1].id : null
					};
				});
			}
			let input: unknown;
			if (op === 'create' || op === 'update') {
				if (request.headers.get('content-type')?.split(';')[0].trim() !== 'application/json')
					throw new ApiError(400, 'invalid_request', 'Expected JSON.');
				const text = await request.text();
				if (Buffer.byteLength(text) > 8192)
					throw new ApiError(400, 'invalid_request', 'Request exceeds 8 KB.');
				try {
					input = JSON.parse(text);
				} catch {
					throw new ApiError(400, 'invalid_request', 'Expected JSON.');
				}
			}
			return db((tx) => changeWebhook(tx, orgId, op, params.id, input));
		},
		op === 'create' ? 201 : 200
	);
}
