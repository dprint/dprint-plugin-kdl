extern crate dprint_development;
extern crate dprint_plugin_kdl;

use std::path::PathBuf;
use std::sync::Arc;

use dprint_core::configuration::*;
use dprint_development::*;
use dprint_plugin_kdl::configuration::Configuration;
use dprint_plugin_kdl::configuration::KdlVersion;
use dprint_plugin_kdl::configuration::resolve_config;
use dprint_plugin_kdl::*;

#[test]
fn test_specs() {
  let global_config = GlobalConfiguration::default();

  run_specs(
    &PathBuf::from("./tests/specs"),
    &ParseSpecOptions {
      default_file_name: "file.kdl",
    },
    &RunSpecsOptions {
      fix_failures: false,
      format_twice: true,
    },
    {
      let global_config = global_config.clone();
      Arc::new(move |file_path, file_text, _range, spec_config| {
        let spec_config: ConfigKeyMap = serde_json::from_value(spec_config.clone().into()).unwrap();
        let config_result = resolve_config(spec_config, &global_config);
        ensure_no_diagnostics(&config_result.diagnostics);

        format_text(file_path, file_text, &config_result.config).map_err(|err| err.into())
      })
    },
    Arc::new(move |_file_path, _file_text, _spec_config| panic!("Plugin does not support dprint-core tracing.")),
  )
}

#[test]
fn should_have_schema_defaults_matching_resolved_config() {
  let schema: serde_json::Value = serde_json::from_str(include_str!("../deployment/schema.json")).unwrap();
  let properties = schema["properties"].as_object().unwrap();
  let config = serde_json::to_value(default_config()).unwrap();
  let config = config.as_object().unwrap();
  assert_eq!(properties.len(), config.len());
  for (key, value) in config {
    assert_eq!(&properties[key]["default"], value, "default of {key}");
  }
}

#[test]
fn should_resolve_kdl_version() {
  for (value, expected) in [("v1", KdlVersion::V1), ("v2", KdlVersion::V2)] {
    let mut config = ConfigKeyMap::new();
    config.insert("kdlVersion".to_string(), ConfigKeyValue::String(value.to_string()));
    let result = resolve_config(config, &GlobalConfiguration::default());
    assert!(result.diagnostics.is_empty());
    assert_eq!(result.config.kdl_version, expected);
  }

  let mut config = ConfigKeyMap::new();
  config.insert("kdlVersion".to_string(), ConfigKeyValue::String("v3".to_string()));
  let result = resolve_config(config, &GlobalConfiguration::default());
  assert_eq!(result.diagnostics.len(), 1);
  assert_eq!(result.diagnostics[0].property_name, "kdlVersion");
}

#[test]
fn should_fail_on_v1_syntax_when_formatting_as_v2() {
  // boolean values without the `#` prefix are only valid in KDL v1.
  // See https://github.com/kachick/dprint-plugin-kdl/issues/225
  let file_path = PathBuf::from("./config.kdl");
  assert!(format_text(&file_path, "simplified_ui true\n", &default_config()).is_err());
  let v1_config = Configuration {
    kdl_version: KdlVersion::V1,
    ..default_config()
  };
  assert!(format_text(&file_path, "simplified_ui true\n", &v1_config).is_ok());
}

#[test]
fn should_read_a_version_marker_after_a_byte_order_mark_when_formatting_again() {
  // kdl-rs writes a line break after the byte order mark, before the marker
  let v1_config = Configuration {
    kdl_version: KdlVersion::V1,
    ..default_config()
  };
  let file_path = PathBuf::from("./file.kdl");
  let text = "\u{feff}/- kdl-version 2\nnode key=value\n";
  let formatted = format_text(&file_path, text, &v1_config)
    .unwrap()
    .unwrap_or_else(|| text.to_string());
  assert_eq!(format_text(&file_path, &formatted, &v1_config).unwrap(), None);
}

