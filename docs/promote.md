# Promote: posting to Instagram and TikTok

Knowledge record: labelkit 0070. Promote makes posts from a release and publishes them to a label's
own Instagram and TikTok accounts, on a schedule, after a person approves each one.

## How it fits together

| Part                                                                                                                                                                                                  | Where                    | What it does                                                                                                                                                                                                                                                          |
| ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------ | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `promote_accounts`, `promote_posts`                                                                                                                                                                   | Postgres, migration 0048 | Members of a label read them through Supabase's API. No write policies: changes go through the functions below.                                                                                                                                                       |
| `promote_tokens`                                                                                                                                                                                      | Postgres, Vault          | Holds the Vault secret id of each account's token. RLS on, no policies: only the service role reaches it.                                                                                                                                                             |
| `promote_save_post`, `promote_approve_post`, `promote_cancel_post`, `promote_can_connect`                                                                                                             | SQL, for signed-in users | Owners and catalogue managers draft, approve and cancel. Editing an approved post sends it back to draft.                                                                                                                                                             |
| `promote_claim_next`, `promote_mark_pending`, `promote_finish_post`, `promote_store_account`, `promote_update_token`, `promote_account_token`, `promote_disconnect_account`, `promote_orphan_folders` | SQL, service role only   | Used by the two functions.                                                                                                                                                                                                                                            |
| `promote-media` bucket                                                                                                                                                                                | Supabase Storage         | Media under `<org id>/`. Writers upload; members read.                                                                                                                                                                                                                |
| `promote-connect`                                                                                                                                                                                     | Supabase function        | `POST` with the user's token gives the platform's sign-in link, valid once for 10 minutes; the platform sends the browser back to `/promote-connect/callback`, which checks the person still owns the label and stores the token.                                     |
| `promote-publish`                                                                                                                                                                                     | Supabase function        | Called every minute. Claims one post at a time (with a claim token, so a slow run cannot overwrite a newer one) and does one step on it: start, check, publish. Stops claiming after 60 s, and gives each post at most 60 s. Then deletes the media of purged labels. |

A post goes `draft → approved → publishing → published`. A failure before the platform has the
post is retried 5 and then 30 minutes later, then stays `failed`; so does a post whose run stopped
three times without a result. Once the platform gives a reference it is recorded at once, so a
later run checks on it rather than posting again. Media of an approved post cannot be removed or
replaced, so what was approved is what goes out. Closed labels do not post. A post a platform is still processing stays `publishing` with
`pending_ref` set and is checked every 2 minutes for up to 30 minutes. If the platform still hasn't confirmed by then, or a call fails after the platform has the post, the post is never sent again automatically: it stays checking, or ends `failed` with a note to look at the account first. Such a post can be canceled but not edited back into a draft. An Instagram publish call is recorded before it goes out (`sent:`), so it is never sent twice; a TikTok upload that breaks off before its last part is retried, one that breaks off on the last part is treated as unknown. A revoked or expired token marks
the account disconnected and fails its queued posts with a note to connect it again.

## Platform limits (checked 13 Dec 2026)

- Instagram: the account must be a professional (Business or Creator) account. Images must be JPEG.
  Instagram fetches the media from a signed link that lasts an hour. Our own accounts need no App
  Review; other people's accounts need App Review and Business Verification.
- TikTok: Direct Post with `FILE_UPLOAD` (`PULL_FROM_URL` needs a verified domain). Until TikTok
  audits the app, every post is private, and the account itself has to be private. Videos only,
  uploaded in parts so a large file never sits in memory. Scopes: `user.info.basic`,
  `user.info.profile` (the username, for post links) and `video.publish`.

## Setting it up (Nate)

Nothing here is done by an agent: each step uses your accounts or production secrets.

1. Create the apps (Linear EPSILON-278). Use this redirect URI for both:
   `https://efalpthvvmvpaikuxymd.supabase.co/functions/v1/promote-connect/callback`
2. Add the Supabase function secrets (Dashboard → Edge Functions → Secrets):
   `PROMOTE_INSTAGRAM_CLIENT_ID`, `PROMOTE_INSTAGRAM_CLIENT_SECRET`, `PROMOTE_TIKTOK_CLIENT_KEY`,
   `PROMOTE_TIKTOK_CLIENT_SECRET`, `PROMOTE_STATE_SECRET` (40 random characters),
   `PROMOTE_CRON_SECRET` (40 random characters). Leave `PROMOTE_TIKTOK_AUDITED` unset until TikTok
   approves the audit, then set it to `true`.
3. Deploy the two functions (after the PR merges): `supabase functions deploy promote-connect` and
   `supabase functions deploy promote-publish`.
4. Schedule the publisher. Enable the `pg_cron` and `pg_net` extensions, store the cron secret in
   Vault as `promote_cron_secret`, and run:

   ```sql
   select cron.schedule(
     'promote-publish',
     '* * * * *',
     $$ select net.http_post(
          url := 'https://efalpthvvmvpaikuxymd.supabase.co/functions/v1/promote-publish',
          headers := jsonb_build_object(
            'Content-Type', 'application/json',
            'x-promote-secret', (select decrypted_secret from vault.decrypted_secrets where name = 'promote_cron_secret')
          ),
          body := '{}'::jsonb
        ) $$
   );
   ```

## Tests

- `src/lib/promote/platforms.test.ts`: the platform calls, against scripted answers.
- `scripts/rls-cases.mjs` (Promote section): who can read and change what, through the API roles.
