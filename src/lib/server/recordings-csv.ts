import { and, eq, gt } from 'drizzle-orm';
import { recordings } from './db/schema';
import type { Scoped } from './db/scoped';

const columns = {
	id: recordings.id,
	isrc: recordings.isrc,
	title: recordings.title,
	version_title: recordings.versionTitle,
	duration_ms: recordings.durationMs,
	genre: recordings.genre,
	subgenre: recordings.subgenre,
	ai_use: recordings.aiUse,
	ai_use_parts: recordings.aiUseParts
};

function cell(value: string | number | string[] | null) {
	const text = Array.isArray(value) ? value.join('|') : String(value ?? '');
	// Quoting alone does not stop spreadsheets from evaluating formulae.
	const prefix = /^[\s\p{Cf}]*[=+@＝＋－＠\t\r\n-]/u.test(text) ? "'" : '';
	return '"' + prefix + text.replaceAll('"', '""') + '"';
}

const batchSize = 500;

/** Fetch one page per pull so a slow download never holds a database connection. */
export function recordingsCsv(db: Scoped, orgId: string) {
	const encoder = new TextEncoder();
	let after: string | undefined;
	return new ReadableStream<Uint8Array>({
		start(controller) {
			controller.enqueue(encoder.encode('\uFEFF' + Object.keys(columns).join(',') + '\r\n'));
		},
		async pull(controller) {
			const rows = await db((tx) =>
				tx
					.select(columns)
					.from(recordings)
					.where(and(eq(recordings.orgId, orgId), after ? gt(recordings.id, after) : undefined))
					.orderBy(recordings.id)
					.limit(batchSize)
			);
			if (rows.length) {
				const lines = rows.map((row) => Object.values(row).map(cell).join(','));
				controller.enqueue(encoder.encode(lines.join('\r\n') + '\r\n'));
				after = rows.at(-1)?.id;
			}
			if (rows.length < batchSize) controller.close();
		}
	});
}
