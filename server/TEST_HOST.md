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
