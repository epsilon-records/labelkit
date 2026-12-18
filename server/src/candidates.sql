-- Read only displayable fields under the same labelkit_app pin as the draft.
SELECT id::text, release_id::text, owner_id::text, NULL::text AS recording,
       lower(format), bytes, digest
FROM app.desktop_uploads
WHERE org_id=app.pinned_org() AND status='ready' AND (
    (format IN ('JPEG','PNG') AND owner_id=release_id AND bytes<=50000000)
    OR (format='WAV' AND owner_id<>release_id))
UNION ALL
SELECT id::text, NULL, NULL, recording_id::text, format, size_bytes, sha256
FROM public.masters
WHERE org_id=app.pinned_org() AND recording_id IN (
    SELECT recording_id FROM public.release_tracks
    WHERE org_id=app.pinned_org() AND release_id=$1::text::uuid)
  AND status='ready' AND completed_at IS NOT NULL AND format='wav'
  AND sha256=claimed_sha256 AND upload_id IS NULL
  AND object_key='orgs/'||org_id||'/recordings/'||recording_id||'/masters/'||id||'.wav'
ORDER BY 2,3,1
