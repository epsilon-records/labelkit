# LabelKit for desktop

The catalogue on your computer (labelkit 0062). Works offline. One SQLite file holds the
catalogue. Uploading attachments requires an explicit destination.

## What it does

- **Import** DDEX ERN 4.3 and 4.3.2 files from your distributor (⌘I, or drop `.xml` files on
  the window). You see a preview first; releases and recordings already in the catalogue are never
  overwritten. Anything LabelKit cannot hold (deals, rights, territories) is listed, not guessed.
- **Edit** releases and tracks from the keyboard. `/` searches, `⌘L` goes to the list, `↑↓`
  moves, `⏎` edits. In the track list, `⌥↑↓` reorders and `⌫` removes a track (the recording
  stays). Enter or leaving a field saves it; Escape puts the old value back. Dates are typed day
  first (15-01-2027).
- **Check masters and covers** locally. Drop WAV masters and the JPEG or PNG cover on a release.
  A master named with its track's ISRC goes to that track; a single master goes to the selected
  track. Masters: sample rate, bit depth, stereo, integrated loudness (LUFS), true peak, clipping,
  and silence at either end. Covers: JPEG or PNG, RGB, square, at least 3000 × 3000 px. Files stay
  where they are; LabelKit keeps their path and SHA-256, and a cover's size and format.
- **Before stores** lists everything a release still needs, among them the label's DDEX party
  ID, the ℗ and © lines on the release and its recordings, the original release date, and the deal
  terms (territories, start date, and streaming, download or both). When the app has a matching
  editor, selecting an item jumps to the field or file that fixes it.
- **Export** a DDEX ERN 4.3.2 message (⌘E). It is a test message for checking with partners, not a
  delivery.

## Local contracts

On a release, choose **Open owner drafts**. Paste supplied Markdown, fill in the terms,
preview and explicitly save. Each release has one draft history. Reopening starts from
the latest saved template. Unsaved edits are discarded when leaving the release.
Only plain text and heading levels 1–3 are supported. The editor lists the available
double-brace fields. Catalogue values are inserted once as literal text.

Rates are percentages with up to four decimal places. Advances use up to six decimal
places in the entered currency. Use a decimal point or comma without grouping.
The currency check covers three uppercase letters only. Terms are whole months and
territories use the catalogue's country codes or Worldwide.

Access requires an unexpired local session and an explicit grant in the catalogue's
`contract_owners(label_id, user_id)` table. For this foundation a trusted administrator
must provision the local label ID and authenticated account UUID pair outside the app.
Migration grants nobody access. Remove the pair to revoke access on subsequent commands.
The app never derives ownership from a name or from opening a release. Protect the SQLite
file with OS permissions. Anyone with direct file access can bypass application controls.

### Signing a split sheet on trusted Wi-Fi

On the release, choose **Review split sheet** under royalty splits. Check the manual
shares and label remainder (integer parts per million, totalling 100%). Select the
Mac’s private Wi-Fi address and open one named invitation at a time. Only this last
step starts a listener. Allow local network access if macOS asks. On the same subnet,
scan the QR code, check all shares and the sheet digest against the Mac, type the
invited name exactly, check agreement and choose **Sign split sheet**.

The phone submission stops the listener and stays in memory. The owner must see the
signer in person, compare the eight-character code and exact terms on both devices,
tick the verification box and choose **Confirm and save signature**. Reject any
mismatch. Check signature history on the Mac before inviting the next person.
The phone cannot confirm the outcome after the listener closes.

The invitation uses a random port and 256-bit bearer secret. Rejection, replacement,
sheet or window close, five minutes from opening or 15 seconds without the owner
view’s heartbeat discard a pending submission. Review, submission and confirmation
recheck local owner access and current terms. Changes to manual shares require a
fresh invitation, even after restoring the percentages. Receipts retain the exact
sheet, consent, SHA-256, declared name, owner account, code and Mac submission and
confirmation times in SQLite alongside a change log entry. These signatures never
approve contract terms or change payouts.

Use only a private network you trust. The app binds to the selected private IPv4
address and accepts private peers on its subnet. This cannot prove a shared SSID or
physical presence. Ethernet can also appear in the address list. Avoid forwarding,
proxies and bridged networks. Guest isolation and firewalls may block access.
The phone page has no external assets. HTTP is unencrypted and unauthenticated.
Anyone who sees the QR can read the shares and submit a name. An interceptor could
alter the phone display or relay a matching code. The comparison code identifies a
submission and cannot prove identity or secure the channel. Names are self-declared,
the Mac supplies the clock and local database integrity is trusted. Closing cannot
erase copies already seen.

### Granting and revoking local access

Only the trusted catalogue administrator should perform these steps. Confirm the
account UUID and local label ID against the approved owner record independently.
If either is unknown, leave access disabled. There is no in-app grant command.

