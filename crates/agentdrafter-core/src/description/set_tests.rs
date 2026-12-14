//! A drawing set's settings, its rows, and templates filled in from a row;
//! and the schemas of all three, which accept exactly what the readers
//! accept.

use std::path::Path;

use serde_json::{json, Value};

use super::set::{parse_rows, parse_set_settings, Row, ROWS_FILE_KEYS, ROW_KEYS, SETTINGS_KEYS};
use super::set_schema::{rows_schema, set_schema, template_schema};
use super::template::{fill, names};
use super::{parse_block_library, parse_sheet_description};
use crate::error::{Error, ErrorCode};
use crate::model::{Object, Sheet};
use crate::set::{Notice, NoticeCode};
use crate::units::Unit;

/// A made-up block library with a title block of three attributes.
const LIBRARY: &str = "units: mm
blocks:
  TB:
    objects:
      - polyline: {points: [[0, 0, 0], [100, 0, 0], [100, 20, 0], [0, 20, 0]], closed: true}
      - attdef: {tag: TITLE, position: [5, 12, 0], height: 3}
      - attdef: {tag: DWG_NO, position: [5, 4, 0], height: 2.5}
      - attdef: {tag: REV, default: '0', position: [80, 4, 0], height: 2.5}
  NOTES:
    objects:
      - attdef: {tag: NOTE, position: [0, 0, 0], height: 2.5}
      - attdef: {tag: NOTE, position: [0, -5, 0], height: 2.5}
      - attdef: {tag: NOTE, position: [0, -10, 0], height: 2.5}
";

/// A made-up template: a title block and a heading from the row.
const TEMPLATE: &str = "units: mm
block_library: blocks.yaml
objects:
  - polyline: {points: [[0, 0, 0], [420, 0, 0], [420, 297, 0], [0, 297, 0]], closed: true}
  - insert:
      block: TB
      position: [310, 10, 0]
      attributes: {TITLE: {row: TITLE}, DWG_NO: {row: DWG_NO}, REV: B}
  - text: {contents: {row: TITLE}, position: [10, 280, 0], height: 5}
";

fn rows(text: &str) -> Vec<Row> {
    parse_rows(text).unwrap_or_else(|e| panic!("{e}"))
}

fn one_row(values: &str) -> Row {
    let text = format!("rows:\n  - sheet: S-1\n    template: t.yaml\n    values: {values}\n");
    rows(&text).remove(0)
}

/// Fills `template` in from `row` as a sheet of a set in millimetres, with
/// [`LIBRARY`] as its block library.
fn fill_in(template: &str, row: &Row) -> Result<Sheet, Error> {
    fill_noting(template, row, &mut Vec::new())
}

/// As [`fill_in`], adding what the fill notices to `notices`.
fn fill_noting(template: &str, row: &Row, notices: &mut Vec<Notice>) -> Result<Sheet, Error> {
    fill(
        template,
        row,
        Path::new("rows.yaml"),
        Unit::Mm,
        &mut |_| parse_block_library(LIBRARY),
        notices,
    )
}

#[track_caller]
fn error(outcome: Result<impl std::fmt::Debug, Error>) -> Error {
    match outcome {
        Ok(read) => panic!("expected an error, read {read:?}"),
        Err(error) => error,
    }
}

#[test]
fn settings_declare_the_unit_the_output_folder_and_the_rows_file() {
    let settings =
        parse_set_settings("units: in\noutput: ../issued/dwg\nrows: data/rows.yaml\n").unwrap();
    assert_eq!(settings.units, Unit::In);
    assert_eq!(settings.output, "../issued/dwg");
    let rows: Vec<&str> = settings.rows.iter().map(|r| r.written.as_str()).collect();
    assert_eq!(rows, ["data/rows.yaml"]);
    assert_eq!(settings.rows[0].field, "rows");
    assert!(!settings.rows_listed);
}

#[test]
fn settings_may_list_rows_files_and_folders_of_them() {
    let settings =
        parse_set_settings("units: in\noutput: dwg\nrows:\n  - rows/areas.yaml\n  - schedules\n")
            .unwrap();
    assert!(settings.rows_listed);
    let rows: Vec<(&str, &str, usize)> = settings
        .rows
        .iter()
        .map(|r| (r.written.as_str(), r.field.as_str(), r.line))
        .collect();
    assert_eq!(
        rows,
        [
            ("rows/areas.yaml", "rows[0]", 4),
            ("schedules", "rows[1]", 5)
        ]
    );

    for (rows, code, field, says) in [
        ("[]", ErrorCode::BadValue, "rows", "lists no rows file"),
        (
            "[a.yaml, /b.yaml]",
            ErrorCode::BadValue,
            "rows[1]",
            "cannot start with `/`",
        ),
        (
            "[a.yaml, 'c:b.yaml']",
            ErrorCode::BadValue,
            "rows[1]",
            "cannot hold `:`",
        ),
        (
            "[a.yaml, null]",
            ErrorCode::WrongType,
            "rows[1]",
            "a rows file or of a folder",
        ),
        (
            "[[a.yaml]]",
            ErrorCode::WrongType,
            "rows[0]",
            "a rows file or of a folder",
        ),
        (
            "[a.yaml, b, a.yaml]",
            ErrorCode::DuplicateName,
            "rows[2]",
            "named twice, by `rows[0]` and by `rows[2]`",
        ),
    ] {
        let text = format!("units: in\noutput: dwg\nrows: {rows}\n");
        let e = error(parse_set_settings(&text));
        assert_eq!(e.code, code, "{rows}: {e:?}");
        assert_eq!(e.field.as_deref(), Some(field), "{rows}: {e:?}");
        assert!(e.message.contains(says), "{rows}: {e:?}");
    }
}

