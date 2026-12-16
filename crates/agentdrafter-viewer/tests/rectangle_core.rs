//! Rectangle's change set against a sheet another client has edited (#172).

use std::fs;
use std::path::Path;

use agentdrafter_core::{change_with, read_dwg, ChangeRequest, Object, Point3, Settings, SnapKind};
use agentdrafter_viewer::tools::{Context, ObjectInfo, Reach, SnapRef, Taken, ToolKind, Tools};
use serde_json::json;

#[test]
fn rectangle_lands_square_after_its_snap_targets_change() {
    let set = Path::new(env!("CARGO_TARGET_TMPDIR")).join("viewer-rectangle-core");
    let _ = fs::remove_dir_all(&set);
    fs::create_dir_all(&set).unwrap();
    let write = |name: &str, text: &str| fs::write(set.join(name), text).unwrap();
    write("set.yaml", "units: in\noutput: dwg\nrows: rows.yaml\n");
    write("rows.yaml", "rows: [{sheet: S, template: sheet.yaml}]\n");
    write(
        "sheet.yaml",
        "units: in
objects:
  - line: {id: A, from: [0, 0, 0], to: [4, 0, 0]}
  - line: {id: B, from: [2, 2, 3], to: [4, 2, 3]}
",
    );
    let apply = |change_set| {
        let reply = change_with(
            &ChangeRequest {
                set: set.clone(),
                change_set,
                newest_seen: None,
                dry_run: false,
            },
            &Settings::default(),
        );
        assert!(reply.ok, "{:#?}", reply.error);
    };

    let mut t = Tools::default();
    t.load(Context {
        sheet: "S".to_owned(),
        template: Some(Reach {
            path: "sheet.yaml".to_owned(),
            sheets: vec!["S".to_owned()],
        }),
        objects: ["S/A", "S/B"]
            .map(|id| ObjectInfo::of(&json!({"id": id, "type": "line"})))
            .into(),
        ..Context::default()
    });
    let endpoint = |object, at, z| Taken {
        at,
        z,
        snap: Some(SnapRef {
            snap: SnapKind::Endpoint,
            object,
            which: Some("from".to_owned()),
            with: None,
        }),
        typed: false,
    };
    t.start(ToolKind::Rectangle, &[]);
    t.point(endpoint(0, [0.0, 0.0], 0.0));
    // Another client moves A. The viewer has not yet reloaded the sheet.
    apply(json!({"operations": [{"op": "move", "target": {"id": "S/A"}, "by": [1, 1, 0]}]}));
    let mut out = t.point(endpoint(1, [2.0, 2.0], 3.0));
    // B disappears while the rectangle's change set is on its way.
    apply(json!({"operations": [{"op": "delete", "target": {"id": "S/B"}}]}));
    apply(out.sends.pop().unwrap().change_set);

    let drawing = read_dwg(&set.join("dwg/S.dwg")).unwrap();
    let [Object::Line(a), Object::Polyline(rectangle)] = drawing.objects.as_slice() else {
        panic!("expected A and the rectangle in the rebuilt drawing");
    };
    assert_eq!(a.from, Point3::new(1.0, 1.0, 0.0));
    assert!(rectangle.closed);
    assert_eq!(
        rectangle.points,
        [
            Point3::new(0.0, 0.0, 0.0),
            Point3::new(2.0, 0.0, 0.0),
            Point3::new(2.0, 2.0, 0.0),
            Point3::new(0.0, 2.0, 0.0),
        ]
    );
    fs::remove_dir_all(set).unwrap();
}
