//! The registry of commands: every interface takes its commands from it, so
//! each command's input schema must say exactly what the command takes, and
//! what a command makes of its input is decided here, once.

use agentdrafter_core::{
    block_library_schema, change_set_schema, commands, find_command, operations, rows_schema,
    set_schema, sheet_description_schema, template_schema, ErrorCode, Interface, JsonReply,
    Settings,
};
use serde_json::{json, Value};

#[path = "support/ctb.rs"]
mod ctb;
#[path = "support/demo_set.rs"]
mod demo_set;
#[path = "support/snapshot.rs"]
mod snapshot;

/// A reply as plain JSON.
fn plain(reply: &JsonReply) -> Value {
    serde_json::to_value(reply).unwrap()
}

fn run(command: &str, input: Value) -> Value {
    plain(
        &find_command(command)
            .unwrap()
            .run(input, &Settings::default(), Interface::Cli),
    )
}

/// For each command, an input its schema accepts, naming files that are not
/// there, so it is read whole and then fails on the file, not on its shape.
fn samples() -> Vec<(&'static str, Value)> {
    vec![
        (
            "build",
            json!({"source": "missing.yaml", "output": "x.dwg", "overwrite": true, "fonts": ["f"], "no_system_fonts": true}),
        ),
        ("schema", json!({"kind": "change-set"})),
        (
            "measure-text",
            json!({"contents": "PUMP 101", "font": "missing.ttf", "height": 2.5, "width_factor": 0.8, "fonts": [], "no_system_fonts": false}),
        ),
        (
            "render",
            json!({"source": "missing.yaml", "output": "x.png", "overwrite": false, "dpi": 96, "width": 320, "height": 200, "margin": 2, "fonts": ["f"], "no_system_fonts": true}),
        ),
        (
            "display-list",
            json!({"source": "missing", "sheet": "DEMO-001", "tolerance": 0.01, "entry": 2, "fonts": ["f"], "no_system_fonts": true}),
        ),
        (
            "plot",
            json!({"source": "missing.yaml", "output": "x.pdf", "plot_style": "monochrome.ctb", "plot_styles": ["p"], "fonts": ["f"], "no_system_fonts": true}),
        ),
        (
            "stale",
            json!({"output": "missing.png", "source": "missing.yaml"}),
        ),
        (
            "query",
            json!({"source": "missing", "sheet": "DEMO-001", "query": {"kind": "measure", "from": {"id": "DEMO-001/a"}, "to": {"name": "b", "point": "center"}}, "fonts": ["f"], "no_system_fonts": true}),
        ),
        ("operations", json!({})),
        (
            "change",
            json!({"set": "missing", "change_set": {"operations": [{"op": "move", "target": {"id": "DEMO-001/border"}, "by": [1, 0, 0]}], "fixes": ["DEMO-002"]}, "dry_run": true, "fonts": ["f"], "no_system_fonts": true}),
        ),
        ("journal", json!({"set": "missing"})),
        (
            "undo",
            json!({"set": "missing", "change_set": 3, "dry_run": true}),
        ),
        (
            "accept",
            json!({"set": "missing", "despite_failed_checks": true, "newest_seen": 4, "dry_run": true, "fonts": ["f"], "no_system_fonts": true}),
        ),
        (
            "propose",
            json!({"set": "missing", "change_set": {"operations": [{"op": "move", "target": {"id": "DEMO-001/border"}, "by": [1, 0, 0]}]}, "by": "Assistant", "fonts": ["f"], "no_system_fonts": true}),
        ),
        ("proposals", json!({"set": "missing"})),
        (
            "keep",
            json!({"set": "missing", "proposal": 1, "by": "reviewer", "fonts": ["f"], "no_system_fonts": true}),
        ),
        (
            "discard",
            json!({"set": "missing", "proposal": 2, "by": "reviewer"}),
        ),
        (
            "guide",
            json!({"set": "missing", "guide": {"title": "Draw a line", "sheet": "DEMO-001", "steps": [
                {"say": "Make notes current.", "setting": {"current_layer": "notes"}},
                {"say": "Draw it.", "title": "The line", "tool": "line",
                 "points": [{"at": [1, 1], "label": "the start"}, {"at": {"snap": {"id": "DEMO-001/border", "snap": "midpoint", "which": "segments[0]"}}}],
                 "completes": {"op": "add_line", "sheet": "DEMO-001", "from": [1, 1, 0], "to": {"snap": {"id": "DEMO-001/border", "snap": "midpoint", "which": "segments[0]"}}}},
                {"say": "Move it.", "tool": "move", "points": [{"object": {"made_by": 2}}],
                 "completes": {"op": "move", "target": {"made_by": 2}, "by": [0, 1, 0]}}
            ]}, "by": "Assistant", "fonts": ["f"], "no_system_fonts": true}),
        ),
        (
            "guides",
            json!({"set": "missing", "fonts": ["f"], "no_system_fonts": true}),
        ),
        (
            "end-guide",
            json!({"set": "missing", "guide": 1, "by": "reviewer"}),
        ),
        (
            "look-at",
            json!({"set": "missing", "sheet": "DEMO-001", "layout": "Wiring", "selected": ["DEMO-001/border"]}),
        ),
        ("looking-at", json!({"set": "missing"})),
        (
            "check",
            json!({"source": "missing", "sheets": ["DEMO-001"], "fonts": ["f"], "no_system_fonts": true}),
        ),
        (
            "import-blocks",
            json!({"drawing": "missing.dwg", "library": "missing-blocks.yaml", "blocks": ["MARKER"], "replace": true, "units": "mm", "dry_run": true}),
        ),
        (
            "read",
            json!({"source": "missing.dwg", "mirror": "missing.mirror.yaml"}),
        ),
        (
            "convert",
            json!({"source": "missing.dwg", "version": "2010", "output": "missing.2010.dwg", "format": "dwg", "overwrite": false, "allow_loss": false, "dry_run": true}),
        ),
    ]
}