#[test]
fn settings_that_lack_a_key_or_hold_a_wrong_one_are_errors_naming_the_field() {
    let cases: [(&str, ErrorCode, &str, &str); 6] = [
        (
            "output: dwg\nrows: rows.yaml\n",
            ErrorCode::MissingUnit,
            "units",
            "mm, cm, m, in, ft",
        ),
        (
            "units: inch\noutput: dwg\nrows: rows.yaml\n",
            ErrorCode::UnknownUnit,
            "units",
            "mm, cm, m, in, ft",
        ),
        (
            "units: mm\nrows: rows.yaml\n",
            ErrorCode::MissingKey,
            "output",
            "`output`",
        ),
        (
            "units: mm\noutput: /dwg\nrows: rows.yaml\n",
            ErrorCode::BadValue,
            "output",
            "relative to the drawing set's folder",
        ),
        (
            "units: mm\noutput: dwg\nrows: 'c:rows.yaml'\n",
            ErrorCode::BadValue,
            "rows",
            "cannot hold `:`",
        ),
        (
            "units: mm\noutput: dwg\nrows: rows.yaml\npaper: A3\n",
            ErrorCode::UnknownKey,
            "paper",
            "units, output, rows",
        ),
    ];
    for (text, code, field, says) in cases {
        let e = error(parse_set_settings(text));
        assert_eq!(e.code, code, "{text}: {e:?}");
        assert_eq!(e.field.as_deref(), Some(field), "{text}: {e:?}");
        assert!(e.message.contains(says), "{text}: {e:?}");
    }
}

#[test]
fn rows_name_their_sheet_their_template_and_their_values() {
    let rows = rows(
        "rows:\n  - sheet: DEMO-001\n    template: templates/a.yaml\n    values: {TITLE: FIRST, dwg-no: '7', EMPTY: ''}\n  - {sheet: DEMO-002, template: b.yaml}\n",
    );
    assert_eq!(rows.len(), 2);
    assert_eq!(
        (rows[0].sheet.as_str(), rows[0].template.as_str()),
        ("DEMO-001", "templates/a.yaml")
    );
    let values: Vec<(&str, &str)> = rows[0]
        .values
        .iter()
        .map(|v| (v.name.as_str(), v.text.as_str()))
        .collect();
    assert_eq!(values, [("TITLE", "FIRST"), ("dwg-no", "7"), ("EMPTY", "")]);
    assert!(rows[1].values.is_empty());
    assert!(parse_rows("rows: []\n").unwrap().is_empty());
}

#[test]
fn a_rows_file_with_a_wrong_row_is_an_error_naming_the_field() {
    let cases: [(&str, ErrorCode, &str, &str); 8] = [
        (
            "rows:\n  - {sheet: A, template: t.yaml}\n  - {sheet: a, template: t.yaml}\n",
            ErrorCode::DuplicateName,
            "rows[1].sheet",
            "line 2",
        ),
        (
            "rows:\n  - {sheet: 'A/B', template: t.yaml}\n",
            ErrorCode::BadValue,
            "rows[0].sheet",
            "cannot hold `/`",
        ),
        (
            "rows:\n  - {sheet: Con.1, template: t.yaml}\n",
            ErrorCode::BadValue,
            "rows[0].sheet",
            "CON, PRN, AUX",
        ),
        (
            "rows:\n  - {sheet: 'A.', template: t.yaml}\n",
            ErrorCode::BadValue,
            "rows[0].sheet",
            "cannot end with `.`",
        ),
        (
            "rows:\n  - {sheet: A}\n",
            ErrorCode::MissingKey,
            "rows[0].template",
            "`template`",
        ),
        (
            "rows:\n  - {sheet: A, template: t.yaml, values: {'DWG NO': 1}}\n",
            ErrorCode::BadValue,
            "rows[0].values.DWG NO",
            "ASCII letters, digits",
        ),
        (
            "rows:\n  - {sheet: A, template: t.yaml, values: {TITLE: [A, B]}}\n",
            ErrorCode::WrongType,
            "rows[0].values.TITLE",
            "text",
        ),
        (
            "rows:\n  - {sheet: A, template: t.yaml, layout: 1}\n",
            ErrorCode::UnknownKey,
            "rows[0].layout",
            "sheet, template, values",
        ),
    ];
    for (text, code, field, says) in cases {
        let e = error(parse_rows(text));
        assert_eq!(e.code, code, "{text}: {e:?}");
        assert_eq!(e.field.as_deref(), Some(field), "{text}: {e:?}");
        assert!(e.message.contains(says), "{text}: {e:?}");
    }
}

#[test]
fn a_template_takes_its_values_from_the_row() {
    let row = one_row("{TITLE: GENERAL ARRANGEMENT, DWG_NO: DEMO-001}");
    let sheet = fill_in(TEMPLATE, &row).unwrap_or_else(|e| panic!("{e}"));
    let Object::Insert(insert) = &sheet.objects[1] else {
        panic!("an insert, read {:?}", sheet.objects[1]);
    };
    let values: Vec<(&str, &str)> = insert
        .attributes
        .iter()
        .map(|a| (a.tag.as_str(), a.value.as_str()))
        .collect();
    assert_eq!(
        values,
        [
            ("TITLE", "GENERAL ARRANGEMENT"),
            ("DWG_NO", "DEMO-001"),
            ("REV", "B")
        ]
    );
    let Object::Text(text) = &sheet.objects[2] else {
        panic!("a text, read {:?}", sheet.objects[2]);
    };
    assert_eq!(text.contents, "GENERAL ARRANGEMENT");
    assert_eq!(sheet.blocks.len(), 1);
    assert_eq!(names(TEMPLATE), ["TITLE", "DWG_NO"]);
}

