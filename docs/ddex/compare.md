# Compare a local ERN export with one store

Use the repository's Node and pnpm versions and run `pnpm install --frozen-lockfile`.
Keep inputs and reports outside the repository. Run once per store and market.

```sh
pnpm -s compare:ern /private/export.zip /private/store.json > /private/report.json
```

The command reads a local ERN 4.3 or 4.3.2 XML file or ZIP of XML files
(4 MB input, 5 MB expanded, up to 100 entries) and one UTF-8 JSON snapshot.
It prints JSON to stdout. Only the optional shell redirection saves a report.
No tenant, database, network, store account or credentials are needed.
Invalid input exits nonzero. A completed report exits zero even with differences.

Use this fictional snapshot as a format example.

```json
{
	"store": "Example / GB",
	"releases": [
		{
			"upc": "0123456789012",
			"title": "Example single",
			"artists": ["Example artist"],
			"originalReleaseDate": "2020-02-29",
			"tracks": [
				{
					"disc": 1,
					"position": 1,
					"isrc": "ZZTST2600001",
					"title": "Example track",
					"versionTitle": "Edit",
					"artists": ["Example artist"],
					"durationMs": 123456,
					"originalReleaseDate": "2020-02-29"
				}
			]
		}
	]
}
```

- Keep identifiers as strings. Releases match by canonical UPC/EAN. For a known
  association with a different or unavailable store barcode, include `ernUpc`
  on that release with the expected ERN barcode and keep the observed `upc` intact.
  Otherwise unrelated barcodes appear as missing and extra releases.
- Tracks match by one-based disc (defaults to 1) and position within the release.
  Reordering may therefore produce several differences. ISRC ignores spaces,
  hyphens and case. Durations compare exactly in milliseconds.
- Supply ordered main and featured artists. Titles, optional version titles
  and names are case-sensitive. Use null for unavailable observations.
  Optional original dates use YYYY-MM-DD. Only direct `OriginalReleaseDate`
  on Release or SoundRecording counts. A missing date on either side is
  incomplete, even when both are absent. ReleaseDate is never substituted.
- Inspect release and track statuses separately. A unique candidate yields
  `matched`, `incomplete` (missing fields only) or `mismatched`, with both values
  for every difference. Absent and duplicate candidates yield `missing` and
  `ambiguous`. Review `extraReleases` and `extraTracks` for store-only rows.
  Importer warnings describe the standard import mapping, which omits original
  dates even though this report reads them. Conflicting ERN records abort the run.