#[test]
fn should_describe_parse_errors() {
  let file_path = PathBuf::from("./file.kdl");
  let err = format_text(&file_path, "a {\n  b 1\n  c \"x\n}\n", &default_config()).unwrap_err();
  assert_eq!(
    err.to_string(),
    concat!(
      "Failed to parse the file as KDL v2.\n",
      "Unexpected newline in single-line quoted string\n",
      "  at line 3, column 5: not quoted string\n",
      "  help: You can make a string multi-line by wrapping it in '\"\"\"', with a newline immediately after the opening quotes."
    )
  );
  // dprint adds the message of each source to the error's own
  assert!(std::error::Error::source(&err).is_none());

  // the column counts characters, and the lines of a CRLF file are the same
  let err = format_text(&file_path, "a 1\r\nb \"é\" 1.\r\n", &default_config()).unwrap_err();
  assert_eq!(
    err.to_string(),
    concat!(
      "Failed to parse the file as KDL v2.\n",
      "Non-digit character found after the '.' of a float\n",
      "  at line 2, column 7: not float"
    )
  );
  // a `\r` on its own ends a line too, even before a `\r\n`
  let err = format_text(&file_path, "a 1\r\r\nb \"\u{e9}\" 1.\r\n", &default_config()).unwrap_err();
  assert_eq!(
    err.to_string(),
    concat!(
      "Failed to parse the file as KDL v2.\n",
      "Non-digit character found after the '.' of a float\n",
      "  at line 3, column 7: not float"
    )
  );
  // a problem in a string at the start of the file is at its start
  let err = format_text(&file_path, "\"\"\"\nfoo\n", &default_config()).unwrap_err();
  assert!(
    err.to_string().starts_with(concat!(
      "Failed to parse the file as KDL v2.\n",
      "Expected quoted string\n",
      "  at line 1, column 1: not quoted string\n"
    )),
    "{err}"
  );

  // each problem is described
  let err = format_text(&file_path, "a {\n", &default_config()).unwrap_err();
  assert_eq!(
    err.to_string(),
    concat!(
      "Failed to parse the file as KDL v2.\n",
      "No closing '}' for child block\n",
      "  at line 1, column 3: not closed\n",
      "Closing '}' was not found after nodes\n",
      "  at line 1, column 4: not closed"
    )
  );

  let v1_config = Configuration {
    kdl_version: KdlVersion::V1,
    ..default_config()
  };
  let err = format_text(&file_path, "a\nnode b=c\n", &v1_config).unwrap_err();
  assert_eq!(
    err.to_string(),
    concat!(
      "Failed to parse the file as KDL v1.\n",
      "Expected property value.\n",
      "  at line 2, column 8: invalid value\n",
      "  help: Please refer to https://github.com/kdl-org/kdl/blob/main/SPEC.md#value for valid KDL value syntaxes."
    )
  );
  assert!(std::error::Error::source(&err).is_none());

  // the lines of the help after the first one line up with it
  let err = format_text(&file_path, "a 1\nb r#\"x\n", &v1_config).unwrap_err();
  assert_eq!(
    err.to_string(),
    concat!(
      "Failed to parse the file as KDL v1.\n",
      "Expected a valid node entry.\n",
      "  at line 2, column 3: plain identifiers can't be used here\n",
      "  help: If this was supposed to be a string, wrap it in quotes.\n",
      "        If this was supposed to be a new node, terminate the previous node with `;` or a newline."
    )
  );
}

