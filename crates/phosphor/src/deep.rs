//! How deep things sit inside each other in a file somebody else made. The libraries that read XML and property lists
//! call themselves once a level and have no limit: a small file with thousands of levels ran the stack out, and that
//! ends Phosphor whatever it was doing (it can't be caught).

/// Levels a real file never reaches (the deepest ones here have about 30).
const DEEPEST: usize = 256;

/// XML (Resolume, VDMX, TouchOSC, SVG, news feeds): are its tags nested no deeper than `DEEPEST`? A rough count (what's
/// inside comments counts too), which only ever errs on files made to be odd.
pub fn xml(text: &str) -> bool {
    let b = text.as_bytes();
    let (mut depth, mut i) = (0usize, 0);
    while let Some(at) = b[i..].iter().position(|c| *c == b'<') {
        i += at + 1;
        match b.get(i) {
            Some(b'/') => depth = depth.saturating_sub(1),
            Some(b'!' | b'?') | None => {}
            Some(_) => {
                // A tag's end, past any ">" inside its quotes; "/>" closes itself.
                let mut quote = None;
                while let Some(c) = b.get(i) {
                    match (quote, c) {
                        (None, b'"' | b'\'') => quote = Some(*c),
                        (Some(q), c) if q == *c => quote = None,
                        (None, b'>') => break,
                        _ => {}
                    }
                    i += 1;
                }
                if i > 0 && b[i - 1] != b'/' {
                    depth += 1;
                    if depth > DEEPEST {
                        return false;
                    }
                }
            }
        }
    }
    true
}

/// `roxmltree::Document::parse` for a file from anywhere.
pub fn parse_xml(text: &str) -> Result<roxmltree::Document<'_>, String> {
    if !xml(text) {
        return Err("its parts are nested too deeply".into());
    }
    roxmltree::Document::parse(text).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    fn deep_files_are_refused_and_wide_ones_are_not() {
        let deep = "<a>".repeat(60_000);
        assert!(!super::xml(&deep));
        assert!(super::parse_xml(&deep).is_err());
        let ok = format!("<r>{}{}</r>", "<a x='>' y=\"/>\"/>".repeat(5_000), "<b>t</b>".repeat(5_000));
        assert!(super::xml(&ok));
        assert!(super::parse_xml(&ok).is_ok());
        assert!(super::xml(&format!("{}{}", "<a>".repeat(200), "</a>".repeat(200))));
        assert!(super::xml("<") && super::xml("") && super::xml("<a"));
    }
}
