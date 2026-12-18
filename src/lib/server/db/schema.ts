import { sql } from 'drizzle-orm';
import {
	bigint,
	boolean,
	check,
	date,
	foreignKey,
	index,
	integer,
	jsonb,
	numeric,
	pgEnum,
	pgTable,
	primaryKey,
	text,
	timestamp,
	unique,
	uniqueIndex,
	uuid
} from 'drizzle-orm/pg-core';
import { uuidv7 } from './uuidv7';

/**
 * Phase 0 core: tenancy, membership and the audit trail.
 * Users live in Supabase Auth (auth.users); we reference them by id only so the
 * schema also runs on a plain local Postgres.
 */

export const roleEnum = pgEnum('role', [
	'owner',
	'catalog_manager',
	'rights_admin',
	'viewer',
	'agent'
]);

export const actorKindEnum = pgEnum('actor_kind', ['user', 'agent', 'system']);

export const orgs = pgTable(
	'orgs',
	{
		id: uuid('id').primaryKey().$defaultFn(uuidv7),
		name: text('name').notNull(),
		slug: text('slug').notNull(),
		createdAt: timestamp('created_at', { withTimezone: true }).notNull().defaultNow(),
		/** Per-customer branding (EPSILON-132). Null: the product's own (LabelKit). */
		displayName: text('display_name'),
		/** Accent colour as lowercase #rrggbb; null keeps the default accent. */
		accentColor: text('accent_color'),
		/** A host the label is served on, e.g. erms.epsilonrecords.com; lowercase, no port. */
		customDomain: text('custom_domain'),
		/**
		 * The label's own browser-tab icon: a square PNG, base64, set by an owner on /org/branding
		 * (migration 0031). Null keeps the product's icon.
		 */
		faviconPng: text('favicon_png'),
		/**
		 * Self-serve custom domain (migration 0032, knowledge labelkit 0036). An owner requests a
		 * domain; it becomes customDomain once its TXT record proves control and it is provisioned.
		 */
		domainRequested: text('domain_requested'),
		/** The value the TXT record at _labelkit-verify.<domain> must hold. */
		domainToken: text('domain_token'),
		/** awaiting_dns | active | failed; null when the label has no domain. */
		domainStatus: text('domain_status'),
		/** Why the last verification or provisioning failed, for the settings page. */
		domainError: text('domain_error'),
		/** Domains the label stopped using that are still to come off Netlify and Supabase Auth. */
		domainRetired: text('domain_retired')
			.array()
			.notNull()
			.default(sql`'{}'::text[]`),
		/** The pending domain's TXT record was verified and LabelKit may have provisioned it. */
		domainProvisioning: boolean('domain_provisioning').notNull().default(false),
		/** Set when an owner closes the label; its data is purged after purgeAfter (migration 0027). */
		closedAt: timestamp('closed_at', { withTimezone: true }),
		purgeAfter: timestamp('purge_after', { withTimezone: true })
	},
	(t) => [
		uniqueIndex('orgs_slug_key').on(t.slug),
		uniqueIndex('orgs_custom_domain_key').on(t.customDomain),
		check('orgs_closed_purge_pair', sql`(${t.closedAt} IS NULL) = (${t.purgeAfter} IS NULL)`),
		check(
			'orgs_display_name_length',
			sql`${t.displayName} IS NULL OR length(${t.displayName}) BETWEEN 1 AND 60`
		),
		check(
			'orgs_accent_color_format',
			sql`${t.accentColor} IS NULL OR ${t.accentColor} ~ '^#[0-9a-f]{6}$'`
		),
		check(
			'orgs_favicon_png_format',
			sql`${t.faviconPng} IS NULL OR (${t.faviconPng} LIKE 'iVBORw0KGgo%' AND length(${t.faviconPng}) <= 44000)`
		),
		check(
			'orgs_domain_requested_format',
			sql`${t.domainRequested} IS NULL OR ${t.domainRequested} ~ '^([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\\.)+[a-z]{2,63}$'`
		),
		check(
			'orgs_domain_status_value',
			sql`${t.domainStatus} IS NULL OR ${t.domainStatus} IN ('awaiting_dns', 'active', 'failed')`
		),
		check(
			'orgs_custom_domain_format',
			sql`${t.customDomain} IS NULL OR ${t.customDomain} ~ '^([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\\.)+[a-z]{2,63}$'`
		)
	]
);

/**
 * A label's own sign-in email sender (EPSILON-146, knowledge labelkit 0035): the domain its auth
 * email is sent from, verified with Resend, and a Resend key limited to that domain, sealed like the
 * per-label AudioKit credentials (labelkit 0024; see auth-email/sender-key.ts). A label without a row
 * sends from auth.labelkit.co under its own name. RLS is on with no policy and no role but the owner
 * has rights (migration 0033): the Send Email hook reads it only through
 * app_auth_email.org_brand_by_host()/org_brand_by_id().
 */
export const orgAuthSenders = pgTable(
	'org_auth_senders',
	{
		orgId: uuid('org_id')
			.primaryKey()
			.references(() => orgs.id, { onDelete: 'cascade' }),
		/** The sending domain, e.g. auth.epsilonrecords.com; lowercase, no port. */
		domain: text('domain').notNull(),
		/** The Resend key for that domain, sealed with AUDIOKIT_CREDENTIALS_KEY. */
		resendKeySealed: text('resend_key_sealed').notNull(),
		createdAt: timestamp('created_at', { withTimezone: true }).notNull().defaultNow()
	},
	(t) => [
		uniqueIndex('org_auth_senders_domain_key').on(t.domain),
		check(
			'org_auth_senders_domain_format',
			sql`${t.domain} ~ '^([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\\.)+[a-z]{2,63}$'`
		)
	]
);

export type OrgAuthSender = typeof orgAuthSenders.$inferSelect;

const HOST_FORMAT = String.raw`^([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}$`;
const HASH_FORMAT = '^[0-9a-f]{64}$';

/**
 * A person's session on one label's own domain (knowledge labelkit 0051, 0054): it reaches that
 * label and no other. The id is never stored, only its SHA-256, so a dump of this table holds no
 * usable cookie. `expiresAt` is the absolute end (30 days); the session also ends after 7 days
 * without use (`lastUsedAt`). RLS is on with no policy and no role but the owner has rights
 * (migration 0039): only label-session.ts reads or writes it, on the owner connection.
 */
export const labelSessions = pgTable(
	'label_sessions',
	{
		idHash: text('id_hash').primaryKey(),
		userId: uuid('user_id').notNull(),
		orgId: uuid('org_id')
			.notNull()
			.references(() => orgs.id, { onDelete: 'cascade' }),
		/** The label's custom domain this session belongs to; lowercase, no port. */
		host: text('host').notNull(),
		createdAt: timestamp('created_at', { withTimezone: true }).notNull().defaultNow(),
		lastUsedAt: timestamp('last_used_at', { withTimezone: true }).notNull().defaultNow(),
		expiresAt: timestamp('expires_at', { withTimezone: true }).notNull(),
		revokedAt: timestamp('revoked_at', { withTimezone: true })
	},
	(t) => [
		index('label_sessions_user_idx').on(t.userId),
		index('label_sessions_org_idx').on(t.orgId),
		index('label_sessions_host_idx').on(t.host),
		index('label_sessions_expires_idx').on(t.expiresAt),
		check('label_sessions_id_hash_format', sql`${t.idHash} ~ '${sql.raw(HASH_FORMAT)}'`),
		check('label_sessions_host_format', sql`${t.host} ~ '${sql.raw(HOST_FORMAT)}'`)
	]
);

