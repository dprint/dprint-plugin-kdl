use std::borrow::Cow;
use std::fmt::Write;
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
  #[error("{}", describe_kdl_error(.0))]
  Kdl(kdl::KdlError),
  /// The text could not be parsed as KDL v1.
  #[error("{}", describe_kdl_v1_error(.0))]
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

/// Describes each problem kdl-rs found and where, since the error's own message
/// is only "Failed to parse KDL document".
fn describe_kdl_error(err: &kdl::KdlError) -> String {
  let mut message = String::from("Failed to parse the file as KDL v2.");
  for diagnostic in &err.diagnostics {
    // the same message as the diagnostic's `Display`
    let problem = diagnostic.message.as_deref().unwrap_or("Unexpected error");
    write_problem(
      &mut message,
      &err.input,
      diagnostic.span.offset(),
      &problem,
      diagnostic.label.as_deref(),
      diagnostic.help.as_deref(),
    );
  }
  message
}

/// Describes the problem kdl-rs 4.x found and where, since the error's own
/// message doesn't say where it is.
fn describe_kdl_v1_error(err: &kdl_v1::KdlError) -> String {
  let mut message = String::from("Failed to parse the file as KDL v1.");
  write_problem(
    &mut message,
    &err.input,
    err.span.offset(),
    &err.kind,
    err.label,
    err.help,
  );
  message
}

/// Writes a line with the problem, then where it is in the text and how to fix it.
fn write_problem(
  message: &mut String,
  text: &str,
  offset: usize,
  problem: &dyn std::fmt::Display,
  label: Option<&str>,
  help: Option<&str>,
) {
  let (line, column) = line_and_column(text, offset);
  write!(message, "\n{problem}\n  at line {line}, column {column}").unwrap();
  if let Some(label) = label {
    write!(message, ": {label}").unwrap();
  }
  if let Some(help) = help {
    write!(message, "\n  help: {help}").unwrap();
  }
}

/// Gets the one-based line and column of a byte offset in the text.
fn line_and_column(text: &str, offset: usize) -> (usize, usize) {
  let mut offset = offset.min(text.len());
  while !text.is_char_boundary(offset) {
    offset -= 1;
  }
  let text_before = &text[..offset];
  let line_start = text_before.rfind('\n').map(|index| index + 1).unwrap_or(0);
  let line = text_before.matches('\n').count() + 1;
  let column = text_before[line_start..].chars().count() + 1;
  (line, column)
}

#[cfg(test)]
mod test {
  use super::*;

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