#[test]
fn every_command_has_one_name_and_an_object_schema_for_its_input() {
    let names: Vec<&str> = commands().iter().map(|c| c.name()).collect();
    let samples = samples();
    assert_eq!(
        names,
        samples.iter().map(|(name, _)| *name).collect::<Vec<_>>(),
        "a sample input for every command, in the registry's order"
    );
    for command in commands() {
        assert_eq!(find_command(command.name()).unwrap().name(), command.name());
        let schema = command.input_schema();
        assert_eq!(schema["type"], "object", "{}", command.name());
        assert_eq!(schema["additionalProperties"], false, "{}", command.name());
        jsonschema::validator_for(&schema).expect("a valid JSON Schema");
        assert!(command.does().len() > 40, "{}", command.name());
        let info = command.info();
        assert_eq!(
            (info.name.as_str(), info.input_schema),
            (command.name(), schema)
        );
    }
    assert!(find_command("draw").is_none());
    assert!(find_command("Build").is_none(), "names are matched whole");
}

#[test]
fn each_schema_accepts_what_its_command_reads_and_refuses_what_it_refuses() {
    for (name, sample) in samples() {
        let command = find_command(name).unwrap();
        let validator = jsonschema::validator_for(&command.input_schema()).unwrap();
        assert!(
            validator.is_valid(&sample),
            "{name}'s schema takes {sample}"
        );
        let reply = run(name, sample.clone());
        assert_ne!(
            reply["error"]["code"], "usage",
            "`{name}` reads {sample} whole: {reply}"
        );

        // A key the command does not know is refused by both.
        let mut extra = sample.clone();
        extra["colour"] = json!(1);
        assert!(!validator.is_valid(&extra), "{name}");
        let reply = run(name, extra);
        assert_eq!(reply["ok"], false);
        assert_eq!(reply["error"]["code"], "usage", "{name}: {reply}");
        assert!(reply["error"]["message"]
            .as_str()
            .unwrap()
            .contains("colour"));

        // So is a required key left out, for a command that has one.
        let required = command.input_schema()["required"].clone();
        for key in required.as_array().unwrap() {
            let mut missing = sample.clone();
            missing
                .as_object_mut()
                .unwrap()
                .remove(key.as_str().unwrap());
            assert!(!validator.is_valid(&missing), "{name} without {key}");
            assert_eq!(
                run(name, missing)["error"]["code"],
                "usage",
                "{name} without {key}"
            );
        }
    }

    // `plot_style: null` reads as left out, in `plot` and `render` alike,
    // and both schemas take it; a plot style that is not text or null is
    // refused by both.
    for name in ["plot", "render"] {
        let validator =
            jsonschema::validator_for(&find_command(name).unwrap().input_schema()).unwrap();
        let null = json!({"source": "missing.yaml", "plot_style": null});
        assert!(validator.is_valid(&null), "{name}'s schema takes {null}");
        let reply = run(name, null);
        assert_eq!(
            reply["error"]["code"], "read_failed",
            "`{name}` reads a null plot style as left out, then fails on the file: {reply}"
        );
        assert_eq!(reply["error"]["field"], Value::Null, "{name}: {reply}");
        let number = json!({"source": "missing.yaml", "plot_style": 1});
        assert!(
            !validator.is_valid(&number),
            "{name}'s schema refuses {number}"
        );
        assert_eq!(run(name, number)["ok"], false, "{name}");
    }
}

