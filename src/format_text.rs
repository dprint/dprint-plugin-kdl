use std::borrow::Cow;
use std::path::Path;

use dprint_core::configuration::resolve_new_line_kind;
use kdl::FormatConfig;

use crate::configuration::Configuration;
use crate::configuration::KdlVersion;

/// Error that occurred while formatting KDL text.
#[derive(Debug, thiserror::Error)]
pub enum FormatError {
  /// The version marker at the top of the file is for a version that isn't supported.
  #[error("Unsupported KDL version '{0}' in version marker. Supported versions are '1' and '2'.")]
  UnsupportedVersionMarker(String),
  // the parse errors aren't sources, since dprint adds the message of each source
  // to the error's own, which already describes them
  /// The text could not be parsed as KDL v2.
  #[error("{}", ParseErrorMessage::V2(.0))]
  Kdl(kdl::KdlError),
  /// The text could not be parsed as KDL v1.
  #[error("{}", ParseErrorMessage::V1(.0))]
  KdlV1(kdl_v1::KdlError),
}

pub fn format_text(_file_path: &Path, input_text: &str, config: &Configuration) -> Result<Option<String>, FormatError> {
  let kdl_version = detect_version_marker(input_text)?.unwrap_or(config.kdl_version);
  let new_line = resolve_new_line_kind(input_text, config.new_line_kind);
  // kdl-rs writes its own newlines as line feeds, so give it line feeds only
  // and apply the newline kind afterwards
  let text = if input_text.contains('\r') {
    Cow::Owned(input_text.replace("\r\n", "\n"))
  } else {
    Cow::Borrowed(input_text)
  };
  let formatted = match kdl_version {
    KdlVersion::V1 => {
      // kdl-rs 4.x always indents with four spaces
      let mut doc = text.parse::<kdl_v1::KdlDocument>().map_err(FormatError::KdlV1)?;
      doc.fmt();
      doc.to_string()
    }
    KdlVersion::V2 => {
      let mut doc = text.parse::<kdl::KdlDocument>().map_err(FormatError::Kdl)?;
      let indent = build_indent(config);
      doc.autoformat_config(&FormatConfig::builder().indent(&indent).build());
      doc.to_string()
    }
  };
  // compare before converting the newlines so that unchanged text isn't copied
  Ok(if input_text.split(new_line).eq(formatted.split('\n')) {
    None
  } else if new_line == "\n" {
    Some(formatted)
  } else {
    Some(formatted.replace('\n', new_line))
  })
}

fn build_indent(config: &Configuration) -> Cow<'static, str> {
  const SPACES: &str = "                ";
  if config.use_tabs {
    Cow::Borrowed("\t")
  } else {
    match SPACES.get(..config.indent_width as usize) {
      Some(spaces) => Cow::Borrowed(spaces),
      None => Cow::Owned(" ".repeat(config.indent_width as usize)),
    }
  }
}

