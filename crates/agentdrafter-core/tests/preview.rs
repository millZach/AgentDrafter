//! A change set drawn before it lands: `display-list` with a change set
//! draws a drawing set's sheet as the change set would leave it, applied
//! in memory as a dry run applies it, marks what it adds and changes,
//! gives what it changes or deletes as it draws now, says sheet by sheet
//! whether it would land and the checks each would then fail, and writes
//! nothing, the journal among it.

use std::fs;
use std::path::{Path, PathBuf};

use agentdrafter_core::{
    display_list_with, DisplayListReport, DisplayListRequest, ErrorCode, HowChanged, Preview, Rule,
    Settings,
};
use serde_json::{json, Value};

#[path = "support/snapshot.rs"]
mod snapshot;

/// An empty folder for one test, under Cargo's scratch folder in `target/`.
fn scratch(test: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("core-preview")
        .join(test);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// A copy of the demo plant's records, to preview change sets on.
fn demo_plant(test: &str) -> PathBuf {
    let set = scratch(test);
    let plant = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/demo-plant");
    for file in ["set.yaml", "rows.yaml", "blocks.yaml"] {
        fs::copy(plant.join(file), set.join(file)).unwrap();
    }
    fs::create_dir_all(set.join("templates")).unwrap();
    for file in ["loop-2-wire.yaml", "loop-3-wire.yaml"] {
        fs::copy(
            plant.join("templates").join(file),
            set.join("templates").join(file),
        )
        .unwrap();
    }
    set
}

/// A made-up set of two sheets built from one template, S-2's row holding
/// a circle of its own named `washer`.
fn two_sheets(test: &str) -> PathBuf {
    let set = scratch(test);
    fs::create_dir_all(set.join("templates")).unwrap();
    fs::write(
        set.join("set.yaml"),
        "units: mm\noutput: dwg\nrows: rows.yaml\n",
    )
    .unwrap();
    fs::write(
        set.join("templates/t.yaml"),
        "units: mm\npaper: [100, 80]\nobjects:\n  - circle: {center: [10, 10, 0], radius: 4, id: hole, name: hole}\n  - line: {from: [5, 40, 0], to: [95, 40, 0], id: rule}\n  - text: {contents: {row: TITLE}, position: [5, 60, 0], height: 3, id: heading}\n",
    )
    .unwrap();
    fs::write(
        set.join("rows.yaml"),
        "rows:\n  - sheet: S-1\n    template: templates/t.yaml\n    values: {TITLE: FIRST}\n  - sheet: S-2\n    template: templates/t.yaml\n    values: {TITLE: SECOND}\n    objects:\n      - circle: {center: [70, 10, 0], radius: 2.5, id: washer, name: washer}\n",
    )
    .unwrap();
    set
}

fn request(set: &Path, sheet: &str, change_set: Option<Value>) -> DisplayListRequest {
    let mut request = DisplayListRequest::new(set);
    request.sheet = Some(sheet.to_owned());
    request.change_set = change_set;
    request
}

fn draw(request: &DisplayListRequest) -> DisplayListReport {
    display_list_with(request, &Settings::default()).unwrap()
}

fn preview(report: &DisplayListReport) -> &Preview {
    report.preview.as_ref().expect("a preview")
}

/// The place among the report's objects of the object `id`.
fn place(report: &DisplayListReport, id: &str) -> usize {
    report
        .objects
        .iter()
        .position(|o| o.id.as_deref() == Some(id))
        .unwrap_or_else(|| panic!("no object {id}"))
}

/// The places of the display list's items that the object `id` draws.
fn items_of(report: &DisplayListReport, id: &str) -> Vec<usize> {
    let at = place(report, id);
    report
        .display_list
        .items
        .iter()
        .enumerate()
        .filter(|(_, item)| item.object == at)
        .map(|(i, _)| i)
        .collect()
}

#[test]
fn a_template_move_is_drawn_on_each_sheet_it_reaches_with_its_checks_and_writes_nothing() {
    let set = demo_plant("template-move");
    let before = snapshot::snapshot(&set);
    // The service text moved right, into the zone line on the loop sheets
    // whose zone line runs there: a template edit, so every sheet built
    // from the template follows.
    let move_service = json!({"operations": [{"op": "move", "target": {"id": "DP-LD-101/service"}, "by": [2.2, 0, 0]}]});
    let report = draw(&request(&set, "DP-LD-301", Some(move_service.clone())));
    let p = preview(&report);

    // The dry run's reply: it would land on all seven sheets of the
    // template, and not on DP-LD-103, which another builds.
    assert!(p.change.dry_run);
    let reached: Vec<&str> = p.change.sheets.iter().map(|s| s.sheet.as_str()).collect();
    assert_eq!(
        reached,
        [
            "DP-LD-101",
            "DP-LD-102",
            "DP-LD-104",
            "DP-LD-201",
            "DP-LD-202",
            "DP-LD-301",
            "DP-LD-302"
        ]
    );
    assert!(p.change.sheets.iter().all(|s| s.ok && s.error.is_none()));
    assert_eq!((p.change.landed, p.change.failed), (7, 0));
    // The objects it changes, on every sheet, as the journal would name them.
    assert_eq!(p.objects.len(), 7);
    assert!(p
        .objects
        .iter()
        .all(|o| o.how == HowChanged::Changed && o.id.ends_with("/service")));

    // On the sheet drawn: the service text where it would go, marked
    // changed, and where it is now under `was`.
    let service = items_of(&report, "DP-LD-301/service");
    assert!(!service.is_empty());
    assert_eq!(
        p.changed, service,
        "only the service text's items are marked"
    );
    assert!(p.added.is_empty());
    assert_eq!(p.was.len(), 1);
    assert_eq!(p.was[0].id, "DP-LD-301/service");
    assert_eq!(p.was[0].how, HowChanged::Changed);
    let x_of = |points: Vec<[f64; 2]>| points.iter().map(|p| p[0]).fold(f64::MAX, f64::min);
    let now_x = x_of(p.was[0].items.iter().flat_map(|i| i.points()).collect());
    let then_x = x_of(
        service
            .iter()
            .flat_map(|&i| report.display_list.items[i].points())
            .collect(),
    );
    assert!(
        (then_x - now_x - 2.2).abs() < 1e-6,
        "moved 2.2 in: {now_x} to {then_x}"
    );

    // The checks the sheets would fail, read from the records as they would
    // be written: the moved text runs through a zone line on three sheets.
    let checks = p.checks.as_ref().expect("checks").result.as_ref().unwrap();
    assert_eq!(checks.sheets.len(), 7);
    let failing: Vec<(&str, Rule)> = checks
        .findings
        .iter()
        .map(|f| (f.sheet.as_str(), f.rule))
        .collect();
    assert_eq!(
        failing,
        [
            ("DP-LD-202", Rule::TextOnLine),
            ("DP-LD-301", Rule::TextOnLine),
            ("DP-LD-302", Rule::TextOnLine)
        ]
    );
    // Clouded on the sheet drawn, round the text's letters.
    assert_eq!(p.clouds.len(), 1);
    assert_eq!(p.clouds[0].rule, Rule::TextOnLine);
    assert!((p.clouds[0].bounds.min[0] - then_x).abs() < 0.05);

    // A sheet it reaches that fails no check has no cloud.
    let other = draw(&request(&set, "DP-LD-101", Some(move_service)));
    assert!(preview(&other).clouds.is_empty());
    assert_eq!(
        preview(&other).changed,
        items_of(&other, "DP-LD-101/service")
    );

    // Nothing was written: the records, no DWG, no journal, no mark.
    assert_eq!(snapshot::snapshot(&set), before);
    assert!(!set.join(".agentdrafter").exists(), "no journal");
}

#[test]
fn sheet_only_draws_the_same_marks_and_checks_just_the_sheet_drawn() {
    let set = demo_plant("sheet-only");
    let before = snapshot::snapshot(&set);
    let edit = json!({"operations": [
        {"op": "move", "target": {"id": "DP-LD-101/service"}, "by": [2.2, 0, 0]},
        {"op": "add_circle", "sheet": "DP-LD-301", "center": [2, 8, 0], "radius": 0.2, "id": "ring"}
    ]});
    let mut req = request(&set, "dp-ld-301", Some(edit));
    req.all_or_none = true;
    let full = draw(&req);
    let all = preview(&full);
    let json = serde_json::to_value(all).unwrap();
    assert!(json.get("sheet_only").is_none() && json.get("reached").is_none());
    req.all_or_none = false;
    req.sheet_only = true;
    let one = draw(&req);
    let here = preview(&one);
    assert!(here.sheet_only);
    assert_eq!(
        here.reached,
        [
            "DP-LD-101",
            "DP-LD-102",
            "DP-LD-104",
            "DP-LD-201",
            "DP-LD-202",
            "DP-LD-301",
            "DP-LD-302"
        ]
    );
    assert_eq!(one.display_list, full.display_list);
    assert!(
        !here.added.is_empty()
            && !here.changed.is_empty()
            && !here.was.is_empty()
            && !here.clouds.is_empty()
    );
    assert_eq!(here.added, all.added);
    assert_eq!(here.changed, all.changed);
    assert_eq!(here.was, all.was);
    assert_eq!(here.clouds, all.clouds);
    assert_eq!(here.change.sheets, all.change.sheets[5..6]);
    assert!(here
        .change
        .message
        .contains("`DP-LD-301` would take its part"));
    assert_eq!((here.change.landed, here.change.failed), (1, 0));
    let checks = here.checks.as_ref().unwrap().result.as_ref().unwrap();
    assert_eq!(checks.sheets, ["DP-LD-301"]);
    let full_checks = all.checks.as_ref().unwrap().result.as_ref().unwrap();
    assert_eq!(
        checks.findings,
        full_checks
            .findings
            .iter()
            .filter(|f| f.sheet == one.sheet)
            .cloned()
            .collect::<Vec<_>>()
    );

    req.sheet = None;
    let first = draw(&req);
    assert_eq!(first.sheet, "DP-LD-101");
    assert_eq!(preview(&first).change.sheets, all.change.sheets[..1]);
    let checks = preview(&first)
        .checks
        .as_ref()
        .unwrap()
        .result
        .as_ref()
        .unwrap();
    assert_eq!(checks.sheets, ["DP-LD-101"]);
    assert!(checks.findings.is_empty());

    req.sheet = Some("DP-LD-103".into());
    let other = draw(&req);
    let untouched = preview(&other);
    assert_eq!(untouched.reached, here.reached);
    assert!(untouched
        .change
        .message
        .contains("does not reach `DP-LD-103`"));
    assert!(untouched.change.sheets.is_empty() && untouched.checks.is_none());
    assert!(untouched.objects.is_empty() && untouched.was.is_empty());
    assert_eq!(snapshot::snapshot(&set), before);
}

#[test]
fn sheet_only_still_resolves_targets_off_the_sheet_and_refuses_invalid_requests() {
    let set = two_sheets("sheet-only-errors");
    let settings = Settings::default();
    let mut req = request(&set, "S-1", None);
    req.sheet_only = true;
    for whole in [false, true] {
        req.all_or_none = whole;
        req.change_set = whole.then(|| json!({"operations": []}));
        let e = display_list_with(&req, &settings).unwrap_err();
        assert_eq!(
            (e.code, e.field.as_deref()),
            (ErrorCode::Usage, Some("sheet_only"))
        );
    }
    req.all_or_none = false;
    for op in [
        json!({"op": "no_such_operation"}),
        json!({"op": "move", "target": {"name": "missing"}, "by": [1, 0, 0]}),
        json!({"op": "move", "target": {"id": "S-2/missing"}, "by": [1, 0, 0]}),
    ] {
        req.change_set = Some(json!({"operations": [op]}));
        req.sheet_only = false;
        let expected = match display_list_with(&req, &settings) {
            Err(e) => e,
            Ok(full) => preview(&full).change.sheets[0].error.clone().unwrap(),
        };
        req.sheet_only = true;
        assert_eq!(display_list_with(&req, &settings).unwrap_err(), expected);
    }
}

#[test]
fn an_added_object_is_marked_and_a_deleted_one_is_given_as_it_draws_now() {
    let set = two_sheets("add-delete");
    let before = snapshot::snapshot(&set);
    let change_set = json!({"operations": [
        {"op": "add_circle", "sheet": "S-2", "center": [50, 20, 0], "radius": 3, "id": "spot"},
        {"op": "delete", "target": {"id": "S-2/rule"}},
        {"op": "change", "target": {"id": "S-2/washer"}, "set": {"radius": 4}}
    ]});
    let report = draw(&request(&set, "S-2", Some(change_set)));
    let p = preview(&report);
    assert_eq!(p.added, items_of(&report, "S-2/spot"));
    assert_eq!(p.changed, items_of(&report, "S-2/washer"));
    assert!(
        !report
            .objects
            .iter()
            .any(|o| o.id.as_deref() == Some("S-2/rule")),
        "the deleted line is not drawn"
    );
    let deleted = p
        .was
        .iter()
        .find(|w| w.id == "S-2/rule")
        .expect("the line as it draws now");
    assert_eq!(deleted.how, HowChanged::Deleted);
    let points: Vec<[f64; 2]> = deleted.items.iter().flat_map(|i| i.points()).collect();
    assert!(points.contains(&[5.0, 40.0]) && points.contains(&[95.0, 40.0]));
    let changed = p
        .was
        .iter()
        .find(|w| w.id == "S-2/washer")
        .expect("the washer as it is");
    assert_eq!(changed.how, HowChanged::Changed);
    // The template's line is deleted on S-1 too, which is not drawn.
    assert!(p
        .objects
        .iter()
        .any(|o| o.id == "S-1/rule" && o.how == HowChanged::Deleted));
    assert_eq!(snapshot::snapshot(&set), before);
}

#[test]
fn a_sheet_that_would_refuse_a_template_edit_holds_back_every_sheet_and_is_drawn_as_it_is() {
    let set = two_sheets("refused");
    let before = snapshot::snapshot(&set);
    // Naming the template's circle `washer` clashes with S-2's own.
    let rename = json!({"operations": [{"op": "change", "target": {"id": "S-1/hole"}, "set": {"name": "washer"}}]});
    let report = draw(&request(&set, "S-1", Some(rename)));
    let p = preview(&report);
    assert_eq!((p.change.landed, p.change.failed), (0, 2));
    let s1 = &p.change.sheets[0];
    let s2 = &p.change.sheets[1];
    assert_eq!((s1.sheet.as_str(), s1.ok), ("S-1", false));
    assert_eq!(
        s1.error.as_ref().unwrap().code,
        ErrorCode::SharedEditFailed,
        "held back"
    );
    assert_eq!((s2.sheet.as_str(), s2.ok), ("S-2", false));
    assert_eq!(s2.error.as_ref().unwrap().code, ErrorCode::DuplicateName);
    // Nothing would land: no checks, nothing marked, the sheet as it is.
    assert!(p.checks.is_none() && p.objects.is_empty());
    assert!(p.added.is_empty() && p.changed.is_empty() && p.was.is_empty());
    let now = draw(&request(&set, "S-1", None));
    assert_eq!(report.display_list, now.display_list);
    assert_eq!(snapshot::snapshot(&set), before);
}

#[test]
fn a_sheet_whose_dwg_cannot_be_written_is_refused_and_takes_it_once_it_can() {
    let set = two_sheets("not-writable");
    agentdrafter_core::build_set_with(
        &agentdrafter_core::SetBuildRequest {
            set: set.clone(),
            overwrite: false,
            clean: None,
        },
        &Settings::default(),
    );
    let dwg = set.join("dwg/S-2.dwg");
    let mut permissions = fs::metadata(&dwg).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&dwg, permissions.clone()).unwrap();
    // As a user who may write any file, such as root, the DWG still opens
    // to write, and there is nothing to refuse.
    let opens = fs::OpenOptions::new().append(true).open(&dwg).is_ok();
    let move_hole =
        json!({"operations": [{"op": "move", "target": {"id": "S-1/hole"}, "by": [1, 0, 0]}]});
    if !opens {
        let mut req = request(&set, "S-1", Some(move_hole.clone()));
        req.all_or_none = true;
        let report = draw(&req);
        let p = preview(&report);
        assert_eq!(p.change.landed, 0);
        let s2 = p.change.sheets.iter().find(|s| s.sheet == "S-2").unwrap();
        assert_eq!(s2.error.as_ref().unwrap().code, ErrorCode::WriteFailed);
        req.all_or_none = false;
        req.sheet_only = true;
        let first = draw(&req);
        assert_eq!(preview(&first).reached, ["S-1", "S-2"]);
        assert_eq!(
            (preview(&first).change.landed, preview(&first).change.failed),
            (1, 0)
        );
        req.sheet = Some("S-2".into());
        let second = draw(&req);
        assert_eq!(preview(&second).change.sheets, std::slice::from_ref(s2));
        assert!(preview(&second).checks.is_none());
    }
    // Once it can be written, the same change set would land.
    #[allow(clippy::permissions_set_readonly_false)]
    permissions.set_readonly(false);
    fs::set_permissions(&dwg, permissions).unwrap();
    let report = draw(&request(&set, "S-1", Some(move_hole)));
    assert_eq!(preview(&report).change.landed, 2);
}