/**
 * The one-time ticket labelkit.co hands to a label's domain after sign-in: valid for 60 seconds,
 * exchanged once for a label session. Only the ticket's SHA-256 is stored. Same access as
 * label_sessions: no role but the owner.
 */
export const labelHandoffs = pgTable(
	'label_handoffs',
	{
		ticketHash: text('ticket_hash').primaryKey(),
		userId: uuid('user_id').notNull(),
		orgId: uuid('org_id')
			.notNull()
			.references(() => orgs.id, { onDelete: 'cascade' }),
		host: text('host').notNull(),
		createdAt: timestamp('created_at', { withTimezone: true }).notNull().defaultNow(),
		expiresAt: timestamp('expires_at', { withTimezone: true }).notNull(),
		usedAt: timestamp('used_at', { withTimezone: true })
	},
	(t) => [
		index('label_handoffs_expires_idx').on(t.expiresAt),
		check('label_handoffs_ticket_hash_format', sql`${t.ticketHash} ~ '${sql.raw(HASH_FORMAT)}'`),
		check('label_handoffs_host_format', sql`${t.host} ~ '${sql.raw(HOST_FORMAT)}'`)
	]
);

export type LabelSession = typeof labelSessions.$inferSelect;

export const memberships = pgTable(
	'memberships',
	{
		orgId: uuid('org_id')
			.notNull()
			.references(() => orgs.id, { onDelete: 'cascade' }),
		userId: uuid('user_id').notNull(),
		role: roleEnum('role').notNull(),
		createdAt: timestamp('created_at', { withTimezone: true }).notNull().defaultNow(),
		// Set once the member has been through first-run onboarding.
		onboardedAt: timestamp('onboarded_at', { withTimezone: true })
	},
	(t) => [primaryKey({ columns: [t.orgId, t.userId] }), index('memberships_user_idx').on(t.userId)]
);

/**
 * A pending invitation to join a label (migration 0044, labelkit#288). It is not a membership: the
 * invited account accepts or declines through app.accept_org_invitation / app.decline_org_invitation.
 * One row per (org, account); never an `agent`, which is created directly with an API key.
 */
export const orgInvitations = pgTable(
	'org_invitations',
	{
		id: uuid('id').primaryKey().defaultRandom(),
		orgId: uuid('org_id')
			.notNull()
			.references(() => orgs.id, { onDelete: 'cascade' }),
		userId: uuid('user_id').notNull(),
		role: roleEnum('role').notNull(),
		invitedBy: uuid('invited_by').notNull(),
		createdAt: timestamp('created_at', { withTimezone: true }).notNull().defaultNow()
	},
	(t) => [
		unique('org_invitations_org_user_key').on(t.orgId, t.userId),
		index('org_invitations_user_idx').on(t.userId),
		check('org_invitations_not_agent', sql`${t.role} <> 'agent'`)
	]
);

export type OrgInvitation = typeof orgInvitations.$inferSelect;

export const proposalRiskEnum = pgEnum('proposal_risk', ['low', 'sensitive']);
export const proposalStatusEnum = pgEnum('proposal_status', ['pending', 'accepted', 'rejected']);

/**
 * A change someone or something proposes to a catalogue record, held with its before and after until
 * a member of the label decides (labelkit#281, knowledge labelkit 0055). Members with metadata approval
 * permission decide explicitly.
 *
 * `before` and `after` are the changed fields only, as the manual edit path would receive them.
 * `risk` is set by the server when the proposal is made: `sensitive` (rights, dates, delivery,
 * money) always waits for a person; `low` may later be applied by a label's policy.
 */
export const proposedChanges = pgTable(
	'proposed_changes',
	{
		id: uuid('id').primaryKey().$defaultFn(uuidv7),
		orgId: uuid('org_id')
			.notNull()
			.references(() => orgs.id, { onDelete: 'cascade' }),
		entity: text('entity').notNull(),
		entityId: text('entity_id').notNull(),
		before: jsonb('before').notNull(),
		after: jsonb('after').notNull(),
		targetVersion: text('target_version'),
		risk: proposalRiskEnum('risk').notNull(),
		status: proposalStatusEnum('status').notNull().default('pending'),
		proposedBy: text('proposed_by').notNull(),
		proposedByKind: actorKindEnum('proposed_by_kind').notNull(),
		reason: text('reason'),
		createdAt: timestamp('created_at', { withTimezone: true }).notNull().defaultNow(),
		decidedBy: uuid('decided_by'),
		decidedAt: timestamp('decided_at', { withTimezone: true })
	},
	(t) => [
		index('proposed_changes_org_status_idx').on(t.orgId, t.status, t.createdAt),
		index('proposed_changes_entity_idx').on(t.orgId, t.entity, t.entityId),
		check(
			'proposed_changes_decided_consistent',
			sql`(${t.status} = 'pending' AND ${t.decidedAt} IS NULL AND ${t.decidedBy} IS NULL) OR (${t.status} <> 'pending' AND ${t.decidedAt} IS NOT NULL AND ${t.decidedBy} IS NOT NULL)`
		),
		check(
			'proposed_changes_snapshots_are_objects',
			sql`jsonb_typeof(${t.before}) = 'object' AND jsonb_typeof(${t.after}) = 'object'`
		)
	]
);

export type ProposedChange = typeof proposedChanges.$inferSelect;

/**
 * The request limiter's counters (migration 0046, labelkit#292): one row per bucket, a fixed window.
 * Nothing reads or writes it directly: only app.hit_rate_limit() does, as its owner (RLS on, no
 * grants), so it is not queried through Drizzle. Declared here so migrations and the schema agree.
 */
export const requestLimits = pgTable(
	'request_limits',
	{
		bucket: text('bucket').primaryKey(),
		windowStart: timestamp('window_start', { withTimezone: true }).notNull().defaultNow(),
		hits: integer('hits').notNull()
	},
	(t) => [check('request_limits_hits_positive', sql`${t.hits} > 0`)]
);

/** Append-only. Written in the same transaction as the change it describes. */
export const auditLog = pgTable(
	'audit_log',
	{
		id: uuid('id').primaryKey().$defaultFn(uuidv7),
		orgId: uuid('org_id')
			.notNull()
			.references(() => orgs.id),
		actorId: text('actor_id').notNull(),
		actorKind: actorKindEnum('actor_kind').notNull(),
		entity: text('entity').notNull(),
		entityId: text('entity_id').notNull(),
		action: text('action').notNull(),
		before: jsonb('before'),
		after: jsonb('after'),
		at: timestamp('at', { withTimezone: true }).notNull().defaultNow()
	},
	(t) => [
		index('audit_log_entity_idx').on(t.orgId, t.entity, t.entityId),
		index('audit_log_at_idx').on(t.orgId, t.at)
	]
);