// The version marker detection logic is inspired by `kdl-rs` (src/document.rs).
// Copyright 2020 Kat Marchán (Apache-2.0)
// https://github.com/kdl-org/kdl-rs/blob/v6.7.1/src/document.rs
//
// In KDL specification, the optional version marker must appear at the very start
// of the document (after an optional BOM): `/- kdl-version <1|2>`
// https://kdl.dev/spec#compatibility
//
// The marker is a slashdashed node, so a comment or the `;` that ends the node can
// follow the version. The spec's grammar doesn't make that a marker, but ignoring it
// would format the file with `kdlVersion`, which can turn a v1 file into one that v1
// parsers reject (ex. v2 removes the quotes of `key="value"`).
//
// For the same reason, blank lines can come before the marker. Formatting removes
// them, so the marker would only count from the next format on, after the file was
// formatted with `kdlVersion`. kdl-rs also writes a line break after a byte order mark
// that's before the marker, which would stop the marker counting on the next format.
fn detect_version_marker(text: &str) -> Result<Option<KdlVersion>, FormatError> {
  let input = text.strip_prefix('\u{FEFF}').unwrap_or(text);
  let Some(first_line) = input.lines().find(|line| !line.trim().is_empty()) else {
    return Ok(None);
  };
  let trimmed = first_line.trim_start();
  let Some(rest) = trimmed.strip_prefix("/-") else {
    return Ok(None);
  };
  let rest = rest.trim_start();
  let Some(rest) = rest.strip_prefix("kdl-version") else {
    return Ok(None);
  };
  let rest_trimmed = rest.trim_start();
  // a comment or a slashdash before the version could hide it, so it's an error like
  // a version that isn't supported (a comment can come right after the node name)
  if rest_trimmed.starts_with("/*") || rest_trimmed.starts_with("/-") {
    return Err(FormatError::UnsupportedVersionMarker(
      rest_trimmed.trim_end().to_string(),
    ));
  }
  if rest.len() == rest_trimmed.len() {
    return Ok(None);
  }
  // a version has no `;` or `/`, so the first one ends the node or starts a comment
  let version_end = rest_trimmed.find([';', '/']).unwrap_or(rest_trimmed.len());
  match rest_trimmed[..version_end].trim_end() {
    // without a version it's a regular slashdashed node
    "" => Ok(None),
    "1" => Ok(Some(KdlVersion::V1)),
    "2" => Ok(Some(KdlVersion::V2)),
    version => Err(FormatError::UnsupportedVersionMarker(version.to_string())),
  }
}

/// The most problems a parse error shows, which is how many diagnostics Biome's
/// CLI shows. A v1 file parsed as v2 can have one for every value.
const MAX_PROBLEMS: usize = 20;

/// The message of a parse error, which says what's wrong and where, since the
/// errors' own messages don't say where (and kdl-rs's only says "Failed to parse
/// KDL document").
enum ParseErrorMessage<'a> {
  V1(&'a kdl_v1::KdlError),
  V2(&'a kdl::KdlError),
}

impl std::fmt::Display for ParseErrorMessage<'_> {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    match self {
      ParseErrorMessage::V1(err) => {
        f.write_str("Failed to parse the file as KDL v1.")?;
        let position = LineStarts::new(&err.input).position(&err.input, err.span.offset());
        write_problem(f, position, &err.kind, err.label, err.help)
      }
      ParseErrorMessage::V2(err) => {
        f.write_str("Failed to parse the file as KDL v2.")?;
        let line_starts = LineStarts::new(&err.input);
        for diagnostic in err.diagnostics.iter().take(MAX_PROBLEMS) {
          let offset = problem_offset(diagnostic);
          // the same message as the diagnostic's `Display`
          let problem = diagnostic.message.as_deref().unwrap_or("Unexpected error");
          write_problem(
            f,
            line_starts.position(&err.input, offset),
            &problem,
            diagnostic.label.as_deref(),
            diagnostic.help.as_deref(),
          )?;
        }
        let not_shown = err.diagnostics.len().saturating_sub(MAX_PROBLEMS);
        if not_shown > 0 {
          write!(f, "\nDiagnostics not shown: {not_shown}.")?;
        }
        Ok(())
      }
    }
  }
}

/// The labels of the problems kdl-rs only recovers from at the end of the file,
/// so their span is from the start of the file to where the problem is.
const LABELS_OF_PROBLEMS_SPANNED_FROM_START: [&str; 2] = ["not property value", "not closing of multi-line comment"];

/// Gets where the problem of a kdl-rs diagnostic is: where its span starts, or
/// where it ends for one of [`LABELS_OF_PROBLEMS_SPANNED_FROM_START`].
fn problem_offset(diagnostic: &kdl::KdlDiagnostic) -> usize {
  let span_start = diagnostic.span.offset();
  let is_spanned_from_start = span_start == 0
    && diagnostic
      .label
      .as_deref()
      .is_some_and(|label| LABELS_OF_PROBLEMS_SPANNED_FROM_START.contains(&label));
  if is_spanned_from_start {
    span_start + diagnostic.span.len()
  } else {
    span_start
  }
}