#[test]
fn should_describe_where_invalid_property_values_are() {
  // kdl-rs's span for these is from the start of the file to where the problem is
  let file_path = PathBuf::from("./file.kdl");
  for (text, problem) in [
    (
      "node key1=1 key2=2 key3=\n",
      "Expected property value\n  at line 1, column 25: not property value",
    ),
    // kdl-rs's own test cases
    (
      "node key=(type)\n",
      "Expected property value\n  at line 1, column 16: not property value",
    ),
    (
      "node key = /-val etc\n",
      "Expected property value\n  at line 1, column 12: not property value",
    ),
    (
      "node key=(ty)/-val other-arg\n",
      "Expected property value\n  at line 1, column 14: not property value",
    ),
    (
      "a {\n  c 1\n  b x=\n}\n",
      "Expected property value\n  at line 3, column 7: not property value",
    ),
    (
      "a {\n  c 1\n  b x=1.\n}\n",
      "Non-digit character found after the '.' of a float\n  at line 3, column 9: not property value",
    ),
    (
      "a 1\nb 2\nb y=#nope\n",
      concat!(
        "Expected property value\n  at line 3, column 6: not property value\n",
        "  help: Available keywords in KDL are '#true', '#false', '#null', '#nan', '#inf', and '#-inf'; they are case-sensitive."
      ),
    ),
  ] {
    let err = format_text(&file_path, text, &default_config()).unwrap_err();
    assert_eq!(
      err.to_string(),
      format!("Failed to parse the file as KDL v2.\n{problem}"),
      "{text:?}"
    );
  }
}

#[test]
fn should_describe_up_to_20_parse_errors() {
  // a v1 file parsed as v2 has a problem for every `true`
  let text = "simplified_ui true\n".repeat(25);
  let err = format_text(&PathBuf::from("./file.kdl"), &text, &default_config()).unwrap_err();
  let message = err.to_string();
  assert_eq!(message.matches("\nExpected identifier string\n").count(), 20);
  let diagnostics = text.parse::<kdl::KdlDocument>().unwrap_err().diagnostics;
  let expected_end = format!("\nDiagnostics not shown: {}.", diagnostics.len() - 20);
  assert!(message.ends_with(&expected_end), "{message}");
}

#[test]
fn should_fail_on_unsupported_version_marker() {
  let err = format_text(
    &PathBuf::from("./file.kdl"),
    "/- kdl-version 3\nnode \"foo\"\n",
    &default_config(),
  )
  .unwrap_err();
  assert_eq!(
    err.to_string(),
    "Unsupported KDL version '3' in version marker. Supported versions are '1' and '2'."
  );
}

#[test]
fn should_use_global_config() {
  let global_config = GlobalConfiguration {
    indent_width: Some(2),
    use_tabs: Some(true),
    new_line_kind: Some(NewLineKind::CarriageReturnLineFeed),
    ..Default::default()
  };
  let config = resolve_config(ConfigKeyMap::new(), &global_config).config;
  assert_eq!(config.indent_width, 2);
  assert!(config.use_tabs);
  assert_eq!(config.new_line_kind, NewLineKind::CarriageReturnLineFeed);
}

#[test]
fn should_apply_new_line_kind() {
  let file_path = PathBuf::from("./file.kdl");
  for kdl_version in [KdlVersion::V1, KdlVersion::V2] {
    let lf_config = Configuration {
      kdl_version,
      new_line_kind: NewLineKind::LineFeed,
      ..default_config()
    };
    let crlf_config = Configuration {
      new_line_kind: NewLineKind::CarriageReturnLineFeed,
      ..lf_config.clone()
    };
    let auto_config = Configuration {
      new_line_kind: NewLineKind::Auto,
      ..lf_config.clone()
    };

    let lf_text = "parent {\n    child 1\n}\n";
    let crlf_text = "parent {\r\n    child 1\r\n}\r\n";
    let unformatted_crlf_text = "parent {\r\nchild   1\r\n}\r\n";

    assert_eq!(
      format_text(&file_path, crlf_text, &lf_config).unwrap().as_deref(),
      Some(lf_text)
    );
    assert_eq!(
      format_text(&file_path, lf_text, &crlf_config).unwrap().as_deref(),
      Some(crlf_text)
    );
    assert_eq!(format_text(&file_path, crlf_text, &crlf_config).unwrap(), None);
    assert_eq!(format_text(&file_path, crlf_text, &auto_config).unwrap(), None);
    assert_eq!(
      format_text(&file_path, unformatted_crlf_text, &auto_config)
        .unwrap()
        .as_deref(),
      Some(crlf_text)
    );
  }
}

fn default_config() -> Configuration {
  resolve_config(Default::default(), &GlobalConfiguration::default()).config
}