export type Org = typeof orgs.$inferSelect;
export type Membership = typeof memberships.$inferSelect;
export type AuditEntry = typeof auditLog.$inferSelect;
export type Role = (typeof roleEnum.enumValues)[number];

/* ------------------------------------------------------------------------- */
/* Phase 1: catalog                                                           */
/* ------------------------------------------------------------------------- */

export const partyKindEnum = pgEnum('party_kind', ['person', 'group', 'unknown']);
export const releaseTypeEnum = pgEnum('release_type', ['single', 'ep', 'album', 'compilation']);
export const creditRoleEnum = pgEnum('credit_role', [
	'main',
	'featured',
	'remixer',
	'producer',
	'writer',
	'composer',
	'mixer',
	'mastering'
]);

/** Imprints within the org, e.g. Epsilon Records, diVerse Records. */
export const labels = pgTable(
	'labels',
	{
		id: uuid('id').primaryKey().$defaultFn(uuidv7),
		orgId: uuid('org_id')
			.notNull()
			.references(() => orgs.id),
		name: text('name').notNull(),
		createdAt: timestamp('created_at', { withTimezone: true }).notNull().defaultNow()
	},
	(t) => [
		uniqueIndex('labels_org_name_key').on(t.orgId, t.name),
		// Target for same-org foreign keys (see releases).
		unique('labels_org_id_key').on(t.orgId, t.id)
	]
);

/** Artists, writers, producers: anyone who can hold a credit. */
export const parties = pgTable(
	'parties',
	{
		id: uuid('id').primaryKey().$defaultFn(uuidv7),
		orgId: uuid('org_id')
			.notNull()
			.references(() => orgs.id),
		kind: partyKindEnum('kind').notNull().default('unknown'),
		displayName: text('display_name').notNull(),
		/** Lowercased, whitespace-collapsed name used to match imports to existing parties. */
		matchKey: text('match_key').notNull(),
		createdAt: timestamp('created_at', { withTimezone: true }).notNull().defaultNow()
	},
	(t) => [
		uniqueIndex('parties_org_match_key').on(t.orgId, t.matchKey),
		unique('parties_org_id_key').on(t.orgId, t.id)
	]
);

export const recordings = pgTable(
	'recordings',
	{
		id: uuid('id').primaryKey().$defaultFn(uuidv7),
		orgId: uuid('org_id')
			.notNull()
			.references(() => orgs.id),
		isrc: text('isrc').notNull(),
		title: text('title').notNull(),
		versionTitle: text('version_title'),
		durationMs: integer('duration_ms'),
		genre: text('genre'),
		subgenre: text('subgenre'),
		/** The label's own generative-AI declaration (shared 0110). Null means not declared, never "no AI". */
		aiUse: text('ai_use'),
		aiUseParts: text('ai_use_parts')
			.array()
			.notNull()
			.default(sql`'{}'::text[]`),
		createdAt: timestamp('created_at', { withTimezone: true }).notNull().defaultNow(),
		updatedAt: timestamp('updated_at', { withTimezone: true }).notNull().defaultNow()
	},
	(t) => [
		uniqueIndex('recordings_org_isrc_key').on(t.orgId, t.isrc),
		unique('recordings_org_id_key').on(t.orgId, t.id),
		// Same rules as identifiers.ts; the app validates first, the database is the backstop.
		check('recordings_isrc_format', sql`${t.isrc} ~ '^[A-Z]{2}[A-Z0-9]{3}[0-9]{7}$'`),
		check('recordings_duration_positive', sql`${t.durationMs} IS NULL OR ${t.durationMs} > 0`),
		check(
			'recordings_ai_use_values',
			sql`${t.aiUse} IS NULL OR ${t.aiUse} IN ('none', 'partly', 'all')`
		),
		// Parts say where AI was used, so they only make sense for a partly or fully AI recording.
		check(
			'recordings_ai_use_parts_values',
			sql`${t.aiUseParts} <@ ARRAY['vocals', 'instruments', 'post_production']::text[]
				AND (COALESCE(${t.aiUse} IN ('partly', 'all'), false) OR cardinality(${t.aiUseParts}) = 0)`
		)
	]
);

export const releases = pgTable(
	'releases',
	{
		id: uuid('id').primaryKey().$defaultFn(uuidv7),
		orgId: uuid('org_id')
			.notNull()
			.references(() => orgs.id),
		labelId: uuid('label_id').notNull(),
		upc: text('upc').notNull(),
		catalogNumber: text('catalog_number'),
		title: text('title').notNull(),
		versionTitle: text('version_title'),
		type: releaseTypeEnum('type').notNull(),
		releaseDate: date('release_date'),
		genre: text('genre'),
		subgenre: text('subgenre'),
		createdAt: timestamp('created_at', { withTimezone: true }).notNull().defaultNow(),
		updatedAt: timestamp('updated_at', { withTimezone: true }).notNull().defaultNow()
	},
	(t) => [
		uniqueIndex('releases_org_upc_key').on(t.orgId, t.upc),
		index('releases_org_date_idx').on(t.orgId, t.releaseDate),
		unique('releases_org_id_key').on(t.orgId, t.id),
		check('releases_upc_format', sql`${t.upc} ~ '^[0-9]{12,13}$'`),
		// Every link carries org_id so the database refuses links across orgs.
		foreignKey({
			name: 'releases_label_same_org_fk',
			columns: [t.orgId, t.labelId],
			foreignColumns: [labels.orgId, labels.id]
		})
	]
);

export const releaseTracks = pgTable(
	'release_tracks',
	{
		orgId: uuid('org_id')
			.notNull()
			.references(() => orgs.id),
		releaseId: uuid('release_id').notNull(),
		recordingId: uuid('recording_id').notNull(),
		disc: integer('disc').notNull().default(1),
		position: integer('position').notNull()
	},
	(t) => [
		primaryKey({ columns: [t.releaseId, t.disc, t.position] }),
		index('release_tracks_recording_idx').on(t.recordingId),
		check('release_tracks_position_positive', sql`${t.position} > 0 AND ${t.disc} > 0`),
		foreignKey({
			name: 'release_tracks_release_same_org_fk',
			columns: [t.orgId, t.releaseId],
			foreignColumns: [releases.orgId, releases.id]
		}).onDelete('cascade'),
		foreignKey({
			name: 'release_tracks_recording_same_org_fk',
			columns: [t.orgId, t.recordingId],
			foreignColumns: [recordings.orgId, recordings.id]
		})
	]
);

/**
 * Who did what. A credit hangs on a recording or on a release (release artist).
 * Imported credits are approved on import: the distributor already published them.
 */
