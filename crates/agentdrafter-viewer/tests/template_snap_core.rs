//! A template Move from the measured start of a row's label (#171).

use std::fs;
use std::path::Path;

use agentdrafter_core::{
    change_with, display_list_with, read_dwg, ChangeRequest, ErrorCode, Object, Point3, Settings,
    SnapKind,
};
use agentdrafter_viewer::mesh::SheetReply;
use agentdrafter_viewer::tools::{Context, ObjectInfo, SnapRef, Taken, ToolKind, Tools};
use serde_json::json;

#[test]
fn template_move_uses_the_open_sheets_text_node_on_both_sheets() {
    let set = Path::new(env!("CARGO_TARGET_TMPDIR")).join("viewer-template-snap");
    let _ = fs::remove_dir_all(&set);
    fs::create_dir_all(&set).unwrap();
    let write = |name: &str, text: &str| fs::write(set.join(name), text).unwrap();
    write("set.yaml", "units: in\noutput: dwg\nrows: rows.yaml\n");
    write(
        "rows.yaml",
        "rows:
  - {sheet: S-1, template: sheet.yaml, values: {LABEL: A}}
  - {sheet: S-2, template: sheet.yaml, values: {LABEL: AAAA}}
",
    );
    write(
        "sheet.yaml",
        "units: in
paper: ANSI B landscape
objects:
  - polyline: {id: border, points: [[0, 0, 0], [17, 0, 0], [17, 11, 0], [0, 11, 0]], closed: true}
  - text: {id: label, contents: {row: LABEL}, justify: right, position: [10, 6, 0], height: 0.25}
  - line: {id: bar, from: [1, 1, 0], to: [4, 1, 0]}
",
    );
    let settings = Settings::default();
    let display = |sheet: &str| -> SheetReply {
        let request = serde_json::from_value(json!({
            "source": set, "sheet": sheet, "origins": true, "snaps": true, "values": true
        }))
        .unwrap();
        let report = display_list_with(&request, &settings).unwrap();
        serde_json::from_value(json!(report)).unwrap()
    };
    let apply = |change_set| {
        change_with(
            &ChangeRequest {
                set: set.clone(),
                change_set,
                newest_seen: None,
                dry_run: false,
            },
            &settings,
        )
    };

    let first = display("S-1");
    let node = |sheet: &SheetReply| {
        let snap = sheet
            .snaps
            .iter()
            .find(|s| s.snap == SnapKind::Node)
            .unwrap();
        assert_eq!(
            sheet.objects[snap.object]["id"],
            format!("{}/label", sheet.sheet)
        );
        snap.clone()
    };
    let base = node(&first);
    assert!(node(&display("S-2")).at.x < base.at.x);
    let Point3 { x, y, z } = base.at;

    // The core resolves a reference on each sheet and refuses two different bases.
    let refused = apply(json!({"operations": [{
        "op": "move", "target": {"id": "S-1/bar"},
        "from": {"snap": {"id": "S-1/label", "snap": "node"}}, "to": [x + 2.0, y + 2.0, 0]
    }]}));
    assert!(!refused.ok);
    let report = refused.result.unwrap();
    assert_eq!(report.landed, 0);
    let error = report.operations[0].error.as_ref().unwrap();
    assert_eq!(error.code, ErrorCode::BadValue);
    assert_eq!(error.field.as_deref(), Some("operations[0].from"));
    assert!(error.message.contains("S-1") && error.message.contains("S-2"));

    let bar = first
        .objects
        .iter()
        .position(|o| o["id"] == "S-1/bar")
        .unwrap();
    let mut tools = Tools::default();
    tools.load(Context {
        sheet: first.sheet,
        objects: first.objects.iter().map(ObjectInfo::of).collect(),
        snaps: first.snaps,
        template: first.template,
        ..Context::default()
    });
    tools.start(ToolKind::Move, &[bar]);
    tools.point(Taken {
        at: [x, y],
        z,
        snap: Some(SnapRef {
            object: base.object,
            snap: base.snap,
            which: base.which,
            with: base.with,
        }),
        typed: false,
    });
    let send = tools.input("@2,2", None).sends.pop().unwrap();
    assert_eq!(send.template.unwrap().sheets, ["S-1", "S-2"]);
    assert_eq!(send.change_set["operations"][0]["from"], json!([x, y, 0]));
    let reply = apply(send.change_set);
    assert!(reply.ok, "{:#?}", reply.error);
    let report = reply.result.unwrap();
    assert_eq!((report.landed, report.failed), (2, 0));
    let checks = report.checks.unwrap().result.unwrap();
    assert!(checks.passed, "{}", checks.message);

    for sheet in ["S-1", "S-2"] {
        let drawing = read_dwg(&set.join(format!("dwg/{sheet}.dwg"))).unwrap();
        let [Object::Polyline(_), Object::Text(_), Object::Line(bar)] = drawing.objects.as_slice()
        else {
            panic!("expected the border, label and bar on {sheet}");
        };
        assert_eq!(bar.from, Point3::new(3.0, 3.0, 0.0));
        assert_eq!(bar.to, Point3::new(6.0, 3.0, 0.0));
    }
    fs::remove_dir_all(set).unwrap();
}