#[test]
fn a_row_that_lacks_a_value_is_an_error_naming_the_sheet_and_the_value() {
    let row = one_row("{DWG_NO: DEMO-001}");
    let e = error(fill_in(TEMPLATE, &row));
    assert_eq!(e.code, ErrorCode::MissingValue);
    assert_eq!(e.field.as_deref(), Some("rows[0].values.TITLE"));
    assert_eq!(e.file.as_deref(), Some("rows.yaml"));
    assert_eq!(e.line, Some(4));
    for says in [
        "sheet `S-1`",
        "no value `TITLE`",
        "template `t.yaml`",
        "`objects[1].insert.attributes.TITLE`",
        "`objects[2].text.contents`",
    ] {
        assert!(e.message.contains(says), "{says}: {e:?}");
    }

    let e = error(fill_in(TEMPLATE, &one_row("{}")));
    assert_eq!(e.code, ErrorCode::MissingValue);
    assert_eq!(e.field.as_deref(), Some("rows[0].values.TITLE"));
    assert!(e.message.contains("no values `TITLE`, `DWG_NO`"), "{e:?}");

    // A bare null leaves a value out, as if the row did not give it; quoted,
    // it is the text, and an unused one left out is not noticed.
    let e = error(fill_in(TEMPLATE, &one_row("{TITLE: null, DWG_NO: D}")));
    assert_eq!(e.code, ErrorCode::MissingValue);
    assert!(e.message.contains("no value `TITLE`"), "{e:?}");
    let mut notices = Vec::new();
    let sheet = fill_noting(
        TEMPLATE,
        &one_row("{TITLE: 'null', DWG_NO: D, DATE: ~}"),
        &mut notices,
    )
    .unwrap_or_else(|e| panic!("{e}"));
    assert!(notices.is_empty(), "{notices:?}");
    let Object::Text(heading) = &sheet.objects[2] else {
        panic!("the heading")
    };
    assert_eq!(heading.contents, "null");
}

#[test]
fn a_value_the_template_has_no_place_for_is_noticed_and_the_sheet_still_reads() {
    let row = one_row("{TITLE: A, DWG_NO: B, DATE: '2026-11-11', CHECKED: ZM}");
    let mut notices = Vec::new();
    let sheet = fill_noting(TEMPLATE, &row, &mut notices).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(sheet.objects.len(), 3);
    let fields: Vec<&str> = notices.iter().map(|n| n.field.as_str()).collect();
    assert_eq!(fields, ["rows[0].values.DATE", "rows[0].values.CHECKED"]);
    let notice = &notices[0];
    assert_eq!(notice.code, NoticeCode::UnusedValue);
    assert_eq!(
        (notice.sheet.as_str(), notice.template.as_str()),
        ("S-1", "t.yaml")
    );
    assert_eq!((notice.file.as_str(), notice.line), ("rows.yaml", 4));
    assert!(notice.message.contains("`DATE`"), "{notice:?}");
    assert!(
        notice.message.contains("it takes TITLE, DWG_NO"),
        "{notice:?}"
    );

    // A row that also lacks a value fails, and its unused value is still noticed.
    let mut notices = Vec::new();
    let e = error(fill_noting(
        TEMPLATE,
        &one_row("{TITLE: A, DATE: X}"),
        &mut notices,
    ));
    assert_eq!(e.code, ErrorCode::MissingValue);
    assert_eq!(e.field.as_deref(), Some("rows[0].values.DWG_NO"));
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].field, "rows[0].values.DATE");
}

#[test]
fn a_value_refused_where_the_template_puts_it_is_an_error_at_the_value() {
    // A text's contents cannot be empty; an attribute's value cannot hold a line break.
    let e = error(fill_in(TEMPLATE, &one_row("{TITLE: '', DWG_NO: B}")));
    assert_eq!(e.code, ErrorCode::BadValue);
    assert_eq!(e.field.as_deref(), Some("rows[0].values.TITLE"));
    assert_eq!(e.file.as_deref(), Some("rows.yaml"));
    assert_eq!((e.line, e.column), (Some(4), Some(21)));
    assert!(e.message.contains("sheet `S-1`"), "{e:?}");
    assert!(e.message.contains("`objects[2].text.contents`"), "{e:?}");
    assert!(e.message.contains("text needs contents"), "{e:?}");

    let e = error(fill_in(TEMPLATE, &one_row("{TITLE: A, DWG_NO: \"B\\nC\"}")));
    assert_eq!(e.field.as_deref(), Some("rows[0].values.DWG_NO"));
    assert!(e.message.contains("one line"), "{e:?}");
}

#[test]
fn an_error_in_the_template_stays_in_the_template() {
    // The tag is the template's mistake, not the row's, though its value comes from the row.
    let template = TEMPLATE.replace("DWG_NO: {row: DWG_NO}", "DWG: {row: DWG_NO}");
    let e = error(fill_in(&template, &one_row("{TITLE: A, DWG_NO: B}")));
    assert_eq!(e.code, ErrorCode::UnknownName);
    assert_eq!(e.field.as_deref(), Some("objects[1].insert.attributes.DWG"));
    assert_eq!(e.file, None, "placed in the template's file by the caller");
}

#[test]
fn a_template_in_another_unit_than_the_set_is_an_error_at_its_units() {
    let template = TEMPLATE.replace("units: mm", "units: in");
    let e = error(fill_in(&template, &one_row("{TITLE: A, DWG_NO: B}")));
    assert_eq!(e.code, ErrorCode::BadValue);
    assert_eq!(e.field.as_deref(), Some("units"));
    assert!(
        e.message
            .contains("the template is in in and the drawing set in mm"),
        "{e:?}"
    );
}

#[test]
fn a_value_from_the_row_is_written_one_way() {
    let cases: [(&str, ErrorCode, &str); 4] = [
        (
            "{row: TITLE, default: A}",
            ErrorCode::UnknownKey,
            "takes row",
        ),
        ("{}", ErrorCode::MissingKey, "`row`"),
        ("{row: 'DWG NO'}", ErrorCode::BadValue, "ASCII letters"),
        (
            "{row: [A]}",
            ErrorCode::WrongType,
            "the name of one of the row's values",
        ),
    ];
    for (written, code, says) in cases {
        let template =
            format!("units: mm\nobjects:\n  - text: {{contents: {written}, position: [0, 0, 0], height: 1}}\n");
        let e = error(fill_in(&template, &one_row("{TITLE: A}")));
        assert_eq!(e.code, code, "{written}: {e:?}");
        assert!(
            e.field
                .as_deref()
                .is_some_and(|f| f.starts_with("objects[0].text.contents")),
            "{written}: {e:?}"
        );
        assert!(e.message.contains(says), "{written}: {e:?}");
    }
}

