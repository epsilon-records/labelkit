export type CampaignRelease = {
	title: string;
	artist: string;
	date: string;
	label: string;
	genre: string | null;
};
export type Proposal = {
	stage: string;
	date: string;
	time: string;
	caption: string;
	hashtags: string;
	still: boolean;
};

export function propose(r: CampaignRelease, voice: string, link: string): Proposal[] {
	const day = new Date(r.date + 'T00:00:00Z');
	if (
		!/^\d{4}-\d{2}-\d{2}$/.test(r.date) ||
		!Number.isFinite(+day) ||
		day.toISOString().slice(0, 10) !== r.date ||
		!r.artist.trim() ||
		!r.title.trim()
	)
		throw Error('Set the artist, title and release date in the catalogue first.');
	const tags = [r.label, r.artist, r.genre]
		.map((s) => s?.replace(/[^\p{L}\p{M}\p{N}_]/gu, ''))
		.filter(Boolean);
	const hashtags = [...new Set(tags)].map((s) => '#' + s).join(' ');
	const intro = voice.trim() || r.label;
	const name = r.artist + ' — ' + r.title;
	const rows = [
		['Pre-save teaser', 'Pre-save ' + name + ' · ' + european(r.date)],
		['Release day', name + ' is out today.'],
		['One week later', 'One week with ' + name + '. Listen again.']
	];
	return rows.map(([stage, line], i) => ({
		stage,
		date: new Date(+day + (i - 1) * 7 * 86400000).toISOString().slice(0, 10),
		time: '18:00',
		caption: [intro, line, i === 0 ? link.trim() : ''].filter(Boolean).join('\n'),
		hashtags,
		still: false
	}));
}
export function european(date: string) {
	return date.split('-').reverse().join('-');
}

// AudioKit WaveformResult. Desktop catalogues have no server job IDs.
export function waveform(input: unknown, duration: number): number[] {
	const w = input as {
		points: number;
		peaks: number[];
		duration_seconds: number;
		sample_rate: number;
		channels: number;
	};
	if (
		!w ||
		!Array.isArray(w.peaks) ||
		w.points !== w.peaks.length ||
		!w.points ||
		!w.peaks.every((p) => Number.isFinite(p) && p >= 0 && p <= 1) ||
		!Number.isFinite(w.duration_seconds) ||
		Math.abs(duration - w.duration_seconds) > 0.1 ||
		!Number.isInteger(w.channels) ||
		w.channels < 1 ||
		!Number.isInteger(w.sample_rate) ||
		w.sample_rate < 1
	)
		throw Error('Choose an AudioKit waveform result for this master.');
	return w.peaks;
}

export function localPeaks(audio: AudioBuffer) {
	const step = Math.ceil(audio.sampleRate / 10);
	const peaks = Array<number>(Math.ceil(audio.length / step)).fill(0);
	for (let channel = 0; channel < audio.numberOfChannels; channel++) {
		const samples = audio.getChannelData(channel);
		for (let i = 0; i < samples.length; i += step) {
			let peak = 0;
			for (let j = i; j < Math.min(i + step, samples.length); j++)
				peak = Math.max(peak, Math.abs(samples[j]));
			peaks[i / step] = Math.max(peaks[i / step], peak);
		}
	}
	return peaks;
}

// Rank sustained energy over the whole excerpt, not a single transient.
export function highlight(peaks: number[], duration: number, length: number) {
	if (
		!peaks.length ||
		!Number.isFinite(duration) ||
		!Number.isInteger(length) ||
		length < 15 ||
		length > 30 ||
		duration < length
	)
		throw Error('Choose 15–30 seconds within the master.');
	const count = Math.max(1, Math.round((peaks.length * length) / duration));
	let score = 0,
		best = 0,
		start = 0;
	for (let i = 0; i < peaks.length; i++) {
		score += peaks[i] ** 2;
		if (i >= count) score -= peaks[i - count] ** 2;
		if (i >= count - 1 && score > best) {
			best = score;
			start = i - count + 1;
		}
	}
	if (!best) throw Error('No audio found in this waveform.');
	return Math.min(duration - length, (start * duration) / peaks.length);
}
