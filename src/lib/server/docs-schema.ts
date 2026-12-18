import { z } from 'zod';
const page = { limit: z.string().optional(), after: z.string().optional() };
const detail = { id: z.string() };
export const docsRead = z.discriminatedUnion('operation', [
	z.strictObject({ operation: z.literal('listArtists'), ...page }),
	z.strictObject({ operation: z.literal('listRecordings'), ...page }),
	z.strictObject({ operation: z.literal('listReleases'), ...page }),
	z.strictObject({ operation: z.literal('getRelease'), ...detail }),
	z.strictObject({ operation: z.literal('getRecording'), ...detail }),
	z.strictObject({ operation: z.literal('getRecordingAnalysis'), ...detail }),
	z.strictObject({ operation: z.literal('searchCatalog'), q: z.string() })
]);
