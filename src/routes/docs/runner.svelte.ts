type Member = { userId: string; orgId: string; orgName: string };

async function current(signal: AbortSignal): Promise<Member | null | 'unavailable'> {
	const res = await fetch('/docs/run', { cache: 'no-store', redirect: 'error', signal });
	if (res.status === 403) return 'unavailable';
	if (res.status === 204) return null;
	if (res.status !== 200) throw new Error('Session check failed');
	const member = await res.json();
	if (
		typeof member?.userId !== 'string' ||
		typeof member.orgId !== 'string' ||
		typeof member.orgName !== 'string'
	)
		throw new Error('Invalid session');
	return member;
}

// One result across the entire page. Discard forms and data on every session boundary.
export class Runner {
	member = $state<Member | null>(null);
	sessionState = $state<'checking' | 'anonymous' | 'failed' | 'unavailable' | 'ready'>('checking');
	operation = $state('');
	pending = $state(false);
	output = $state('');
	private controller = new AbortController();

	clear = () => {
		this.controller.abort();
		this.controller = new AbortController();
		this.member = null;
		this.sessionState = 'checking';
		this.operation = '';
		this.output = '';
		this.pending = false;
	};

	refresh = async () => {
		this.clear();
		if (document.hidden) return;
		await this.verify(this.controller.signal);
	};

	async verify(signal: AbortSignal) {
		const latest = await current(signal).catch(() => undefined);
		if (signal.aborted) return false;
		if (latest === 'unavailable') {
			this.clear();
			this.sessionState = 'unavailable';
			return false;
		}
		if (!latest || latest.userId !== this.member?.userId || latest.orgId !== this.member.orgId) {
			this.clear();
			this.member = latest ?? null;
			this.sessionState = latest === undefined ? 'failed' : latest === null ? 'anonymous' : 'ready';
			return false;
		}
		return true;
	}

	async run(operation: string, form: HTMLFormElement) {
		if (!this.member || this.pending) return;
		this.operation = operation;
		this.output = '';
		this.pending = true;
		const { userId, orgId } = this.member;
		const { signal } = this.controller;
		const params = Object.fromEntries([...new FormData(form)].filter(([, v]) => v !== ''));
		try {
			const res = await fetch('/docs/run', {
				method: 'POST',
				cache: 'no-store',
				redirect: 'error',
				signal,
				headers: { 'Content-Type': 'application/json' },
				body: JSON.stringify({ userId, orgId, read: { ...params, operation } })
			});
			const body = await res.json().catch(() => null);
			if (!(await this.verify(signal)) || signal.aborted) return;
			this.output =
				res.ok || body?.error?.code ? JSON.stringify(body, null, 2) : 'Could not run this request.';
		} catch {
			if (!signal.aborted) this.output = 'Could not run this request.';
		} finally {
			if (!signal.aborted) this.pending = false;
		}
	}

	mount = () => {
		void this.refresh();
		const timer = setInterval(() => {
			if (this.output) void this.verify(this.controller.signal);
		}, 30000);
		return () => {
			clearInterval(timer);
			this.clear();
		};
	};
}