1. Quit LabelKit to clear any open previews. Open the existing migrated
   `catalogue.db` in a local SQLite client with foreign keys enabled.
2. Bind `:label` to the verified local label ID and `:account` to the account UUID.
   Run **one** of the following statements for the approved operation.

   ```sql
   -- Grant
   INSERT INTO contract_owners (label_id, user_id) VALUES (:label, :account);

   -- Revoke
   DELETE FROM contract_owners WHERE label_id = :label AND user_id = :account;
   ```

3. Commit and verify with the same bindings. Expect one row after a grant and
   zero after revocation. Reopen LabelKit and check **Open owner drafts**.
   Revocation preserves saved versions and the audit history.

   ```sql
   SELECT count(*) FROM contract_owners WHERE label_id = :label AND user_id = :account;
   ```

The history stores the supplied template, catalogue snapshot, rendered text, terms,
account ID and UTC time. Its SHA-256 digest guards against stale previews. Drafts and signatures alone have no
path to royalty splits, statements, advances or payouts.

### Sign in person and check an export

Keep the owner present at the Mac throughout. The app stays in the owner's session.
Each signer enters a distinct name, chooses **Review before signing**, checks the
saved version, terms and any earlier signatures, then explicitly checks the consent
box and chooses **Sign version**. Cancel discards that review. Signing requires
the latest version, unchanged catalogue fields and a fresh review for each person.
A revised version starts with no signatures. Earlier versions remain available.

The signer declares their own name. Only the owner account is authenticated.
The local clock supplies UTC time. A UUID in the app data file
`contract-installation` identifies this installation. Copying that file copies
its identifier and removing it causes a new identifier to be generated.

Expand a version and export the PDF through the desired signature to a new filename.
The PDF contains the reviewed fields, rendered text and cumulative signing history.
Signing stops for unsupported characters or documents over 200 pages. Each signature
stores its own PDF in SQLite, increasing backup size. In that same history entry,
choose a PDF (up to 32 MiB) to compare every byte with the stored export after
checking its SHA-256. Even re-saving a PDF can change its bytes. Verification
depends on the trusted local catalogue and cannot detect replacement of that
catalogue and its hashes together. No certificate or remote identity check is used.

### Approve a net royalty share

**Catalogue upgrade.** Use this version or newer for royalties after opening
a catalogue here. The upgrade renames the period table so older builds fail
when closing periods or reading and exporting statements. This prevents
older builds from silently omitting approvals. Existing periods and their
statement links are retained.

An authenticated label owner opens the latest signed version on the release,
chooses an existing catalogue payee and supplies the agreed term start. Confirm
the signer history, payee ID, exact before and after shares, dates and net basis
against the agreement before approving. Signer names never select a payee.
The approval and its audit entry commit together. Approval is permanent. A
later signature or draft does not change it.

The term begins after the last closed period and ends **before** the same
calendar day after the signed number of months. Missing anniversary dates,
zero rates and shares above 100% are rejected.

**Owner decisions for EPSILON-272.** A nonzero advance requires verified
payment and recoupment history plus explicit owner approval. For a new
advance choose the release when recording it in Royalties. For an existing
advance use the ledger ID on the issued entry. Never re-enter an advance
to qualify for approval. Check the original payment and recoupment records,
supply their references, and enter the paid, recouped and remaining amounts
through the last close, including explicit zeros. Use up to six decimal places.

The owner verifies external records. LabelKit checks the full signed amount,
payee, release and currency against the issued debit and reconciles the
declared amounts to the ledger. Only a zero opening balance with that debit
and same-release royalties through the review date is supported. Unassigned,
pooled, unissued or reused evidence stays blocked. Approval records a history
digest and references in the local audit trail. Statements show the verified
amounts as of the review date. The existing balance carries forward once.
Approval never posts a charge, adjustment or payment. This uses the existing
statement ledger covered by EPSILON-513.

Overlapping earnings require a signed amendment. Include this standalone
line in the template before signing, replacing HASH with the earlier approved
content SHA-256 and YYYY-MM-DD with the effective date.

`Supersedes SHA-256 HASH from YYYY-MM-DD`

Exactly one earlier term may overlap. The new version must be for the same
label, release, payee, territory and currency and start on or after the
earlier start. Its rate applies only for its signed duration. The earlier
rate still applies elsewhere within its term, even for later corrections.
Existing approvals, signatures and issued statements remain intact.

Manual shares continue outside the term. Within it the approved rate replaces
only that payee’s manual share. Close checks the original report dates, including
late reports, and refuses a report spanning a boundary, a currency mismatch or
a missing or excluded country for a restricted territory. No conversion or
proration is performed. Each applicable rate uses the existing floor to a micro
per store, including negative corrections. Statements retain the applied terms
and content and PDF hashes independently of later edits. No payment is booked.

