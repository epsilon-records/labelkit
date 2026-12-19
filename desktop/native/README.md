# Native desktop builds

LabelKit uses AppKit on macOS, GTK 3 on Linux and Windows Forms on Windows. The hosts create system text fields, secure fields, buttons, checkboxes, images, scroll views and file panels. Each calls the same Rust library in process through `labelkit_event` on its UI thread. A response describes visible controls and their current revision. Rust retains callbacks, pending reviews and the account session. The worker runs catalogue and network operations off the UI thread. A stale revision cannot invoke a newer form's controls.

These are development builds. There is no publishing workflow. Build from this directory using stable Rust. Run the core and upload suites separately from the parent directory with `cargo test --locked --workspace`.

| System  | Build                 | Output and requirements                                                                                |
| ------- | --------------------- | ------------------------------------------------------------------------------------------------------ |
| macOS   | `./mac-build.sh`      | `target/debug/labelkit-native` with Xcode command line tools                                           |
| Linux   | `./linux-build.sh`    | `target/labelkit-linux.tar.gz` with Python 3, PyGObject, GTK 3, a desktop secret service and xdg-utils |
| Windows | `./windows-build.ps1` | `target/LabelKit-windows.zip` with MSVC, .NET 8 SDK and Desktop Runtime                                |

Start the extracted Linux or Windows package with `labelkit-launch` or `labelkit-launch.exe`. Keep the library beside the host executable. Install FFmpeg and ffprobe for campaign encoding. The renderer looks in the usual Homebrew and Unix binary directories or `C:\Program Files\FFmpeg\bin`. Independent browser clients use the root pnpm workspace. The phone consent page is served by Rust only while an owner has opened an invitation on a private interface.

## Verification

Run `python3 coverage.py`, `python3 release-check.py`, `cargo fmt --check` and `cargo test --locked`. The inventory in `commands.txt` preserves the 73 original entry points. Static references and tests of the state transitions cover different risks. Confirm end-to-end behaviour on each target before shipping.

- `python3 smoke.py <binary>` starts a normal build on an empty in-memory catalogue with account and network actions disabled. macOS CI also inspects the window server.
- For a disposable GTK build run `./linux-build.sh --features rehearsal`. For Windows run `./windows-build.ps1 -Rehearsal`. Run `python3 rehearsal.py <binary>` and then rebuild normally. On a headless Linux machine use `xvfb-run -a`.
- On macOS, `./package-test.sh` creates a temporary ad hoc signed app and DMG after a normal build. It checks the archive signature with throwaway keys, rejects changed archives and wrong keys, tests interrupted installation, restoration and launch, and signs a separate rehearsal app. The rehearsal is excluded from distribution builds.
- The rehearsal starts with a damaged transfer copy, reopens the original catalogue, retries migration and checks offline identity on relaunch. The rehearsal checks that only the copied schema advances and the transfer database and installation identifier survive. Platform buttons open import, creation, royalty overview, sign-out, access request and code entry. macOS asserts the Apple Keychain backend, checks the UUID-scoped service and account and verifies deletion. Other systems use a temporary session file in the test profile. The normal host uses the platform credential store.
- Run `cargo test --locked render_local_media_without_a_catalogue_or_network -- --ignored` with FFmpeg and `./verify-test.sh` with Minisign. Test phone consent using `node --test desktop/wifi.test.mjs` from the repository root with Playwright Chromium installed.

### Record selection

Select a release or track before working on its credits, files, splits and contracts. Use draft history for signature and PDF actions. In royalty approvals, select the version and payee to load issued advances for that payee and release. Changing the advance clears previous evidence. Approval still requires a separate review and explicit consent. The royalty overview links payees to their ledgers and eligible releases, reports to removal review, statements to their breakdown and PDF, and payouts to approval or export.

Choose the destination label before selecting attachments. The transfer queue offers resume and cancellation for unfinished jobs. For promotion, choose a connected account from the label’s posts and accounts, upload media, then review and save the draft. Preparing a campaign proposal loads connected accounts for matching labels and offers supported formats. Posting requires separate approval. Internal record IDs and digests stay bound to the selection. External identifiers such as the recipient DPID still come from the user.

### Dependency and package checks

`release-check.py` rejects Electron, Rune, Tauri and Wry references in desktop Cargo manifests and locks, web package manifests and lock, workflow definitions, and the platform build scripts and project manifests. On macOS the packaging script also checks signed bundle paths and the main executable’s linked libraries from `otool -L`. On Windows and Linux `portable-test.py` checks unpacked names and JSON dependency manifests before testing the extracted host. These checks cover known dependency and packaging paths. They cannot establish complete provenance of embedded binary code.

