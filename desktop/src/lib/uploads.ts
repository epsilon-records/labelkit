import { invoke } from '@tauri-apps/api/core';

export type Transfer = {
	id: string;
	title: string;
	org: string;
	release: string;
	name: string;
	status: string;
	done: number;
	total: number;
};

export const active = (row: Transfer) =>
	['queued', 'uploading', 'verifying', 'retrying', 'full', 'cancelling'].includes(row.status);
export const list = () => invoke<Transfer[]>('upload_list');

// Run independently of the selected release and tab. A lost connection (including
// an expired signed PUT) always returns through the signer on the next attempt.
export function worker(update: (rows: Transfer[]) => void, error: (message: string) => void) {
	let stopped = false;
	let timer: ReturnType<typeof setTimeout>;
	const next = new Map<string, number>();
	async function tick() {
		let delay = 3000;
		try {
			const rows = await list();
			if (stopped) return;
			update(rows);
			const row = rows
				.filter(active)
				.filter((r) => (next.get(r.id) ?? 0) <= Date.now())
				.sort((a, b) => (next.get(a.id) ?? 0) - (next.get(b.id) ?? 0))[0];
			if (row) {
				delay = 100;
				try {
					await invoke('upload_step', { id: row.id });
				} catch {
					delay = 10000;
				}
				next.set(
					row.id,
					Date.now() + (['retrying', 'full', 'cancelling'].includes(row.status) ? 10000 : 0)
				);
			}
		} catch (e) {
			if (!stopped) error(String(e));
			delay = 30000;
		}
		if (!stopped) timer = setTimeout(tick, delay);
	}
	void tick();
	return () => {
		stopped = true;
		clearTimeout(timer);
	};
}