/// Writes a line with the problem, then where it is in the text and how to fix it.
fn write_problem(
  f: &mut std::fmt::Formatter<'_>,
  (line, column): (usize, usize),
  problem: &dyn std::fmt::Display,
  label: Option<&str>,
  help: Option<&str>,
) -> std::fmt::Result {
  write!(f, "\n{problem}\n  at line {line}, column {column}")?;
  if let Some(label) = label {
    write!(f, ": {label}")?;
  }
  if let Some(help) = help {
    f.write_str("\n  help: ")?;
    // the lines after the first one line up with it
    for (index, help_line) in help.split('\n').enumerate() {
      if index > 0 {
        f.write_str("\n        ")?;
      }
      f.write_str(help_line)?;
    }
  }
  Ok(())
}

/// Where each line of a text starts, to find the positions of offsets in it
/// without going over the text again for each one.
struct LineStarts(Vec<usize>);

impl LineStarts {
  /// Finds the lines of the text kdl-rs parsed, which end at the line breaks an
  /// editor shows: a `\n` or a `\r`. The file's `\r\n`s are already `\n`s, so a
  /// `\r` is a line break on its own, even before a `\n`.
  fn new(text: &str) -> Self {
    let line_starts = text.match_indices(['\n', '\r']).map(|(index, _)| index + 1);
    Self(std::iter::once(0).chain(line_starts).collect())
  }

  /// Gets the one-based line and column of a byte offset in the text, where the
  /// column counts characters.
  fn position(&self, text: &str, offset: usize) -> (usize, usize) {
    let mut offset = offset.min(text.len());
    while !text.is_char_boundary(offset) {
      offset -= 1;
    }
    // the first line starts at 0, so this is at least 1
    let line = self.0.partition_point(|line_start| *line_start <= offset);
    let column = text[self.0[line - 1]..offset].chars().count() + 1;
    (line, column)
  }
}

#[cfg(test)]
mod test {
  use super::*;

  #[test]
  fn gets_positions() {
    let position = |text: &str, offset: usize| LineStarts::new(text).position(text, offset);
    assert_eq!(position("ab\ncd", 0), (1, 1));
    assert_eq!(position("ab\ncd", 3), (2, 1));
    // the column counts characters
    assert_eq!(position("é\néa", 5), (2, 2));
    // an offset inside a character is the character's
    assert_eq!(position("aé", 2), (1, 2));
    // an offset past the end is the end
    assert_eq!(position("ab\ncd", 99), (2, 3));
    // a `\r` ends a line, even before a `\n`, since the `\r\n`s of the file are
    // `\n`s by then (a `\r\r\n` is `\r\n`)
    assert_eq!(position("a\rb", 2), (2, 1));
    assert_eq!(position("a\r\nb", 3), (3, 1));
  }

  #[test]
  fn gets_problem_offsets() {
    let offset = |text: &str| problem_offset(&text.parse::<kdl::KdlDocument>().unwrap_err().diagnostics[0]);
    // the span of these is from the start of the file to the problem
    assert_eq!(offset("a 1\nb x=\n"), 8);
    assert_eq!(offset("node key=(type)\n"), 15);
    assert_eq!(offset("a 1\n/* x\n"), 9);
    // the others start at the problem
    assert_eq!(offset("a 1\nb x=(t\n"), 9);
    assert_eq!(offset("\"\"\"\nfoo\n"), 0);
    assert_eq!(offset("a 1\nb 1.\n"), 6);
  }

  #[test]
  fn finds_problems_spanned_from_start_by_their_labels() {
    // when kdl-rs changes these labels, so must the plugin
    for (text, label) in [
      ("a 1\nb x=\n", "not property value"),
      ("a 1\n/* x\n", "not closing of multi-line comment"),
    ] {
      let err = text.parse::<kdl::KdlDocument>().unwrap_err();
      assert_eq!(err.diagnostics[0].label.as_deref(), Some(label), "{text:?}");
      assert_eq!(err.diagnostics[0].span.offset(), 0, "{text:?}");
      assert!(LABELS_OF_PROBLEMS_SPANNED_FROM_START.contains(&label));
    }
  }

