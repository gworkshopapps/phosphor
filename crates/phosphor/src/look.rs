//! The two looks Phosphor comes in: the first one (0.5) and the new one. Both are released side by side. A copy
//! updates itself only within its own look; the person chooses to change over, and back (owner, 2026-12-29).

/// This program has the new look.
pub(crate) const NEW: bool = false;

/// What a release with the new look has in its text (`scripts/release-notes.sh`; the page doesn't show it).
const MARK: &str = "look: new";

/// Does the release with these notes have the new look?
pub(crate) fn in_notes(notes: &str) -> bool {
    notes.split("<!--").skip(1).any(|m| m.split_once("-->").is_some_and(|(mark, _)| mark.trim() == MARK))
}

/// The first release with the old look that can be gone back to: it reads what the new look leaves in the settings,
/// and doesn't put the new look in again by itself.
pub(crate) const BACK_TO: &str = "0.5.98";

#[cfg(test)]
mod tests {
    #[test]
    fn a_release_says_its_look() {
        assert!(super::in_notes("words\n<!-- urgent-since: 0.5.78 -->\n<!-- look: new -->\n"));
        assert!(!super::in_notes("words about the look: new\n<!-- urgent-since: 0.5.78 -->"));
        assert!(!super::in_notes("<!-- look: new"));
    }
}
