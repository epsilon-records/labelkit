import { isIP } from 'node:net';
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

export const webhookAad = (org: string, id: string) =>
	Buffer.from('labelkit:outbound:' + org + ':' + id);
