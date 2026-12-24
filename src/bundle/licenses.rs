//! Full texts of the standard licenses that a Cargo `license` expression
//! can name.
//!
//! `Cargo.toml` declares licensing with an SPDX expression such as
//! `MIT OR Apache-2.0`; the installer's license dialog must show the terms
//! the manifest actually grants rather than that bare expression.  The
//! texts below are the SPDX License List documents from `licenses/`, which
//! is what the `license` field is required to reference.
//!
//! Those documents are distributed as templates: their copyright lines and
//! sample notices leave blanks for the licensor.  The blanks are written
//! here in one notation — `<year>`, `<owner>`, `<program>` and
//! `<description>` — so [`fill_placeholders`] can complete them all with a
//! fixed set of substitutions.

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

/// The blanks a shipped license text leaves for the licensor to complete,
/// in the notation every template in `licenses/` uses.
#[derive(Clone, Debug)]
pub struct Placeholders {
    /// `<year>`: the four-digit year the notice is dated with.
    pub year: String,
    /// `<owner>`: the copyright holders — the package's `authors`, else the
    /// `copyright` bundle setting, else the package name.
    pub owner: String,
    /// `<program>`: the program the terms are granted for — the package
    /// name.
    pub program: String,
    /// `<description>`: one line on what the program does — the package's
    /// `description`.
    pub description: String,
}

/// Replaces the `<...>` blanks of the shipped license texts with the
/// [`Placeholders`] taken from `Cargo.toml`.
///
/// The SPDX documents are templates: their copyright lines read
/// `Copyright (c) <year> <owner>` and their sample notices open with
/// `<description>`.  An installer's license dialog must show a finished
/// notice, so the blanks are completed from the manifest instead of being
/// shipped to the user.
///
/// Only the text this module ships is passed in: a project's own
/// `license-file` is never rewritten.  Anything that is not one of the four
/// blanks — a URL, say — is left untouched.
pub fn fill_placeholders(text: &str, values: &Placeholders) -> String {
    text.replace("<year>", &values.year)
        .replace("<owner>", &values.owner)
        .replace("<program>", &values.program)
        .replace("<description>", &values.description)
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
    use super::{Placeholders, expand_expression, fill_placeholders, standard_license_text};

    /// Every text this module ships, so a new template's blanks cannot go
    /// unnoticed.
    const SHIPPED: &[&str] = &[
        "MIT",
        "Apache-2.0",
        "BSD-2-Clause",
        "BSD-3-Clause",
        "ISC",
        "Zlib",
        "Unlicense",
        "BSL-1.0",
        "MPL-2.0",
        "EPL-2.0",
        "CC0-1.0",
        "GPL-2.0-only",
        "GPL-3.0-only",
        "LGPL-2.1-only",
        "LGPL-3.0-only",
        "AGPL-3.0-only",
    ];

    fn values() -> Placeholders {
        Placeholders {
            year: "2025".to_string(),
            owner: "Ada Lovelace".to_string(),
            program: "analytical-engine".to_string(),
            description: "Computes primes".to_string(),
        }
    }

    /// The text inside every `<...>` pair of `text`.
    fn angle_tokens(text: &str) -> Vec<&str> {
        text.split('<')
            .skip(1)
            .filter_map(|rest| Some(&rest[..rest.find('>')?]))
            .collect()
    }

    /// The blanks are standardised so that completing them stays a fixed
    /// set of substitutions: a template re-imported from SPDX in its own
    /// notation (`[yyyy]`, `name of author`, ...) must fail here.
    #[test]
    fn every_blank_in_a_shipped_text_uses_the_standard_notation() {
        for id in SHIPPED {
            let text = standard_license_text(id).unwrap_or_else(|| panic!("{id} missing"));
            for token in angle_tokens(text) {
                let is_url = token.starts_with("http://") || token.starts_with("https://");
                assert!(
                    is_url || matches!(token, "year" | "owner" | "program" | "description"),
                    "{id} holds the non-standard blank <{token}>"
                );
            }
            for legacy in [
                "yyyy",
                "(C) year",
                "name of author",
                "name of copyright owner",
            ] {
                assert!(!text.contains(legacy), "{id} still uses {legacy:?}");
            }
        }
    }

    #[test]
    fn the_blanks_of_every_shipped_license_are_filled() {
        let values = values();
        for id in SHIPPED {
            let text = standard_license_text(id).unwrap_or_else(|| panic!("{id} missing"));
            let filled = fill_placeholders(text, &values);
            for blank in ["<year>", "<owner>", "<program>", "<description>"] {
                assert!(!filled.contains(blank), "{id} still holds {blank:?}");
            }
            for (blank, value) in [
                ("<year>", "2025"),
                ("<owner>", "Ada Lovelace"),
                ("<program>", "analytical-engine"),
                ("<description>", "Computes primes"),
            ] {
                if text.contains(blank) {
                    assert!(filled.contains(value), "{id}: {blank} was not filled");
                }
            }
        }
    }

    #[test]
    fn anything_but_a_blank_is_left_alone() {
        let filled = fill_placeholders(
            "Copyright (c) <year> <owner>\nsee <https://example.com/license> for <unknown> terms",
            &values(),
        );
        assert_eq!(
            filled,
            "Copyright (c) 2025 Ada Lovelace\nsee <https://example.com/license> for <unknown> terms"
        );
    }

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
