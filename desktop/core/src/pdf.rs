//! A small A4 document writer for statements and contracts: headings, wrapped paragraphs,
//! tables with right-aligned numbers, rules and automatic page breaks, in the canon fonts
//! (Space Grotesk and JetBrains Mono, OFL; see assets/fonts/LICENSE.txt).

use printpdf::{
    Color, Line, LinePoint, Mm, Op, ParsedFont, PdfDocument, PdfFontHandle, PdfPage,
    PdfSaveOptions, Point, Pt, Rgb, TextItem,
};

const REGULAR: &[u8] = include_bytes!("../assets/fonts/SpaceGrotesk-Medium.ttf");
const BOLD: &[u8] = include_bytes!("../assets/fonts/SpaceGrotesk-Bold.ttf");
const MONO: &[u8] = include_bytes!("../assets/fonts/JetBrainsMono-Medium.ttf");

const PAGE_W: f32 = 595.28;
const PAGE_H: f32 = 841.89;
const MARGIN: f32 = 56.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Face {
    Regular,
    Bold,
    Mono,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Right,
}

struct Metrics {
    face: ttf_parser::Face<'static>,
}

impl Metrics {
    fn new(bytes: &'static [u8]) -> Self {
        Self {
            face: ttf_parser::Face::parse(bytes, 0).expect("bundled font parses"),
        }
    }

    fn has(&self, c: char) -> bool {
        self.face.glyph_index(c).is_some()
    }

    /// Width of `text` at `size` points.
    fn width(&self, text: &str, size: f32) -> f32 {
        let upm = f32::from(self.face.units_per_em());
        text.chars()
            .map(|c| {
                self.face
                    .glyph_index(c)
                    .and_then(|g| self.face.glyph_hor_advance(g))
                    .map_or(upm * 0.5, f32::from)
            })
            .sum::<f32>()
            * size
            / upm
    }
}

pub struct Doc {
    title: String,
    pages: Vec<Vec<Op>>,
    ops: Vec<Op>,
    y: f32,
    fonts: [printpdf::FontId; 3],
    metrics: [Metrics; 3],
    pdf: PdfDocument,
    footer: String,
}

