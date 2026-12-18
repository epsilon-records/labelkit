import { describe, expect, it } from 'vitest';
import { changedFields, proposalSchema, riskOf } from './proposals';

describe('riskOf', () => {
	it('is low only when every field is on the entity list', () => {
		expect(riskOf('release', ['title'])).toBe('low');
		expect(riskOf('recording', ['title', 'genre'])).toBe('low');
	});

	it('is sensitive when any field is off the list', () => {
		expect(riskOf('release', ['title', 'releaseDate'])).toBe('sensitive');
		expect(riskOf('recording', ['isrc'])).toBe('sensitive');
	});

	it('fails closed for an unknown entity and for no fields', () => {
		expect(riskOf('agreement', ['title'])).toBe('sensitive');
		expect(riskOf('release', [])).toBe('sensitive');
	});
});

describe('changedFields', () => {
	it('keeps only fields whose value differs, with both values, sorted', () => {
		expect(
			changedFields(
				{ title: 'A', genre: 'Techno' },
				{ title: 'B', genre: 'Techno', subgenre: 'Dub' }
			)
		).toEqual([
			{ field: 'subgenre', before: null, after: 'Dub' },
			{ field: 'title', before: 'A', after: 'B' }
		]);
	});

	it('is empty when nothing differs', () => {
		expect(changedFields({ title: 'A' }, { title: 'A' })).toEqual([]);
	});
});

describe('proposalSchema', () => {
	const ok = { entity: 'release', entityId: 'r1', before: { title: 'A' }, after: { title: 'B' } };

	it('accepts a before and after that name the same fields', () => {
		expect(proposalSchema.safeParse(ok).success).toBe(true);
	});

	it('refuses an empty proposal and mismatched fields', () => {
		expect(proposalSchema.safeParse({ ...ok, before: {}, after: {} }).success).toBe(false);
		expect(proposalSchema.safeParse({ ...ok, before: { genre: 'x' } }).success).toBe(false);
	});
});

describe('proposal hardening', () => {
	const ok = { entity: 'release', entityId: 'r1' };
	it('treats inherited names as unknown entities', () => {
		expect(riskOf('constructor', ['title'])).toBe('sensitive');
	});
	it('rejects non-JSON values and mismatched or NUL field names', () => {
		expect(proposalSchema.safeParse({ ...ok, before: { n: 1 }, after: { n: 2n } }).success).toBe(
			false
		);
		expect(
			proposalSchema.safeParse({ ...ok, before: { a: 1, b: 1 }, after: { 'a\u0000b': 2 } }).success
		).toBe(false);
		expect(
			proposalSchema.safeParse({ ...ok, before: { 'a\u0000b': 1 }, after: { 'a\u0000b': 2 } })
				.success
		).toBe(false);
	});
	it('ignores object key order but not array order, and stores a cleared field as null', () => {
		expect(changedFields({ f: { x: 1, y: 2 } }, { f: { y: 2, x: 1 } })).toEqual([]);
		expect(changedFields({ f: [1, 2] }, { f: [2, 1] })).toHaveLength(1);
		expect(changedFields({ title: 'A' }, { title: undefined as never })).toEqual([
			{ field: 'title', before: 'A', after: null }
		]);
	});
});
