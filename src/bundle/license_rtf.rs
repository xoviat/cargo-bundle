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

/// Shown when neither the manifest's `license`/`license-file` nor a license
/// file in the working directory supplies terms.
const FALLBACK_TEXT: &str = "This software is licensed under the MIT License.";

/// The terms for the license dialog: what the manifest declares, else the
/// project's own license file, else [`FALLBACK_TEXT`].
pub fn dialog_text(settings: &Settings) -> String {
    settings
        .license_content()
        .or_else(find_default_license)
        .unwrap_or_else(|| FALLBACK_TEXT.to_string())
}

/// The project's own license file, looked up in the working directory.
fn find_default_license() -> Option<String> {
    [
        "License_MIT.md",
        "License_Apache.md",
        "LICENSE",
        "LICENSE_MIT",
        "LICENSE_APACHE",
        "LICENSE.txt",
        "LICENSE-MIT",
        "LICENSE-APACHE",
        "COPYING",
    ]
    .iter()
    .find_map(|filename| std::fs::read_to_string(filename).ok())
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
