//! A drawing set whose rows are in more than one rows file (#103): the
//! two-kinds example lists two, and a folder of them gives the same set.
//! The set builds each file's rows in turn, in the order given; a folder's
//! files go in the byte order of their names. A sheet is named once across
//! the files. Each error and each ID taken from a row's place names the
//! row's own file, a change set writes each edit to the file its row is in,
//! and an undo puts every file it touched back byte for byte.

use std::fs;
use std::path::{Path, PathBuf};

use agentdrafter_core::{
    build_set_with, change_with, display_list, plot_set_with, plot_with, query_with, undo, Answer,
    ChangeRequest, DisplayListRequest, ErrorCode, PageFrom, PlotRequest, PlotSetRequest, Query,
    QueryRequest, Reply, Selection, SetBuildRequest, SetReport, Settings, SourceKind, UndoRequest,
    JOURNAL_FILE, MARK_FILE,
};
use serde_json::json;

#[path = "support/snapshot.rs"]
mod snapshot;

use snapshot::snapshot;

/// A copy of `examples/two-kinds`, its YAML files only, in a folder of its
/// own under Cargo's scratch folder in `target/`.
fn two_kinds(test: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("core-rows-files")
        .join(test);
    let _ = fs::remove_dir_all(&dir);
    let set = dir.join("two-kinds");
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/two-kinds");
    copy_yaml(&from, &set);
    set
}

fn copy_yaml(from: &Path, to: &Path) {
    for entry in fs::read_dir(from).unwrap() {
        let path = entry.unwrap().path();
        let target = to.join(path.file_name().unwrap());
        if path.is_dir() {
            copy_yaml(&path, &target);
        } else if path.extension().is_some_and(|e| e == "yaml") {
            fs::create_dir_all(to).unwrap();
            fs::copy(&path, &target).unwrap();
        }
    }
}

/// Writes the set's settings with `rows` as given, in YAML.
fn rows_are(set: &Path, rows: &str) {
    fs::write(
        set.join("set.yaml"),
        format!("units: in\noutput: dwg\nrows: {rows}\n"),
    )
    .unwrap();
}

fn build(set: &Path) -> Reply<SetReport> {
    build_set_with(
        &SetBuildRequest {
            set: set.to_owned(),
            overwrite: true,
            clean: None,
        },
        &Settings::default(),
    )
}

fn built(set: &Path) -> SetReport {
    let reply = build(set);
    assert!(reply.ok, "{:#?}", reply.error);
    reply.result.unwrap()
}

fn sheets(report: &SetReport) -> Vec<&str> {
    report.sheets.iter().map(|s| s.sheet.as_str()).collect()
}

/// The error a set's build stops with, before any sheet is built.
#[track_caller]
fn refused(set: &Path) -> agentdrafter_core::Error {
    let reply = build(set);
    assert!(reply.result.is_none(), "{:#?}", reply.result);
    reply.error.unwrap()
}

/// Where a path the core gives back leads, relative to the set's folder,
/// with `/` between folders.
fn in_set(set: &Path, path: &str) -> String {
    Path::new(path)
        .strip_prefix(set)
        .unwrap_or_else(|_| panic!("{path} is in {}", set.display()))
        .to_string_lossy()
        .replace('\\', "/")
}

