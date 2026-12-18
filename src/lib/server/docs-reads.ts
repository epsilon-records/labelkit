import type { z } from 'zod';
import type { Database } from './audit';
import {
	analysisDetail,
	listArtistsPage,
	listRecordingsPage,
	listReleasesPage,
	pageParams,
	recordingDetail,
	releaseDetail,
	requireId,
	searchQuery,
	searchResponse
} from './api/v1';

import type { docsRead } from './docs-schema';
// Only a parameter container for the same validators as /v1. No outgoing requests.
export function runRead(tx: Database, orgId: string, input: z.infer<typeof docsRead>) {
	const url = new URL('https://localhost/');
	for (const [name, value] of Object.entries(input)) url.searchParams.set(name, value);
	switch (input.operation) {
		case 'listArtists':
			return listArtistsPage(tx, orgId, pageParams(url));
		case 'listRecordings':
			return listRecordingsPage(tx, orgId, pageParams(url));
		case 'listReleases':
			return listReleasesPage(tx, orgId, pageParams(url));
		case 'getRecording':
			return recordingDetail(tx, orgId, requireId(input.id, 'Recording'));
		case 'getRecordingAnalysis':
			return analysisDetail(tx, orgId, requireId(input.id, 'Recording'));
		case 'getRelease':
			return releaseDetail(tx, orgId, requireId(input.id, 'Release'));
		case 'searchCatalog':
			return searchResponse(tx, orgId, searchQuery(url));
	}
}
