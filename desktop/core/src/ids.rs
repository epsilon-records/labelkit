//! Catalogue identifiers: ISRC, UPC/EAN and the key that matches party names.
//! Same rules as the web app's `src/lib/server/import/identifiers.ts`.

/// ISRC written without dashes or spaces, upper case.
pub fn normalize_isrc(raw: &str) -> String {
    raw.chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect::<String>()
        .to_uppercase()
}

/// CC-XXX-YY-NNNNN without dashes: two letters, three letters or digits, seven digits.
pub fn is_valid_isrc(isrc: &str) -> bool {
    let b = isrc.as_bytes();
    b.len() == 12
        && b[..2].iter().all(u8::is_ascii_uppercase)
        && b[2..5]
            .iter()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        && b[5..].iter().all(u8::is_ascii_digit)
}

/// UPC-A (12) or EAN-13 (13) with a valid GTIN check digit.
pub fn is_valid_gtin(code: &str) -> bool {
    if !(12..=13).contains(&code.len()) || !code.bytes().all(|c| c.is_ascii_digit()) {
        return false;
    }
    let mut digits: Vec<u32> = code.bytes().map(|c| u32::from(c - b'0')).collect();
    let check = digits.pop().unwrap_or(0);
    let sum: u32 = digits
        .iter()
        .rev()
        .enumerate()
        .map(|(i, d)| if i % 2 == 0 { d * 3 } else { *d })
        .sum();
    (10 - sum % 10) % 10 == check
}

/// One identity for a UPC/EAN however it is zero-padded: UPC-A where the code has one,
/// otherwise EAN-13. A 14-digit form is read only when its indicator digit is zero.
pub fn canonical_gtin(code: &str) -> Option<String> {
    let code = code.trim();
    let short =
        if code.len() == 14 && code.starts_with('0') && code.bytes().all(|c| c.is_ascii_digit()) {
            &code[1..]
        } else {
            code
        };
    if !is_valid_gtin(short) {
        return None;
    }
    if short.len() == 13 && short.starts_with('0') {
        Some(short[1..].to_string())
    } else {
        Some(short.to_string())
    }
}

/// Case and spacing insensitive key used to match an imported name to an existing party.
pub fn party_match_key(name: &str) -> String {
    name.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Milliseconds as "mm:ss".
pub fn format_duration(ms: Option<i64>) -> String {
    match ms {
        None => "--:--".into(),
        Some(ms) => {
            let total = (ms + 500) / 1000;
            format!("{:02}:{:02}", total / 60, total % 60)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn isrc() {
        assert_eq!(normalize_isrc("nl-a1b-26-00001"), "NLA1B2600001");
        assert!(is_valid_isrc("NLA1B2600001"));
        assert!(!is_valid_isrc("NLA1B260000"));
        assert!(!is_valid_isrc("1LA1B2600001"));
    }

    #[test]
    fn gtin_forms_share_one_identity() {
        assert!(is_valid_gtin("036000291452"));
        assert!(!is_valid_gtin("036000291453"));
        assert_eq!(
            canonical_gtin("036000291452").as_deref(),
            Some("036000291452")
        );
        assert_eq!(
            canonical_gtin("0036000291452").as_deref(),
            Some("036000291452")
        );
        assert_eq!(
            canonical_gtin("00036000291452").as_deref(),
            Some("036000291452")
        );
        assert_eq!(
            canonical_gtin("4006381333931").as_deref(),
            Some("4006381333931")
        );
        assert_eq!(canonical_gtin("14006381333931"), None);
        assert_eq!(canonical_gtin("abc"), None);
    }

    #[test]
    fn party_keys() {
        assert_eq!(party_match_key("  Rook   Sable "), "rook sable");
        assert_eq!(format_duration(Some(376_000)), "06:16");
        assert_eq!(format_duration(None), "--:--");
    }
}