#[test]
fn the_set_schema_and_reader_agree_on_string_paths_in_rows() {
    use agentdrafter_core::{journal, set_schema, JournalRequest};
    use ErrorCode::{DuplicateName, MissingKey, WrongType};

    let validator = jsonschema::validator_for(&set_schema()).unwrap();
    // The journal calls read_set_settings without opening the rows files.
    // Even on a case-insensitive file system, "true" and "TRUE" are distinct strings.
    let request = JournalRequest {
        set: two_kinds("rows-strings"),
    };
    for (yaml, rows, error) in [
        ("rows.yaml", json!("rows.yaml"), None),
        ("1.yaml", json!("1.yaml"), None),
        ("true.yaml", json!("true.yaml"), None),
        (r#""1""#, json!("1"), None),
        (r#""true""#, json!("true"), None),
        (r#"["1", "true"]"#, json!(["1", "true"]), None),
        (r#"["1", "1.0"]"#, json!(["1", "1.0"]), None),
        (r#"["true", "TRUE"]"#, json!(["true", "TRUE"]), None),
        ("1", json!(1), Some(WrongType)),
        ("1.0", json!(1.0), Some(WrongType)),
        ("true", json!(true), Some(WrongType)),
        ("FALSE", json!(false), Some(WrongType)),
        ("null", json!(null), Some(MissingKey)),
        ("[1]", json!([1]), Some(WrongType)),
        ("[true]", json!([true]), Some(WrongType)),
        (r#"[1, "1"]"#, json!([1, "1"]), Some(WrongType)),
        (r#"[true, "true"]"#, json!([true, "true"]), Some(WrongType)),
        ("[1, 1.0]", json!([1, 1.0]), Some(WrongType)),
        ("[TRUE, true]", json!([true, true]), Some(WrongType)),
        (r#"["1", "1"]"#, json!(["1", "1"]), Some(DuplicateName)),
        (
            "[rows.yaml, rows.yaml]",
            json!(["rows.yaml", "rows.yaml"]),
            Some(DuplicateName),
        ),
    ] {
        let settings = json!({"units": "in", "output": "dwg", "rows": rows});
        let accepted = error.is_none();
        assert_eq!(validator.is_valid(&settings), accepted, "schema: {yaml}");
        rows_are(&request.set, yaml);
        let reply = journal(&request);
        assert_eq!(reply.ok, accepted, "reader: {yaml}: {:?}", reply.error);
        assert_eq!(reply.error.map(|e| e.code), error, "reader: {yaml}");
    }
}

#[test]
fn a_list_of_rows_files_builds_each_files_rows_in_turn() {
    let set = two_kinds("list");
    let report = built(&set);
    assert_eq!(sheets(&report), ["AREA-101", "AREA-102", "SCHED-201"]);
    let templates: Vec<&str> = report.sheets.iter().map(|s| s.template.as_str()).collect();
    assert_eq!(
        templates,
        [
            "templates/area.yaml",
            "templates/area.yaml",
            "templates/schedule.yaml"
        ]
    );
    for sheet in ["AREA-101", "AREA-102", "SCHED-201"] {
        assert!(set.join("dwg").join(format!("{sheet}.dwg")).is_file());
    }

    // The list's order is the build's.
    rows_are(&set, "[rows/schedules.yaml, rows/areas.yaml]");
    assert_eq!(sheets(&built(&set)), ["SCHED-201", "AREA-101", "AREA-102"]);
}

const EXTRA_ROWS: &str = "rows:
  - sheet: EXTRA-1
    template: templates/schedule.yaml
    values: {TITLE: EXTRA, DWG_NO: EXTRA-1, REV: '0', COVERS: NONE}
";

#[test]
fn a_folder_of_rows_files_builds_the_same_set_as_the_list_of_them() {
    let set = two_kinds("folder");
    built(&set);
    let listed: Vec<Vec<u8>> = ["AREA-101", "AREA-102", "SCHED-201"]
        .iter()
        .map(|s| fs::read(set.join("dwg").join(format!("{s}.dwg"))).unwrap())
        .collect();

    rows_are(&set, "rows");
    let report = built(&set);
    assert_eq!(sheets(&report), ["AREA-101", "AREA-102", "SCHED-201"]);
    for (sheet, bytes) in ["AREA-101", "AREA-102", "SCHED-201"].iter().zip(&listed) {
        let again = fs::read(set.join("dwg").join(format!("{sheet}.dwg"))).unwrap();
        assert!(again == *bytes, "{sheet} is built the same from a folder");
    }

    // A folder and a list mixed.
    fs::create_dir_all(set.join("more")).unwrap();
    fs::write(set.join("more/extra.yaml"), EXTRA_ROWS).unwrap();
    rows_are(&set, "[more, rows/schedules.yaml]");
    assert_eq!(sheets(&built(&set)), ["EXTRA-1", "SCHED-201"]);
}

/// Changes a value in rows/schedules.yaml and returns the entry it landed in.
fn change_heading(set: &Path, heading: &str) -> u64 {
    let reply = change_with(
        &ChangeRequest {
            set: set.to_owned(),
            change_set: json!({"operations": [
                {"op": "change", "target": {"id": "SCHED-201/heading"}, "set": {"contents": heading}}
            ]}),
            newest_seen: None,
            dry_run: false,
        },
        &Settings::default(),
    );
    assert!(reply.ok, "{:#?}", reply.error);
    let report = reply.result.unwrap();
    assert_eq!(report.landed, 1);
    report.journal_entry.unwrap()
}

#[test]
fn a_rows_file_added_later_cannot_change_or_break_an_old_entry() {
    for (test, folder) in [
        ("history", "rows"),
        ("history-dot", "./rows"),
        ("history-parent", "rows/../rows"),
    ] {
        let set = two_kinds(test);
        rows_are(&set, folder);
        assert_eq!(change_heading(&set, "FIRST"), 1);
        let journal = fs::read_to_string(set.join(JOURNAL_FILE)).unwrap();
        let entry: serde_json::Value =
            serde_json::from_str(journal.lines().next().unwrap()).unwrap();
        assert_eq!(
            entry["rows_folders"],
            json!({"rows": ["areas.yaml", "schedules.yaml"]})
        );

        let extra = set.join("rows/extra.yaml");
        fs::write(&extra, EXTRA_ROWS).unwrap();
        let mut request = DisplayListRequest::new(&set);
        request.sheet = Some("EXTRA-1".into());
        assert_eq!(display_list(&request).unwrap().sheet, "EXTRA-1");
        request.entry = Some(1);
        let error = display_list(&request).unwrap_err();
        assert_eq!(error.code, ErrorCode::UnknownName);
        assert_eq!(error.field.as_deref(), Some("sheet"));

        request.sheet = Some("SCHED-201".into());
        let first = display_list(&request).unwrap();
        assert_eq!(first.sheets, ["AREA-101", "AREA-102", "SCHED-201"]);
        assert!(!first.display_list.items.is_empty());
        fs::write(extra, "rows: [").unwrap();
        assert_eq!(display_list(&request).unwrap(), first);
    }
}

#[test]
fn a_deleted_rows_file_is_drawn_from_the_next_changes_undo_state() {
    let set = two_kinds("history-deleted");
    rows_are(&set, "rows");
    fs::remove_file(set.join("rows/areas.yaml")).unwrap();
    assert_eq!(change_heading(&set, "FIRST"), 1);
    let mut request = DisplayListRequest::new(&set);
    request.sheet = Some("SCHED-201".into());
    request.entry = Some(1);
    let first = display_list(&request).unwrap();

    fs::write(set.join("rows/extra.yaml"), EXTRA_ROWS).unwrap();
    assert_eq!(change_heading(&set, "SECOND"), 2);
    request.entry = Some(2);
    let second = display_list(&request).unwrap();
    assert_eq!(second.sheets, ["EXTRA-1", "SCHED-201"]);
    assert_ne!(second.display_list, first.display_list);

    request.entry = Some(1);
    fs::remove_file(set.join("rows/schedules.yaml")).unwrap();
    assert_eq!(display_list(&request).unwrap(), first);
    // Even the folder can be gone. Its list is entry 1's, not entry 2's.
    fs::remove_dir_all(set.join("rows")).unwrap();
    assert_eq!(display_list(&request).unwrap(), first);
}

#[test]
fn named_files_need_no_snapshot_and_legacy_entries_still_list_the_folder() {
    let set = two_kinds("history-legacy");
    assert_eq!(change_heading(&set, "FIRST"), 1);
    let journal = fs::read_to_string(set.join(JOURNAL_FILE)).unwrap();
    assert!(!journal.contains("rows_folders"));

    // The same two files named by folder, with a pre-#195 entry.
    rows_are(&set, "rows");
    fs::write(set.join("rows/extra.yaml"), EXTRA_ROWS).unwrap();
    let mut request = DisplayListRequest::new(&set);
    request.entry = Some(1);
    request.sheet = Some("EXTRA-1".into());
    assert_eq!(display_list(&request).unwrap().sheet, "EXTRA-1");
}

#[test]
fn a_folder_gives_its_yaml_files_in_the_byte_order_of_their_names_and_no_other() {
    let set = two_kinds("order");
    let rows = set.join("by-name");
    fs::create_dir_all(rows.join("inner")).unwrap();
    let one = |sheet: &str| {
        format!("rows:\n  - {{sheet: {sheet}, template: templates/schedule.yaml, values: {{TITLE: T, DWG_NO: {sheet}, REV: '0', COVERS: C}}}}\n")
    };
    // In byte order, `Z` comes before `a`, and `-` before `.` before `_`.
    fs::write(rows.join("a_1.YAML"), one("FOURTH")).unwrap();
    fs::write(rows.join("a-2.YML"), one("SECOND")).unwrap();
    fs::write(rows.join("Z.yaml"), one("FIRST")).unwrap();
    fs::write(rows.join("a.yml"), one("THIRD")).unwrap();
    fs::write(rows.join("é.YmL"), one("SIXTH")).unwrap();
    fs::write(rows.join("b.YaMl"), one("FIFTH")).unwrap();
    for name in ["notes.txt", ".yaml", ".yml", "é.txt", "é.md"] {
        fs::write(rows.join(name), "not rows").unwrap();
    }
    fs::write(rows.join("inner/deeper.yaml"), one("DEEPER")).unwrap();
    rows_are(&set, "by-name");
    assert_eq!(
        sheets(&built(&set)),
        ["FIRST", "SECOND", "THIRD", "FOURTH", "FIFTH", "SIXTH"]
    );
}

#[test]
fn rows_that_name_no_file_or_a_file_twice_are_refused() {
    let set = two_kinds("refused");
    let settings = set.join("set.yaml").display().to_string();

    rows_are(&set, "[]");
    let e = refused(&set);
    assert_eq!(e.code, ErrorCode::BadValue, "{e:?}");
    assert_eq!(e.field.as_deref(), Some("rows"));
    assert_eq!(e.file.as_deref(), Some(settings.as_str()));

    fs::create_dir_all(set.join("empty")).unwrap();
    for name in ["readme.txt", ".YAML", ".YML"] {
        fs::write(set.join("empty").join(name), "no rows here").unwrap();
    }
    rows_are(&set, "[rows/areas.yaml, empty]");
    let e = refused(&set);
    assert_eq!(e.code, ErrorCode::BadValue, "{e:?}");
    assert_eq!(e.field.as_deref(), Some("rows[1]"));
    assert!(e.message.contains("holds no rows file"), "{e:?}");
    assert!(e.message.contains("`.yaml` or `.yml`"), "{e:?}");
    assert_eq!(e.file.as_deref(), Some(settings.as_str()));

    for (rows, says) in [
        (
            "[rows/areas.yaml, rows/areas.yaml]",
            "by `rows[0]` and by `rows[1]`",
        ),
        (
            "[rows/areas.yaml, ./rows/../rows/areas.yaml]",
            "reached twice",
        ),
        (
            "[rows/areas.yaml, rows]",
            "by `rows[0]` and by `rows[1]`, the folder `rows`",
        ),
    ] {
        rows_are(&set, rows);
        let e = refused(&set);
        assert_eq!(e.code, ErrorCode::DuplicateName, "{rows}: {e:?}");
        assert_eq!(e.field.as_deref(), Some("rows[1]"), "{rows}: {e:?}");
        assert!(e.message.contains(says), "{rows}: {e:?}");
    }
}

#[test]
fn a_rows_path_outside_the_set_is_refused_alone_or_in_a_list() {
    let set = two_kinds("outside");
    let parent = set.parent().unwrap();
    fs::create_dir(parent.join("shared")).unwrap();
    fs::copy(set.join("rows/areas.yaml"), parent.join("outside.yaml")).unwrap();
    for (rows, field) in [
        ("../outside.yaml", "rows"),
        ("[../outside.yaml]", "rows[0]"),
        ("[rows/schedules.yaml, rows/../../shared]", "rows[1]"),
        ("../shared", "rows"),
    ] {
        rows_are(&set, rows);
        let e = refused(&set);
        assert_eq!(e.code, ErrorCode::BadValue, "{rows}: {e:?}");
        assert_eq!(e.field.as_deref(), Some(field), "{rows}: {e:?}");
        assert!(
            e.message.contains("outside the drawing set's folder"),
            "{e:?}"
        );
    }
}

#[test]
fn two_hard_link_names_for_one_rows_file_are_refused_in_a_list_or_folder() {
    let set = two_kinds("hard-links");
    fs::hard_link(set.join("rows/areas.yaml"), set.join("rows/alias.yaml")).unwrap();

    for rows in ["[rows/areas.yaml, rows/alias.yaml]", "rows"] {
        rows_are(&set, rows);
        let e = refused(&set);
        assert_eq!(e.code, ErrorCode::DuplicateName, "{rows}: {e:?}");
        assert!(e.message.contains("reached twice"), "{rows}: {e:?}");
    }
}

#[test]
fn identical_rows_files_are_read_separately_until_a_sheet_name_repeats() {
    let set = two_kinds("copies");
    fs::copy(set.join("rows/areas.yaml"), set.join("rows/alias.yaml")).unwrap();
    rows_are(&set, "[rows/areas.yaml, rows/alias.yaml]");

    let e = refused(&set);
    assert_eq!(e.code, ErrorCode::DuplicateName, "{e:?}");
    assert_eq!(e.field.as_deref(), Some("rows[0].sheet"));
    assert!(e.message.contains("the sheet `AREA-101`"), "{e:?}");
}

#[test]
fn a_sheet_named_in_two_rows_files_is_refused_naming_both_places() {
    let set = two_kinds("duplicate");
    let schedules = set.join("rows/schedules.yaml");
    let text = fs::read_to_string(&schedules).unwrap();
    fs::write(
        &schedules,
        text.replace("sheet: SCHED-201", "sheet: area-102"),
    )
    .unwrap();
    let e = refused(&set);
    assert_eq!(e.code, ErrorCode::DuplicateName, "{e:?}");
    assert_eq!(e.field.as_deref(), Some("rows[0].sheet"));
    assert_eq!(
        e.file.as_deref(),
        Some(schedules.display().to_string().as_str())
    );
    assert!(
        e.message.contains(
            "the sheet `area-102` is named in the rows file `rows/areas.yaml`, at line 14, \
             `rows[1]`, already"
        ),
        "{e:?}"
    );
}

#[test]
fn an_error_in_a_row_is_placed_in_the_rows_file_the_row_is_in() {
    let set = two_kinds("placed");
    let schedules = set.join("rows/schedules.yaml");
    let text = fs::read_to_string(&schedules).unwrap();
    fs::write(&schedules, text.replace("      REV: '0'\n", "")).unwrap();
    let reply = build(&set);
    assert_eq!(reply.error.unwrap().code, ErrorCode::SheetsFailed);
    let report = reply.result.unwrap();
    assert_eq!((report.built, report.failed), (2, 1));
    let failed = &report.sheets[2];
    assert_eq!(failed.sheet, "SCHED-201");
    let e = failed.error.as_ref().unwrap();
    assert_eq!(e.code, ErrorCode::MissingValue, "{e:?}");
    assert_eq!(e.field.as_deref(), Some("rows[0].values.REV"));
    assert_eq!(
        e.file.as_deref(),
        Some(schedules.display().to_string().as_str())
    );
}

#[test]
fn an_object_of_a_row_is_written_in_its_rows_file_and_takes_its_place_there() {
    let set = two_kinds("ids");
    built(&set);
    let report = query_with(
        &QueryRequest {
            source: set.clone(),
            sheet: None,
            query: Query::Find(Selection::default()),
        },
        &Settings::default(),
    )
    .unwrap();
    let Answer::Find { objects, .. } = report.answer else {
        panic!("a find's answer")
    };
    let label = objects
        .iter()
        .find(|o| o.id == "AREA-102/rows[1].objects[1]")
        .expect("the label without an id takes its place in its rows file");
    assert_eq!(in_set(&set, &label.written_at.file), "rows/areas.yaml");
    assert_eq!(
        label.written_at.field.as_deref(),
        Some("rows[1].objects[1]")
    );
    let heading = objects
        .iter()
        .find(|o| o.id == "SCHED-201/heading")
        .unwrap();
    assert_eq!(
        in_set(&set, &heading.written_at.file),
        "templates/schedule.yaml"
    );
}

#[test]
fn each_sheets_plot_is_stamped_with_its_own_rows_file() {
    let set = two_kinds("stamp");
    let reply = plot_set_with(
        &PlotSetRequest {
            set: set.clone(),
            overwrite: false,
            clean: None,
            plot_style: None,
        },
        &Settings::default(),
    );
    assert!(reply.ok, "{:#?}", reply.error);
    for (sheet, rows) in reply
        .result
        .unwrap()
        .sheets
        .iter()
        .map(|s| (s.sheet.as_str(), s.result.as_ref().unwrap()))
        .map(|(s, r)| {
            let rows: Vec<String> = r
                .stamp
                .sources
                .iter()
                .filter(|source| source.kind == SourceKind::Rows)
                .map(|source| source.path.clone())
                .collect();
            (s.to_owned(), rows)
        })
    {
        // A stamp names each source from the PDF's folder.
        let own = if sheet.starts_with("AREA") {
            "../rows/areas.yaml"
        } else {
            "../rows/schedules.yaml"
        };
        assert_eq!(rows, [own], "{sheet}");
    }
}

#[test]
fn a_change_set_on_sheets_of_two_rows_files_writes_each_and_undoes_byte_for_byte() {
    let set = two_kinds("change");
    built(&set);
    let before = snapshot(&set);
    let areas = set.join("rows/areas.yaml");
    let schedules = set.join("rows/schedules.yaml");
    let areas_before = fs::read_to_string(&areas).unwrap();
    let schedules_before = fs::read_to_string(&schedules).unwrap();

    let reply = change_with(
        &ChangeRequest {
            set: set.clone(),
            change_set: json!({"operations": [
                {"op": "move", "target": {"id": "AREA-102/tank"}, "by": [1, 0, 0]},
                {"op": "move", "target": {"id": "AREA-102/rows[1].objects[1]"}, "by": [1, 0, 0]},
                {"op": "change", "target": {"id": "SCHED-201/heading"}, "set": {"contents": "AREA SHEETS"}},
            ]}),
            newest_seen: None,
            dry_run: false,
        },
        &Settings::default(),
    );
    assert!(reply.ok, "{:#?}", reply.error);
    let report = reply.result.unwrap();
    assert_eq!((report.landed, report.failed), (2, 0));
    let mut records: Vec<String> = report.records.iter().map(|r| in_set(&set, r)).collect();
    records.sort();
    assert_eq!(records, ["rows/areas.yaml", "rows/schedules.yaml"]);
    let written: Vec<String> = report
        .operations
        .iter()
        .map(|o| in_set(&set, o.record.as_deref().unwrap()))
        .collect();
    assert_eq!(
        written,
        ["rows/areas.yaml", "rows/areas.yaml", "rows/schedules.yaml"]
    );
    let areas_after = fs::read_to_string(&areas).unwrap();
    let schedules_after = fs::read_to_string(&schedules).unwrap();
    assert!(
        areas_after.contains("center: [10, 5.5, 0]"),
        "{areas_after}"
    );
    assert!(
        areas_after.contains("position: [9.2, 3, 0]"),
        "{areas_after}"
    );
    assert!(!areas_after.contains("AREA SHEETS"));
    assert!(
        schedules_after.contains("TITLE: AREA SHEETS"),
        "{schedules_after}"
    );
    assert_ne!(areas_after, areas_before);
    assert_ne!(schedules_after, schedules_before);

    let undone = undo(&UndoRequest {
        set: set.clone(),
        change_set: report.journal_entry.unwrap(),
        newest_seen: None,
        dry_run: false,
    });
    assert!(undone.ok, "{:#?}", undone.error);
    assert!(snapshot(&set) == before, "the undo puts every file back");
}

#[test]
fn a_change_finds_a_tank_after_its_list_comment_and_undoes_byte_for_byte() {
    let set = two_kinds("commented-objects");
    let areas = set.join("rows/areas.yaml");
    let text = fs::read_to_string(&areas)
        .unwrap()
        .replacen("- circle:", "- # tank\n        circle:", 1)
        .replacen(
            "- text:",
            "- # label\n\n        # keep this - too\n        text:",
            1,
        );
    fs::write(&areas, &text).unwrap();
    built(&set);
    let before = snapshot(&set);

    let reply = change_with(
        &ChangeRequest {
            set: set.clone(),
            change_set: json!({"operations": [
                {"op": "move", "target": {"id": "AREA-101/tank"}, "by": [1, 0, 0]}
            ]}),
            newest_seen: None,
            dry_run: false,
        },
        &Settings::default(),
    );
    assert!(reply.ok, "{reply:#?}");
    let report = reply.result.unwrap();
    assert_eq!((report.landed, report.failed), (1, 0));
    assert_eq!(
        fs::read_to_string(areas).unwrap(),
        text.replace("center: [6, 5.5, 0]", "center: [7, 5.5, 0]")
    );
    let undone = undo(&UndoRequest {
        set: set.clone(),
        change_set: report.journal_entry.unwrap(),
        newest_seen: None,
        dry_run: false,
    });
    assert!(undone.ok, "{:#?}", undone.error);
    assert!(snapshot(&set) == before);
}

// The reader accepts the explicit key. Expanding [] to a block sequence
// would leave `? objects:`, which fails the rewriter's read-back check.
const AREAS_WITH_EXPLICIT_KEY: &str = "rows:
  - sheet: AREA-101
    template: templates/area.yaml
    values: {TITLE: AREA, DWG_NO: AREA-101, REV: A}
    ? objects
    : []
  - {sheet: AREA-102, template: templates/area.yaml, values: {TITLE: OTHER, DWG_NO: AREA-102, REV: A}}
";

#[test]
fn a_rows_rewrite_failure_leaves_another_files_operations_and_build_alone() {
    let set = two_kinds("rewrite-failure");
    let areas = set.join("rows/areas.yaml");
    fs::write(&areas, AREAS_WITH_EXPLICIT_KEY).unwrap();
    built(&set);
    let area_dwg = set.join("dwg/AREA-101.dwg");
    let schedule_dwg = set.join("dwg/SCHED-201.dwg");
    let area_before = fs::read(&area_dwg).unwrap();
    let schedule_before = fs::read(&schedule_dwg).unwrap();

    // replace_text must read the schedule after the area edit, before
    // validation reads the final records of both sheets.
    let reply = change_with(
        &ChangeRequest {
            set: set.clone(),
            change_set: json!({"operations": [
                {"op": "add_circle", "sheet": "AREA-101", "center": [5, 5, 0], "radius": 1},
                {"op": "replace_text", "sheets": ["SCHED-201"], "in": ["text"],
                 "find": "AREA SHEET SCHEDULE", "replace": "NEW SCHEDULE"}
            ]}),
            newest_seen: None,
            dry_run: false,
        },
        &Settings::default(),
    );
    let report = reply.result.expect("a report for both sheets");
    assert_eq!((report.landed, report.failed), (1, 1), "{report:#?}");
    let area = &report.sheets[0];
    assert_eq!(area.sheet, "AREA-101");
    assert!(!area.ok);
    let error = area.error.as_ref().unwrap();
    assert_eq!(error.code, ErrorCode::WriteFailed);
    assert_eq!(
        in_set(&set, error.file.as_deref().unwrap()),
        "rows/areas.yaml"
    );
    assert!(error
        .message
        .contains("does not read back as the edit made it"));
    assert_eq!(fs::read_to_string(areas).unwrap(), AREAS_WITH_EXPLICIT_KEY);
    assert!(fs::read(area_dwg).unwrap() == area_before);

    let schedule = &report.sheets[1];
    assert_eq!(schedule.sheet, "SCHED-201");
    assert!(schedule.ok && schedule.dwg_written);
    assert!(fs::read_to_string(set.join("rows/schedules.yaml"))
        .unwrap()
        .contains("TITLE: NEW SCHEDULE"));
    assert!(fs::read(schedule_dwg).unwrap() != schedule_before);
    let mark = report.inconsistent.unwrap();
    assert_eq!(mark.failures.len(), 1);
    assert_eq!(mark.failures[0].sheet, "AREA-101");
    assert_eq!(mark.failures[0].landed_on, ["SCHED-201"]);
    assert!(fs::read_to_string(set.join(MARK_FILE))
        .unwrap()
        .contains("AREA-101"));
}

#[test]
fn a_sole_rows_files_rewrite_failure_is_reported_on_each_touched_sheet() {
    let set = two_kinds("sole-rewrite-failure");
    rows_are(&set, "rows/areas.yaml");
    fs::write(set.join("rows/areas.yaml"), AREAS_WITH_EXPLICIT_KEY).unwrap();
    built(&set);
    let before = snapshot(&set);
    let reply = change_with(
        &ChangeRequest {
            set: set.clone(),
            change_set: json!({"operations": [
                {"op": "add_circle", "sheet": "AREA-101", "center": [5, 5, 0], "radius": 1},
                {"op": "change", "target": {"id": "AREA-102/heading"}, "set": {"contents": "NEW"}}
            ]}),
            newest_seen: None,
            dry_run: false,
        },
        &Settings::default(),
    );
    let report = reply.result.expect("a sheet failure has a report");
    assert_eq!((report.landed, report.failed), (0, 2));
    for sheet in &report.sheets {
        assert!(!sheet.ok);
        assert_eq!(sheet.error.as_ref().unwrap().code, ErrorCode::WriteFailed);
    }
    assert!(snapshot(&set) == before);
}

/// Makes a link at `link` to the folder or file `target`; false, with a
/// note, when this system will not let the test make one, such as Windows
/// without the privilege to make symbolic links.
fn link(target: &Path, link: &Path) -> bool {
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(target, link);
    #[cfg(windows)]
    let made = if target.is_dir() {
        std::os::windows::fs::symlink_dir(target, link)
    } else {
        std::os::windows::fs::symlink_file(target, link)
    };
    match made {
        Ok(()) => true,
        Err(e) => {
            eprintln!("skipped: this system will not make a link here: {e}");
            false
        }
    }
}

/// Asserts that the set's build stops with `bad_value` at `field`, saying
/// that the rows file leads through the link `through`.
#[track_caller]
fn refused_through_a_link(set: &Path, field: &str, through: &str) {
    let e = refused(set);
    assert_eq!(e.code, ErrorCode::BadValue, "{e:?}");
    assert_eq!(e.field.as_deref(), Some(field), "{e:?}");
    assert!(
        e.message
            .contains(&format!("leads through a link, `{through}`")),
        "{e:?}"
    );
}

#[test]
fn a_rows_path_through_a_link_is_refused_alone_or_in_a_list_or_folder() {
    let set = two_kinds("links");
    let elsewhere = set.parent().unwrap().join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    fs::copy(
        set.join("rows/schedules.yaml"),
        elsewhere.join("schedules.yaml"),
    )
    .unwrap();

    // A folder in the set linked to a folder outside it.
    if !link(&elsewhere, &set.join("linked")) {
        return;
    }
    rows_are(&set, "[rows/areas.yaml, linked/schedules.yaml]");
    refused_through_a_link(&set, "rows[1]", "linked");
    rows_are(&set, "[rows/areas.yaml, linked]");
    refused_through_a_link(&set, "rows[1]", "linked");
    rows_are(&set, "linked");
    refused_through_a_link(&set, "rows", "linked");
    rows_are(&set, "linked/schedules.yaml");
    refused_through_a_link(&set, "rows", "linked");

    // A folder in the set linked to another in the set.
    assert!(link(&set.join("rows"), &set.join("inner")));
    rows_are(&set, "[inner/areas.yaml]");
    refused_through_a_link(&set, "rows[0]", "inner");

    // A rows file in a rows folder that is a link, and the same named in
    // a list.
    fs::create_dir_all(set.join("more")).unwrap();
    assert!(link(
        &elsewhere.join("schedules.yaml"),
        &set.join("more/schedules.yaml")
    ));
    rows_are(&set, "[rows/areas.yaml, more]");
    refused_through_a_link(&set, "rows[1]", "more/schedules.yaml");
    rows_are(&set, "[more/schedules.yaml]");
    refused_through_a_link(&set, "rows[0]", "more/schedules.yaml");

    // A single file named directly, even when its link stays in the set.
    assert!(link(&set.join("rows/areas.yaml"), &set.join("link.yaml")));
    rows_are(&set, "link.yaml");
    refused_through_a_link(&set, "rows", "link.yaml");
}

#[test]
fn a_sheets_dwg_names_its_own_rows_file_and_is_plotted_from_it_alone() {
    check_plots_with_broken_areas(&two_kinds("mark"), "rows/schedules.yaml");
}

#[test]
fn a_dwg_names_its_rows_file_even_when_the_path_contains_a_semicolon() {
    let set = two_kinds("mark-semicolon");
    let schedules = "rows/schedules;50%.yaml";
    fs::rename(set.join("rows/schedules.yaml"), set.join(schedules)).unwrap();
    rows_are(&set, &format!("[rows/areas.yaml, '{schedules}']"));
    check_plots_with_broken_areas(&set, schedules);
}

fn check_plots_with_broken_areas(set: &Path, schedules: &str) {
    built(set);
    // Another of the set's rows files that cannot be read.
    fs::write(set.join("rows/areas.yaml"), "rows: [\n").unwrap();
    let plot = |sheet: &str| {
        plot_with(
            &PlotRequest {
                source: set.join("dwg").join(format!("{sheet}.dwg")),
                output: Some(set.join(format!("{sheet}-alone.pdf"))),
                overwrite: false,
                plot_style: None,
            },
            &Settings::default(),
        )
    };
    let rows_of = |report: &agentdrafter_core::PlotReport| -> Vec<String> {
        report
            .stamp
            .sources
            .iter()
            .filter(|source| source.kind == SourceKind::Rows)
            .map(|source| source.path.clone())
            .collect()
    };

    // The schedule's DWG names its own rows file, which is read alone: its
    // page is its template's paper, and its stamp names that file.
    let report = plot("SCHED-201").unwrap_or_else(|e| panic!("{e:#?}"));
    assert_eq!(report.page, PageFrom::Paper);
    assert_eq!(rows_of(&report), [schedules]);

    // The area's rows file cannot be read, so its DWG plots to its extents.
    let report = plot("AREA-101").unwrap_or_else(|e| panic!("{e:#?}"));
    assert_eq!(report.page, PageFrom::Extents);
    assert!(rows_of(&report).is_empty());
}

#[test]
fn a_sole_rows_file_that_is_not_utf8_is_refused_by_a_plot_as_it_was() {
    let set = two_kinds("not-utf8");
    rows_are(&set, "rows/areas.yaml");
    let rows = set.join("rows/areas.yaml");
    fs::write(&rows, b"rows:\n  - sheet: \xff\n").unwrap();
    let reply = plot_set_with(
        &PlotSetRequest {
            set: set.clone(),
            overwrite: false,
            clean: None,
            plot_style: None,
        },
        &Settings::default(),
    );
    assert!(reply.result.is_none(), "{:#?}", reply.result);
    let e = reply.error.unwrap();
    assert_eq!(e.code, ErrorCode::ReadFailed);
    assert_eq!(
        e.message,
        "could not read the drawing set's rows: it is not UTF-8 text"
    );
    assert_eq!(e.file.as_deref(), Some(rows.display().to_string().as_str()));
    assert_eq!(e.field, None);
}