export const credits = pgTable(
	'credits',
	{
		id: uuid('id').primaryKey().$defaultFn(uuidv7),
		orgId: uuid('org_id')
			.notNull()
			.references(() => orgs.id),
		recordingId: uuid('recording_id'),
		releaseId: uuid('release_id'),
		partyId: uuid('party_id').notNull(),
		role: creditRoleEnum('role').notNull(),
		position: integer('position').notNull().default(0),
		source: text('source').notNull(),
		approvedAt: timestamp('approved_at', { withTimezone: true }),
		approvedBy: text('approved_by')
	},
	(t) => [
		uniqueIndex('credits_recording_party_role_key').on(t.recordingId, t.partyId, t.role),
		uniqueIndex('credits_release_party_role_key').on(t.releaseId, t.partyId, t.role),
		index('credits_party_idx').on(t.partyId),
		index('credits_org_recording_idx').on(t.orgId, t.recordingId),
		index('credits_org_release_idx').on(t.orgId, t.releaseId),
		check('credits_position_nonnegative', sql`${t.position} >= 0`),
		check('credits_one_target', sql`(${t.recordingId} IS NULL) <> (${t.releaseId} IS NULL)`),
		foreignKey({
			name: 'credits_recording_same_org_fk',
			columns: [t.orgId, t.recordingId],
			foreignColumns: [recordings.orgId, recordings.id]
		}).onDelete('cascade'),
		foreignKey({
			name: 'credits_release_same_org_fk',
			columns: [t.orgId, t.releaseId],
			foreignColumns: [releases.orgId, releases.id]
		}).onDelete('cascade'),
		foreignKey({
			name: 'credits_party_same_org_fk',
			columns: [t.orgId, t.partyId],
			foreignColumns: [parties.orgId, parties.id]
		})
	]
);

export const importRuns = pgTable(
	'import_runs',
	{
		id: uuid('id').primaryKey().$defaultFn(uuidv7),
		orgId: uuid('org_id')
			.notNull()
			.references(() => orgs.id),
		source: text('source').notNull(),
		fileName: text('file_name').notNull(),
		fileSha256: text('file_sha256').notNull(),
		actorId: text('actor_id').notNull(),
		summary: jsonb('summary').notNull(),
		createdAt: timestamp('created_at', { withTimezone: true }).notNull().defaultNow()
	},
	(t) => [
		index('import_runs_org_created_idx').on(t.orgId, t.createdAt),
		check('import_runs_sha256_format', sql`${t.fileSha256} ~ '^[0-9a-f]{64}$'`)
	]
);

export type Label = typeof labels.$inferSelect;
export type Party = typeof parties.$inferSelect;
export type Recording = typeof recordings.$inferSelect;
export type Release = typeof releases.$inferSelect;
export type Credit = typeof credits.$inferSelect;
export type CreditRole = (typeof creditRoleEnum.enumValues)[number];

/* ------------------------------------------------------------------------- */
/* Phase 2: rights and contracts                                              */
/* ------------------------------------------------------------------------- */

export const rightTypeEnum = pgEnum('right_type', ['master', 'publishing']);
export const writerRoleEnum = pgEnum('writer_role', [
	'composer',
	'lyricist',
	'composer_lyricist',
	'arranger'
]);
export const agreementKindEnum = pgEnum('agreement_kind', [
	'recording',
	'license',
	'publishing',
	'remix',
	'distribution',
	'other'
]);
export const agreementStatusEnum = pgEnum('agreement_status', [
	'draft',
	'active',
	'expired',
	'terminated'
]);
/** What a consent covers, and what authorize() is asked about. */
export const processingPurposeEnum = pgEnum('processing_purpose', [
	'analysis',
	'transcode',
	'stem_separation',
	'mastering',
	'voice',
	'generation'
]);

/** A territory: 'WW' for worldwide or an ISO 3166-1 alpha-2 code. */
const territoryCheck = (col: unknown) => sql`${col} ~ '^(WW|[A-Z]{2})$'`;
/** Percentages are stored with four decimals, e.g. 33.3333. */
const percent = (name: string) => numeric(name, { precision: 7, scale: 4 });

/** A musical work. Recordings embody it; writers wrote it; publishers own it. */
export const compositions = pgTable(
	'compositions',
	{
		id: uuid('id').primaryKey().$defaultFn(uuidv7),
		orgId: uuid('org_id')
			.notNull()
			.references(() => orgs.id),
		title: text('title').notNull(),
		/** Stored without separators: T1234567890. */
		iswc: text('iswc'),
		createdAt: timestamp('created_at', { withTimezone: true }).notNull().defaultNow(),
		updatedAt: timestamp('updated_at', { withTimezone: true }).notNull().defaultNow()
	},
	(t) => [
		uniqueIndex('compositions_org_iswc_key').on(t.orgId, t.iswc),
		unique('compositions_org_id_key').on(t.orgId, t.id),
		check('compositions_iswc_format', sql`${t.iswc} IS NULL OR ${t.iswc} ~ '^T[0-9]{10}$'`)
	]
);

export const recordingCompositions = pgTable(
	'recording_compositions',
	{
		orgId: uuid('org_id')
			.notNull()
			.references(() => orgs.id),
		recordingId: uuid('recording_id').notNull(),
		compositionId: uuid('composition_id').notNull()
	},
	(t) => [
		primaryKey({ columns: [t.recordingId, t.compositionId] }),
		index('recording_compositions_composition_idx').on(t.compositionId),
		foreignKey({
			name: 'recording_compositions_recording_same_org_fk',
			columns: [t.orgId, t.recordingId],
			foreignColumns: [recordings.orgId, recordings.id]
		}).onDelete('cascade'),
		foreignKey({
			name: 'recording_compositions_composition_same_org_fk',
			columns: [t.orgId, t.compositionId],
			foreignColumns: [compositions.orgId, compositions.id]
		}).onDelete('cascade')
	]
);

/** Writer splits on a composition. Per composition they total 100 or are absent. */
export const compositionWriters = pgTable(
	'composition_writers',
	{
		id: uuid('id').primaryKey().$defaultFn(uuidv7),
		orgId: uuid('org_id')
			.notNull()
			.references(() => orgs.id),
		compositionId: uuid('composition_id').notNull(),
		partyId: uuid('party_id').notNull(),
		role: writerRoleEnum('role').notNull(),
		share: percent('share').notNull()
	},
	(t) => [
		uniqueIndex('composition_writers_party_role_key').on(t.compositionId, t.partyId, t.role),
		check('composition_writers_share_range', sql`${t.share} > 0 AND ${t.share} <= 100`),
		foreignKey({
			name: 'composition_writers_composition_same_org_fk',
			columns: [t.orgId, t.compositionId],
			foreignColumns: [compositions.orgId, compositions.id]
		}).onDelete('cascade'),
		foreignKey({
			name: 'composition_writers_party_same_org_fk',
			columns: [t.orgId, t.partyId],
			foreignColumns: [parties.orgId, parties.id]
		})
	]
);

