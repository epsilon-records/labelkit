//! Adapted from desktop/core/src/ern_export.rs. This renderer only accepts
//! validated metadata and has no catalogue or desktop dependencies.
use super::*;
use std::fmt::Write as _;
const ERN_NAMESPACE: &str = "http://ddex.net/xml/ern/432";
const ERN_AVS_VERSION: &str = "12";
const NOT_FOR_DELIVERY: &str = "Development export — not for delivery";
fn display_title(title: &str, version: Option<&str>) -> String {
    match version {
        None => title.to_string(),
        Some(v) => {
            let suffix = format!(" ({v})");
            if title.trim_end().ends_with(&suffix) {
                title.to_string()
            } else {
                format!("{title}{suffix}")
            }
        }
    }
}

fn duration(ms: i64) -> String {
    if ms % 1000 == 0 {
        format!("PT{}S", ms / 1000)
    } else {
        format!("PT{}.{:03}S", ms / 1000, ms % 1000)
    }
}
struct Xml {
    out: String,
    depth: usize,
}

fn esc(v: &str) -> String {
    let mut s = String::with_capacity(v.len());
    for c in v.chars() {
        match c {
            '&' => s.push_str("&amp;"),
            '<' => s.push_str("&lt;"),
            '>' => s.push_str("&gt;"),
            '"' => s.push_str("&quot;"),
            '\r' => s.push_str("&#13;"),
            _ => s.push(c),
        }
    }
    s
}

impl Xml {
    fn indent(&mut self) {
        for _ in 0..self.depth {
            self.out.push_str("  ");
        }
    }
    fn open(&mut self, tag: &str, attrs: &[(&str, &str)]) {
        self.indent();
        let _ = write!(self.out, "<{tag}");
        for (k, v) in attrs {
            let _ = write!(self.out, " {k}=\"{}\"", esc(v));
        }
        self.out.push_str(">\n");
        self.depth += 1;
    }
    fn close(&mut self, tag: &str) {
        self.depth -= 1;
        self.indent();
        let _ = writeln!(self.out, "</{tag}>");
    }
    fn leaf(&mut self, tag: &str, text: &str) {
        self.leaf_with(tag, &[], text);
    }
    fn leaf_with(&mut self, tag: &str, attrs: &[(&str, &str)], text: &str) {
        self.indent();
        let _ = write!(self.out, "<{tag}");
        for (k, v) in attrs {
            let _ = write!(self.out, " {k}=\"{}\"", esc(v));
        }
        let _ = writeln!(self.out, ">{}</{tag}>", esc(text));
    }
}