impl Doc {
    pub fn new(title: &str, footer: &str) -> Self {
        let mut pdf = PdfDocument::new(title);
        let mut warnings = Vec::new();
        let mut add = |bytes: &'static [u8]| {
            let font = ParsedFont::from_bytes(bytes, 0, &mut warnings).expect("bundled font loads");
            pdf.add_font(&font)
        };
        let fonts = [add(REGULAR), add(BOLD), add(MONO)];
        Self {
            title: title.to_string(),
            pages: Vec::new(),
            ops: Vec::new(),
            y: PAGE_H - MARGIN,
            fonts,
            metrics: [
                Metrics::new(REGULAR),
                Metrics::new(BOLD),
                Metrics::new(MONO),
            ],
            pdf,
            footer: footer.to_string(),
        }
    }

    fn index(face: Face) -> usize {
        match face {
            Face::Regular => 0,
            Face::Bold => 1,
            Face::Mono => 2,
        }
    }

    /// Characters a bundled font lacks are written the way they are typed out: ℗ as (P).
    fn clean(&self, face: Face, text: &str) -> String {
        let m = &self.metrics[Self::index(face)];
        text.chars()
            .map(|c| {
                if m.has(c) || c == ' ' {
                    c.to_string()
                } else if c == '℗' {
                    "(P)".into()
                } else {
                    "?".into()
                }
            })
            .collect()
    }

    pub fn text_width(&self, face: Face, size: f32, text: &str) -> f32 {
        self.metrics[Self::index(face)].width(&self.clean(face, text), size)
    }

    fn ensure(&mut self, height: f32) {
        if self.y - height < MARGIN + 24.0 {
            self.break_page();
        }
    }

    pub(crate) fn break_page(&mut self) {
        let ops = std::mem::take(&mut self.ops);
        self.pages.push(ops);
        self.y = PAGE_H - MARGIN;
    }

    fn put(&mut self, face: Face, size: f32, x: f32, y: f32, text: &str) {
        let text = self.clean(face, text);
        self.ops.extend([
            Op::StartTextSection,
            Op::SetFont {
                font: PdfFontHandle::External(self.fonts[Self::index(face)].clone()),
                size: Pt(size),
            },
            Op::SetTextCursor {
                pos: Point { x: Pt(x), y: Pt(y) },
            },
            Op::ShowText {
                items: vec![TextItem::Text(text)],
            },
            Op::EndTextSection,
        ]);
    }

    /// Contracts must preserve literal spacing and never substitute missing glyphs.
    pub(crate) fn literal(&mut self, face: Face, size: f32, text: &str) -> crate::Result<()> {
        let mut start = 0;
        let mut width = 0.0;
        for (i, ch) in text.char_indices() {
            let metrics = &self.metrics[Self::index(face)];
            if ch.is_control()
                || !metrics.has(ch)
                || matches!(ch, '\u{ad}' | '\u{300}'..='\u{36f}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}')
            {
                return Err(crate::Error::Invalid(format!(
                    "Cannot print U+{:04X} faithfully. Revise before signing.",
                    ch as u32
                )));
            }
            let advance = metrics.width(ch.encode_utf8(&mut [0; 4]), size);
            if width + advance > PAGE_W - 2.0 * MARGIN {
                self.literal_row(face, size, &text[start..i])?;
                start = i;
                width = 0.0;
            }
            width += advance;
        }
        self.literal_row(face, size, &text[start..])
    }

    fn literal_row(&mut self, face: Face, size: f32, text: &str) -> crate::Result<()> {
        self.ensure(size * 1.5);
        if self.pages.len() >= 200 {
            return Err(crate::Error::Invalid("Contract exceeds 200 pages.".into()));
        }
        self.y -= size * 1.5;
        if !text.is_empty() {
            self.put(face, size, MARGIN, self.y, text);
        }
        Ok(())
    }

    pub fn space(&mut self, pt: f32) {
        self.y -= pt;
    }

    pub fn heading(&mut self, text: &str, size: f32) {
        self.ensure(size * 2.0);
        self.y -= size;
        let y = self.y;
        self.put(Face::Bold, size, MARGIN, y, text);
        self.y -= size * 0.6;
    }

    /// A paragraph wrapped to the page width, or to `width` from `indent`.
    pub fn paragraph(&mut self, face: Face, size: f32, text: &str) {
        let width = PAGE_W - 2.0 * MARGIN;
        let line_h = size * 1.45;
        for raw in text.split('\n') {
            let mut line = String::new();
            for word in raw.split_whitespace() {
                let candidate = if line.is_empty() {
                    word.to_string()
                } else {
                    format!("{line} {word}")
                };
                if self.text_width(face, size, &candidate) > width && !line.is_empty() {
                    self.ensure(line_h);
                    self.y -= line_h;
                    let y = self.y;
                    self.put(face, size, MARGIN, y, &line);
                    line = word.to_string();
                } else {
                    line = candidate;
                }
            }
            self.ensure(line_h);
            self.y -= line_h;
            if !line.is_empty() {
                let y = self.y;
                self.put(face, size, MARGIN, y, &line);
            }
        }
    }

    /// One table row. `cols` are (x offset from the left margin, alignment); a right-aligned
    /// cell ends at its x.
    pub fn row(&mut self, cells: &[(&str, Face)], cols: &[(f32, Align)], size: f32) {
        let line_h = size * 1.6;
        self.ensure(line_h);
        self.y -= line_h;
        let y = self.y;
        const GAP: f32 = 8.0;
        for (i, ((text, face), (x, align))) in cells.iter().zip(cols).enumerate() {
            // A left-aligned cell ends before the next column starts; a right-aligned cell
            // starts after the previous one. Text that doesn't fit is cut with an ellipsis.
            let room = match align {
                Align::Left => cols.get(i + 1).map(|(nx, na)| match na {
                    Align::Left => nx - x - GAP,
                    // The next cell is right-aligned at nx; leave it room for a short number.
                    Align::Right => nx - x - GAP - 70.0,
                }),
                Align::Right => i.checked_sub(1).map(|p| x - cols[p].0 - GAP),
            }
            .unwrap_or(PAGE_W - 2.0 * MARGIN - x);
            let text = self.fit(*face, size, text, room.max(10.0));
            let x = match align {
                Align::Left => MARGIN + x,
                Align::Right => MARGIN + x - self.text_width(*face, size, &text),
            };
            self.put(*face, size, x, y, &text);
        }
    }

    /// `text` cut to `width` points, ending in an ellipsis when it was cut.
    pub fn fit(&self, face: Face, size: f32, text: &str, width: f32) -> String {
        if self.text_width(face, size, text) <= width {
            return text.to_string();
        }
        let mut out: String = text.to_string();
        while !out.is_empty() && self.text_width(face, size, &format!("{out}…")) > width {
            out.pop();
        }
        format!("{}…", out.trim_end())
    }

    pub fn rule(&mut self) {
        self.ensure(10.0);
        self.y -= 6.0;
        let y = self.y;
        self.ops.extend([
            Op::SetOutlineColor {
                col: Color::Rgb(Rgb::new(0.0, 0.0, 0.0, None)),
            },
            Op::SetOutlineThickness { pt: Pt(0.75) },
            Op::DrawLine {
                line: Line {
                    points: vec![
                        LinePoint {
                            p: Point {
                                x: Pt(MARGIN),
                                y: Pt(y),
                            },
                            bezier: false,
                        },
                        LinePoint {
                            p: Point {
                                x: Pt(PAGE_W - MARGIN),
                                y: Pt(y),
                            },
                            bezier: false,
                        },
                    ],
                    is_closed: false,
                },
            },
        ]);
        self.y -= 4.0;
    }

    pub fn save(mut self) -> Vec<u8> {
        self.break_page();
        let total = self.pages.len();
        let pages: Vec<PdfPage> = std::mem::take(&mut self.pages)
            .into_iter()
            .enumerate()
            .map(|(i, mut ops)| {
                let text = format!("{} · page {} of {}", self.footer, i + 1, total);
                let clean = self.clean(Face::Regular, &text);
                ops.extend([
                    Op::StartTextSection,
                    Op::SetFont {
                        font: PdfFontHandle::External(self.fonts[0].clone()),
                        size: Pt(8.0),
                    },
                    Op::SetTextCursor {
                        pos: Point {
                            x: Pt(MARGIN),
                            y: Pt(MARGIN - 20.0),
                        },
                    },
                    Op::ShowText {
                        items: vec![TextItem::Text(clean)],
                    },
                    Op::EndTextSection,
                ]);
                PdfPage::new(Mm(210.0), Mm(297.0), ops)
            })
            .collect();
        let _ = &self.title;
        self.pdf
            .with_pages(pages)
            .save(&PdfSaveOptions::default(), &mut Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_a_multi_page_pdf() {
        let mut d = Doc::new("Test", "LabelKit test");
        d.heading("Statement", 18.0);
        for i in 0..80 {
            d.row(
                &[
                    (&format!("Line {i}"), Face::Regular),
                    ("€ 1.234,56", Face::Mono),
                ],
                &[(0.0, Align::Left), (480.0, Align::Right)],
                10.0,
            );
        }
        d.paragraph(
            Face::Regular,
            10.0,
            "℗ 2026 Fictional Tone Records. ".repeat(40).trim(),
        );
        let bytes = d.save();
        assert!(bytes.starts_with(b"%PDF"));
        assert!(bytes.len() > 10_000);
        let text = String::from_utf8_lossy(&bytes);
        // Count page objects only: "/Type /Page" followed by anything but the "s" of "/Pages".
        let pages = |needle: &str| {
            text.match_indices(needle)
                .filter(|(i, _)| text.as_bytes().get(i + needle.len()) != Some(&b's'))
                .count()
        };
        assert!(pages("/Type /Page") + pages("/Type/Page") >= 2);
    }
}