/** A contract with a counterparty, signed on behalf of one of the org's labels. */
export const agreements = pgTable(
	'agreements',
	{
		id: uuid('id').primaryKey().$defaultFn(uuidv7),
		orgId: uuid('org_id')
			.notNull()
			.references(() => orgs.id),
		labelId: uuid('label_id').notNull(),
		counterpartyId: uuid('counterparty_id').notNull(),
		kind: agreementKindEnum('kind').notNull(),
		title: text('title').notNull(),
		status: agreementStatusEnum('status').notNull().default('draft'),
		signedOn: date('signed_on'),
		startsOn: date('starts_on'),
		endsOn: date('ends_on'),
		territory: text('territory').notNull().default('WW'),
		/** Signed copy in Supabase Storage, with its checksum taken on upload. */
		documentPath: text('document_path'),
		documentSha256: text('document_sha256'),
		notes: text('notes'),
		createdAt: timestamp('created_at', { withTimezone: true }).notNull().defaultNow(),
		updatedAt: timestamp('updated_at', { withTimezone: true }).notNull().defaultNow()
	},
	(t) => [
		index('agreements_org_counterparty_idx').on(t.orgId, t.counterpartyId),
		unique('agreements_org_id_key').on(t.orgId, t.id),
		check('agreements_territory_format', territoryCheck(t.territory)),
		check(
			'agreements_term_order',
			sql`${t.endsOn} IS NULL OR ${t.startsOn} IS NULL OR ${t.endsOn} >= ${t.startsOn}`
		),
		check(
			'agreements_document_pair',
			sql`(${t.documentPath} IS NULL) = (${t.documentSha256} IS NULL) AND (${t.documentSha256} IS NULL OR ${t.documentSha256} ~ '^[0-9a-f]{64}$')`
		),
		foreignKey({
			name: 'agreements_label_same_org_fk',
			columns: [t.orgId, t.labelId],
			foreignColumns: [labels.orgId, labels.id]
		}),
		foreignKey({
			name: 'agreements_counterparty_same_org_fk',
			columns: [t.orgId, t.counterpartyId],
			foreignColumns: [parties.orgId, parties.id]
		})
	]
);

/**
 * Ownership. Master shares hang on a recording, publishing shares on a composition.
 * The holder is one of the org's labels or a party (artist, publisher, another label).
 * Per target, right and territory the shares total exactly 100, checked at commit.
 */
export const rightsShares = pgTable(
	'rights_shares',
	{
		id: uuid('id').primaryKey().$defaultFn(uuidv7),
		orgId: uuid('org_id')
			.notNull()
			.references(() => orgs.id),
		right: rightTypeEnum('right').notNull(),
		recordingId: uuid('recording_id'),
		compositionId: uuid('composition_id'),
		holderLabelId: uuid('holder_label_id'),
		holderPartyId: uuid('holder_party_id'),
		territory: text('territory').notNull().default('WW'),
		share: percent('share').notNull(),
		agreementId: uuid('agreement_id'),
		createdAt: timestamp('created_at', { withTimezone: true }).notNull().defaultNow()
	},
	(t) => [
		index('rights_shares_org_recording_idx').on(t.orgId, t.recordingId),
		index('rights_shares_org_composition_idx').on(t.orgId, t.compositionId),
		// One row per target, right, territory and holder: an expression index in 0010.
		check(
			'rights_shares_target_matches_right',
			sql`(${t.right} = 'master' AND ${t.recordingId} IS NOT NULL AND ${t.compositionId} IS NULL) OR (${t.right} = 'publishing' AND ${t.compositionId} IS NOT NULL AND ${t.recordingId} IS NULL)`
		),
		check(
			'rights_shares_one_holder',
			sql`(${t.holderLabelId} IS NULL) <> (${t.holderPartyId} IS NULL)`
		),
		check('rights_shares_share_range', sql`${t.share} > 0 AND ${t.share} <= 100`),
		check('rights_shares_territory_format', territoryCheck(t.territory)),
		foreignKey({
			name: 'rights_shares_recording_same_org_fk',
			columns: [t.orgId, t.recordingId],
			foreignColumns: [recordings.orgId, recordings.id]
		}).onDelete('cascade'),
		foreignKey({
			name: 'rights_shares_composition_same_org_fk',
			columns: [t.orgId, t.compositionId],
			foreignColumns: [compositions.orgId, compositions.id]
		}).onDelete('cascade'),
		foreignKey({
			name: 'rights_shares_label_same_org_fk',
			columns: [t.orgId, t.holderLabelId],
			foreignColumns: [labels.orgId, labels.id]
		}),
		foreignKey({
			name: 'rights_shares_party_same_org_fk',
			columns: [t.orgId, t.holderPartyId],
			foreignColumns: [parties.orgId, parties.id]
		}),
		foreignKey({
			name: 'rights_shares_agreement_same_org_fk',
			columns: [t.orgId, t.agreementId],
			foreignColumns: [agreements.orgId, agreements.id]
		})
	]
);

/**
 * Permission from a party (usually an artist) for a processing purpose: for one
 * recording, or for every recording that credits them when recording_id is null.
 */
export const consents = pgTable(
	'consents',
	{
		id: uuid('id').primaryKey().$defaultFn(uuidv7),
		orgId: uuid('org_id')
			.notNull()
			.references(() => orgs.id),
		partyId: uuid('party_id').notNull(),
		purpose: processingPurposeEnum('purpose').notNull(),
		recordingId: uuid('recording_id'),
		agreementId: uuid('agreement_id'),
		grantedOn: date('granted_on').notNull(),
		expiresOn: date('expires_on'),
		revokedAt: timestamp('revoked_at', { withTimezone: true }),
		notes: text('notes'),
		createdAt: timestamp('created_at', { withTimezone: true }).notNull().defaultNow()
	},
	(t) => [
		index('consents_org_party_idx').on(t.orgId, t.partyId),
		check('consents_term_order', sql`${t.expiresOn} IS NULL OR ${t.expiresOn} >= ${t.grantedOn}`),
		foreignKey({
			name: 'consents_party_same_org_fk',
			columns: [t.orgId, t.partyId],
			foreignColumns: [parties.orgId, parties.id]
		}),
		foreignKey({
			name: 'consents_recording_same_org_fk',
			columns: [t.orgId, t.recordingId],
			foreignColumns: [recordings.orgId, recordings.id]
		}).onDelete('cascade'),
		foreignKey({
			name: 'consents_agreement_same_org_fk',
			columns: [t.orgId, t.agreementId],
			foreignColumns: [agreements.orgId, agreements.id]
		})
	]
);

/** Every authorize() verdict, kept as evidence. AudioKit jobs reference one by id. */
export const authorizationDecisions = pgTable(
	'authorization_decisions',
	{
		id: uuid('id').primaryKey().$defaultFn(uuidv7),
		orgId: uuid('org_id')
			.notNull()
			.references(() => orgs.id),
		recordingId: uuid('recording_id').notNull(),
		purpose: processingPurposeEnum('purpose').notNull(),
		allowed: boolean('allowed').notNull(),
		/** Stable codes, e.g. master_incomplete, consent_missing. */
		reasons: jsonb('reasons').notNull(),
		/** The facts the verdict was based on: shares, consents used. */
		basis: jsonb('basis').notNull(),
		actorId: text('actor_id').notNull(),
		actorKind: actorKindEnum('actor_kind').notNull(),
		decidedAt: timestamp('decided_at', { withTimezone: true }).notNull().defaultNow()
	},
	(t) => [
		index('authorization_decisions_org_recording_idx').on(t.orgId, t.recordingId, t.decidedAt),
		unique('authorization_decisions_org_id_id_key').on(t.orgId, t.id),
		foreignKey({
			name: 'authorization_decisions_recording_same_org_fk',
			columns: [t.orgId, t.recordingId],
			foreignColumns: [recordings.orgId, recordings.id]
		}).onDelete('cascade')
	]
);

