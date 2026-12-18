import { spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';

function launch() {
	// Keep driver, loader and uncaught error output out of deployment logs.
	return spawn(
		process.execPath,
		['--import', 'tsx', fileURLToPath(new URL('./sender-worker.ts', import.meta.url))],
		{
			stdio: 'ignore'
		}
	);
}

export function schedule(
	start = launch,
	report = (event: string) => console.log('sender-worker', event)
) {
	let terminate: (() => void) | undefined;
	let stopping = false;
	let drain: NodeJS.Timeout | undefined;
	function tick() {
		if (stopping) return;
		if (terminate) return report('busy');
		report('start');
		try {
			const child = start();
			let expired = false;
			terminate = () => {
				if (expired) return;
				expired = true;
				child.kill('SIGKILL');
			};
			const deadline = setTimeout(terminate, 55_000);
			child.on('error', () => report('process-error'));
			child.once('close', (code) => {
				clearTimeout(deadline);
				clearTimeout(drain);
				terminate = undefined;
				report(expired ? 'timeout' : code === 0 ? 'ok' : code === 2 ? 'locked' : 'failed');
			});
		} catch {
			report('launch-failed');
		}
	}
	const interval = setInterval(tick, 60_000);
	tick();
	return () => {
		if (stopping) return;
		stopping = true;
		clearInterval(interval);
		report('stopping');
		if (terminate) drain = setTimeout(terminate, 20_000);
	};
}
