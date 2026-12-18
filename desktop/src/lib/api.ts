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
	p_line_year: number | null;
	p_line_text: string | null;
	c_line_year: number | null;
	c_line_text: string | null;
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
	deal_territories: string | null;
	deal_start_date: string | null;
	deal_commercial_models: string | null;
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
	width: number | null;
	height: number | null;
	format: string | null;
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

// ---- royalties (labelkit 0066). Money arrives in micros: millionths of the currency.

export type ReportMapping = {
	isrc: string | null;
	upc: string | null;
	store: string | null;
	territory: string | null;
	units: string | null;
	net: string;
	gross: string | null;
	fee_percent: string | null;
	currency_column: string | null;
	currency: string | null;
	decimal: '.' | ',';
};
export type Payee = { id: string; name: string; email: string | null; iban: string | null };
export type SeparateBalance = {
	original_draft: string;
	name: string;
	totals: [string, string, string];
};
export type PayeeSummary = {
	separate: SeparateBalance[];
	payee: Payee;
	balances: Record<string, number>;
	releases: number;
};
export type ReportRow = {
	id: string;
	source: string;
	file_name: string;
	period_start: string;
	period_end: string;
	rows: number;
	unmatched: number;
	closed: boolean;
	totals: Record<string, number>;
};
export type ReleaseBreakdown = {
	terms: string | null;
	release: string;
	upc: string;
	gross: string | null;
	basis: string;
	fee: string | null;
	net: string;
	percent: string;
	artist: string;
};
export type Statement = {
	separate: SeparateBalance[];
	id: string;
	period_start: string;
	period_end: string;
	payee_id: string;
	payee: string;
	currency: string;
	opening_micros: number;
	earned_micros: number;
	charged_micros: number;
	paid_micros: number;
	closing_micros: number;
	totals: string[];
	issued_at: string;
};
export type PayoutRun = {
	id: string;
	currency: string;
	minimum_micros: number;
	created_at: string;
	approved_at: string | null;
	approved_by: string | null;
	items: { payee_id: string; payee: string; iban: string | null; amount_micros: number }[];
};
export type Entry = {
	id: string;
	release_id: string | null;
	release: string | null;
	kind: string;
	amount_micros: number;
	currency: string;
	on_date: string;
	note: string | null;
	statement_id: string | null;
};
export type Split = {
	payee_id: string;
	payee: string;
	share_ppm: number;
	contract_id: string | null;
};

export const royalties = {
	overview: () =>
		invoke<{
			payees: PayeeSummary[];
			reports: ReportRow[];
			statements: Statement[];
			payouts: PayoutRun[];
			recoupment_releases: string[];
		}>('royalty_overview'),
	preview: (path: string, source: string) =>
		invoke<{
			file_name: string;
			preview: {
				delimiter: string;
				headers: string[];
				sample: string[][];
				saved: ReportMapping | null;
			};
		}>('report_preview', { path, source }),
	import: (
		path: string,
		source: string,
		periodStart: string,
		periodEnd: string,
		mapping: ReportMapping
	) =>
		invoke<{
			report_id: string;
			rows: number;
			matched: number;
			unmatched: number;
			totals: Record<string, number>;
			problems: string[];
		}>('report_import', { path, source, periodStart, periodEnd, mapping }),
	removeReport: (id: string) => invoke<void>('report_remove', { id }),
	rematch: () =>
		invoke<{ matched: number; blocked: number; first_conflict: string | null }>('sales_rematch'),
	splits: (releaseId: string) => invoke<Split[]>('splits', { releaseId }),
	setSplit: (releaseId: string, payee: string, percent: string) =>
		invoke<void>('split_set', { releaseId, payee, percent }),
	removeSplit: (releaseId: string, payeeId: string) =>
		invoke<void>('split_remove', { releaseId, payeeId }),
	addPayee: (name: string) => invoke<string>('payee_add', { name }),
	updatePayee: (id: string, email: string | null, iban: string | null) =>
		invoke<Payee>('payee_update', { id, email, iban }),
	entries: (id: string) => invoke<Entry[]>('payee_entries', { id }),
	addEntry: (e: {
		payeeId: string;
		releaseId: string | null;
		kind: string;
		amount: string;
		currency: string;
		onDate: string;
		note: string | null;
	}) => invoke<string>('entry_add', e),
	removeEntry: (id: string) => invoke<void>('entry_remove', { id }),
	closePeriod: (start: string, end: string) =>
		invoke<{
			period_id: string;
			reports: number;
			statements: number;
			label_micros: Record<string, number>;
		}>('period_close', { start, end }),
	breakdown: (id: string) => invoke<ReleaseBreakdown[]>('statement_breakdown', { id }),
	savePdf: (id: string, path: string) => invoke<void>('statement_save_pdf', { id, path }),
	preparePayout: (currency: string, minimum: string) =>
		invoke<PayoutRun>('payout_prepare', { currency, minimum }),
	discardPayout: (id: string) => invoke<void>('payout_discard', { id }),
	exportPayout: (id: string, path: string) => invoke<void>('payout_export', { id, path }),
	approvePayout: (id: string, approver: string, reference: string, path: string) =>
		invoke<void>('payout_approve', { id, approver, reference, path })
};