#[test]
fn a_sheet_description_built_on_its_own_takes_no_value_from_a_row() {
    let e = error(parse_sheet_description(
        "units: mm\nobjects:\n  - text: {contents: {row: TITLE}, position: [0, 0, 0], height: 1}\n",
    ));
    assert_eq!(e.code, ErrorCode::WrongType);
    assert_eq!(e.field.as_deref(), Some("objects[0].text.contents"));
    assert!(e.message.contains("drawing set"), "{e:?}");
}

fn keys(value: &Value) -> Vec<String> {
    let mut keys: Vec<String> = value.as_object().unwrap().keys().cloned().collect();
    keys.sort();
    keys
}

fn sorted(keys: &[&str]) -> Vec<String> {
    let mut keys: Vec<String> = keys.iter().map(|k| (*k).to_owned()).collect();
    keys.sort();
    keys
}

#[test]
fn the_schemas_and_the_readers_know_the_same_keys() {
    assert_eq!(keys(&set_schema()["properties"]), sorted(&SETTINGS_KEYS));
    let rows = rows_schema();
    assert_eq!(keys(&rows["properties"]), sorted(&ROWS_FILE_KEYS));
    assert_eq!(keys(&rows["$defs"]["row"]["properties"]), sorted(&ROW_KEYS));
    let template = template_schema();
    assert_eq!(template["title"], "AgentDrafter template");
    assert!(template["$defs"]["row_value"].is_object());
}

/// Where a value goes: the YAML a reader reads and the same document as
/// JSON, each with `V` where the value belongs.
struct Place {
    name: &'static str,
    yaml: &'static str,
    json: &'static str,
}

/// `(place, value as YAML, the same value as JSON, accepted)`.
type Case = (&'static Place, &'static str, Value, bool);

/// Asserts that `read` and `schema` both accept exactly the cases marked
/// accepted, listing every case where either disagrees.
fn assert_reader_and_schema_agree(
    schema: &Value,
    cases: Vec<Case>,
    read: impl Fn(&str) -> Result<(), Error>,
) {
    let validator = jsonschema::validator_for(schema).expect("the schema is a valid JSON Schema");
    let mut disagreements = Vec::new();
    for (place, yaml_value, json_value, accepted) in cases {
        let yaml = place.yaml.replace('V', yaml_value);
        let json: Value = serde_json::from_str(&place.json.replace('V', &json_value.to_string()))
            .expect("the JSON case is JSON");
        let reader = read(&yaml);
        let by_schema = validator.is_valid(&json);
        if reader.is_ok() != accepted || by_schema != accepted {
            disagreements.push(format!(
                "{} {yaml_value}: expected {}, the reader {} ({}), the schema {}",
                place.name,
                if accepted { "accepted" } else { "refused" },
                if reader.is_ok() { "accepts" } else { "refuses" },
                reader.err().map(|e| e.message).unwrap_or_default(),
                if by_schema { "accepts" } else { "refuses" },
            ));
        }
    }
    assert!(
        disagreements.is_empty(),
        "{} disagreements:\n{}",
        disagreements.len(),
        disagreements.join("\n")
    );
}

const UNITS: Place = Place {
    name: "the set's units",
    yaml: "units: V\noutput: dwg\nrows: rows.yaml\n",
    json: r#"{"units": V, "output": "dwg", "rows": "rows.yaml"}"#,
};

const OUTPUT: Place = Place {
    name: "the set's output",
    yaml: "units: mm\noutput: V\nrows: rows.yaml\n",
    json: r#"{"units": "mm", "output": V, "rows": "rows.yaml"}"#,
};

const ROWS: Place = Place {
    name: "the set's rows",
    yaml: "units: mm\noutput: dwg\nrows: V\n",
    json: r#"{"units": "mm", "output": "dwg", "rows": V}"#,
};

const CLEAN: Place = Place {
    name: "the set's clean",
    yaml: "units: mm\noutput: dwg\nrows: rows.yaml\nclean: V\n",
    json: r#"{"units": "mm", "output": "dwg", "rows": "rows.yaml", "clean": V}"#,
};

const FORMAT: Place = Place {
    name: "the set's format",
    yaml: "units: mm\noutput: dwg\nrows: rows.yaml\nformat: V\n",
    json: r#"{"units": "mm", "output": "dwg", "rows": "rows.yaml", "format": V}"#,
};

const SET_ID: Place = Place {
    name: "the set's id",
    yaml: "id: V\nunits: mm\noutput: dwg\nrows: rows.yaml\n",
    json: r#"{"id": V, "units": "mm", "output": "dwg", "rows": "rows.yaml"}"#,
};

const DWG_VERSION: Place = Place {
    name: "the set's dwg_version",
    yaml: "units: mm\noutput: dwg\nrows: rows.yaml\ndwg_version: V\n",
    json: r#"{"units": "mm", "output": "dwg", "rows": "rows.yaml", "dwg_version": V}"#,
};