pub(super) fn render(s: &Snapshot, ctx: &Header<'_>, created: &str) -> String {
    let message_id = ctx.message_id;
    let r = &s.release;
    let mut x = Xml {
        out: String::new(),
        depth: 0,
    };
    x.out
        .push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    let _ = writeln!(x.out, "<!--{NOT_FOR_DELIVERY}-->");
    x.open(
        "ern:NewReleaseMessage",
        &[
            ("xmlns:ern", ERN_NAMESPACE),
            ("AvsVersionId", ERN_AVS_VERSION),
            ("LanguageAndScriptCode", &r.metadata_language),
        ],
    );
    x.open("MessageHeader", &[]);
    x.leaf("MessageId", message_id);
    x.open("MessageSender", &[]);
    x.leaf("PartyId", ctx.sender_dpid);
    x.close("MessageSender");
    x.open("MessageRecipient", &[]);
    x.leaf("PartyId", ctx.recipient_dpid);
    x.close("MessageRecipient");
    x.leaf("MessageCreatedDateTime", created);
    x.leaf("MessageControlType", "TestMessage");
    x.close("MessageHeader");

    let label_ref = format!("Plabel{}", s.label.id);
    let mut parties: Vec<(String, String)> = vec![(label_ref.clone(), s.label.name.clone())];
    parties.extend(
        s.parties
            .iter()
            .map(|p| (format!("Pparty{}", p.id), p.display_name.clone())),
    );
    parties.sort();
    x.open("PartyList", &[]);
    for (reference, name) in &parties {
        x.open("Party", &[]);
        x.leaf("PartyReference", reference);
        x.open("PartyName", &[]);
        x.leaf("FullName", name);
        x.close("PartyName");
        x.close("Party");
    }
    x.close("PartyList");

    let titles = |x: &mut Xml, title: &str, version: Option<&str>| {
        x.leaf("DisplayTitleText", &display_title(title, version));
        x.open("DisplayTitle", &[]);
        x.leaf("TitleText", title);
        if let Some(v) = version {
            x.leaf("SubTitle", v);
        }
        x.close("DisplayTitle");
    };
    let artists = |x: &mut Xml, name: &str, credits: &[&Credit]| {
        x.leaf("DisplayArtistName", name);

        for (index, c) in credits
            .iter()
            .filter(|c| c.role == "main" || c.role == "featured")
            .enumerate()
        {
            let order = index + 1;
            x.open("DisplayArtist", &[("SequenceNumber", &order.to_string())]);
            x.leaf("ArtistPartyReference", &format!("Pparty{}", c.party_id));
            x.leaf(
                "DisplayArtistRole",
                if c.role == "main" {
                    "MainArtist"
                } else {
                    "FeaturedArtist"
                },
            );
            x.close("DisplayArtist");
        }
    };

    x.open("ResourceList", &[]);
    let mut recordings: Vec<_> = s.recordings.iter().collect();
    recordings.sort_by(|a, b| a.id.cmp(&b.id));
    for rec in recordings {
        let attrs: Vec<(&str, &str)> = rec
            .metadata_language
            .as_deref()
            .map(|l| vec![("LanguageAndScriptCode", l)])
            .unwrap_or_default();
        x.open("SoundRecording", &attrs);
        x.leaf("ResourceReference", &format!("A{}", rec.id));
        x.leaf("Type", &rec.recording_type);
        x.open("SoundRecordingEdition", &[]);
        x.open("ResourceId", &[]);
        x.leaf("ISRC", &rec.isrc);
        x.close("ResourceId");
        x.close("SoundRecordingEdition");
        let mut works: Vec<_> = s
            .work_links
            .iter()
            .filter(|l| l.recording_id == rec.id)
            .map(|l| {
                s.works
                    .iter()
                    .find(|w| w.id == l.composition_id)
                    .expect("validated work link")
            })
            .collect();
        works.sort_by_key(|w| &w.id);
        for work in works {
            x.open("WorkId", &[]);
            x.leaf("ISWC", &work.iswc);
            x.close("WorkId");
        }
        titles(&mut x, &rec.title, rec.version_title.as_deref());
        let credits = s.credits_for(Some(&rec.id));
        artists(&mut x, &rec.display_artist_name, &credits);
        let mut seq = 0;
        for c in credits {
            if let Some(role) = lookup(CONTRIBUTORS, &c.role) {
                seq += 1;
                x.open("Contributor", &[("SequenceNumber", &seq.to_string())]);
                x.leaf(
                    "ContributorPartyReference",
                    &format!("Pparty{}", c.party_id),
                );
                // ERN 4.3.2 wraps the role code in Value (the official XSD rejects bare text).
                x.open("Role", &[]);
                x.leaf("Value", role);
                x.close("Role");
                x.close("Contributor");
            }
        }
        x.leaf("Duration", &duration(rec.duration_ms));
        x.leaf("ParentalWarningType", &rec.parental_warning);
        // Only a declared value is exported. Not declared stays absent, never "None".
        if let Some(ai) = rec.ai_use.as_deref() {
            let v = match ai {
                "none" => "None",
                "partly" => "Partly",
                _ => "All",
            };
            x.leaf("ContainsAI", v);
        }
        x.close("SoundRecording");
    }
    x.close("ResourceList");

    x.open("ReleaseList", &[]);
    x.open("Release", &[]);
    x.leaf("ReleaseReference", &format!("R{}", r.id));
    x.leaf(
        "ReleaseType",
        lookup(RELEASE_TYPES, &r.release_type).unwrap_or_default(),
    );
    x.open("ReleaseId", &[]);
    x.leaf("ICPN", &r.upc);
    x.close("ReleaseId");
    titles(&mut x, &r.title, r.version_title.as_deref());
    artists(&mut x, &r.display_artist_name, &s.credits_for(None));
    x.leaf("ReleaseLabelReference", &label_ref);
    x.open("DisplayGenre", &[]);
    x.leaf("GenreText", &r.genre);
    if let Some(sub) = r.subgenre.as_deref() {
        x.leaf("SubGenre", sub);
    }
    x.close("DisplayGenre");
    if let Some(d) = r.release_date.as_deref() {
        x.leaf("ReleaseDate", d);
    }
    x.leaf("ParentalWarningType", &r.parental_warning);
    x.open("ResourceGroup", &[]);
    let mut discs: Vec<u32> = s.tracks.iter().map(|t| t.disc).collect();
    discs.sort_unstable();
    discs.dedup();
    let single = discs == [1];
    for disc in &discs {
        if !single {
            x.open("ResourceGroup", &[("ResourceGroupType", "Component")]);
        }
        x.leaf("SequenceNumber", &disc.to_string());
        let mut tracks: Vec<&Track> = s.tracks.iter().filter(|t| t.disc == *disc).collect();
        tracks.sort_by_key(|t| t.position);
        for t in tracks {
            x.open("ResourceGroupContentItem", &[]);
            x.leaf("SequenceNumber", &t.position.to_string());
            x.leaf("ReleaseResourceReference", &format!("A{}", t.recording_id));
            x.close("ResourceGroupContentItem");
        }
        if !single {
            x.close("ResourceGroup");
        }
    }
    x.close("ResourceGroup");
    x.close("Release");
    x.close("ReleaseList");
    x.close("ern:NewReleaseMessage");
    x.out
}
