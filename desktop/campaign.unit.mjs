import { test } from 'node:test';
import assert from 'node:assert/strict';
import { highlight, localPeaks, propose, waveform } from './src/lib/campaign.ts';

test('sustained energy wins over a spike, including the final window', () => {
	const audio = {
		numberOfChannels: 2,
		length: 300,
		sampleRate: 10,
		getChannelData: (i) =>
			i
				? Float32Array.from({ length: 300 }, (_, j) => (j === 0 ? 1 : j >= 150 ? 0.7 : 0))
				: new Float32Array(300)
	};
	assert.equal(highlight(localPeaks(audio), 30, 15), 15);
	assert.equal(highlight([1], 30, 30), 0);
	for (const length of [14, 31, 15.2, NaN]) assert.throws(() => highlight([1], 40, length));
	assert.throws(() => highlight([1], 14, 15));
	assert.throws(() => highlight([0], 18, 15));
});

test('reject malformed or mismatched AudioKit results', () => {
	const w = { points: 2, peaks: [0, 1], duration_seconds: 20, sample_rate: 44100, channels: 2 };
	assert.deepEqual(waveform(w, 20), [0, 1]);
	for (const change of [
		{ points: 3 },
		{ peaks: [-1, 0] },
		{ duration_seconds: 21 },
		{ channels: 0 },
		{ peaks: [1, Infinity] }
	])
		assert.throws(() => waveform({ ...w, ...change }, 20));
});

test('copy is editable and dates cross leap day', () => {
	const r = {
		title: 'Test',
		artist: 'Artist',
		label: 'Läbel',
		genre: 'Deep house',
		date: '2028-03-01'
	};
	const rows = propose(r, 'Our line', 'https://example.invalid');
	assert.deepEqual(
		rows.map((p) => p.date),
		['2028-02-23', '2028-03-01', '2028-03-08']
	);
	assert.match(rows[0].caption, /Our line\nPre-save Artist — Test · 01-03-2028\nhttps:/);
	assert.equal(rows[1].hashtags, '#Läbel #Artist #Deephouse');
	rows[0].caption = 'Edited';
	assert.ok(!rows[1].caption.includes('Edited'));
	assert.throws(() => propose({ ...r, date: '2027-02-29' }, '', ''));
});