#[test]
fn a_preview_takes_snaps_origins_and_values_and_without_a_change_set_the_reply_is_as_it_was() {
    let set = two_sheets("options");
    let mut plain = request(&set, "S-1", None);
    plain.snaps = true;
    plain.origins = true;
    plain.values = true;
    let without = draw(&plain);
    assert!(without.preview.is_none());
    let text = serde_json::to_value(&without).unwrap();
    assert!(text.get("preview").is_none(), "no preview key without one");

    // A change set whose point is a snapped point, as the drafting app's
    // Move sends it, drawn with snaps, origins and values.
    let mut with = plain.clone();
    with.change_set = Some(
        json!({"operations": [{"op": "move", "target": {"id": "S-1/heading"},
        "from": {"snap": {"id": "S-1/hole", "snap": "center"}}, "to": [20, 20, 0]}]}),
    );
    let report = draw(&with);
    let p = preview(&report);
    assert_eq!(p.change.landed, 2);
    assert!(report.snaps.as_ref().is_some_and(|s| !s.is_empty()));
    assert!(report.template.is_some());
    let heading = &report.objects[place(&report, "S-1/heading")];
    assert!(heading.from.is_some() && heading.values.is_some());
    assert_eq!(p.changed, items_of(&report, "S-1/heading"));
    // The rest of the reply is the sheet as it would be: its own objects,
    // in the same order as without.
    assert_eq!(report.objects.len(), without.objects.len());
}