  #[test]
  fn detects_version_marker() {
    assert_eq!(detect_version_marker("/- kdl-version 1").unwrap(), Some(KdlVersion::V1));
    assert_eq!(detect_version_marker("/- kdl-version 2").unwrap(), Some(KdlVersion::V2));
    assert_eq!(detect_version_marker("/-kdl-version 1").unwrap(), Some(KdlVersion::V1));
    assert_eq!(
      detect_version_marker("  /-   kdl-version   2  \nnode").unwrap(),
      Some(KdlVersion::V2)
    );
    assert_eq!(
      detect_version_marker("\u{FEFF}/- kdl-version 1\n").unwrap(),
      Some(KdlVersion::V1)
    );
    // formatting removes the blank lines before it
    assert_eq!(
      detect_version_marker("\n/- kdl-version 1").unwrap(),
      Some(KdlVersion::V1)
    );
    assert_eq!(
      detect_version_marker("  \n\t\n/- kdl-version 2\nnode").unwrap(),
      Some(KdlVersion::V2)
    );

    // a comment, or the `;` that ends the node, can follow the version
    assert_eq!(
      detect_version_marker("/- kdl-version 2 // comment\nnode").unwrap(),
      Some(KdlVersion::V2)
    );
    assert_eq!(
      detect_version_marker("/- kdl-version 1/* comment */").unwrap(),
      Some(KdlVersion::V1)
    );
    assert_eq!(
      detect_version_marker("/- kdl-version 2;").unwrap(),
      Some(KdlVersion::V2)
    );
    assert_eq!(
      detect_version_marker("/- kdl-version 1 ; // comment").unwrap(),
      Some(KdlVersion::V1)
    );

    // invalid or missing version markers (ignored as regular text)
    assert_eq!(detect_version_marker("/- kdl-version // comment").unwrap(), None);
    assert_eq!(detect_version_marker("/- kdl-version  ").unwrap(), None);
    assert_eq!(detect_version_marker("/- kdl-version1").unwrap(), None);
    assert_eq!(detect_version_marker("node 1").unwrap(), None);
    assert_eq!(detect_version_marker("// comment\n/- kdl-version 1").unwrap(), None);
    assert_eq!(detect_version_marker("\n\n").unwrap(), None);
    // only blank lines can come before the marker
    assert_eq!(detect_version_marker("\n// comment\n/- kdl-version 1").unwrap(), None);
    assert_eq!(detect_version_marker("// regular comment").unwrap(), None);
    assert_eq!(detect_version_marker("/* regular block comment */").unwrap(), None);
    assert_eq!(detect_version_marker("/- other_node 1 2").unwrap(), None);

    // unsupported version markers are an error
    assert_eq!(
      detect_version_marker("/- kdl-version 3").unwrap_err().to_string(),
      "Unsupported KDL version '3' in version marker. Supported versions are '1' and '2'."
    );
    assert_eq!(
      detect_version_marker("/- kdl-version foo").unwrap_err().to_string(),
      "Unsupported KDL version 'foo' in version marker. Supported versions are '1' and '2'."
    );
    assert_eq!(
      detect_version_marker("/- kdl-version 3 // comment")
        .unwrap_err()
        .to_string(),
      "Unsupported KDL version '3' in version marker. Supported versions are '1' and '2'."
    );
    // a comment or a slashdash before the version could hide it
    assert_eq!(
      detect_version_marker("/- kdl-version /* comment */ 1")
        .unwrap_err()
        .to_string(),
      "Unsupported KDL version '/* comment */ 1' in version marker. Supported versions are '1' and '2'."
    );
    assert_eq!(
      detect_version_marker("/- kdl-version/* comment */ 1")
        .unwrap_err()
        .to_string(),
      "Unsupported KDL version '/* comment */ 1' in version marker. Supported versions are '1' and '2'."
    );
    assert_eq!(
      detect_version_marker("/- kdl-version /- 2 1").unwrap_err().to_string(),
      "Unsupported KDL version '/- 2 1' in version marker. Supported versions are '1' and '2'."
    );
  }
}