#[test]
fn the_set_schema_accepts_exactly_the_settings_the_reader_accepts() {
    let cases: Vec<Case> = vec![
        (&SET_ID, "unit-4-loops", json!("unit-4-loops"), true),
        (&SET_ID, "A1_b.2", json!("A1_b.2"), true),
        (&SET_ID, "''", json!(""), false),
        (&SET_ID, "'-bad'", json!("-bad"), false),
        (&SET_ID, "'a;b'", json!("a;b"), false),
        (&SET_ID, "'has space'", json!("has space"), false),
        (&SET_ID, "null", json!(null), false),
        (&SET_ID, "[a]", json!(["a"]), false),
        (&DWG_VERSION, "AC1032", json!("AC1032"), true),
        (&DWG_VERSION, "AC1024", json!("AC1024"), true),
        (&DWG_VERSION, "2010", json!(2010), true),
        (&DWG_VERSION, "'2010'", json!("2010"), true),
        (&DWG_VERSION, "R14", json!("R14"), true),
        (&DWG_VERSION, "R12", json!("R12"), true),
        (&DWG_VERSION, "ac1024", json!("ac1024"), false),
        (&DWG_VERSION, "2099", json!(2099), false),
        (&DWG_VERSION, "null", json!(null), false),
        (&DWG_VERSION, "[2010]", json!([2010]), false),
        (&FORMAT, "dwg", json!("dwg"), true),
        (&FORMAT, "dxf", json!("dxf"), true),
        (&FORMAT, "dxf_binary", json!("dxf_binary"), true),
        (&FORMAT, "DXF", json!("DXF"), false),
        (&FORMAT, "pdf", json!("pdf"), false),
        (&FORMAT, "1", json!(1), false),
        (&FORMAT, "[dxf]", json!(["dxf"]), false),
        (&CLEAN, "true", json!(true), true),
        (&CLEAN, "false", json!(false), true),
        (&CLEAN, "yes", json!("yes"), false),
        (&CLEAN, "1", json!(1), false),
        (&CLEAN, "[true]", json!([true]), false),
        (&UNITS, "in", json!("in"), true),
        (&UNITS, "'mm'", json!("mm"), true),
        (&UNITS, "MM", json!("MM"), false),
        (&UNITS, "''", json!(""), false),
        (&OUTPUT, "dwg", json!("dwg"), true),
        (&OUTPUT, "../issued/dwg", json!("../issued/dwg"), true),
        (&OUTPUT, ".", json!("."), true),
        (&OUTPUT, "2026", json!(2026), true),
        // A bare null leaves a field out, so a required one is refused
        // (Zach, 2026-11-11); quoted, it is the text.
        (&OUTPUT, "null", json!(null), false),
        (&OUTPUT, "~", json!(null), false),
        (&OUTPUT, "", json!(null), false),
        (&OUTPUT, "'null'", json!("null"), true),
        (&OUTPUT, "/dwg", json!("/dwg"), false),
        (&OUTPUT, "'a//b'", json!("a//b"), false),
        (&OUTPUT, "'a\\b'", json!("a\\b"), false),
        (&OUTPUT, "dwg/", json!("dwg/"), false),
        (&OUTPUT, "''", json!(""), false),
        (&OUTPUT, "[dwg]", json!(["dwg"]), false),
        (&ROWS, "rows.yaml", json!("rows.yaml"), true),
        (&ROWS, "data/rows.yaml", json!("data/rows.yaml"), true),
        (&ROWS, "null", json!(null), false),
        (&ROWS, "'~'", json!("~"), true),
        (&ROWS, "'c:rows.yaml'", json!("c:rows.yaml"), false),
        (&ROWS, "rows", json!("rows"), true),
        (
            &ROWS,
            "[rows/a.yaml, rows/b.yaml]",
            json!(["rows/a.yaml", "rows/b.yaml"]),
            true,
        ),
        (&ROWS, "[rows]", json!(["rows"]), true),
        (&ROWS, "[2026]", json!([2026]), false),
        (&ROWS, "[]", json!([]), false),
        (&ROWS, "['/a.yaml']", json!(["/a.yaml"]), false),
        (&ROWS, "[a.yaml, null]", json!(["a.yaml", null]), false),
        (&ROWS, "[[a.yaml]]", json!([["a.yaml"]]), false),
        (&ROWS, "{a: b}", json!({"a": "b"}), false),
        (
            &ROWS,
            "[rows/a.yaml, rows/a.yaml]",
            json!(["rows/a.yaml", "rows/a.yaml"]),
            false,
        ),
        (
            &ROWS,
            "[rows/a.yaml, rows/b.yaml, rows/a.yaml]",
            json!(["rows/a.yaml", "rows/b.yaml", "rows/a.yaml"]),
            false,
        ),
    ];
    assert_reader_and_schema_agree(&set_schema(), cases, |yaml| {
        parse_set_settings(yaml).map(|_| ())
    });
}

const SHEET: Place = Place {
    name: "a row's sheet",
    yaml: "rows:\n  - {sheet: V, template: t.yaml}\n",
    json: r#"{"rows": [{"sheet": V, "template": "t.yaml"}]}"#,
};

const TEMPLATE_PATH: Place = Place {
    name: "a row's template",
    yaml: "rows:\n  - {sheet: A, template: V}\n",
    json: r#"{"rows": [{"sheet": "A", "template": V}]}"#,
};

const VALUES: Place = Place {
    name: "a row's values",
    yaml: "rows:\n  - {sheet: A, template: t.yaml, values: V}\n",
    json: r#"{"rows": [{"sheet": "A", "template": "t.yaml", "values": V}]}"#,
};

const ROW_LIST: Place = Place {
    name: "the rows",
    yaml: "rows: V\n",
    json: r#"{"rows": V}"#,
};