/** "1.234,56 EUR" from micros. */
export function money(micros: number, currency: string): string {
	const magnitude = Math.abs(micros);
	const base = Math.floor(magnitude / 10_000);
	const remainder = magnitude % 10_000;
	const cents = base + Number(remainder > 5000 || (remainder === 5000 && base % 2 === 1));
	const whole = Math.floor(cents / 100)
		.toString()
		.replace(/\B(?=(\d{3})+(?!\d))/g, '.');
	const sign = micros < 0 && cents > 0 ? '-' : '';
	return `${sign}${whole},${String(cents % 100).padStart(2, '0')} ${currency}`;
}

/** "12,5%" from parts per million. */
export function percent(ppm: number): string {
	return `${String(ppm / 10_000).replace('.', ',')}%`;
}

/** DD-MM-YYYY typed or shown; YYYY-MM-DD stored. */
export function isoDate(v: string): string {
	const m = /^(\d{1,2})[-./](\d{1,2})[-./](\d{4})$/.exec(v.trim());
	return m ? `${m[3]}-${m[2].padStart(2, '0')}-${m[1].padStart(2, '0')}` : v.trim();
}

// ---- sign-in (decision 0068)

export type AuthState = { signed_in: boolean; email: string | null; offline: boolean };

export const auth = {
	state: () => invoke<AuthState>('auth_state'),
	sendCode: (email: string) => invoke<void>('auth_send_code', { email }),
	verify: (email: string, code: string) => invoke<AuthState>('auth_verify', { email, code }),
	signOut: () => invoke<void>('auth_sign_out'),
	requestAccess: (email: string, name: string, label: string) =>
		invoke<void>('auth_request_access', { email, name, label })
};

// ---- Promote (knowledge labelkit 0070): posts to the label's Instagram and TikTok, through
// LabelKit's server. Unlike the rest of this file, these calls need a connection.

export type Platform = 'instagram' | 'tiktok';
export type PostKind = 'reel' | 'image' | 'video';
export type PostStatus = 'draft' | 'approved' | 'publishing' | 'published' | 'failed' | 'canceled';

export type LabelRef = { org_id: string; name: string; role: string };

export type PromoteAccount = {
	id: string;
	platform: Platform;
	handle: string;
	connected: boolean;
	token_expires_at: string | null;
};

export type PromotePost = {
	id: string;
	updated_at: string;
	account_id: string;
	kind: PostKind;
	caption: string;
	media_path: string;
	release_ref: string | null;
	scheduled_at: string;
	status: PostStatus;
	attempts: number;
	last_error: string | null;
	permalink: string | null;
	published_at: string | null;
	/** On a failed post: the platform may have it, so it can't be edited back into a draft. */
	pending_ref: string | null;
};

export type PostDraft = {
	id: string | null;
	org_id: string;
	account_id: string;
	kind: PostKind;
	caption: string;
	media_path: string;
	scheduled_at: string;
	release_ref: string | null;
};

export const promote = {
	labels: () => invoke<LabelRef[]>('promote_labels'),
	state: (orgId: string) =>
		invoke<{ accounts: PromoteAccount[]; posts: PromotePost[] }>('promote_state', { orgId }),
	connect: (orgId: string, platform: Platform) =>
		invoke<void>('promote_connect', { orgId, platform }),
	upload: (orgId: string, path: string) => invoke<string>('promote_upload', { orgId, path }),
	save: (draft: PostDraft) => invoke<string>('promote_save', { draft }),
	approve: (id: string, updatedAt: string) => invoke<void>('promote_approve', { id, updatedAt }),
	cancel: (id: string) => invoke<void>('promote_cancel', { id })
};

/** A timestamp as the person reads it: European date, 24-hour time, local zone. */
export function euDateTime(iso: string | null): string {
	if (!iso) return '—';
	const d = new Date(iso);
	if (Number.isNaN(d.getTime())) return '—';
	const p = (n: number) => String(n).padStart(2, '0');
	return `${p(d.getDate())}-${p(d.getMonth() + 1)}-${d.getFullYear()} ${p(d.getHours())}:${p(d.getMinutes())}`;
}

/** Local date and time fields to RFC 3339 with the local offset. */
export function localToIso(date: string, time: string): string | null {
	if (!/^\d{4}-\d{2}-\d{2}$/.test(date) || !/^\d{2}:\d{2}$/.test(time)) return null;
	const d = new Date(`${date}T${time}:00`);
	if (Number.isNaN(d.getTime())) return null;
	return d.toISOString();
}