#[test]
fn a_change_set_is_drawn_only_on_a_drawing_sets_sheet_as_it_is() {
    let set = two_sheets("refused-requests");
    let change_set =
        json!({"operations": [{"op": "move", "target": {"id": "S-1/hole"}, "by": [1, 0, 0]}]});
    let mut at_entry = request(&set, "S-1", Some(change_set.clone()));
    at_entry.entry = Some(1);
    let e = display_list_with(&at_entry, &Settings::default()).unwrap_err();
    assert_eq!(
        (e.code, e.field.as_deref()),
        (ErrorCode::BadValue, Some("change_set"))
    );

    let description = scratch("refused-description").join("one.yaml");
    fs::write(
        &description,
        "units: mm\nobjects:\n  - circle: {center: [0, 0, 0], radius: 1, id: c}\n",
    )
    .unwrap();
    let mut one = DisplayListRequest::new(&description);
    one.change_set = Some(change_set);
    let e = display_list_with(&one, &Settings::default()).unwrap_err();
    assert_eq!(
        (e.code, e.field.as_deref()),
        (ErrorCode::BadValue, Some("change_set"))
    );

    // A change set the core refuses whole gives its error, as change does.
    let wrong = request(
        &set,
        "S-1",
        Some(json!({"operations": [{"op": "no_such_operation"}]})),
    );
    assert!(display_list_with(&wrong, &Settings::default()).is_err());
}