export type Composition = typeof compositions.$inferSelect;
export type CompositionWriter = typeof compositionWriters.$inferSelect;
export type Agreement = typeof agreements.$inferSelect;
export type RightsShare = typeof rightsShares.$inferSelect;
export type Consent = typeof consents.$inferSelect;
export type AuthorizationDecision = typeof authorizationDecisions.$inferSelect;
export type ProcessingPurpose = (typeof processingPurposeEnum.enumValues)[number];

/* ------------------------------------------------------------------------- */
/* Phase 3: master files (Cloudflare R2, ERMS decision 0011)                  */
/* ------------------------------------------------------------------------- */

/**
 * pending: URLs signed, upload not confirmed. verifying: the upload is complete and the right size;
 * a background step is hashing what R2 holds (EPSILON-120). ready: object checked and recorded.
 * rejected: the uploaded object failed a check and was deleted. aborted: cancelled.
 * Only `ready` masters are used for anything: jobs, exports and downloads all filter on it.
 */
export const masterStatusEnum = pgEnum('master_status', [
	'pending',
	'verifying',
	'ready',
	'rejected',
	'aborted'
]);

/**
 * A master file for a recording. The bytes live in R2 under an org-scoped key;
 * this row is ERMS's record of it. Supabase RLS doesn't reach R2, so ERMS only signs
 * URLs for keys under the signed-in user's org, and the key check below is the backstop.
 */
export const masters = pgTable(
	'masters',
	{
		id: uuid('id').primaryKey().$defaultFn(uuidv7),
		orgId: uuid('org_id')
			.notNull()
			.references(() => orgs.id),
		recordingId: uuid('recording_id').notNull(),
		/** orgs/{org_id}/recordings/{recording_id}/masters/{id}.wav */
		objectKey: text('object_key').notNull(),
		format: text('format').notNull().default('wav'),
		/** Declared before upload, confirmed against R2 before the master is ready. */
		sizeBytes: bigint('size_bytes', { mode: 'number' }).notNull(),
		/**
		 * Hex SHA-256 of the file, as the server computed it from R2. Set only when the master
		 * becomes ready, and only if it matches `claimedSha256` (EPSILON-120).
		 */
		sha256: text('sha256'),
		/** The SHA-256 the browser reported when it finished uploading. Never trusted on its own. */
		claimedSha256: text('claimed_sha256'),
		/** Lease for the background check: who holds it, since when, and how many tries so far. */
		verifyToken: uuid('verify_token'),
		verifyStartedAt: timestamp('verify_started_at', { withTimezone: true }),
		verifyAttempts: integer('verify_attempts').notNull().default(0),
		fileName: text('file_name').notNull(),
		status: masterStatusEnum('status').notNull().default('pending'),
		/** R2 multipart upload id while a multipart upload is in progress. */
		uploadId: text('upload_id'),
		uploadedBy: text('uploaded_by').notNull(),
		createdAt: timestamp('created_at', { withTimezone: true }).notNull().defaultNow(),
		completedAt: timestamp('completed_at', { withTimezone: true })
	},
	(t) => [
		uniqueIndex('masters_object_key_key').on(t.objectKey),
		index('masters_org_recording_idx').on(t.orgId, t.recordingId, t.createdAt),
		check(
			'masters_key_in_org',
			sql`${t.objectKey} = 'orgs/' || ${t.orgId}::text || '/recordings/' || ${t.recordingId}::text || '/masters/' || ${t.id}::text || '.wav'`
		),
		check('masters_format_wav', sql`${t.format} = 'wav'`),
		check('masters_size_positive', sql`${t.sizeBytes} > 0`),
		check('masters_sha256_format', sql`${t.sha256} IS NULL OR ${t.sha256} ~ '^[0-9a-f]{64}$'`),
		check(
			'masters_claimed_sha256_format',
			sql`${t.claimedSha256} IS NULL OR ${t.claimedSha256} ~ '^[0-9a-f]{64}$'`
		),
		// Compared as text: the migration that adds 'verifying' cannot use it as an enum value yet.
		check(
			'masters_verifying_claimed',
			sql`${t.status}::text <> 'verifying' OR ${t.claimedSha256} IS NOT NULL`
		),
		check(
			'masters_ready_complete',
			sql`${t.status} <> 'ready' OR (${t.sha256} IS NOT NULL AND ${t.completedAt} IS NOT NULL)`
		),
		foreignKey({
			name: 'masters_recording_same_org_fk',
			columns: [t.orgId, t.recordingId],
			foreignColumns: [recordings.orgId, recordings.id]
		})
	]
);

export type Master = typeof masters.$inferSelect;
export type MasterStatus = (typeof masterStatusEnum.enumValues)[number];

/* ------------------------------------------------------------------------- */
/* Phase 3: AudioKit jobs                                                     */
/* ------------------------------------------------------------------------- */

/**
 * queued: waiting to be submitted. submitted: sent to AudioKit. succeeded/failed/canceled: final.
 */
export const audiokitJobStatusEnum = pgEnum('audiokit_job_status', [
	'queued',
	'submitted',
	'succeeded',
	'failed',
	'canceled'
]);

/**
 * Lifecycle of a label's AudioKit client (shared 0021/0022, contract in knowledge#69).
 * pending: issued, but billing has not confirmed the API accepts it yet; never used.
 * active: the client new jobs are submitted under (at most one per org).
 * draining: replaced by a newer client; no new jobs, but its webhooks still verify and its
 *   unfinished jobs are still polled with its key, until none are left and it is revoked.
 * revoked: revoked at billing; the stored key and secret are wiped.
 */
export const labelClientStatusEnum = pgEnum('audiokit_label_client_status', [
	'pending',
	'active',
	'draining',
	'revoked'
]);

/**
 * One AudioKit client per label (org), plus a second only while rotating. The key and the
 * webhook secret are sealed with AES-256-GCM before they reach this table (audiokit-credentials.ts)
 * and the key that seals them is not in the database, so a dump or backup of this table holds no
 * usable secret. No database role other than the owner holds any privilege on it (migration
 * 0021): members read nothing here through RLS, PostgREST or the app role.
 */
