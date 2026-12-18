# Private DDEX media review

Enable `test-host` only with a fresh disposable database, synthetic uploads and a
queue drained exclusively by the fake partner. The crate installs no routes.
Follow the connection and session requirements in `src/test_host.rs`.

1. Call `TestHost::choose_media(cookie, release, facts)` with the web release UUID
   and trusted delivery facts. Keep the returned `OwnerPage` on the server for
   this session and release. Render only `page.html()` in the private browser.
2. On each integrity-checked form submission, consume the current page with
   `page.submit(&mut host, cookie, pairs, now)`. Pass all original field pairs,
   including duplicates. Use the current session cookie and server clock.
   Replace the retained page with the result. Discard old pages on restart,
   error or sign-out. Do not cache HTML or return database errors to the browser.
3. Review the selected files before approving. Approval saves a version even
   if the subsequent enqueue is cancelled. Only the separate queue confirmation
   creates a job. A successful page exposes its ID through `page.job()`.
   If a review expires or inputs change, start again with fresh facts.

The durable suite exercises the same forms with PostgreSQL and a fake partner.
For Chromium, install the repository dependencies and Playwright Chromium.
Set `QUEUE_TEST_URL` to a disposable local Supabase PostgreSQL cluster and run
the following from the repository root.

```sh
QUEUE_TEST_BROWSER=1 cargo test --manifest-path server/Cargo.toml --locked --features test-host --test durable -- --ignored
```

The browser receives rendered HTML and returns form pairs over pipes. No
listener, storage credentials, partner credentials or network transfer is needed.

## Checking simulated store results

Use the trusted worker’s existing `DurableQueue::poll` with the fake partner.
For each private page load, render `TestHost::test_status(cookie, release)?`
with the current session and web release UUID. Do not cache the returned HTML.
Reading the page never polls, submits or retries. An uncertain submission still
requires independent confirmation and worker reconciliation.

The page joins disposable queue jobs to approved versions by organisation,
release and version. It shows the newest job per store and the history of
submissions, including earlier versions and same-version takedowns. Reports
update the original job, so the first terminal outcome wins and a late result
cannot replace a newer job. No test result writes to live distribution records.

## Reviewing simulated changes

After approval, discard the new-release confirmation and call
`TestHost::review_change(cookie, release, Action::Update)` or use
`Action::Takedown`. Keep and consume the resulting page as above. Cancel
discards the review without changing the approval or queue.

The review targets all stores whose latest result is simulated live. It
excludes rejected and removed stores. Resolve uncertain, queued or stalled
submissions and wait for outstanding latest store reports first. Updates
require a newer approved version. Takedowns can use the same version.
Confirmation checks the owner, approval and store results again under the
release lock and records the action and stores in the existing enqueue audit.

Both operations stage synthetic media through the existing test worker.
The fake partner reads the action on the submission. The test ERN is still
the approved release snapshot. This does not implement a partner-specific
update or removal message.