/// A made-up set of one sheet, `S-1`, built from a template of `objects`.
fn one_sheet(test: &str, objects: &str) -> PathBuf {
    let set = scratch(test);
    fs::create_dir_all(set.join("templates")).unwrap();
    fs::write(
        set.join("set.yaml"),
        "units: mm\noutput: dwg\nrows: rows.yaml\n",
    )
    .unwrap();
    fs::write(
        set.join("templates/t.yaml"),
        format!("units: mm\npaper: [100, 80]\nobjects:\n{objects}"),
    )
    .unwrap();
    fs::write(
        set.join("rows.yaml"),
        "rows:\n  - sheet: S-1\n    template: templates/t.yaml\n",
    )
    .unwrap();
    set
}

#[test]
fn a_change_set_that_repairs_a_sheet_that_does_not_draw_now_is_drawn_with_a_warning() {
    // A line on a layer the template lacks: the sheet does not draw.
    let set = one_sheet(
        "repair",
        "  - line: {from: [0, 0, 0], to: [100, 80, 0], id: frame}\n  - line: {from: [5, 40, 0], to: [95, 40, 0], id: rule, layer: notes}\n",
    );
    assert!(display_list_with(&request(&set, "S-1", None), &Settings::default()).is_err());
    let before = snapshot::snapshot(&set);
    let change_set = json!({"operations": [
        {"op": "add_layer", "template": "templates/t.yaml", "name": "notes"},
        {"op": "move", "target": {"id": "S-1/rule"}, "by": [0, 5, 0]}
    ]});
    let report = draw(&request(&set, "S-1", Some(change_set)));
    let p = preview(&report);
    assert!(p.change.sheets.iter().all(|s| s.ok), "{:?}", p.change);
    assert!(p.checks.is_some());
    // Without the sheet as it is, there are no old places, and every item
    // of what it changes is marked.
    assert_eq!(p.changed, items_of(&report, "S-1/rule"));
    assert!(p.was.is_empty());
    let warning = p.warning.as_deref().expect("a warning");
    assert!(warning.contains("cannot be drawn as it is"), "{warning}");
    assert!(warning.contains("notes"), "{warning}");
    assert_eq!(snapshot::snapshot(&set), before);

    // A sheet that draws as it is gives no warning.
    let set = two_sheets("repair-none");
    let moved =
        json!({"operations": [{"op": "move", "target": {"id": "S-1/rule"}, "by": [0, 5, 0]}]});
    assert!(preview(&draw(&request(&set, "S-1", Some(moved))))
        .warning
        .is_none());
}

