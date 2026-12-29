//! The license text the Windows Installer dialogs show, and the RTF framing
//! both MSI backends wrap it in.
//!
//! The dialog word-wraps the text itself, so the hard wraps of the source
//! documents must not survive: a newline *inside* a paragraph is a line
//! break of the width the source was written at, not a paragraph break, and
//! only a blank line ends a paragraph.  Keeping it would make the text wrap
//! twice — once at the source's width and once in the dialog, at the wrong
//! places.

use super::settings::Settings;

/// The terms for the license dialog: the license text the manifest
/// declares.
///
/// Fails when the manifest sets neither `license` nor `license-file`: the
/// dialog must show the terms the package actually grants, and inventing a
/// notice (the old fallback claimed the software "is licensed under the MIT
/// License") misstates them instead.
pub fn dialog_text(settings: &Settings) -> crate::Result<String> {
    settings.license_content().ok_or_else(|| {
        anyhow::anyhow!(
            "Package '{}' declares no license; set `license` or `license-file` in Cargo.toml \
             to generate an installer with a license page",
            settings.package_name(),
        )
    })
}

/// The license text as paragraphs: a blank line separates them, while the
/// line breaks *within* a paragraph are dropped so the dialog's own word
/// wrapping decides where lines end.
///
/// Indentation and runs of whitespace are padding of the source layout, so
/// they collapse into the single space the words are joined with.
pub fn paragraphs(text: &str) -> Vec<String> {
    let mut paragraphs = Vec::new();
    let mut current = String::new();
    for line in text.lines() {
        let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if line.is_empty() {
            if !current.is_empty() {
                paragraphs.push(std::mem::take(&mut current));
            }
        } else {
            if !current.is_empty() {
                current.push(' ');
            }
            current.push_str(&line);
        }
    }
    if !current.is_empty() {
        paragraphs.push(current);
    }
    paragraphs
}

/// The re-flowed paragraphs, escaped for RTF and separated by `\par`.
pub fn rtf_body(text: &str) -> String {
    paragraphs(text)
        .iter()
        .map(|paragraph| escape(paragraph))
        .collect::<Vec<_>>()
        .join("\\par\n")
}

/// Escapes the characters that would otherwise end up as RTF markup.
fn escape(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('{', "\\{")
        .replace('}', "\\}")
}

#[cfg(test)]
mod tests {
    use super::{paragraphs, rtf_body};

    #[test]
    fn line_breaks_inside_a_paragraph_are_dropped() {
        let text = "Permission is hereby granted,\nfree of charge, to any person\nobtaining a copy of this software.\n\nThe second paragraph\nwraps as well.";
        assert_eq!(
            paragraphs(text),
            vec![
                "Permission is hereby granted, free of charge, to any person obtaining a copy of this software.",
                "The second paragraph wraps as well."
            ]
        );
    }

    #[test]
    fn indentation_is_padding_not_text() {
        assert_eq!(
            paragraphs("  Copyright (c) 2025\n\tAda Lovelace\n\n     Analytical Engine"),
            vec!["Copyright (c) 2025 Ada Lovelace", "Analytical Engine"]
        );
        // Empty lines of every shape end the paragraph, never the sentence.
        assert_eq!(
            paragraphs("one\r\ntwo\n\n\nthree"),
            vec!["one two", "three"]
        );
    }

    #[test]
    fn rtf_separates_paragraphs_and_escapes_markup() {
        let body = rtf_body("a {b} \\ c\nsecond line\n\nnext");
        assert_eq!(body, "a \\{b\\} \\\\ c second line\\par\nnext");
        // The dialog word-wraps; a `\line` would hard-break it instead.
        assert!(!body.contains("\\line"), "{body}");
    }
}
