-- One statement snapshot, following src/lib/server/ddex/snapshot.ts.
-- Owner-supplied delivery fields live in the worker's version history.
WITH target AS (
    SELECT r.* FROM public.releases r
    JOIN public.orgs o ON o.id=r.org_id
    JOIN public.memberships m ON m.org_id=o.id
    WHERE r.org_id=app.pinned_org() AND r.id=$1::text::uuid
      AND o.closed_at IS NULL AND m.user_id=app.current_user_id()
      AND m.user_id=nullif(current_setting('request.jwt.claim.sub',true),'')::uuid
      AND m.role='owner' AND m.onboarded_at IS NOT NULL
), choices AS (
    SELECT key AS recording, value->>'id' AS asset, value->>'kind' AS kind,
           value->>'owner' AS owner
    FROM jsonb_each($2::jsonb->'masters')
    UNION ALL SELECT NULL, $2->>'cover', 'Desktop', $2->>'desktop_release'
), placements AS (
    SELECT t.* FROM public.release_tracks t JOIN target r
      ON t.org_id=r.org_id AND t.release_id=r.id
), resources AS (
    SELECT s.* FROM public.recordings s JOIN target r ON r.org_id=s.org_id
    WHERE s.id IN (SELECT recording_id FROM placements)
), credit_rows AS (
    SELECT c.* FROM public.credits c JOIN target r ON r.org_id=c.org_id
    WHERE c.release_id=r.id OR c.recording_id IN (SELECT id FROM resources)
), links AS (
    SELECT x.* FROM public.recording_compositions x JOIN resources s
      ON x.org_id=s.org_id AND x.recording_id=s.id
), works AS (
    SELECT w.* FROM public.compositions w JOIN target r ON r.org_id=w.org_id
    WHERE w.id IN (SELECT composition_id FROM links)
), artists AS (
    SELECT p.* FROM public.parties p JOIN target r ON r.org_id=p.org_id
    WHERE p.id IN (SELECT party_id FROM credit_rows)
)
SELECT app.current_user_id()::text, r.org_id::text, r.id::text,
    jsonb_build_object(
        'selection',$2::jsonb,
        'media',(SELECT jsonb_agg(jsonb_build_object(
            'id',a.asset,'recording',a.recording,'format',coalesce(m.format,lower(u.format)),
            'desktop',u.release_id,'owner',u.owner_id,
            'size',coalesce(m.size_bytes,u.bytes),'digest',coalesce(m.sha256,u.digest))
            ORDER BY a.recording COLLATE "C" NULLS LAST)
            FROM choices a LEFT JOIN public.masters m
              ON a.kind='Web' AND m.org_id=r.org_id AND m.recording_id::text=a.recording
              AND m.id::text=a.asset AND m.status='ready' AND m.completed_at IS NOT NULL
              AND m.format='wav' AND m.sha256=m.claimed_sha256 AND m.upload_id IS NULL
              AND m.object_key='orgs/'||r.org_id||'/recordings/'||a.recording||'/masters/'||a.asset||'.wav'
            LEFT JOIN app.desktop_uploads u
              ON a.kind='Desktop' AND u.org_id=r.org_id AND u.id::text=a.asset
              AND u.release_id::text=$2->>'desktop_release' AND u.owner_id::text=a.owner
              AND u.status='ready' AND (
                (a.recording IS NOT NULL AND u.format='WAV' AND u.owner_id<>u.release_id)
                OR (a.recording IS NULL AND u.format IN ('JPEG','PNG')
                    AND u.owner_id=u.release_id AND u.bytes<=50000000))),
        'orgId',r.org_id,
        'release',jsonb_build_object(
            'id',r.id,'orgId',r.org_id,'labelId',r.label_id,'upc',r.upc,
            'catalogNumber',r.catalog_number,'title',r.title,'versionTitle',r.version_title,
            'type',r.type,'releaseDate',r.release_date,'genre',r.genre,'subgenre',r.subgenre),
        'label',jsonb_build_object('id',l.id,'orgId',l.org_id,'name',l.name),
        'tracks',(SELECT jsonb_agg(jsonb_build_object(
            'orgId',t.org_id,'releaseId',t.release_id,'recordingId',t.recording_id,
            'disc',t.disc,'position',t.position) ORDER BY t.disc,t.position) FROM placements t),
        'recordings',(SELECT jsonb_agg(jsonb_build_object(
            'id',s.id,'orgId',s.org_id,'isrc',s.isrc,'title',s.title,'versionTitle',s.version_title,
            'durationMs',s.duration_ms,'genre',s.genre,'subgenre',s.subgenre,'aiUse',s.ai_use)
            ORDER BY s.id) FROM resources s),
        'credits',(SELECT jsonb_agg(jsonb_build_object(
            'id',c.id,'orgId',c.org_id,'releaseId',c.release_id,'recordingId',c.recording_id,
            'partyId',c.party_id,'role',c.role,'position',c.position,'approvedAt',c.approved_at)
            ORDER BY c.position,c.id) FROM credit_rows c),
        'parties',(SELECT jsonb_agg(jsonb_build_object(
            'id',p.id,'orgId',p.org_id,'displayName',p.display_name) ORDER BY p.id) FROM artists p),
        'workLinks',coalesce((SELECT jsonb_agg(jsonb_build_object(
            'orgId',x.org_id,'recordingId',x.recording_id,'compositionId',x.composition_id)
            ORDER BY x.recording_id,x.composition_id) FROM links x),'[]'),
        'works',coalesce((SELECT jsonb_agg(jsonb_build_object(
            'id',w.id,'orgId',w.org_id,'iswc',w.iswc) ORDER BY w.id) FROM works w),'[]'),
        'writers','[]'::jsonb,'rights','[]'::jsonb
    )
FROM target r JOIN public.labels l ON l.org_id=r.org_id AND l.id=r.label_id
-- The renderer cannot yet represent these. Never discard an existing row.
WHERE NOT EXISTS (SELECT FROM public.composition_writers w
    WHERE w.org_id=r.org_id AND w.composition_id IN (SELECT composition_id FROM links))
AND NOT EXISTS (SELECT FROM public.rights_shares s WHERE s.org_id=r.org_id AND
    (s.recording_id IN (SELECT id FROM resources) OR s.composition_id IN (SELECT composition_id FROM links)))