#[test]
fn a_sheet_emptied_by_a_change_set_is_clouded_on_its_paper() {
    let set = one_sheet(
        "emptied",
        "  - circle: {center: [50, 40, 0], radius: 4, id: hole}\n",
    );
    let change_set = json!({"operations": [{"op": "delete", "target": {"id": "S-1/hole"}}]});
    let report = draw(&request(&set, "S-1", Some(change_set)));
    let p = preview(&report);
    let cloud = p
        .clouds
        .iter()
        .find(|c| c.rule == Rule::PaperSize)
        .unwrap_or_else(|| panic!("a cloud for the paper: {:?}", p.checks));
    assert_eq!(
        (cloud.bounds.min, cloud.bounds.max),
        ([0.0, 0.0], [100.0, 80.0])
    );
}

#[test]
fn a_preview_in_a_circular_viewport_carries_old_and_new_clip_boundaries() {
    // An invented sheet with a circular viewport and a filled 2D solid that
    // crosses its boundary (#188).
    let set = scratch("circular-viewport");
    fs::create_dir_all(set.join("templates")).unwrap();
    fs::write(
        set.join("set.yaml"),
        "units: mm\noutput: dwg\nrows: rows.yaml\n",
    )
    .unwrap();
    fs::write(
        set.join("templates/t.yaml"),
        "\
units: mm
paper: ISO A4 landscape
layout: {name: Plan}
objects:
  - solid: {id: pad, corners: [[38, 20, 0], [56, 20, 0], [56, 60, 0], [38, 60, 0]]}
  - viewport: {id: round, space: paper, clip: {center: [50, 40, 0], radius: 15}, view_center: [50, 40, 0], scale: 1}
",
    )
    .unwrap();
    fs::write(
        set.join("rows.yaml"),
        "rows:\n  - sheet: S-1\n    template: templates/t.yaml\n",
    )
    .unwrap();

    // Move the filled solid AND shrink the circular viewport clip: the new
    // display list carries the smaller clip boundary while `was_clip_boundaries`
    // carries the original radius-15 circular boundary for the old geometry.
    let change_set = json!({"operations": [
        {"op": "move", "target": {"id": "S-1/pad"}, "by": [4, 0, 0]},
        {"op": "clip_viewport", "target": {"id": "S-1/round"}, "clip": {"center": [50, 40, 0], "radius": 10}}
    ]});
    let report = draw(&request(&set, "S-1", Some(change_set)));
    let p = preview(&report);

    let pad_items = items_of(&report, "S-1/pad");
    assert!(!pad_items.is_empty(), "moved pad draws through viewport");
    assert_eq!(report.display_list.clip_boundaries.len(), 1);
    for &idx in &pad_items {
        assert!(p.changed.contains(&idx), "pad item {idx} is marked changed");
        let item = &report.display_list.items[idx];
        assert_eq!(item.clip_boundary, Some(0));
    }
    let new_radius = report.display_list.clip_boundaries[0]
        .iter()
        .map(|p| (p[0] - 50.0).hypot(p[1] - 40.0))
        .fold(0.0_f64, f64::max);
    assert!((new_radius - 10.0).abs() < 0.2, "new radius={new_radius}");

    let was_pad = p
        .was
        .iter()
        .find(|w| w.id.eq_ignore_ascii_case("S-1/pad"))
        .expect("old pad items in preview.was");
    assert!(!was_pad.items.is_empty());
    assert_eq!(p.was_clip_boundaries.len(), 1);
    for item in &was_pad.items {
        assert_eq!(item.clip_boundary, Some(0));
    }
    let old_radius = p.was_clip_boundaries[0]
        .iter()
        .map(|p| (p[0] - 50.0).hypot(p[1] - 40.0))
        .fold(0.0_f64, f64::max);
    assert!(
        (old_radius - 15.0).abs() < 0.2,
        "old clip boundary keeps original radius 15: {old_radius}"
    );
}

