import { ChildProcess } from 'node:child_process';
import { afterEach, expect, it, vi } from 'vitest';
import { schedule } from '../../../../scripts/sender-schedule';

afterEach(() => {
	vi.clearAllTimers();
	vi.useRealTimers();
});

function fixture() {
	vi.useFakeTimers();
	const child = new ChildProcess();
	const kill = vi.spyOn(child, 'kill').mockReturnValue(true);
	const start = vi.fn(() => child);
	const report = vi.fn();
	const stop = schedule(start, report);
	return { child, kill, start, report, stop };
}

it('keeps a minute cadence across failure, contention and success', () => {
	const { child, start, report } = fixture();
	expect(start).toHaveBeenCalledTimes(1);
	for (const code of [1, 2, 0]) {
		vi.advanceTimersByTime(7000);
		child.emit('close', code);
		vi.advanceTimersByTime(53000);
	}
	expect(report.mock.calls.flat()).toEqual([
		'start',
		'failed',
		'start',
		'locked',
		'start',
		'ok',
		'start'
	]);
});

it('bounds a stuck sweep and waits for close before starting another', () => {
	const { child, start, report, kill } = fixture();
	vi.advanceTimersByTime(60000);
	expect(kill).toHaveBeenCalledWith('SIGKILL');
	expect(start).toHaveBeenCalledTimes(1);
	expect(report).toHaveBeenCalledWith('busy');
	child.emit('close', null);
	expect(report).toHaveBeenCalledWith('timeout');
	vi.advanceTimersByTime(60000);
	expect(start).toHaveBeenCalledTimes(2);
});

it.each([true, false])('stops scheduling and bounds shutdown (drained %s)', (drained) => {
	const { child, start, stop, kill } = fixture();
	stop();
	stop();
	vi.advanceTimersByTime(19000);
	expect(kill).not.toHaveBeenCalled();
	if (drained) child.emit('close', 0);
	vi.advanceTimersByTime(60000);
	expect(kill).toHaveBeenCalledTimes(drained ? 0 : 1);
	expect(start).toHaveBeenCalledTimes(1);
});

it('redacts launch errors and tries again on the next tick', () => {
	vi.useFakeTimers();
	const report = vi.fn();
	const start = vi.fn(() => {
		throw new Error('synthetic-secret');
	});
	schedule(start, report);
	vi.advanceTimersByTime(60000);
	expect(report.mock.calls.flat()).toEqual(['start', 'launch-failed', 'start', 'launch-failed']);
});