#[test]
fn the_rows_schema_accepts_exactly_the_rows_the_reader_accepts() {
    let longest = "A".repeat(251);
    let too_long = "A".repeat(252);
    let longest: &'static str = Box::leak(longest.into_boxed_str());
    let too_long: &'static str = Box::leak(too_long.into_boxed_str());
    let cases: Vec<Case> = vec![
        (&SHEET, "DEMO-001", json!("DEMO-001"), true),
        (&SHEET, "'Sheet 1 of 3'", json!("Sheet 1 of 3"), true),
        (&SHEET, "101", json!(101), true),
        (&SHEET, "true", json!(true), true),
        (&SHEET, "null", json!(null), false),
        (&SHEET, "~", json!(null), false),
        (&SHEET, "", json!(null), false),
        (&SHEET, "'null'", json!("null"), true),
        (&SHEET, "CONSOLE", json!("CONSOLE"), true),
        (&SHEET, "COM10", json!("COM10"), true),
        (&SHEET, "'.hidden'", json!(".hidden"), true),
        (&SHEET, longest, json!(longest), true),
        (&SHEET, too_long, json!(too_long), false),
        (&SHEET, "''", json!(""), false),
        (&SHEET, "' A'", json!(" A"), false),
        (&SHEET, "'A '", json!("A "), false),
        (&SHEET, "'A.'", json!("A."), false),
        (&SHEET, "'.'", json!("."), false),
        (&SHEET, "'A/B'", json!("A/B"), false),
        (&SHEET, "'A:B'", json!("A:B"), false),
        (&SHEET, "'A?'", json!("A?"), false),
        (&SHEET, "\"A\\tB\"", json!("A\tB"), false),
        (&SHEET, "NUL", json!("NUL"), false),
        (&SHEET, "con", json!("con"), false),
        (&SHEET, "lpt9.a", json!("lpt9.a"), false),
        (&SHEET, "[A]", json!(["A"]), false),
        (
            &TEMPLATE_PATH,
            "templates/a.yaml",
            json!("templates/a.yaml"),
            true,
        ),
        (&TEMPLATE_PATH, "../t.yaml", json!("../t.yaml"), true),
        (&TEMPLATE_PATH, "null", json!(null), false),
        (&TEMPLATE_PATH, "'null'", json!("null"), true),
        (&TEMPLATE_PATH, "/t.yaml", json!("/t.yaml"), false),
        (&TEMPLATE_PATH, "''", json!(""), false),
        (
            &VALUES,
            "{TITLE: A, dwg-no: '1', REV_2: ''}",
            json!({"TITLE": "A", "dwg-no": "1", "REV_2": ""}),
            true,
        ),
        (
            &VALUES,
            "{N: 5, B: true, E: ~}",
            json!({"N": 5, "B": true, "E": null}),
            true,
        ),
        // A bare null leaves a value out; its name is still checked.
        (
            &VALUES,
            "{E: null, F: }",
            json!({"E": null, "F": null}),
            true,
        ),
        (&VALUES, "{'E F': null}", json!({"E F": null}), false),
        (&VALUES, "{}", json!({}), true),
        (&VALUES, "{'DWG NO': A}", json!({"DWG NO": "A"}), false),
        (&VALUES, "{'DWG.NO': A}", json!({"DWG.NO": "A"}), false),
        (&VALUES, "{ÉTAT: A}", json!({"ÉTAT": "A"}), false),
        (&VALUES, "{T: [A]}", json!({"T": ["A"]}), false),
        (&VALUES, "{T: {A: B}}", json!({"T": {"A": "B"}}), false),
        (&VALUES, "[A]", json!(["A"]), false),
        (&ROW_LIST, "[]", json!([]), true),
        (&ROW_LIST, "[{sheet: A}]", json!([{"sheet": "A"}]), false),
        (
            &ROW_LIST,
            "[{template: t.yaml}]",
            json!([{"template": "t.yaml"}]),
            false,
        ),
        (&ROW_LIST, "A", json!("A"), false),
    ];
    assert_reader_and_schema_agree(&rows_schema(), cases, |yaml| parse_rows(yaml).map(|_| ()));
}

const ROW_OBJECTS: Place = Place {
    name: "a row's own objects",
    yaml: "rows:\n  - sheet: S-1\n    template: t.yaml\n    objects: V\n",
    json: r#"{"rows": [{"sheet": "S-1", "template": "t.yaml", "objects": V}]}"#,
};

#[test]
fn the_rows_schema_accepts_exactly_the_objects_a_row_holds() {
    // A row's own objects are read with its sheet, once its template says
    // what they may name, so the reader here reads the rows and fills a
    // template in from the row, as a build does.
    let template = "units: mm\nblock_library: blocks.yaml\nlayers:\n  notes: {color: cyan}\nobjects:\n  - line: {from: [0, 0, 0], to: [1, 0, 0], id: edge}\n";
    let cases: Vec<Case> = vec![
        (&ROW_OBJECTS, "[]", json!([]), true),
        (
            &ROW_OBJECTS,
            "[{line: {from: [0, 0, 0], to: [1, 1, 0], id: a}}]",
            json!([{"line": {"from": [0, 0, 0], "to": [1, 1, 0], "id": "a"}}]),
            true,
        ),
        (
            &ROW_OBJECTS,
            "[{circle: {center: [0, 0, 0], radius: '2 mm', layer: notes, name: n}}]",
            json!([{"circle": {"center": [0, 0, 0], "radius": "2 mm", "layer": "notes", "name": "n"}}]),
            true,
        ),
        (
            &ROW_OBJECTS,
            "[{circle: {center: [0, 0, 0], radius: 1, id: 'rows[0].objects[0]'}}]",
            json!([{"circle": {"center": [0, 0, 0], "radius": 1, "id": "rows[0].objects[0]"}}]),
            true,
        ),
        (
            &ROW_OBJECTS,
            "[{insert: {block: TB, position: [0, 0, 0], attributes: {TITLE: A}}}]",
            json!([{"insert": {"block": "TB", "position": [0, 0, 0], "attributes": {"TITLE": "A"}}}]),
            true,
        ),
        (
            &ROW_OBJECTS,
            "[{line: {from: [0, 0, 0]}}]",
            json!([{"line": {"from": [0, 0, 0]}}]),
            false,
        ),
        (
            &ROW_OBJECTS,
            "[{circle: {center: [0, 0, 0], radius: 1, colour: 1}}]",
            json!([{"circle": {"center": [0, 0, 0], "radius": 1, "colour": 1}}]),
            false,
        ),
        (
            &ROW_OBJECTS,
            "[{attdef: {tag: A, position: [0, 0, 0], height: 1}}]",
            json!([{"attdef": {"tag": "A", "position": [0, 0, 0], "height": 1}}]),
            false,
        ),
        (
            &ROW_OBJECTS,
            "[{text: {contents: {row: T}, position: [0, 0, 0], height: 1}}]",
            json!([{"text": {"contents": {"row": "T"}, "position": [0, 0, 0], "height": 1}}]),
            false,
        ),
        (
            &ROW_OBJECTS,
            "[{circle: {center: [0, 0, 0], radius: 1, id: 'objects[02]'}}]",
            json!([{"circle": {"center": [0, 0, 0], "radius": 1, "id": "objects[02]"}}]),
            false,
        ),
        (&ROW_OBJECTS, "A", json!("A"), false),
        (&ROW_OBJECTS, "{line: {}}", json!({"line": {}}), false),
    ];
    assert_reader_and_schema_agree(&rows_schema(), cases, |yaml| {
        let rows = parse_rows(yaml)?;
        fill_in(template, &rows[0]).map(|_| ())
    });
    // What the schema cannot see the reader still refuses: a name the
    // template does not define, or an id the template gives.
    for objects in [
        "[{circle: {center: [0, 0, 0], radius: 1, layer: nope}}]",
        "[{circle: {center: [0, 0, 0], radius: 1, id: EDGE}}]",
    ] {
        let rows = rows(&ROW_OBJECTS.yaml.replace('V', objects));
        let e = fill_in(template, &rows[0]).unwrap_err();
        assert!(e.field.unwrap().starts_with("rows[0].objects[0].circle."));
        assert_eq!(e.file.as_deref(), Some("rows.yaml"));
    }
}

