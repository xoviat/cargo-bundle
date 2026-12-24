//! Full texts of the standard licenses that a Cargo `license` expression
//! can name.
//!
//! `Cargo.toml` declares licensing with an SPDX expression such as
//! `MIT OR Apache-2.0`; the installer's license dialog must show the terms
//! the manifest actually grants rather than that bare expression.  The
//! texts below are the SPDX License List documents from `licenses/`, which
//! is what the `license` field is required to reference.

/// The full text of the SPDX license `id`, when cargo-bundle ships it.
///
/// Identifiers are matched case-insensitively and the deprecated spellings
/// (`GPL-2.0`, `GPL-3.0+`, ...) resolve to the text of the license they
/// name.
pub fn standard_license_text(id: &str) -> Option<&'static str> {
    let normalized = normalize(id)?;
    Some(match normalized.as_str() {
        "MIT" => include_str!("licenses/MIT.txt"),
        "APACHE-2.0" => include_str!("licenses/Apache-2.0.txt"),
        "BSD-2-CLAUSE" => include_str!("licenses/BSD-2-Clause.txt"),
        "BSD-3-CLAUSE" => include_str!("licenses/BSD-3-Clause.txt"),
        "ISC" => include_str!("licenses/ISC.txt"),
        "ZLIB" => include_str!("licenses/Zlib.txt"),
        "UNLICENSE" => include_str!("licenses/Unlicense.txt"),
        "BSL-1.0" => include_str!("licenses/BSL-1.0.txt"),
        "MPL-2.0" => include_str!("licenses/MPL-2.0.txt"),
        "EPL-2.0" => include_str!("licenses/EPL-2.0.txt"),
        "CC0-1.0" => include_str!("licenses/CC0-1.0.txt"),
        "GPL-2.0-ONLY" => include_str!("licenses/GPL-2.0-only.txt"),
        "GPL-3.0-ONLY" => include_str!("licenses/GPL-3.0-only.txt"),
        "LGPL-2.1-ONLY" => include_str!("licenses/LGPL-2.1-only.txt"),
        "LGPL-3.0-ONLY" => include_str!("licenses/LGPL-3.0-only.txt"),
        "AGPL-3.0-ONLY" => include_str!("licenses/AGPL-3.0-only.txt"),
        _ => return None,
    })
}

/// The full texts of every license in the SPDX `expression`, or `None`
/// when none of them is a standard license cargo-bundle ships.
///
/// A dual-licensed package (`MIT OR Apache-2.0`) gets both texts: the
/// licensee must be able to choose, so both sets of terms have to be on
/// screen.  Repeats are collapsed and `AND`/`OR`/`WITH`/parentheses are
/// understood well enough to pick the identifiers out of a valid
/// expression; a `LicenseRef-...` reference simply contributes no text.
pub fn expand_expression(expression: &str) -> Option<String> {
    let mut texts = Vec::<&'static str>::new();
    let mut expect_exception = false;
    for token in expression.split_whitespace() {
        let token = token.trim_matches(['(', ')']);
        if token.is_empty() {
            continue;
        }
        if expect_exception {
            // A `WITH <exception>` refines a license; the exception's own
            // terms (all permissive) are not a separate license to show.
            expect_exception = false;
            continue;
        }
        if token.eq_ignore_ascii_case("WITH") {
            expect_exception = true;
            continue;
        }
        if matches!(token.to_ascii_uppercase().as_str(), "AND" | "OR" | "WITH") {
            continue;
        }
        if let Some(text) = standard_license_text(token)
            && !texts.contains(&text)
        {
            texts.push(text);
        }
    }
    if texts.is_empty() {
        return None;
    }
    Some(
        texts
            .join(&format!("\n\n{}\n\n", "-".repeat(72)))
            .to_string(),
    )
}

/// The uppercase form of a license identifier cargo-bundle can look up:
/// deprecated `GPL-2.0`-style ids and the `+`/`-or-later` "or any later
/// version" notations all name the license document shipped here.
fn normalize(id: &str) -> Option<String> {
    let id = id.trim();
    if id.is_empty() || id.contains(char::is_whitespace) {
        return None;
    }
    let id = id.strip_suffix('+').unwrap_or(id);
    let id = id
        .strip_suffix("-or-later")
        .map(|base| format!("{base}-only"))
        .unwrap_or_else(|| id.to_string());
    let id = id.to_ascii_uppercase();
    if matches!(
        id.as_str(),
        "GPL-2.0" | "GPL-3.0" | "LGPL-2.1" | "LGPL-3.0" | "AGPL-3.0"
    ) {
        return Some(format!("{id}-ONLY"));
    }
    Some(id)
}

#[cfg(test)]
mod tests {
    use super::{expand_expression, standard_license_text};

    #[test]
    fn shipped_standard_licenses_resolve() {
        for (id, marker) in [
            ("MIT", "MIT License"),
            ("Apache-2.0", "Apache License"),
            ("BSD-3-Clause", "Redistribution and use"),
            ("MPL-2.0", "Mozilla Public License"),
            ("GPL-3.0-only", "GNU GENERAL PUBLIC LICENSE"),
        ] {
            let text = standard_license_text(id).unwrap_or_else(|| panic!("{id} missing"));
            assert!(text.contains(marker), "{id} text lacks {marker:?}");
        }
        assert!(standard_license_text("LicenseRef-Acme").is_none());
    }

    #[test]
    fn deprecated_spellings_and_case_name_the_same_license() {
        assert_eq!(
            standard_license_text("gpl-2.0"),
            standard_license_text("GPL-2.0-only")
        );
        assert_eq!(standard_license_text("MIT+"), standard_license_text("mit"));
        assert_eq!(
            standard_license_text("GPL-3.0-or-later"),
            standard_license_text("GPL-3.0-only")
        );
    }

    #[test]
    fn a_dual_license_includes_every_alternative() {
        let expanded = expand_expression("MIT OR Apache-2.0").expect("both are standard");
        assert!(expanded.contains("MIT License"), "{expanded}");
        assert!(expanded.contains("Apache License"), "{expanded}");
        assert!(
            !expanded.contains("MIT OR Apache-2.0"),
            "the raw expression must be replaced by the texts: {expanded}"
        );
        // The two texts are separate documents, not one run-on paragraph.
        assert!(expanded.contains(&"-".repeat(72)), "{expanded}");
    }

    #[test]
    fn groupings_repeats_and_exceptions_are_understood() {
        let grouped = expand_expression("(MIT OR Apache-2.0) AND BSD-3-Clause")
            .expect("every id is standard");
        assert!(grouped.contains("MIT License"));
        assert!(grouped.contains("Apache License"));
        assert!(grouped.contains("Redistribution and use"));

        let repeated = expand_expression("MIT AND MIT").expect("MIT is standard");
        assert_eq!(repeated.matches("MIT License").count(), 1);

        let with_exception = expand_expression("GPL-2.0-only WITH Classpath-exception-2.0")
            .expect("GPL-2.0-only is standard");
        assert!(with_exception.contains("GNU GENERAL PUBLIC LICENSE"));
    }

    #[test]
    fn expressions_without_a_shipped_text_fall_back_to_the_raw_expression() {
        assert!(expand_expression("LicenseRef-Proprietary").is_none());
        assert!(expand_expression("").is_none());
        assert!(expand_expression("(  )").is_none());
    }
}
