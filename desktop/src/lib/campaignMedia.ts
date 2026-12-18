import { european, type CampaignRelease } from './campaign';

export function poster(image: CanvasImageSource, r: CampaignRelease, vertical: boolean) {
	const canvas = document.createElement('canvas');
	canvas.width = vertical ? 720 : 1080;
	canvas.height = vertical ? 1280 : 1080;
	const ctx = canvas.getContext('2d', { willReadFrequently: true })!;
	if (vertical) ctx.scale(2 / 3, 2 / 3);
	ctx.fillStyle = '#111114';
	ctx.fillRect(0, 0, 1080, vertical ? 1920 : 1080);
	const size = vertical ? 972 : 760;
	const top = vertical ? 256 : 38;
	ctx.drawImage(image, (1080 - size) / 2, top, size, size);
	ctx.textAlign = 'center';
	ctx.fillStyle = '#fff';
	const y = top + size + (vertical ? 125 : 86);
	ctx.font = 'bold 64px sans-serif';
	ctx.fillText(r.title, 540, y, 960);
	ctx.font = '46px sans-serif';
	ctx.fillText(r.artist, 540, y + 70, 960);
	ctx.fillStyle = '#ffc170';
	ctx.font = '36px sans-serif';
	ctx.fillText(european(r.date), 540, y + 145, 960);
	return canvas;
}

export function jpeg(canvas: HTMLCanvasElement) {
	return new Promise<Blob>((resolve, reject) =>
		canvas.toBlob(
			(blob) =>
				blob?.type === 'image/jpeg' ? resolve(blob) : reject(Error('Could not render JPEG.')),
			'image/jpeg',
			0.94
		)
	);
}

// Real-time encoding can drift under load. Fail before offering a broken draft.
async function checkMovie(blob: Blob, length: number) {
	const preview = document.createElement('video');
	const url = URL.createObjectURL(blob);
	let timeout: ReturnType<typeof setTimeout> | undefined;
	try {
		await new Promise<void>((resolve, reject) => {
			const failed = () => reject(Error('Could not read the recorded MP4.'));
			preview.onloadedmetadata = () => resolve();
			preview.onerror = failed;
			timeout = setTimeout(failed, 10000);
			preview.preload = 'metadata';
			preview.src = url;
		});
		if (
			!Number.isFinite(preview.duration) ||
			Math.abs(preview.duration - length) > 0.5 ||
			preview.videoWidth !== 720 ||
			preview.videoHeight !== 1280
		)
			throw Error('Video capture fell behind. Keep Promote in front and try again.');
	} finally {
		clearTimeout(timeout);
		URL.revokeObjectURL(url);
	}
}

// Capture only the canvas and a private audio graph. No microphone or speakers.
export async function video(
	ctx: AudioContext,
	canvas: HTMLCanvasElement,
	audio: AudioBuffer,
	start: number,
	length: number
) {
	if (!window.MediaRecorder?.isTypeSupported('video/mp4') || !canvas.captureStream)
		throw Error('MP4 recording requires a compatible WebKit version.');
	await ctx.resume();
	const source = ctx.createBufferSource();
	source.buffer = audio;
	const gain = ctx.createGain();
	const output = ctx.createMediaStreamDestination();
	source.connect(gain).connect(output);
	const stream = canvas.captureStream(24);
	stream.addTrack(output.stream.getAudioTracks()[0]);
	const chunks: Blob[] = [];
	let timer: ReturnType<typeof setInterval> | undefined;
	let timeout: ReturnType<typeof setTimeout> | undefined;
	try {
		const recorder = new MediaRecorder(stream, {
			mimeType: 'video/mp4',
			videoBitsPerSecond: 4000000
		});
		await new Promise<void>((resolve, reject) => {
			recorder.ondataavailable = (e) => {
				if (e.data.size) chunks.push(e.data);
			};
			recorder.onerror = () => reject(Error('MP4 encoding failed.'));
			recorder.onstop = () => resolve();
			source.onended = () => {
				if (recorder.state === 'recording') recorder.stop();
			};
			recorder.start();
			const now = ctx.currentTime;
			gain.gain
				.setValueAtTime(0, now)
				.linearRampToValueAtTime(1, now + 0.15)
				.setValueAtTime(1, now + length - 0.45)
				.linearRampToValueAtTime(0, now + length);
			source.start(now, start, length);
			const pen = canvas.getContext('2d')!;
			timer = setInterval(() => {
				pen.fillStyle = '#ffc170';
				pen.fillRect(54, 1620, 972 * Math.min(1, (ctx.currentTime - now) / length), 6);
			}, 1000 / 24);
			timeout = setTimeout(
				() => reject(Error('Recording timed out. Keep Promote open while rendering.')),
				(length + 10) * 1000
			);
		});
		if (!chunks.length) throw Error('No MP4 was produced.');
		const movie = new Blob(chunks, { type: 'video/mp4' });
		await checkMovie(movie, length);
		return movie;
	} finally {
		clearInterval(timer);
		clearTimeout(timeout);
		source.disconnect();
		stream.getTracks().forEach((track) => track.stop());
	}
}
