import { describe, expect, it } from 'vitest';
import { checkReadiness, type ReadinessInput } from './release-readiness';

const approved = { approvedAt: new Date('2026-11-01T10:00:00Z') };

function track(
	n: number,
	over: Partial<ReadinessInput['tracks'][number]['recording']> = {},
	territories: string[] | null = ['WW']
): ReadinessInput['tracks'][number] {
	return {
		disc: 1,
		position: n,
		recording: {
			id: `rec-${n}`,
			title: `Track ${n}`,
			durationMs: 180_000,
			artists: [approved],
			masterStatuses: ['ready'],
			...over
		},
		masterTerritories: territories
	};
}

function input(over: Partial<ReadinessInput> = {}): ReadinessInput {
	return {
		release: {
			id: 'rel-1',
			title: 'EP',
			releaseDate: '2026-12-04',
			genre: 'Techno',
			artists: [approved]
		},
		tracks: [track(1), track(2)],
		...over
	};
}

const get = (i: ReadinessInput, id: string) => checkReadiness(i).checks.find((c) => c.id === id)!;

describe('checkReadiness', () => {
	it('passes a complete release', () => {
		const report = checkReadiness(input());
		expect(report.ready).toBe(true);
		expect(report.checks.map((c) => [c.id, c.status])).toEqual([
			['metadata', 'pass'],
			['rights', 'pass'],
			['masters', 'pass']
		]);
	});

	describe('metadata', () => {
		it('sends release gaps to the release edit page', () => {
			const i = input({
				release: { id: 'rel-1', title: 'EP', releaseDate: null, genre: ' ', artists: [] }
			});
			const c = get(i, 'metadata');
			expect(c.status).toBe('fail');
			expect(c.problems).toHaveLength(3);
			expect(c.problems.every((p) => p.href === '/releases/rel-1/edit')).toBe(true);
		});

		it('does not count an unapproved main artist', () => {
			const i = input({
				release: { ...input().release, artists: [{ approvedAt: null }] }
			});
			expect(get(i, 'metadata').problems[0].message).toMatch(/approved main artist/);
		});

		it('links a track gap to the recording field that fixes it', () => {
			const i = input({
				tracks: [track(1, { durationMs: null }), track(2, { artists: [{ approvedAt: null }] })]
			});
			expect(get(i, 'metadata').problems).toEqual([
				{ message: '01 Track 1 has no duration.', href: '/recordings/rec-1#details-h' },
				{
					message: '02 Track 2 has no approved main artist.',
					href: '/recordings/rec-2#credits-h'
				}
			]);
		});

		it('fails a release with no tracks and links to adding one', () => {
			const c = get(input({ tracks: [] }), 'metadata');
			expect(c.status).toBe('fail');
			expect(c.problems[0].href).toBe('/releases/rel-1/tracks/new');
		});
	});

	describe('rights', () => {
		it('fails a track with no ownership', () => {
			const c = get(input({ tracks: [track(1), track(2, {}, [])] }), 'rights');
			expect(c.status).toBe('fail');
			expect(c.problems).toEqual([
				{
					message: '02 Track 2 has no master ownership.',
					href: '/recordings/rec-2#master-h'
				}
			]);
		});

		it('names the territories when ownership is not worldwide', () => {
			const c = get(input({ tracks: [track(1, {}, ['SE', 'DE'])] }), 'rights');
			expect(c.problems[0].message).toBe(
				'01 Track 1 has master ownership only in DE, SE, not worldwide.'
			);
		});

		it('accepts worldwide ownership next to country overrides', () => {
			expect(get(input({ tracks: [track(1, {}, ['WW', 'SE'])] }), 'rights').status).toBe('pass');
		});

		it('is unknown, and the release not ready, when the role cannot read ownership', () => {
			const report = checkReadiness(input({ tracks: [track(1, {}, null)] }));
			expect(report.checks.find((c) => c.id === 'rights')!.status).toBe('unknown');
			expect(report.ready).toBe(false);
		});
	});

	describe('masters', () => {
		it.each([
			[[], 'has no master file'],
			[['pending'], 'has a master upload that is not finished'],
			[['verifying'], 'has a master that is still being verified'],
			[['rejected', 'aborted'], 'has no usable master (rejected or aborted)']
		])('fails a track whose masters are %j', (statuses, why) => {
			const c = get(input({ tracks: [track(1, { masterStatuses: statuses })] }), 'masters');
			expect(c.status).toBe('fail');
			expect(c.problems).toEqual([
				{ message: `01 Track 1 ${why}.`, href: '/recordings/rec-1#master-file-h' }
			]);
		});

		it('passes when one master is ready next to a rejected one', () => {
			const i = input({ tracks: [track(1, { masterStatuses: ['rejected', 'ready'] })] });
			expect(get(i, 'masters').status).toBe('pass');
		});

		it('fails a release with no tracks', () => {
			expect(get(input({ tracks: [] }), 'masters').status).toBe('fail');
		});
	});

	it('is not ready when any one check fails', () => {
		const report = checkReadiness(input({ tracks: [track(1), track(2, { masterStatuses: [] })] }));
		expect(report.ready).toBe(false);
		expect(report.checks.filter((c) => c.status === 'fail').map((c) => c.id)).toEqual(['masters']);
	});
});
