// Typed calls into the Rust side (src-tauri/src/lib.rs). Every call works on the local catalogue.
import { invoke } from '@tauri-apps/api/core';

export type Level = 'error' | 'warning';

export type Label = { id: string; name: string; ddex_party_id: string | null };

export type Recording = {
	id: string;
	isrc: string;
	title: string;
	version_title: string | null;
	duration_ms: number | null;
	genre: string | null;
	subgenre: string | null;
	ai_use: string | null;
	recording_type: string | null;
	parental_warning: string | null;
	display_artist_name: string | null;
	metadata_language: string | null;
	updated_at: string;
};

export type Release = {
	id: string;
	label_id: string;
	upc: string;
	catalog_number: string | null;
	title: string;
	version_title: string | null;
	release_type: string;
	release_date: string | null;
	original_release_date: string | null;
	genre: string | null;
	subgenre: string | null;
	parental_warning: string | null;
	display_artist_name: string | null;
	metadata_language: string | null;
	p_line_year: number | null;
	p_line_text: string | null;
	c_line_year: number | null;
	c_line_text: string | null;
	locked_at: string | null;
	updated_at: string;
};

export type CreditRow = {
	id: string;
	party_id: string;
	name: string;
	role: string;
	position: number;
	approved: boolean;
};

export type CheckReport = {
	findings: { level: Level; code: string; message: string }[];
	format: string | null;
	sample_rate: number | null;
	bit_depth: number | null;
	channels: number | null;
	duration_ms: number | null;
	integrated_lufs: number | null;
	true_peak_dbtp: number | null;
	clipped_samples: number | null;
	leading_silence_ms: number | null;
	trailing_silence_ms: number | null;
	width: number | null;
	height: number | null;
	color: string | null;
};

export type Asset = {
	id: string;
	owner_kind: 'recording' | 'release';
	owner_id: string;
	kind: 'master' | 'artwork';
	path: string;
	sha256: string;
	bytes: number;
	report: CheckReport;
	checked_at: string;
};

export type Missing = { level: Level; target: string; path: string; message: string };

export type TrackRow = {
	disc: number;
	position: number;
	recording: Recording;
	artists: CreditRow[];
};

export type ReleaseDetail = {
	release: Release;
	label: Label;
	credits: CreditRow[];
	tracks: TrackRow[];
	assets: Asset[];
	readiness: Missing[];
};

export type ReleaseSummary = {
	id: string;
	upc: string;
	title: string;
	display_artist_name: string | null;
	label: string;
	release_type: string;
	release_date: string | null;
	catalog_number: string | null;
	tracks: number;
	missing: number;
};

export type Info = {
	path: string;
	author: string;
	labels: Label[];
	parental_warnings: string[];
	recording_types: string[];
	credit_roles: string[];
	version: string;
};

export type Issue = { level: Level; code: string; message: string };

export type ImportPreview = {
	releases: [string, string, string, number][];
	recordings: number;
	labels: string[];
	parties: number;
	issues: Issue[];
	can_apply: boolean;
};

export type ImportSummary = {
	releases_added: number;
	releases_existing: number;
	recordings_added: number;
	recordings_existing: number;
};

export type Finding = { kind: string; target: string; path: string; message: string };

export const api = {
	info: () => invoke<Info>('info'),
	listReleases: (query: string) => invoke<ReleaseSummary[]>('list_releases', { query }),
	releaseDetail: (id: string) => invoke<ReleaseDetail>('release_detail', { id }),
	updateRelease: (id: string, field: string, value: string | null) =>
		invoke<Release>('update_release', { id, field, value }),
	updateRecording: (id: string, field: string, value: string | null) =>
		invoke<Recording>('update_recording', { id, field, value }),
	createRelease: (label: string, upc: string, title: string, releaseType: string) =>
		invoke<string>('create_release', { label, upc, title, releaseType }),
	setLabelDpid: (id: string, dpid: string | null) => invoke<void>('set_label_dpid', { id, dpid }),
	addTrack: (releaseId: string, isrc: string, title: string, disc: number) =>
		invoke<string>('add_track', { releaseId, isrc, title, disc }),
	moveTrack: (releaseId: string, disc: number, position: number, delta: number) =>
		invoke<void>('move_track', { releaseId, disc, position, delta }),
	removeTrack: (releaseId: string, disc: number, position: number) =>
		invoke<void>('remove_track', { releaseId, disc, position }),
	addCredit: (ownerKind: 'release' | 'recording', ownerId: string, name: string, role: string) =>
		invoke<string>('add_credit', { ownerKind, ownerId, name, role }),
	removeCredit: (id: string) => invoke<void>('remove_credit', { id }),
	attachFile: (ownerKind: 'release' | 'recording', ownerId: string, path: string) =>
		invoke<Asset>('attach_file', { ownerKind, ownerId, path }),
	importPreview: (paths: string[]) => invoke<ImportPreview>('import_preview', { paths }),
	importApply: () => invoke<ImportSummary>('import_apply'),
	importCancel: () => invoke<void>('import_cancel'),
	exportErn: (releaseId: string, recipientDpid: string, path: string | null) =>
		invoke<{ findings: Finding[]; path: string | null }>('export_ern', {
			releaseId,
			recipientDpid,
			path
		})
};

/** "06:16" from milliseconds. */
export function clock(ms: number | null): string {
	if (ms == null) return '--:--';
	const total = Math.round(ms / 1000);
	const h = Math.floor(total / 3600);
	const m = Math.floor((total % 3600) / 60);
	const s = String(total % 60).padStart(2, '0');
	return h ? `${h}:${String(m).padStart(2, '0')}:${s}` : `${String(m).padStart(2, '0')}:${s}`;
}

/** European date: 15-01-2027. */
export function euDate(iso: string | null): string {
	if (!iso) return '—';
	const [y, m, d] = iso.slice(0, 10).split('-');
	return `${d}-${m}-${y}`;
}

export function megabytes(bytes: number): string {
	return `${(bytes / 1_000_000).toFixed(1)} MB`;
}
