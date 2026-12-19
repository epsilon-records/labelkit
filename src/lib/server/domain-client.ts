import { createHmac, randomUUID } from 'node:crypto';
import type { Provisioner } from './custom-domain.js';
import { DomainError, operationPath, operationVersion, parseDomain } from './domain-provider.js';

export function remoteProvisioner(
	origin?: string,
	key?: string,
	http = fetch,
	labelSessions = false
): Provisioner {
	const configured =
		!!origin &&
		/^https:\/\/[a-z0-9.-]+(:\d+)?$/i.test(origin) &&
		URL.canParse(origin) &&
		!!key &&
		/^[a-f0-9]{64}$/.test(key);
	async function change(action: 'add' | 'remove', domain: string) {
		if (!configured)
			throw new DomainError(503, 'Domain setup is not configured for this site yet.');
		if (parseDomain(domain) !== domain) throw new DomainError(400, 'Invalid domain.');
		const body = operationVersion(labelSessions) + '/' + action + '/' + domain;
		const stamp = Date.now() + '.' + randomUUID();
		const signature = createHmac('sha256', key)
			.update(stamp + ' POST ' + operationPath + '\n' + body)
			.digest('hex');
		let response: Response;
		try {
			response = await http(origin + operationPath, {
				method: 'POST',
				redirect: 'error',
				signal: AbortSignal.timeout(45000),
				body,
				headers: {
					'content-type': 'text/plain',
					authorization: 'Domain ' + stamp + '.' + signature
				}
			});
		} catch {
			throw new DomainError(502, 'Domain setup did not answer.');
		}
		if (response.status === 204 && response.headers.get('x-domain-operation') === stamp) return;
		if (response.status === 409) throw new DomainError(409, 'This domain cannot be detached.');
		throw new DomainError(
			response.status === 503 || response.status === 429 ? 503 : 502,
			'Domain setup failed. Please retry.'
		);
	}
	return {
		configured,
		add: (domain) => change('add', domain),
		remove: (domain) => change('remove', domain)
	};
}
