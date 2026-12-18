import { and, eq, isNull, notExists, sql } from 'drizzle-orm';
import { MULTIPART_THRESHOLD } from '../masters';
import { type Database, recordSystemAudit } from './audit';
import { audiokitJobs, auditLog, masters } from './db/schema';
import { masterKey } from './masters';
import { REQUEST_LIMITS, UPLOAD_IDLE_HOURS } from './request-limits';
import type { MasterStorage } from './storage/r2';

/** One explicit worker invocation, scoped to a label and bounded even for legacy backlogs. */
export async function sweepPendingMasters(db: Database, storage: MasterStorage, orgId: string) {
	const cutoff = sql`statement_timestamp() - make_interval(hours => ${UPLOAD_IDLE_HOURS})`;
	const expired = and(
		eq(masters.orgId, orgId),
		eq(masters.status, 'pending'),
		isNull(masters.completedAt),
		isNull(masters.sha256),
		isNull(masters.claimedSha256),
		isNull(masters.verifyToken),
		isNull(masters.verifyStartedAt),
		eq(masters.verifyAttempts, 0),
		sql`${masters.createdAt} <= ${cutoff}`,
		notExists(
			db
				.select({ id: auditLog.id })
				.from(auditLog)
				.where(
					and(
						eq(auditLog.orgId, orgId),
						eq(auditLog.entity, 'master'),
						sql`${auditLog.entityId} = ${masters.id}::text`,
						eq(auditLog.action, 'upload_parts'),
						sql`${auditLog.at} > ${cutoff}`
					)
				)
		),
		notExists(
			db
				.select({ id: audiokitJobs.id })
				.from(audiokitJobs)
				.where(eq(audiokitJobs.masterId, masters.id))
		)
	);
	const candidates = await db
		.select({ id: masters.id })
		.from(masters)
		.where(expired)
		.orderBy(masters.createdAt, masters.id)
		.limit(REQUEST_LIMITS.open_uploads_per_label);
	const result = { removed: 0, skipped: 0, failed: 0 };
	for (const { id } of candidates) {
		try {
			const removed = await db.transaction(async (tx) => {
				const [row] = await tx
					.select()
					.from(masters)
					.where(and(eq(masters.orgId, orgId), eq(masters.id, id)))
					.for('update', { skipLocked: true });
				if (!row || row.objectKey !== masterKey(row.orgId, row.recordingId, row.id)) return false;
				// Recheck activity in a fresh snapshot after locking against signing and
				// completion. Check foreign keys before R2. Roll back the row on any failure
				// so a retry can repeat both idempotent storage operations.
				const [deleted] = await tx
					.delete(masters)
					.where(and(eq(masters.id, id), expired))
					.returning({ id: masters.id });
				if (!deleted) return false;
				await recordSystemAudit(tx, {
					orgId: row.orgId,
					actorId: 'system:master-sweep',
					entity: 'master',
					entityId: id,
					action: 'upload_expire',
					before: { status: row.status }
				});
				if (row.uploadId) {
					// R2 can finish a multipart upload before the DB commits. NoSuchUpload
					// also describes that case. Never delete an assembled multipart object.
					await storage.abortMultipart(row.objectKey, row.uploadId);
				} else {
					if (row.sizeBytes > MULTIPART_THRESHOLD) throw new Error('Missing multipart ID');
					await storage.remove(row.objectKey);
				}
				// A missing bucket, an ambiguous response or a still-present object
				// leaves the row available for inspection, completion or retry.
				if (!(await storage.isMissing(row.objectKey))) throw new Error('Unconfirmed cleanup');
				return true;
			});
			if (removed) result.removed++;
			else result.skipped++;
		} catch {
			result.failed++;
		}
	}
	return result;
}