const ATTRIBUTE_VALUE: Place = Place {
    name: "an insert's attribute value in a template",
    yaml: "units: mm\nblock_library: blocks.yaml\nobjects:\n  - insert: {block: TB, position: [0, 0, 0], attributes: {TITLE: V}}\n",
    json: r#"{"units": "mm", "block_library": "blocks.yaml", "objects": [{"insert": {"block": "TB", "position": [0, 0, 0], "attributes": {"TITLE": V}}}]}"#,
};

const ATTRIBUTE_LIST: Place = Place {
    name: "a repeated tag's values in a template",
    yaml: "units: mm\nblock_library: blocks.yaml\nobjects:\n  - insert: {block: NOTES, position: [0, 0, 0], attributes: {NOTE: V}}\n",
    json: r#"{"units": "mm", "block_library": "blocks.yaml", "objects": [{"insert": {"block": "NOTES", "position": [0, 0, 0], "attributes": {"NOTE": V}}}]}"#,
};

const TEXT_CONTENTS: Place = Place {
    name: "a text's contents in a template",
    yaml: "units: mm\nobjects:\n  - text: {contents: V, position: [0, 0, 0], height: 1}\n",
    json: r#"{"units": "mm", "objects": [{"text": {"contents": V, "position": [0, 0, 0], "height": 1}}]}"#,
};

const MTEXT_CONTENTS: Place = Place {
    name: "an mtext's contents in a template",
    yaml: "units: mm\nobjects:\n  - mtext: {contents: V, position: [0, 0, 0], height: 1}\n",
    json: r#"{"units": "mm", "objects": [{"mtext": {"contents": V, "position": [0, 0, 0], "height": 1}}]}"#,
};

const LAYER_NAME: Place = Place {
    name: "an object's layer in a template",
    yaml: "units: mm\nobjects:\n  - circle: {center: [0, 0, 0], radius: 1, layer: V}\n",
    json: r#"{"units": "mm", "objects": [{"circle": {"center": [0, 0, 0], "radius": 1, "layer": V}}]}"#,
};

const TABLE_CELL: Place = Place {
    name: "a table's cell in a template",
    yaml: "units: mm\nobjects:\n  - table: {position: [0, 0, 0], columns: [10], rows: [5], cells: [[V]]}\n",
    json: r#"{"units": "mm", "objects": [{"table": {"position": [0, 0, 0], "columns": [10], "rows": [5], "cells": [[V]]}}]}"#,
};

const TABLE_CELL_TEXT: Place = Place {
    name: "a table cell's text in a template",
    yaml: "units: mm\nobjects:\n  - table: {position: [0, 0, 0], columns: [10], rows: [5], cells: [[{text: V, height: 2}]]}\n",
    json: r#"{"units": "mm", "objects": [{"table": {"position": [0, 0, 0], "columns": [10], "rows": [5], "cells": [[{"text": V, "height": 2}]]}}]}"#,
};

/// Reads a template as a set builds it, from a row that gives each value
/// it takes the text `A`.
fn read_template_with_every_value(yaml: &str) -> Result<(), Error> {
    let values: Vec<String> = names(yaml).iter().map(|n| format!("{n}: A")).collect();
    let row = one_row(&format!("{{{}}}", values.join(", ")));
    fill_in(yaml, &row).map(|_| ())
}