#[test]
fn a_key_the_schema_does_not_name_is_refused_in_every_kind_of_query() {
    let validator =
        jsonschema::validator_for(&find_command("query").unwrap().input_schema()).unwrap();
    let end = json!({"id": "DEMO-001/border"});
    for (query, key) in [
        (json!({"kind": "find", "name": "title-block"}), "colour"),
        (json!({"kind": "blocks"}), "name"),
        (
            json!({"kind": "attributes", "block": "TITLE_BLOCK"}),
            "colour",
        ),
        (json!({"kind": "measure", "from": end, "to": end}), "colour"),
        (json!({"kind": "extents"}), "typo"),
    ] {
        let taken = json!({"source": "missing", "query": query});
        assert!(validator.is_valid(&taken), "{taken}");
        assert_ne!(
            run("query", taken.clone())["error"]["code"],
            "usage",
            "{taken}"
        );

        let mut refused = taken.clone();
        refused["query"][key] = json!("x");
        assert!(!validator.is_valid(&refused), "{refused}");
        let reply = run("query", refused.clone());
        assert_eq!(reply["error"]["code"], "usage", "{refused}: {reply}");
        assert!(reply["error"]["message"].as_str().unwrap().contains(key));
    }
    // And in an end of a distance.
    let refused = json!({"source": "missing", "query": {
        "kind": "measure", "from": {"id": "DEMO-001/border", "colour": 1}, "to": end}});
    assert!(!validator.is_valid(&refused));
    assert_eq!(run("query", refused)["error"]["code"], "usage");
}

#[test]
fn a_key_the_schema_does_not_name_is_refused_in_a_change_set_and_changes_nothing() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("commands-unknown-key");
    let _ = std::fs::remove_dir_all(&dir);
    let set = dir.join("demo-set");
    demo_set::copy_demo_set(&set);
    let before = snapshot::snapshot(&set);
    let validator =
        jsonschema::validator_for(&find_command("change").unwrap().input_schema()).unwrap();
    let operation = json!({"op": "move", "target": {"id": "DEMO-001/border"}, "by": [0.1, 0, 0]});
    let mut in_operation = operation.clone();
    in_operation["colour"] = json!(1);
    for change_set in [
        json!({"operations": [operation], "colour": 1}),
        json!({"operations": [in_operation]}),
    ] {
        let input = json!({"set": set, "change_set": change_set, "dry_run": false});
        assert!(!validator.is_valid(&input), "{input}");
        let reply = run("change", input.clone());
        assert_eq!(reply["ok"], false, "{input}: {reply}");
        assert!(
            ["unknown_key", "usage"].contains(&reply["error"]["code"].as_str().unwrap()),
            "{reply}"
        );
    }
    // Every record as it was, and no DWG built; only the journal says the
    // attempts were made.
    assert_eq!(snapshot::snapshot(&set), before);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_value_of_the_wrong_shape_is_a_usage_error_naming_it() {
    for (name, input) in [
        ("build", json!({"source": "a.yaml", "fonts": "one-folder"})),
        ("plot", json!({"source": "a.yaml", "plot_styles": [1]})),
        (
            "build",
            json!({"source": "a.yaml", "plot_style": "monochrome.ctb"}),
        ),
        ("undo", json!({"set": "s", "change_set": "first"})),
        ("schema", json!({"kind": "drawing"})),
        (
            "query",
            json!({"source": "s", "query": {"kind": "everything"}}),
        ),
    ] {
        let reply = run(name, input.clone());
        assert_eq!(reply["ok"], false, "{name}: {input}");
        assert_eq!(reply["error"]["code"], "usage", "{name}: {input}: {reply}");
        let validator =
            jsonschema::validator_for(&find_command(name).unwrap().input_schema()).unwrap();
        assert!(
            !validator.is_valid(&input),
            "{name}'s schema refuses {input}"
        );
    }
    let reply = run("build", json!({"source": "a.yaml", "fonts": "one-folder"}));
    assert_eq!(reply["error"]["field"], "fonts");
    for not_an_object in [json!(null), json!([]), json!("build"), json!(3)] {
        let reply = run("operations", not_an_object.clone());
        assert_eq!(reply["error"]["code"], "usage", "{not_an_object}");
    }
}