#[test]
fn a_viewport_view_center_edit_highlights_moved_model_ink_by_stable_viewport_identity() {
    // Two viewports showing the same model-space line, plus an earlier paper
    // line we delete to shift both object and viewport indices (#187).
    let set = scratch("viewport-view-center");
    fs::create_dir_all(set.join("templates")).unwrap();
    fs::write(
        set.join("set.yaml"),
        "units: mm\noutput: dwg\nrows: rows.yaml\n",
    )
    .unwrap();
    fs::write(
        set.join("templates/t.yaml"),
        "\
units: mm
paper: ISO A4 landscape
layout: {name: Plan}
objects:
  - line: {id: banner, space: paper, from: [10, 195, 0], to: [40, 195, 0]}
  - line: {id: part, from: [40, 40, 0], to: [60, 40, 0]}
  - viewport: {id: vp-a, space: paper, center: [80, 100, 0], width: 80, height: 80, view_center: [50, 40, 0], scale: 1}
  - viewport: {id: vp-b, space: paper, center: [200, 100, 0], width: 80, height: 80, view_center: [50, 40, 0], scale: 1}
",
    )
    .unwrap();
    fs::write(
        set.join("rows.yaml"),
        "rows:\n  - sheet: S-1\n    template: templates/t.yaml\n",
    )
    .unwrap();

    // Pan vp-a's view_center by +10 in X (shifting model ink -10 in paper X)
    // and delete `banner` so vp-a, vp-b, and part all shift object indices.
    let change_set = json!({"operations": [
        {"op": "delete", "target": {"id": "S-1/banner"}},
        {"op": "change", "target": {"id": "S-1/vp-a"}, "set": {"view_center": [60, 40, 0]}}
    ]});
    let report = draw(&request(&set, "S-1", Some(change_set)));
    let p = preview(&report);

    let vp_a_idx = place(&report, "S-1/vp-a");
    let vp_b_idx = place(&report, "S-1/vp-b");
    let part_items = items_of(&report, "S-1/part");
    let part_in_a: Vec<usize> = part_items
        .iter()
        .copied()
        .filter(|&i| report.display_list.items[i].viewport == Some(vp_a_idx))
        .collect();
    let part_in_b: Vec<usize> = part_items
        .iter()
        .copied()
        .filter(|&i| report.display_list.items[i].viewport == Some(vp_b_idx))
        .collect();
    assert_eq!(part_in_a.len(), 1);
    assert_eq!(part_in_b.len(), 1);

    // Only part's item seen through vp-a moved; vp-b's item and vp-a's frame
    // stayed put despite the index shift from deleting `banner`.
    assert_eq!(p.changed, part_in_a);
    let was_part = p
        .was
        .iter()
        .find(|w| w.id.eq_ignore_ascii_case("S-1/part"))
        .expect("old position of part in vp-a");
    assert_eq!(was_part.how, HowChanged::Changed);
    assert_eq!(was_part.items.len(), 1);
    let old_min_x = was_part.items[0]
        .points()
        .map(|pt| pt[0])
        .fold(f64::MAX, f64::min);
    let new_min_x = report.display_list.items[part_in_a[0]]
        .points()
        .map(|pt| pt[0])
        .fold(f64::MAX, f64::min);
    assert!(
        (old_min_x - new_min_x - 10.0).abs() < 1e-6,
        "panning view_center +10 shifts paper ink -10: old={old_min_x} new={new_min_x}"
    );

    // The deleted banner is still marked Deleted in `was`.
    let was_banner = p
        .was
        .iter()
        .find(|w| w.id.eq_ignore_ascii_case("S-1/banner"))
        .expect("deleted banner in was");
    assert_eq!(was_banner.how, HowChanged::Deleted);
}