#[test]
fn the_template_schema_accepts_exactly_the_templates_the_reader_accepts() {
    let mut cases: Vec<Case> = Vec::new();
    for place in [&ATTRIBUTE_VALUE, &TEXT_CONTENTS, &MTEXT_CONTENTS] {
        cases.extend([
            (place, "PLAIN TEXT", json!("PLAIN TEXT"), true),
            (place, "{row: TITLE}", json!({"row": "TITLE"}), true),
            (place, "{row: dwg-no_2}", json!({"row": "dwg-no_2"}), true),
            (place, "{row: '7'}", json!({"row": "7"}), true),
            (place, "{row: 7}", json!({"row": 7}), true),
            (place, "{row: true}", json!({"row": true}), true),
            (place, "{row: null}", json!({"row": null}), false),
            (place, "{row: 'null'}", json!({"row": "null"}), true),
            (place, "{row: 'DWG NO'}", json!({"row": "DWG NO"}), false),
            (place, "{row: ''}", json!({"row": ""}), false),
            (place, "{row: [A]}", json!({"row": ["A"]}), false),
            (
                place,
                "{row: A, default: B}",
                json!({"row": "A", "default": "B"}),
                false,
            ),
            (place, "{}", json!({}), false),
            (place, "{value: A}", json!({"value": "A"}), false),
        ]);
    }
    // A list is a repeated tag's; the schema cannot see how many times the
    // insert's block defines a tag, so a list for a tag it defines once, or
    // one value for a tag it defines more than once, is the reader's to
    // refuse.
    for place in [&TEXT_CONTENTS, &MTEXT_CONTENTS] {
        cases.push((place, "[A]", json!(["A"]), false));
    }
    // A list of parts (#102): plain text and values from the row, one at
    // least, in a text's contents and an attribute its block defines once.
    for place in [&ATTRIBUTE_VALUE, &TEXT_CONTENTS, &MTEXT_CONTENTS] {
        cases.extend([
            (
                place,
                "['PANEL ', {row: PANEL}, ' SLOT ', {row: SLOT}]",
                json!(["PANEL ", {"row": "PANEL"}, " SLOT ", {"row": "SLOT"}]),
                true,
            ),
            (place, "[{row: A}, 7]", json!([{"row": "A"}, 7]), true),
            (
                place,
                "['{SPARE} ', {row: A}]",
                json!(["{SPARE} ", {"row": "A"}]),
                true,
            ),
        ]);
    }
    for place in [&TEXT_CONTENTS, &MTEXT_CONTENTS] {
        cases.extend([
            (place, "[]", json!([]), false),
            (
                place,
                "[A, null, {row: B}]",
                json!(["A", null, {"row": "B"}]),
                false,
            ),
            (
                place,
                "[{row: A}, [B]]",
                json!([{"row": "A"}, ["B"]]),
                false,
            ),
            (place, "[{row: 'A B'}]", json!([{"row": "A B"}]), false),
        ]);
    }
    // A text is one line, so a fixed part holding a line break can never
    // build; an mtext's may.
    cases.extend([
        (
            &TEXT_CONTENTS,
            "[\"A\\nB \", {row: PANEL}]",
            json!(["A\nB ", {"row": "PANEL"}]),
            false,
        ),
        (
            &MTEXT_CONTENTS,
            "[\"A\\nB \", {row: PANEL}]",
            json!(["A\nB ", {"row": "PANEL"}]),
            true,
        ),
        // Nor any other control character, as the text's reader refuses.
        (
            &TEXT_CONTENTS,
            "[\"A\\tB \", {row: PANEL}]",
            json!(["A\tB ", {"row": "PANEL"}]),
            false,
        ),
    ]);
    cases.extend([
        (&ATTRIBUTE_LIST, "[A, B, C]", json!(["A", "B", "C"]), true),
        (
            &ATTRIBUTE_LIST,
            "[A, {row: TITLE}]",
            json!(["A", {"row": "TITLE"}]),
            true,
        ),
        (&ATTRIBUTE_LIST, "[null, B]", json!([null, "B"]), true),
        (&ATTRIBUTE_LIST, "[]", json!([]), true),
        (&ATTRIBUTE_LIST, "[[A]]", json!([["A"]]), false),
        (
            &ATTRIBUTE_LIST,
            "[{row: [A]}]",
            json!([{"row": ["A"]}]),
            false,
        ),
        (
            &ATTRIBUTE_LIST,
            "[{value: A}]",
            json!([{"value": "A"}]),
            false,
        ),
        // Control characters other than line breaks are refused by both reader
        // and schema; line breaks are accepted by the schema (for multiline
        // attributes, #117) and refused by the reader on single-line definitions.
        (&ATTRIBUTE_LIST, "[\"A\\tB\"]", json!(["A\tB"]), false),
    ]);
    // A text's contents written in the template must show, as in a sheet
    // description; an attribute's value may be empty.
    for place in [&TEXT_CONTENTS, &MTEXT_CONTENTS] {
        cases.push((place, "''", json!(""), false));
        cases.push((place, "' '", json!(" "), false));
    }
    cases.push((&ATTRIBUTE_VALUE, "''", json!(""), true));
    // A table's cell may be a value from the row, as may its text.
    for place in [&TABLE_CELL, &TABLE_CELL_TEXT] {
        cases.extend([
            (place, "PLAIN TEXT", json!("PLAIN TEXT"), true),
            (place, "''", json!(""), true),
            (place, "{row: TITLE}", json!({"row": "TITLE"}), true),
            (place, "{row: 7}", json!({"row": 7}), true),
            (place, "{row: 'DWG NO'}", json!({"row": "DWG NO"}), false),
            (place, "{row: [A]}", json!({"row": ["A"]}), false),
        ]);
    }
    cases.push((
        &TABLE_CELL,
        "{row: A, height: 2}",
        json!({"row": "A", "height": 2}),
        false,
    ));
    // Only an attribute's value and text's contents come from the row.
    cases.push((&LAYER_NAME, "{row: LAYER}", json!({"row": "LAYER"}), false));
    assert_reader_and_schema_agree(&template_schema(), cases, read_template_with_every_value);
}

#[test]
fn the_sheet_description_schema_takes_no_value_from_a_row() {
    let validator = jsonschema::validator_for(&super::schema::sheet_description_schema()).unwrap();
    let json: Value = serde_json::from_str(
        &TEXT_CONTENTS
            .json
            .replace('V', &json!({"row": "TITLE"}).to_string()),
    )
    .unwrap();
    assert!(!validator.is_valid(&json));
    assert!(parse_sheet_description(&TEXT_CONTENTS.yaml.replace('V', "{row: TITLE}")).is_err());
    // Nor as a table's cell, or a cell's text.
    for place in [&TABLE_CELL, &TABLE_CELL_TEXT] {
        let json: Value = serde_json::from_str(
            &place
                .json
                .replace('V', &json!({"row": "TITLE"}).to_string()),
        )
        .unwrap();
        assert!(!validator.is_valid(&json), "{}", place.name);
        assert!(
            parse_sheet_description(&place.yaml.replace('V', "{row: TITLE}")).is_err(),
            "{}",
            place.name
        );
    }
}