If a new payee is missing, choose **Refresh payees**. **Match again** keeps
incompatible late rows unmatched and reports the first conflict. Check the
source file, release mapping and terms. Correct any catalogue error and
retry. Other sales can still be stated. A closed source report cannot be
rewritten, and a genuine coverage conflict must remain unresolved until
the terms support it.

## Not in this version

Sync between computers (Turso), delivery to stores through the distribution partner and
licence management come later. The Mac app is not signed with an Apple Developer ID yet, so macOS asks
before opening it the first time: Control-click the app, choose **Open**, then **Open** again.

## Where things are

- `core/`: the catalogue in Rust: database, ERN import and export, master and cover checks, and the
  "before stores" list. Its tests run the whole workflow on a fictional catalogue.
- `src-tauri/`: the app shell. Each command calls the core.
- `src/`: the Svelte interface, styled with the shared design canon (`src/tokens.css` is a
  verbatim mirror of `knowledge/shared/design/tokens.css`).

The catalogue file lives in the app's data folder: on a Mac,
`~/Library/Application Support/co.labelkit.desktop/catalogue.db`.

## Build and test

```sh
pnpm install                 # from the repo root
cd desktop
pnpm check                   # type-check the interface
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
pnpm tauri dev               # run the app
pnpm tauri build             # build the app (on a Mac: LabelKit.app and a .dmg)
```

On Linux, Tauri needs `libwebkit2gtk-4.1-dev`, `libappindicator3-dev`, `librsvg2-dev`,
`patchelf` and `libssl-dev`. CI (`.github/workflows/desktop.yml`) runs the checks on Linux and
builds the Apple silicon `.dmg` on macOS; the ERN schema workflow validates the app's exports
against the official XSDs.

To seed a catalogue from ERN files without the interface:
`cargo run -p labelkit-core --example import -- catalogue.db release.xml`.

## Uploading release files

Drop a WAV and a JPEG or PNG onto an open release, or choose them individually.
Select **Upload masters and cover…**, choose the destination label, and confirm.
The selection applies to this release only. Local release and recording UUIDs are
references within that label, independent of the retired web catalogue.

Leave the app open to transfer in the background. Restarting resumes the signed-in
account's queue from `transfers.db` beside the catalogue. It stores paths, hashes and
part receipts. Each 8 MiB part gets a fresh 15-minute PUT URL. Cancel a changed
file and attach it again. A cancellation during a request takes effect after the
request returns. Only the server can mark files verified.

### Server prerequisites

Migration 0053 and the private Supabase function `desktop-upload` must be available
before enabling uploads. The function checks the caller with Auth and needs
`UPLOAD_DATABASE_URL` (a restricted login allowed to assume `labelkit_app`, no
owner rights) and the existing server-side R2 settings. Scope all R2 access to
the private bucket. Never bundle those settings into the desktop app.
The function reads back the assembled object as a stream on a separate verification
request. Validate Edge runtime limits with large WAVs before rollout. Interrupted
reads restart verification without re-uploading parts. Starts sweep stale desktop
transfers after 24 hours of inactivity. Web and desktop share ten open slots per
label. Keep an R2 lifecycle rule for orphaned multipart allocations when a start
fails between storage allocation and database commit.

### Desktop recoupment and statement totals

Item 158 (owner e1840, example e1844, approval e1852) narrows decision 0056.
Use synthetic catalogues only pending validation. No artist distribution, live
payments or automatic Epsilon enrolment. A trusted local administrator opts
each validated label in separately by adding its ID to
`recoupment_labels(label_id)`. Removing that row pauses new advances and
closes involving that advance. It leaves issued history and exact balances readable.

An €80 release A advance applies only to signed NL and BE earnings. At 50%
of net, €100.01 and €20.01 give €50.005 and €10.005, leaving €19.99.
A verified NL report correction of −€2 reduces earnings by €1. A signed
amendment identifying the original approval carries €20.99 once with zero
new charge. Manual adjustments lack verified attribution. Pooling requires
explicit signed authority. No structured pool or manual attribution proof
is available yet, so both operations remain blocked.

Alongside one verified advance, a separately signed zero-advance agreement
for the same payee and currency has its own opening, earnings and closing
balance. A correction follows the original report interval. A superseding
agreement retains the original scope. The statement and PDF show each
balance separately and the primary balance excludes independent earnings.
Unsigned or ambiguous entries roll back the whole close. Payment files
cannot attribute payments across independent balances, so a run involving
those balances is blocked. Existing single-balance history stays intact.
This does not support multiple advances in the same payee and currency,
or concurrent terms on one release. Use the upgraded client to read the
catalogue after migration.

Separately, B's US net of €40.01 and $30.03 gives €20.005 and $15.015.
Show €20.00 and $15.02. Aggregate exact micros per currency before rounding
statement totals to cents with ties to even. The +€0.005 and −$0.005
differences remain in the exact opening balance next time. Never book
a residual, conversion or implied payment. Previously issued statements
retain their original display rule. Existing per-store share precision and
payout rules are unchanged.