export const audiokitLabelClients = pgTable(
	'audiokit_label_clients',
	{
		id: uuid('id').primaryKey().$defaultFn(uuidv7),
		orgId: uuid('org_id')
			.notNull()
			.references(() => orgs.id),
		/** Billing's client id; also the AudioKit client id, and the webhook URL's path segment. */
		clientId: uuid('client_id').notNull(),
		/** Sealed API key. Null once revoked. */
		apiKeySealed: text('api_key_sealed'),
		/** Sealed webhook secret. Null once revoked. */
		webhookSecretSealed: text('webhook_secret_sealed'),
		/** First characters of the key, for telling clients apart in a human-readable record. */
		keyPrefix: text('key_prefix'),
		status: labelClientStatusEnum('status').notNull(),
		/** The sync_state billing last reported: pending_sync, synced, pending_revoke or revoked. */
		syncState: text('sync_state').notNull(),
		createdAt: timestamp('created_at', { withTimezone: true }).notNull().defaultNow(),
		revokedAt: timestamp('revoked_at', { withTimezone: true })
	},
	(t) => [
		uniqueIndex('audiokit_label_clients_client_key').on(t.clientId),
		index('audiokit_label_clients_org_idx').on(t.orgId),
		// One client takes new jobs, and at most one is waiting to become that client.
		uniqueIndex('audiokit_label_clients_one_active')
			.on(t.orgId)
			.where(sql`${t.status} = 'active'`),
		uniqueIndex('audiokit_label_clients_one_pending')
			.on(t.orgId)
			.where(sql`${t.status} = 'pending'`),
		check(
			'audiokit_label_clients_secrets_while_live',
			sql`(${t.status} = 'revoked') = (${t.apiKeySealed} IS NULL) AND (${t.status} = 'revoked') = (${t.webhookSecretSealed} IS NULL)`
		)
	]
);

export type AudiokitLabelClient = typeof audiokitLabelClients.$inferSelect;
export type LabelClientStatus = (typeof labelClientStatusEnum.enumValues)[number];

/**
 * Jobs submitted to AudioKit for audio processing. One row per job; the worker polls for
 * queued jobs, issues presigned URLs, submits to AudioKit, and stores the provider_job_id.
 * Webhooks from AudioKit update the row with results or errors.
 */
export const audiokitJobs = pgTable(
	'audiokit_jobs',
	{
		/** ERMS's job id, used as the idempotency key in AudioKit's API. */
		id: uuid('id').primaryKey().$defaultFn(uuidv7),
		orgId: uuid('org_id')
			.notNull()
			.references(() => orgs.id),
		recordingId: uuid('recording_id').notNull(),
		masterId: uuid('master_id').notNull(),
		/** The AudioKit operation to run (analyze, transcode, etc). */
		operation: text('operation').notNull(),
		/** Operation parameters as JSON (null for operations with no params). */
		params: jsonb('params'),
		/** AudioKit's provider_job_id, returned when the job is submitted. */
		providerJobId: uuid('provider_job_id'),
		/**
		 * The AudioKit client the job was (or is about to be) submitted under; its key polls the job
		 * and its secret verifies the job's webhook. Null means unstamped or legacy.
		 */
		clientId: uuid('client_id').references(() => audiokitLabelClients.clientId),
		status: audiokitJobStatusEnum('status').notNull().default('queued'),
		/** The result from AudioKit (for succeeded jobs). */
		result: jsonb('result'),
		/** The error from AudioKit (for failed jobs). */
		error: jsonb('error'),
		/** Provenance from AudioKit (input hash, version, operation, params). */
		provenance: jsonb('provenance'),
		/** Authorization decision id that allowed this job. */
		authorizationId: uuid('authorization_id'),
		/** Who requested the job. */
		requestedBy: text('requested_by').notNull(),
		requestedAt: timestamp('requested_at', { withTimezone: true }).notNull().defaultNow(),
		/** When the job was submitted to AudioKit. */
		submittedAt: timestamp('submitted_at', { withTimezone: true }),
		/** When AudioKit reported the job finished (succeeded, failed or canceled). */
		finishedAt: timestamp('finished_at', { withTimezone: true }),
		/** Number of times the worker has tried to submit this job. */
		attempts: integer('attempts').notNull().default(0),
		/** When the worker last tried to submit (used to avoid retrying too fast). */
		lastAttemptAt: timestamp('last_attempt_at', { withTimezone: true })
	},
	(t) => [
		index('audiokit_jobs_org_recording_idx').on(t.orgId, t.recordingId, t.requestedAt),
		index('audiokit_jobs_master_idx').on(t.masterId),
		index('audiokit_jobs_status_idx').on(t.status, t.requestedAt),
		index('audiokit_jobs_provider_idx').on(t.providerJobId),
		check(
			'audiokit_jobs_submitted_complete',
			// A job that never reached AudioKit (e.g. its label has no client, EPSILON-135) may still
			// fail or be canceled before submission.
			sql`${t.status} IN ('queued', 'failed', 'canceled') OR (${t.providerJobId} IS NOT NULL AND ${t.submittedAt} IS NOT NULL)`
		),
		check(
			'audiokit_jobs_finished_complete',
			sql`${t.status} NOT IN ('succeeded', 'failed', 'canceled') OR ${t.finishedAt} IS NOT NULL`
		),
		check(
			'audiokit_jobs_result_on_success',
			sql`${t.status} <> 'succeeded' OR ${t.result} IS NOT NULL`
		),
		check('audiokit_jobs_error_on_failure', sql`${t.status} <> 'failed' OR ${t.error} IS NOT NULL`),
		foreignKey({
			name: 'audiokit_jobs_recording_same_org_fk',
			columns: [t.orgId, t.recordingId],
			foreignColumns: [recordings.orgId, recordings.id]
		}),
		foreignKey({
			name: 'audiokit_jobs_master_fk',
			columns: [t.masterId],
			foreignColumns: [masters.id]
		}),
		foreignKey({
			name: 'audiokit_jobs_authorization_same_org_fk',
			columns: [t.orgId, t.authorizationId],
			foreignColumns: [authorizationDecisions.orgId, authorizationDecisions.id]
		})
	]
);

export type AudiokitJob = typeof audiokitJobs.$inferSelect;
export type AudiokitJobStatus = (typeof audiokitJobStatusEnum.enumValues)[number];

/**
 * Tracks webhook event_ids to drop duplicates. AudioKit may resend the same webhook if it
 * doesn't receive a 2xx response, so ERMS tracks seen event_ids and ignores repeats.
 */
export const webhookEvents = pgTable(
	'webhook_events',
	{
		/** The event_id from AudioKit's webhook (UUID). */
		eventId: uuid('event_id').primaryKey(),
		/** The event type (job.succeeded, job.failed, job.canceled). */
		eventType: text('event_type').notNull(),
		/** The ERMS job_id this event relates to. */
		jobId: uuid('job_id')
			.notNull()
			.references(() => audiokitJobs.id),
		/** When ERMS first received this event. */
		receivedAt: timestamp('received_at', { withTimezone: true }).notNull().defaultNow()
	},
	(t) => [
		index('webhook_events_job_idx').on(t.jobId),
		index('webhook_events_received_idx').on(t.receivedAt)
	]
);

export type WebhookEvent = typeof webhookEvents.$inferSelect;

/**
 * API keys for the public /v1 API (EPSILON-137). Each key acts as its own agent: `actor_id` is the
 * user id of an `agent` membership in the key's org, so every /v1 query runs under the same RLS
 * as the app. Only the SHA-256 of the key is kept; the key is shown once, at creation. Created
 * and revoked only through app.create_api_key / app.revoke_api_key (migration 0026).
 */
