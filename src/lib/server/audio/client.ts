import {
	KNOWN_API_ERROR_CODES,
	DEPRECATED_API_ERROR_CODES,
	type ApiError,
	type Capability,
	type Job,
	type JobRequest,
	type WebhookEvent
} from './contract';
import { AudioProviderError, type AudioProvider, WebhookRejected } from './provider';
import * as webhook from './webhook';

/**
 * AudioKit HTTP client: the production AudioProvider implementation. Talks to the live
 * AudioKit API at the given base URL, using the API key for authentication and the webhook
 * secret to verify incoming webhooks.
 */
export class AudioKitClient implements AudioProvider {
	readonly name = 'AudioKit';

	constructor(
		private readonly baseUrl: string,
		private readonly apiKey: string,
		private readonly webhookSecret: string,
		private readonly fetchImpl: typeof fetch = fetch
	) {
		if (!this.baseUrl || !this.apiKey || !this.webhookSecret) {
			throw new Error('AudioKit client requires baseUrl, apiKey, and webhookSecret');
		}
	}

	private async request<T>(
		method: string,
		path: string,
		body?: unknown,
		signal?: AbortSignal
	): Promise<{ data: T; status: number }> {
		const url = `${this.baseUrl}${path}`;
		const headers: Record<string, string> = {
			Authorization: `Bearer ${this.apiKey}`,
			'Content-Type': 'application/json'
		};

		// Both scheduled callers stop waiting at 25 s. Cover the body read too.
		// A timeout leaves acceptance unknown. Only the queue may retry a submit.
		const timeout = AbortSignal.timeout(20_000);
		const res = await this.fetchImpl(url, {
			method,
			headers,
			signal: signal ? AbortSignal.any([signal, timeout]) : timeout,
			body: body ? JSON.stringify(body) : undefined
		});

		const text = await res.text();
		let data: unknown;
		try {
			data = text ? JSON.parse(text) : null;
		} catch {
			throw new AudioProviderError('internal', 'Invalid JSON response from AudioKit');
		}

		if (!res.ok) {
			const error = data as ApiError | null;
			// Responses can echo the Authorization header or signed storage URLs.
			const code =
				[...KNOWN_API_ERROR_CODES, ...DEPRECATED_API_ERROR_CODES].find(
					(c) => c === error?.error?.code
				) ?? 'internal';
			const message = 'AudioKit returned ' + res.status;
			// AudioKit publishes delta seconds (integer >= 1), not an HTTP date.
			const retryAfter = res.status === 429 ? res.headers.get('Retry-After') : null;
			const seconds = retryAfter && /^[0-9]+$/.test(retryAfter) ? Number(retryAfter) : NaN;
			const retryAfterSeconds = Number.isSafeInteger(seconds) && seconds >= 1 ? seconds : undefined;
			throw new AudioProviderError(code, message, retryAfterSeconds);
		}

		// Successful job payloads are persisted and visible to members.
		const payload = JSON.stringify(data);
		if (payload.includes(this.apiKey) || payload.includes(this.webhookSecret))
			throw new AudioProviderError('internal', 'Invalid AudioKit response');
		return { data: data as T, status: res.status };
	}

	async capabilities(): Promise<Capability[]> {
		const { data } = await this.request<{ operations: Capability[] }>('GET', '/v1/capabilities');
		return data.operations;
	}

	async submit(request: JobRequest, signal?: AbortSignal): Promise<Job> {
		const { data } = await this.request<Job>('POST', '/v1/jobs', request, signal);
		return data;
	}

	async status(providerJobId: string): Promise<Job> {
		const { data } = await this.request<Job>('GET', `/v1/jobs/${providerJobId}`);
		return data;
	}

	async cancel(providerJobId: string): Promise<Job> {
		const { data } = await this.request<Job>('POST', `/v1/jobs/${providerJobId}/cancel`);
		return data;
	}

	async verifyWebhook(rawBody: string, signatureHeader: string | null): Promise<WebhookEvent> {
		const result = webhook.verify(this.webhookSecret, rawBody, signatureHeader);
		if (!result.ok) {
			throw new WebhookRejected(result.reason);
		}

		let event: unknown;
		try {
			event = JSON.parse(rawBody);
		} catch {
			throw new WebhookRejected('invalid_json');
		}

		// Basic validation - the full schema is checked by the caller
		if (
			!event ||
			typeof event !== 'object' ||
			!('event_id' in event) ||
			!('type' in event) ||
			!('data' in event)
		) {
			throw new WebhookRejected('invalid_event_structure');
		}

		return event as WebhookEvent;
	}
}

/**
 * Creates an AudioKit client from environment variables. Returns null if AudioKit
 * isn't configured (base URL or API key missing).
 */
export function createAudioKitClient(
	baseUrl: string | undefined,
	apiKey: string | undefined,
	webhookSecret: string | undefined
): AudioKitClient | null {
	if (!baseUrl || !apiKey || !webhookSecret) {
		return null;
	}
	return new AudioKitClient(baseUrl, apiKey, webhookSecret);
}