#[test]
fn a_layer_color_edit_highlights_bylayer_ink_and_skips_explicit_color() {
    // Recolouring layer `wires` changes ByLayer `wire`, leaves explicit-colour
    // `fixed` and layer-0 `frame` untouched (#187).
    let set = scratch("layer-color");
    fs::create_dir_all(set.join("templates")).unwrap();
    fs::write(
        set.join("set.yaml"),
        "units: mm\noutput: dwg\nrows: rows.yaml\n",
    )
    .unwrap();
    fs::write(
        set.join("templates/t.yaml"),
        "\
units: mm
paper: [100, 80]
layers:
  wires: {color: red}
objects:
  - line: {id: frame, from: [0, 0, 0], to: [100, 0, 0]}
  - line: {id: wire, from: [10, 40, 0], to: [90, 40, 0], layer: wires}
  - line: {id: fixed, from: [10, 20, 0], to: [90, 20, 0], layer: wires, color: green}
",
    )
    .unwrap();
    fs::write(
        set.join("rows.yaml"),
        "rows:\n  - sheet: S-1\n    template: templates/t.yaml\n",
    )
    .unwrap();

    let change_set = json!({"operations": [
        {"op": "change_layer", "template": "templates/t.yaml", "name": "wires", "set": {"color": 5}}
    ]});
    let report = draw(&request(&set, "S-1", Some(change_set)));
    let p = preview(&report);

    let wire_items = items_of(&report, "S-1/wire");
    assert_eq!(wire_items.len(), 1);
    assert_eq!(p.changed, wire_items, "only ByLayer wire is highlighted");
    assert_eq!(report.display_list.items[wire_items[0]].color.0, 5);
    assert_eq!(p.was.len(), 1);
    assert_eq!(p.was[0].id, "S-1/wire");
    assert_eq!(p.was[0].how, HowChanged::Changed);
    assert_eq!(p.was[0].items.len(), 1);
    assert_eq!(p.was[0].items[0].color.0, 1, "old wire keeps red color");
}