The Mac packaging exercise verifies the archive, launches the updated and rollback copies, then runs the signed migration rehearsal before creating and verifying the disk image. Each stage reports its name and failure status without tracing environment variables or keys.

## Upgrade and rollback

Preview data and account sessions are isolated under `co.labelkit.desktop.preview`. Do not test with a live account. The production path is disabled in these builds. For disposable tests, set up a temporary OS user and place only test data under its application data directory. On Windows this is roaming AppData, on macOS Application Support and on Linux the XDG data directory.

Each new local workspace belongs to one authenticated account UUID on this OS profile. Only that account may open its catalogue, payees, transfer journal and rendered media. Labels inside that personal workspace are catalogue metadata. Connected organisations are explicit remote destinations subject to service membership, never local ownership claims. There is no label switcher. A current cached credential permits offline work until expiry. Clock expiry, missing credentials or identity changes lock access. Sign in again to recover access. OS permissions remain necessary for files outside the app.

Legacy catalogues have no proven account owner. Keep both versions and their original directories intact. An administrator must establish ownership before any separate recovery. The normal host refuses unbound catalogues and explicit snapshots. Never assign them to the first person who signs in.

The migration rehearsal uses a UUID-scoped temporary directory with `legacy` and `native` subdirectories. It verifies copies of both databases, the installation identifier, integrity and the original fingerprint. Its disposable Keychain service on macOS and temporary session file on other platforms are separate from production. Inspect only the temporary paths. Production identifiers are `co.labelkit.desktop.native` for the root and `co.labelkit.desktop` / `session` for the credential.

Binary-only rollback cannot make account-scoped data readable by the former native build. It requires a separately retained original data root and prior binary. A fresh account-only installation has no such rollback target. Never create a legacy completion marker by hand.

For rollback quit the new app, preserve both directories and reopen the separately retained prior installation with its original directory. Do not copy an upgraded database over an older schema. Database rollback cannot undo remote effects, refresh-token rotation or edits made after migration. Keep both versions for reconciliation if either changed. The new packages contain no older application runtime.

## Windows and Linux update checks

Development launchers open the bundled host directly. For a production build, both the host and launcher need an explicit production flag, pinned public key and HTTPS channel. The worker downloads `LabelKit.tar.gz` and its base64 Minisign signature `LabelKit.tar.gz.sig` under `<os>-<architecture>/` with redirects disabled. The signed archive includes a manifest containing `co.labelkit.desktop <os> <architecture> <stable-version>` and exactly the host files listed in `update/src/portable.rs`. The launcher itself stays in the original installation.

On restart, the launcher rechecks the signature, extracts into a fresh directory, and starts the candidate with an in-memory catalogue. The reported version must match the signed manifest. A failed health check retains the previous active archive or original host. Before atomic promotion an interruption leaves the candidate pending for another check. Changes to an active archive stop launch. Preserve the installation and archives for inspection in that case. No elevated access is required.

On x86-64 run `python3 portable-test.py target/linux` or `python portable-test.py target/windows`. The tests use inert signed text fixtures for both operating systems and a disposable public key scoped to the test process. They separately extract and launch the locally built host to verify its readiness signal. No private signing key is stored.

## Release limits

No production trust root or distribution identity is provided. The macOS update path requires an explicitly enabled production build, HTTPS channel, public key and team identity. It checks the archive signature, version, bundle identity and system trust before a reversible swap. No platform has a configured production channel. No production publishing, installer registration or signed upgrade from an installed release has been verified.

The remaining checks require separate environments.

- **Devices** — Check file panels, keyboard input, display scaling, sleep and wake, FFmpeg availability, QR scanning on physical Wi-Fi, and local network access prompts.
- **Installed identities** — Verify OS credential access across signed upgrades, including Keychain access controls, Windows Credential Manager and Linux Secret Service. A disposable credential test cannot prove access to a prior signed installation.
- **Providers** — Verify token rotation, upload storage, account linking and post scheduling with authorised test accounts.
- **Distribution** — Validate Developer ID, notarisation, Windows signing, production update channels, launcher replacement and trust-root rotation separately. Release remains disabled.

Credential writes by these native builds use an OS file lock around the final comparison and Keychain mutation. That lock coordinates cooperating LabelKit processes only. Older builds, Keychain tools and external writers do not take it. Quit other versions before account changes.