#[test]
fn a_command_gives_what_the_core_entry_point_gives() {
    for (kind, schema) in [
        (None, sheet_description_schema()),
        (Some("sheet-description"), sheet_description_schema()),
        (Some("block-library"), block_library_schema()),
        (Some("template"), template_schema()),
        (Some("set"), set_schema()),
        (Some("rows"), rows_schema()),
        (Some("change-set"), change_set_schema()),
    ] {
        let input = kind.map_or(json!({}), |kind| json!({ "kind": kind }));
        let reply = run("schema", input);
        assert_eq!(reply, json!({"ok": true, "result": schema}), "{kind:?}");
    }
    let reply = run("operations", json!({}));
    assert_eq!(reply["result"], serde_json::to_value(operations()).unwrap());

    // The reply keeps the order the core gives its fields, not the
    // alphabet's: a look-alike's warning at the top, then the result.
    let reply = find_command("measure-text").unwrap().run(
        json!({"contents": "PUMP 101", "font": "missing.ttf", "height": 2.5}),
        &Settings::default(),
        Interface::Cli,
    );
    let text = serde_json::to_string(&reply).unwrap();
    assert!(
        text.starts_with(
            r#"{"ok":true,"warnings":[{"code":"font_look_alike","font":"missing.ttf","look_alike":"Hershey Roman Simplex","sheets":[]}],"result":{"width":"#
        ),
        "{text}"
    );

    // Drawing-set change schemas hold the strict change-set schema; `change`
    // relaxes `sheet` omission only when `set` ends in `.dwg`.
    let input = find_command("change").unwrap().input_schema();
    let mut own = change_set_schema();
    let defs = own.as_object_mut().unwrap().remove("$defs").unwrap();
    own.as_object_mut().unwrap().remove("$schema");
    assert_eq!(input["else"]["properties"]["change_set"], own);
    assert_eq!(input["$defs"], defs);

    let propose_schema = find_command("propose").unwrap().input_schema();
    assert_eq!(propose_schema["properties"]["change_set"], own);
    assert_eq!(propose_schema["$defs"], defs);

    let sheetless_add =
        json!({"operations": [{"op": "add_line", "from": [0, 0, 0], "to": [1, 1, 0]}]});
    let change_validator = jsonschema::validator_for(&input).unwrap();
    let propose_validator = jsonschema::validator_for(&propose_schema).unwrap();
    let dl_validator =
        jsonschema::validator_for(&find_command("display-list").unwrap().input_schema()).unwrap();

    // Drawing-set commands reject sheetless `add_line`.
    assert!(!change_validator.is_valid(&json!({"set": "demo-set", "change_set": sheetless_add})));
    assert!(!propose_validator.is_valid(&json!({"set": "demo-set", "change_set": sheetless_add})));
    assert!(!propose_validator.is_valid(&json!({"set": "P-101.dwg", "change_set": sheetless_add})));
    assert!(!dl_validator.is_valid(&json!({"source": "demo-set", "change_set": sheetless_add})));

    // `change` on a `.dwg` path accepts sheetless `add_line` and `add_layer`,
    // while still rejecting both `sheet` and `template` together.
    assert!(change_validator.is_valid(&json!({"set": "P-101.dwg", "change_set": sheetless_add})));
    assert!(change_validator.is_valid(&json!({"set": "P-101.DWG", "change_set": sheetless_add})));
    assert!(!change_validator.is_valid(&json!({
        "set": "P-101.dwg",
        "change_set": {"operations": [{"op": "add_line", "sheet": "S", "template": "t.yaml", "from": [0, 0, 0], "to": [1, 1, 0]}]}
    })));
}