export const apiKeys = pgTable(
	'api_keys',
	{
		id: uuid('id').primaryKey().$defaultFn(uuidv7),
		orgId: uuid('org_id')
			.notNull()
			.references(() => orgs.id, { onDelete: 'cascade' }),
		actorId: uuid('actor_id').notNull(),
		name: text('name').notNull(),
		/** The key's public prefix, shown in lists: lk_<prefix>_… */
		prefix: text('prefix').notNull(),
		keySha256: text('key_sha256').notNull(),
		scopes: text('scopes').array().notNull(),
		createdBy: uuid('created_by').notNull(),
		createdAt: timestamp('created_at', { withTimezone: true }).notNull().defaultNow(),
		lastUsedAt: timestamp('last_used_at', { withTimezone: true }),
		revokedAt: timestamp('revoked_at', { withTimezone: true })
	},
	(t) => [
		uniqueIndex('api_keys_actor_key').on(t.actorId),
		uniqueIndex('api_keys_prefix_key').on(t.prefix),
		uniqueIndex('api_keys_sha256_key').on(t.keySha256),
		index('api_keys_org_idx').on(t.orgId, t.createdAt),
		check('api_keys_name_length', sql`length(${t.name}) BETWEEN 1 AND 60`),
		check('api_keys_prefix_format', sql`${t.prefix} ~ '^[a-z0-9]{8}$'`),
		check('api_keys_sha256_format', sql`${t.keySha256} ~ '^[0-9a-f]{64}$'`),
		check(
			'api_keys_scopes_allowed',
			sql`${t.scopes} <@ ARRAY['catalog:read','catalog:write','processing:request','integration:create']::text[] AND cardinality(${t.scopes}) > 0 OR ${t.scopes} = ARRAY['webhooks:manage']::text[]`
		)
	]
);

export type ApiKey = typeof apiKeys.$inferSelect;

/** Retry receipts are private to one API actor and route; never returned in catalogue lists. */
export const apiCreateRequests = pgTable(
	'api_create_requests',
	{
		orgId: uuid('org_id')
			.notNull()
			.references(() => orgs.id, { onDelete: 'cascade' }),
		actorId: uuid('actor_id').notNull(),
		route: text('route').notNull(),
		key: text('key').notNull(),
		fingerprint: text('fingerprint').notNull(),
		response: jsonb('response').notNull(),
		createdAt: timestamp('created_at', { withTimezone: true }).notNull().defaultNow()
	},
	(t) => [primaryKey({ columns: [t.orgId, t.actorId, t.route, t.key] })]
);

/**
 * Promote (knowledge labelkit 0070): content made from a release and posted to a label's own
 * Instagram and TikTok accounts. The Mac app reads these tables through Supabase's API and changes
 * them only through the `promote_*` functions in migration 0048. Platform tokens never sit in a
 * table anyone can read: `promote_tokens` holds a Vault secret id and has no policies, so only the
 * Supabase functions (service role) reach it.
 */
export const promotePlatformEnum = pgEnum('promote_platform', ['instagram', 'tiktok']);
export const promoteKindEnum = pgEnum('promote_kind', ['reel', 'image', 'video']);
export const promoteStatusEnum = pgEnum('promote_status', [
	'draft',
	'approved',
	'publishing',
	'published',
	'failed',
	'canceled'
]);

export const promoteAccounts = pgTable(
	'promote_accounts',
	{
		id: uuid('id')
			.primaryKey()
			.default(sql`gen_random_uuid()`),
		orgId: uuid('org_id')
			.notNull()
			.references(() => orgs.id, { onDelete: 'cascade' }),
		platform: promotePlatformEnum('platform').notNull(),
		externalId: text('external_id').notNull(),
		handle: text('handle').notNull(),
		connected: boolean('connected').notNull().default(true),
		tokenExpiresAt: timestamp('token_expires_at', { withTimezone: true }),
		connectedBy: uuid('connected_by').notNull(),
		connectedAt: timestamp('connected_at', { withTimezone: true }).notNull().defaultNow()
	},
	(t) => [
		uniqueIndex('promote_accounts_org_platform_external_idx').on(t.orgId, t.platform, t.externalId),
		index('promote_accounts_org_idx').on(t.orgId)
	]
);

export const promoteTokens = pgTable('promote_tokens', {
	accountId: uuid('account_id')
		.primaryKey()
		.references(() => promoteAccounts.id, { onDelete: 'cascade' }),
	secretId: uuid('secret_id').notNull(),
	// Bumped on every reconnect, so a refresh that started before it cannot overwrite it.
	revision: integer('revision').notNull().default(1),
	updatedAt: timestamp('updated_at', { withTimezone: true }).notNull().defaultNow()
});

export const promotePosts = pgTable(
	'promote_posts',
	{
		id: uuid('id')
			.primaryKey()
			.default(sql`gen_random_uuid()`),
		orgId: uuid('org_id')
			.notNull()
			.references(() => orgs.id, { onDelete: 'cascade' }),
		accountId: uuid('account_id')
			.notNull()
			.references(() => promoteAccounts.id, { onDelete: 'cascade' }),
		kind: promoteKindEnum('kind').notNull(),
		caption: text('caption').notNull().default(''),
		mediaPath: text('media_path').notNull(),
		releaseRef: text('release_ref'),
		scheduledAt: timestamp('scheduled_at', { withTimezone: true }).notNull(),
		status: promoteStatusEnum('status').notNull().default('draft'),
		attempts: integer('attempts').notNull().default(0),
		lastError: text('last_error'),
		platformPostId: text('platform_post_id'),
		permalink: text('permalink'),
		createdBy: uuid('created_by').notNull(),
		createdAt: timestamp('created_at', { withTimezone: true }).notNull().defaultNow(),
		updatedAt: timestamp('updated_at', { withTimezone: true }).notNull().defaultNow(),
		approvedBy: uuid('approved_by'),
		approvedAt: timestamp('approved_at', { withTimezone: true }),
		claimedAt: timestamp('claimed_at', { withTimezone: true }),
		// Set on every claim; a run's results count only while it still holds the claim.
		claimToken: uuid('claim_token'),
		// A platform still processing the media: the Instagram container or TikTok publish id, checked
		// again on the next run, and since when (the run gives up after 30 minutes).
		pendingRef: text('pending_ref'),
		pendingSince: timestamp('pending_since', { withTimezone: true }),
		publishedAt: timestamp('published_at', { withTimezone: true })
	},
	(t) => [
		index('promote_posts_org_scheduled_idx').on(t.orgId, t.scheduledAt),
		index('promote_posts_due_idx').on(t.status, t.scheduledAt),
		check('promote_posts_caption_length', sql`char_length(${t.caption}) <= 2200`),
		check(
			'promote_posts_approved_consistent',
			sql`(${t.status} = 'draft' AND ${t.approvedAt} IS NULL AND ${t.approvedBy} IS NULL) OR (${t.status} <> 'draft' AND ${t.status} <> 'canceled' AND ${t.approvedAt} IS NOT NULL AND ${t.approvedBy} IS NOT NULL) OR ${t.status} = 'canceled'`
		)
	]
);

export type PromoteAccount = typeof promoteAccounts.$inferSelect;
export type PromotePost = typeof promotePosts.$inferSelect;