#[test]
fn a_folder_is_a_drawing_set_whose_outputs_go_where_its_settings_say() {
    let dir = std::env::temp_dir().join(format!("agentdrafter-commands-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for name in ["build", "plot"] {
        let reply = run(name, json!({"source": dir, "output": "x"}));
        assert_eq!(reply["error"]["code"], "usage", "{name}: {reply}");
        assert!(reply["error"]["message"]
            .as_str()
            .unwrap()
            .contains("is for one sheet description"));
        // Without an output path the folder is read as a set, which has no
        // settings here.
        let reply = run(name, json!({"source": dir}));
        assert_ne!(reply["error"]["code"], "usage", "{name}: {reply}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(
        serde_json::to_value(ErrorCode::Unauthorized).unwrap(),
        "unauthorized"
    );
    assert_eq!(
        serde_json::to_value(ErrorCode::ListenFailed).unwrap(),
        "listen_failed"
    );
}

/// Every file under `folder`, the journal's own among them, with its bytes.
fn every_file(folder: &std::path::Path) -> std::collections::BTreeMap<std::path::PathBuf, Vec<u8>> {
    let mut found = std::collections::BTreeMap::new();
    let mut stack = vec![folder.to_owned()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else {
                found.insert(path.clone(), std::fs::read(&path).unwrap());
            }
        }
    }
    found
}

#[test]
fn a_preview_through_the_registry_writes_nothing_and_rolls_nothing_back() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("commands-preview-journal");
    let _ = std::fs::remove_dir_all(&dir);
    let set = dir.join("demo-set");
    demo_set::copy_demo_set(&set);
    let moved = json!({"operations": [{"op": "move", "target": {"id": "DEMO-001/border"}, "by": [0.1, 0, 0]}]});
    let landed = run("change", json!({"set": set, "change_set": moved}));
    assert_eq!(landed["ok"], true, "{landed}");
    let preview = json!({"source": set, "sheet": "DEMO-001", "change_set": moved});

    // On a set whose journal is finished, the preview is drawn, and every
    // file, the journal's own among them, is as it was.
    let before = every_file(&set);
    assert!(before.contains_key(&set.join(agentdrafter_core::JOURNAL_FILE)));
    let reply = run("display-list", preview.clone());
    assert_eq!(reply["ok"], true, "{}", reply["error"]);
    assert!(reply["result"]["preview"].is_object());
    assert_eq!(every_file(&set), before);

    // Left with a last line written in part, as a process killed while it
    // wrote it leaves it; and with a commit that never finished, the line
    // that marks it done taken away, as one killed before it wrote that.
    let journal = set.join(agentdrafter_core::JOURNAL_FILE);
    let text = std::fs::read_to_string(&journal).unwrap();
    let (rest, last) = text.trim_end().rsplit_once('\n').unwrap();
    assert!(last.contains(r#""state":"done""#), "{last}");
    let torn = format!("{text}{{\"entry\":2,\"kind\":\"chan");
    for (journal_text, says) in [
        (torn, "written only in part"),
        (format!("{rest}\n"), "is pending"),
    ] {
        std::fs::write(&journal, &journal_text).unwrap();
        let before = every_file(&set);
        let reply = run("display-list", preview.clone());
        assert_eq!(reply["ok"], false, "{reply}");
        assert_eq!(reply["error"]["code"], "rollback_failed", "{reply}");
        let message = reply["error"]["message"].as_str().unwrap();
        assert!(message.contains(says), "{message}");
        assert!(message.contains("does not roll that back"), "{message}");
        assert!(reply.get("rolled_back").is_none(), "{reply}");
        assert_eq!(
            every_file(&set),
            before,
            "nothing restored, nothing cut off"
        );
    }
    // Without a change set, the display list rolls it back, as before.
    let reply = run("display-list", json!({"source": set, "sheet": "DEMO-001"}));
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["rolled_back"]["entry"], 1, "{reply}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn sheet_only_requires_a_change_set_and_excludes_all_or_none() {
    let schema = find_command("display-list").unwrap().input_schema();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let moved = json!({"operations": [{"op": "move", "target": {"id": "DEMO-001/border"}, "by": [0.1, 0, 0]}]});
    for input in [
        json!({"source": "demo-set", "sheet_only": true}),
        json!({"source": "demo-set", "sheet_only": false}),
        json!({"source": "demo-set", "change_set": moved, "sheet_only": true, "all_or_none": true}),
    ] {
        assert!(!validator.is_valid(&input), "{input}");
        let reply = run("display-list", input);
        assert_eq!(reply["error"]["code"], "usage", "{reply}");
        assert_eq!(reply["error"]["field"], "sheet_only", "{reply}");
    }
    for only in [true, false] {
        assert!(validator.is_valid(&json!({
            "source": "demo-set", "change_set": moved, "sheet_only": only, "all_or_none": !only
        })));
    }
}

#[test]
fn a_change_set_given_as_null_or_with_an_entry_is_refused_by_the_schema_and_the_command() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("commands-preview-null");
    let _ = std::fs::remove_dir_all(&dir);
    let set = dir.join("demo-set");
    demo_set::copy_demo_set(&set);
    let validator =
        jsonschema::validator_for(&find_command("display-list").unwrap().input_schema()).unwrap();
    let moved = json!({"operations": [{"op": "move", "target": {"id": "DEMO-001/border"}, "by": [0.1, 0, 0]}]});
    let taken = json!({"source": set, "change_set": moved});
    assert!(validator.is_valid(&taken));
    assert!(validator.is_valid(&json!({"source": set, "entry": 1})));
    let null = json!({"source": set, "change_set": null});
    assert!(!validator.is_valid(&null));
    let reply = run("display-list", null);
    assert_eq!(reply["ok"], false, "null is not read as left out: {reply}");
    assert_eq!(reply["error"]["code"], "wrong_type", "{reply}");
    // With an entry, even `null`, which reads as left out.
    for entry in [json!(1), json!(null)] {
        let both = json!({"source": set, "change_set": moved, "entry": entry});
        assert!(!validator.is_valid(&both), "{both}");
        let reply = run("display-list", both);
        assert_eq!(reply["ok"], false, "{reply}");
        assert_eq!(reply["error"]["code"], "bad_value", "{reply}");
        assert_eq!(reply["error"]["field"], "change_set", "{reply}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_proposal_s_schema_and_its_command_refuse_the_same_who_and_number() {
    // Each input the schema refuses, the command refuses as `usage`, and
    // each it takes, the command reads whole.
    let mut cases = vec![
        (
            "propose",
            json!({"set": "missing", "change_set": {"operations": [{"op": "move", "target": {"id": "DEMO-001/border"}, "by": [1, 0, 0]}]}, "by": null}),
            false,
        ),
        (
            "propose",
            json!({"set": "missing", "change_set": {"operations": [{"op": "move", "target": {"id": "DEMO-001/border"}, "by": [1, 0, 0]}]}, "by": "two\nlines"}),
            false,
        ),
        (
            "keep",
            json!({"set": "missing", "proposal": 1, "by": "   "}),
            false,
        ),
        (
            "keep",
            json!({"set": "missing", "proposal": 1, "by": "x".repeat(81)}),
            false,
        ),
        (
            "discard",
            json!({"set": "missing", "proposal": 1, "by": "Assistant (MCP)"}),
            true,
        ),
        (
            "look-at",
            json!({"set": "missing", "sheet": "DEMO-001", "selected": "DEMO-001/border"}),
            false,
        ),
        (
            "look-at",
            json!({"set": "missing", "sheet": "DEMO-001", "selected": [1]}),
            false,
        ),
        (
            "look-at",
            json!({"set": "missing", "sheet": "DEMO-001", "layout": null}),
            true,
        ),
        (
            "look-at",
            json!({"set": "missing", "sheet": "DEMO-001", "selected": vec!["x"; 1001]}),
            false,
        ),
        (
            "keep",
            json!({"set": "missing", "proposal": 2, "by": " reviewer "}),
            true,
        ),
    ];
    for name in ["keep", "discard"] {
        for (proposal, takes) in [
            (json!(1.0), true),
            (json!(u64::MAX), true),
            (serde_json::from_str("18446744073709551616").unwrap(), false),
            (json!(1e20), false),
            (json!(1.5), false),
            (json!(0), false),
            (json!(0.0), false),
            (json!(-1), false),
            (json!(-1.0), false),
            (json!("1"), false),
            (json!(null), false),
            (json!(true), false),
        ] {
            cases.push((name, json!({"set": "missing", "proposal": proposal}), takes));
        }
    }
    for (name, input, takes) in cases {
        let command = find_command(name).unwrap();
        let validator = jsonschema::validator_for(&command.input_schema()).unwrap();
        assert_eq!(
            validator.is_valid(&input),
            takes,
            "{name}'s schema with {input}"
        );
        let reply = run(name, input.clone());
        assert_eq!(
            reply["error"]["code"] == "usage",
            !takes,
            "`{name}` with {input}: {reply}"
        );
    }

    // The one difference, by design (#207): the drafter's names, which the
    // schema takes because the viewer's page sends them, are refused
    // through any other interface.
    let keep = find_command("keep").unwrap();
    let validator = jsonschema::validator_for(&keep.input_schema()).unwrap();
    for by in [" drafter ", "You"] {
        let input = json!({"set": "missing", "proposal": 2, "by": by});
        assert!(validator.is_valid(&input), "the schema takes {input}");
        let reply = run("keep", input.clone());
        assert_eq!(reply["error"]["code"], "usage", "{reply}");
        assert_eq!(reply["error"]["field"], "by", "{reply}");
        let reply = plain(&keep.run(input, &Settings::default(), Interface::Viewer));
        assert_ne!(reply["error"]["code"], "usage", "{reply}");
    }
}

#[test]
fn read_through_the_registry_never_triggers_drawing_set_journal_recovery() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("commands-read-no-recover");
    let _ = std::fs::remove_dir_all(&dir);
    let set = dir.join("demo-set");
    demo_set::copy_demo_set(&set);
    let moved = json!({"operations": [{"op": "move", "target": {"id": "DEMO-001/border"}, "by": [0.1, 0, 0]}]});
    let landed = run("change", json!({"set": set, "change_set": moved}));
    assert_eq!(landed["ok"], true, "{landed}");
    let dwg = set.join("dwg").join("DEMO-001.dwg");
    assert!(dwg.is_file());

    // Leave the journal with a pending commit (strip the final "done" line).
    let journal = set.join(agentdrafter_core::JOURNAL_FILE);
    let text = std::fs::read_to_string(&journal).unwrap();
    let (rest, last) = text.trim_end().rsplit_once('\n').unwrap();
    assert!(last.contains(r#""state":"done""#), "{last}");
    std::fs::write(&journal, format!("{rest}\n")).unwrap();
    let before = every_file(&set);

    // `read --no-mirror` on the set's DWG must NOT recover/mutate the set.
    let reply = run("read", json!({"source": dwg, "no_mirror": true}));
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(reply.get("rolled_back").is_none(), "{reply}");
    assert_eq!(every_file(&set), before, "no-mirror left set untouched");

    // `read` writing a mirror elsewhere must ALSO leave the set untouched.
    let mirror = dir.join("elsewhere.mirror.yaml");
    let reply = run("read", json!({"source": dwg, "mirror": mirror}));
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(reply.get("rolled_back").is_none(), "{reply}");
    assert!(mirror.is_file());
    assert_eq!(every_file(&set), before, "read left set untouched");

    // `query` and `check` on a DWG are strictly read-only and never trigger
    // drawing-set journal recovery. `query find` reads only the DWG itself and
    // succeeds; `query layout` and `check` need the set's template paper for a
    // built DWG, so they refuse an unfinished commit (ADR-0005) without
    // modifying the set.
    let reply = run(
        "query",
        json!({"source": dwg, "query": {"kind": "find", "id": "DEMO-001/border"}}),
    );
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(reply.get("rolled_back").is_none(), "{reply}");
    assert_eq!(reply["result"]["count"], 1, "{reply}");
    assert_eq!(
        every_file(&set),
        before,
        "query find on DWG left set untouched"
    );

    let reply = run("query", json!({"source": dwg, "query": {"kind": "layout"}}));
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(reply["error"]["code"], "rollback_failed", "{reply}");
    assert!(reply.get("rolled_back").is_none(), "{reply}");
    assert_eq!(
        every_file(&set),
        before,
        "query layout on built DWG in pending set left set untouched"
    );

    let reply = run("check", json!({"source": dwg}));
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(reply["error"]["code"], "rollback_failed", "{reply}");
    assert!(reply.get("rolled_back").is_none(), "{reply}");
    assert_eq!(
        every_file(&set),
        before,
        "check on built DWG in pending set left set untouched"
    );

    // A standalone original (built from a sheet description on its own, no set
    // in its build mark) still succeeds cleanly beside the pending set.
    let solo_yaml = dir.join("solo.yaml");
    std::fs::write(
        &solo_yaml,
        "units: mm\nobjects:\n  - line: {from: [0, 0, 0], to: [10, 0, 0]}\n",
    )
    .unwrap();
    assert_eq!(run("build", json!({"source": solo_yaml}))["ok"], true);
    let solo_dwg = dir.join("solo.dwg");
    assert_eq!(
        run(
            "query",
            json!({"source": solo_dwg, "query": {"kind": "layout"}})
        )["ok"],
        true
    );
    assert_eq!(run("check", json!({"source": solo_dwg}))["ok"], true);
    assert_eq!(every_file(&set), before, "pending set still untouched");

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_assistants_reads_refuse_an_unfinished_commit_until_another_caller_recovers_it() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("commands-assistant-recovery");
    let _ = std::fs::remove_dir_all(&dir);
    let set = dir.join("demo-set");
    demo_set::copy_demo_set(&set);
    let moved = json!({"operations": [{"op": "move", "target": {"id": "DEMO-001/border"}, "by": [0.1, 0, 0]}]});
    let change = json!({"set": set, "change_set": moved});
    let landed = run("change", change.clone());
    assert_eq!(landed["ok"], true, "{landed}");
    let dwg = set.join("dwg").join("DEMO-001.dwg");
    assert!(dwg.is_file());

    // Leave the commit pending after its files have been put in place.
    let journal = set.join(agentdrafter_core::JOURNAL_FILE);
    let text = std::fs::read_to_string(&journal).unwrap();
    let (rest, last) = text.trim_end().rsplit_once('\n').unwrap();
    assert!(last.contains(r#""state":"done""#), "{last}");
    std::fs::write(&journal, format!("{rest}\n")).unwrap();
    let before = every_file(&set);

    let assistant = |name: &str, input| {
        plain(&find_command(name).unwrap().run_as_assistant(
            input,
            &Settings::default(),
            Interface::Mcp,
        ))
    };
    let reads = [
        (
            "query",
            json!({"source": set, "query": {"kind": "find", "id": "DEMO-001/border"}}),
        ),
        ("check", json!({"source": set})),
        ("journal", json!({"set": set})),
    ];
    let outputs = [
        ("display-list", json!({"source": set, "sheet": "DEMO-001"})),
        ("stale", json!({"output": dwg})),
    ];
    for (name, input) in reads.iter().chain(&outputs) {
        let reply = assistant(name, input.clone());
        assert_eq!(reply["ok"], false, "{name}: {reply}");
        assert_eq!(reply["error"]["code"], "rollback_failed", "{name}: {reply}");
        assert!(reply["error"]["message"]
            .as_str()
            .unwrap()
            .contains("outside the assistant"));
        assert!(reply.get("rolled_back").is_none(), "{name}: {reply}");
        assert_eq!(every_file(&set), before, "{name}");
    }
    let refused = assistant("change", change);
    assert_eq!(refused["ok"], false, "{refused}");
    assert_eq!(refused["error"]["code"], "usage", "{refused}");
    assert!(refused.get("rolled_back").is_none(), "{refused}");
    assert_eq!(every_file(&set), before);

    // An original bypasses the registry's set check. Its own journal must
    // refuse a torn line without cutting it off or creating a lock.
    let original = dir.join("original.dwg");
    std::fs::copy(&dwg, &original).unwrap();
    let file = agentdrafter_core::original_journal_file(&original).unwrap();
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, r#"{"entry":"#).unwrap();
    let before = every_file(&dir);
    let reply = assistant("journal", json!({"set": original}));
    assert_eq!(reply["error"]["code"], "rollback_failed", "{reply}");
    assert!(reply.get("rolled_back").is_none(), "{reply}");
    assert_eq!(every_file(&dir), before);

    let recovered = run("journal", json!({"set": set}));
    assert_eq!(recovered["ok"], true, "{recovered}");
    assert_eq!(recovered["rolled_back"]["entry"], 1, "{recovered}");
    for (name, input) in reads {
        let reply = assistant(name, input);
        assert_eq!(reply["ok"], true, "{name}: {reply}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn drawing_set_folder_ending_in_dwg_still_runs_journal_recovery_on_query_and_check() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("commands-set-ending-dwg");
    let _ = std::fs::remove_dir_all(&dir);
    for (label, cmd_name, payload) in [
        (
            "query",
            "query",
            json!({"query": {"kind": "find", "id": "DEMO-001/border"}}),
        ),
        ("check", "check", json!({})),
    ] {
        let set = dir.join(format!("{label}-set.DWG"));
        demo_set::copy_demo_set(&set);
        let moved = json!({"operations": [{"op": "move", "target": {"id": "DEMO-001/border"}, "by": [0.1, 0, 0]}]});
        let landed = run("change", json!({"set": set, "change_set": moved}));
        assert_eq!(landed["ok"], true, "{landed}");

        // Leave a pending commit in the journal.
        let journal = set.join(agentdrafter_core::JOURNAL_FILE);
        let text = std::fs::read_to_string(&journal).unwrap();
        let (rest, last) = text.trim_end().rsplit_once('\n').unwrap();
        assert!(last.contains(r#""state":"done""#), "{last}");
        std::fs::write(&journal, format!("{rest}\n")).unwrap();

        let mut input = payload;
        input["source"] = json!(set);
        let reply = run(cmd_name, input);
        assert_eq!(reply["ok"], true, "{label}: {reply}");
        assert!(
            reply.get("rolled_back").is_some(),
            "{label}: directory ending in .DWG must still recover its journal: {reply}"
        );
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn read_schema_and_command_agree_on_mirror_null_and_no_mirror_combination() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("commands-read-schema");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let yaml = dir.join("one.yaml");
    std::fs::write(
        &yaml,
        "units: mm\nobjects:\n  - line: {from: [0, 0, 0], to: [10, 0, 0]}\n",
    )
    .unwrap();
    let built = run("build", json!({"source": yaml}));
    assert_eq!(built["ok"], true, "{built}");
    let dwg = dir.join("one.dwg");
    let custom_mirror = dir.join("custom.mirror.yaml");

    let command = commands().iter().find(|c| c.name() == "read").unwrap();
    let validator = jsonschema::validator_for(&command.input_schema()).unwrap();

    for (input, valid) in [
        (json!({"source": dwg}), true),
        (
            json!({"source": dwg, "mirror": null, "no_mirror": true}),
            true,
        ),
        (
            json!({"source": dwg, "mirror": custom_mirror, "no_mirror": false}),
            true,
        ),
        (
            json!({"source": dwg, "mirror": custom_mirror, "no_mirror": true}),
            false,
        ),
    ] {
        assert_eq!(
            validator.is_valid(&input),
            valid,
            "read schema with {input}"
        );
        let reply = run("read", input.clone());
        assert_eq!(reply["ok"], valid, "read command with {input}: {reply}");
        if !valid {
            assert_eq!(reply["error"]["code"], "usage", "{reply}");
        }
    }

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn render_schema_and_command_agree_on_plot_style_and_monochrome() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("commands-render-schema");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let yaml = dir.join("one.yaml");
    std::fs::write(
        &yaml,
        "units: mm\nobjects:\n  - line: {from: [0, 0, 0], to: [10, 0, 0]}\n",
    )
    .unwrap();
    std::fs::write(dir.join("test.ctb"), ctb::made_up_ctb(&[])).unwrap();

    let command = commands().iter().find(|c| c.name() == "render").unwrap();
    let validator = jsonschema::validator_for(&command.input_schema()).unwrap();

    for (mut input, valid) in [
        (json!({}), true),
        (json!({"plot_style": null, "monochrome": true}), true),
        (json!({"plot_style": "test.ctb", "monochrome": false}), true),
        (json!({"monochrome": true}), true),
        (json!({"plot_style": "test.ctb"}), true),
        (json!({"plot_style": "test.ctb", "monochrome": true}), false),
        (json!({"plot_style": "", "monochrome": true}), false),
    ] {
        input["source"] = json!(yaml);
        input["plot_styles"] = json!([dir]);
        input["overwrite"] = json!(true);
        assert_eq!(
            validator.is_valid(&input),
            valid,
            "render schema with {input}"
        );
        let reply = run("render", input.clone());
        assert_eq!(reply["ok"], valid, "render command with {input}: {reply}");
        if !valid {
            assert_eq!(reply["error"]["code"], "usage", "{reply}");
            assert_eq!(reply["error"]["field"], "monochrome", "{reply}");
        }
    }

    std::fs::remove_dir_all(&dir).unwrap();
}
