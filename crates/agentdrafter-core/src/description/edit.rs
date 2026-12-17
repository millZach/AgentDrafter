//! Edits a record in place: a template's objects, a row's own objects and a
//! row's values, as an operation of a change set asks (`crate::change`).
//!
//! The file is read into the strict YAML tree, which keeps where each node
//! is written. An edit changes the tree; the new text rewrites only the
//! objects and values the edits touched, each in the style it was written
//! in, and keeps every other byte of the file, comments included. An object
//! added goes after the list's last, an object deleted takes its lines with
//! it, and a row that had no objects gains `objects:`.
//!
//! The new text is read back before anything is saved and must read as the
//! tree the edits made; a text that does not is refused.
//!
//! A block library's blocks are edited one block at a time: a block an
//! edit sets is written again whole, a key to a line, in the place of its
//! entry, and a block added goes after the library's last; every other
//! block, and every other byte, stays as it was.
//!
//! IDs stay put. An object an edit adds is given an `id` by the caller, and
//! deleting an object writes the place of each later object that has no
//! `id` as its `id`, such as `objects[3]`, so that no object's ID moves.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use super::blocks::tag_in_capitals;
use super::emit::{number_text, scalar_text, Context, Emitter};
use super::ids::{COPY_OF_KEY, ID_KEY, NAME_KEY};
use super::leader::{ANNOTATION_KEYS, TEXT_CONTENT_KEYS};
use super::objects::{article, BLOCK_OBJECT_TYPES, OBJECT_TYPES};
use super::parts::{parts_of, Part};
use super::polyline::VERTEX_KEYS;
use super::set::ROW_OBJECTS_KEY;
use super::strict_yaml::{self, index_path, key_path, Entry, Kind, Node, Source, Style};
use super::template::{Carries, ROW_KEY};
use crate::error::{Error, ErrorCode};
use crate::units::{parse_length, LengthError, Unit};

mod cells;
mod transform;
pub(crate) use cells::{Axis, TableEdit, TableEdited};
pub(crate) use transform::{How, Resolved, Transform};

/// A list of objects in a record: a template's own, at `objects`, or one
/// row's, at `rows[N].objects`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum ObjectList {
    Template,
    Row(usize),
}

impl ObjectList {
    /// The path of the list in its file, such as `rows[1].objects`.
    pub(crate) fn path(self) -> String {
        match self {
            ObjectList::Template => "objects".to_owned(),
            ObjectList::Row(row) => key_path(&index_path("rows", row), ROW_OBJECTS_KEY),
        }
    }

    /// The place of the list's object at `index`, such as `objects[3]`,
    /// which is the object's ID in its file when it has no `id`.
    pub(crate) fn place(self, index: usize) -> String {
        index_path(&self.path(), index)
    }
}

/// One object of a list as the record writes it now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Listed {
    /// The ID it carries in its file: its `id`, or its place.
    pub id: String,
    /// Whether the file writes its `id`.
    pub written: bool,
    pub name: Option<String>,
    /// Its type, such as `line`.
    pub kind: String,
}

/// An edit of a multileader's leader lines.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum LeaderLineEdit {
    /// Adds a leader line through `points`, in the declared unit, from its
    /// arrow's point; the point where the leader lines meet the landing is
    /// appended.
    Add { points: Vec<[f64; 3]> },
    /// Deletes the leader line at `leader`, counted from 0.
    Delete { leader: usize },
}

/// What a change did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Changed {
    /// Whether the object's keys were edited.
    pub edited: bool,
    /// How the template takes a text's contents from the row and the text
    /// to set them to, when the change set the contents of a text whose
    /// template takes them from the row.
    pub from_row: Option<(FromRow, String)>,
    /// The key whose text is set in the row instead of the object.
    pub from_row_key: Option<&'static str>,
}

/// How a template takes a value from the row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FromRow {
    /// Whole, as the row's value of this name, `{row: NAME}`.
    Whole(String),
    /// As a list of parts, plain text and values from the row joined in
    /// order (#102).
    Parts(Vec<Part>),
}

/// An insert in a list of objects, or among a block's: its place in the
/// list, the block it inserts, and each attribute value it gives, by tag,
/// as the record writes the value, such as `B` or `{row: REV}`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct InsertValues {
    pub index: usize,
    pub block: String,
    pub values: Vec<GivenValue>,
}

/// A value an insert's record gives for an attribute.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GivenValue {
    /// The tag as the record writes it, which may be in lowercase.
    pub key: String,
    /// The tag in capitals, as the block keeps it.
    pub tag: String,
    /// The value as the record writes it, such as `B`, `{row: REV}` or, for
    /// a tag the block defines more than once, `[A, B]`.
    pub text: String,
    /// Whether the value is a bare null, which takes the default.
    pub null: bool,
    /// Each item of the value, as the record writes it, when it is a list;
    /// none for an item written as a bare null.
    pub items: Option<Vec<Option<String>>>,
    /// Whether the value is a list of parts by its shape: plain text and
    /// values from the row, one at least (#102).
    pub parts: bool,
}

impl GivenValue {
    /// What fitting this value to a block that now carries its tag
    /// `carried` times would take away, as AutoCAD's ATTSYNC does: the whole
    /// value when the block no longer carries the tag, and each item past
    /// the last occurrence it keeps, with its occurrence, counted from 1.
    /// None when the value fits as it is; an empty list when it changes
    /// shape only, a single value becoming a list or a list of one a single
    /// value.
    pub(crate) fn unfitted(&self, carried: usize) -> Option<Vec<(Option<usize>, String)>> {
        let past = |items: &[Option<String>], keep: usize| -> Vec<(Option<usize>, String)> {
            items
                .iter()
                .enumerate()
                .skip(keep)
                .filter_map(|(i, item)| item.clone().map(|text| (Some(i + 1), text)))
                .collect()
        };
        match (carried, &self.items) {
            (0, _) => Some(vec![(None, self.text.clone())]),
            (1, None) => None,
            // A list of parts is one value, of a tag carried once.
            (1, Some(_)) if self.parts => None,
            (1, Some(items)) => Some(past(items, 1)),
            (_, None) if self.null => None,
            (_, None) => Some(Vec::new()),
            (n, Some(items)) if items.len() > n => Some(past(items, n)),
            (_, Some(_)) => None,
        }
    }
}

/// What setting an attribute did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AttributeSet {
    /// The insert's attribute was written.
    Written,
    /// The template takes the attribute's value from the row, whole or in
    /// parts: the row's values are set in the sheet's row, not here.
    FromRow(FromRow),
}

/// A record file being edited.
pub(crate) struct RecordFile {
    pub(crate) path: PathBuf,
    /// The text as read, without a byte-order mark.
    text: String,
    bom: bool,
    newline: &'static str,
    root: Node,
    lists: Vec<(ObjectList, ListState)>,
    values: Vec<ValueEdit>,
    /// The row values an edit added, by row and name, in the order added.
    added_values: Vec<(usize, String)>,
    /// The tables at the top of the file an edit changed, such as
    /// `layers`, each written again whole, one entry to a line, unless
    /// edits only added to it ([`RecordFile::table_append`]).
    tables: Vec<String>,
    /// The tables an edit changed otherwise than by adding an entry.
    rewritten: Vec<String>,
    /// Rows whose `groups:` mapping was added or edited.
    row_groups: Vec<usize>,
    /// The blocks of a block library an edit set or changed, each written
    /// again whole on its own lines.
    blocks: Vec<BlockEdit>,
}

/// A block of a block library an edit set or changed.
struct BlockEdit {
    name: String,
    /// The lines its entry was written on, from the start of its key's
    /// line to just after its value's last line, and the column of its
    /// key; none for a block the file did not have.
    lines: Option<(usize, usize, usize)>,
}

/// What became of one list's objects: where the file wrote each at first,
/// and for each object now, which one it was and which operations touched
/// it.
struct ListState {
    /// Whether the list was written in the file.
    existed: bool,
    /// Where the file wrote each object, in its first order.
    sources: Vec<Option<Source>>,
    /// Each object now, in order.
    items: Vec<Item>,
}

struct Item {
    /// Its place in the file as read, or `None` for an object added.
    origin: Option<usize>,
    edited: bool,
    /// The operations that touched it, by their place in the change set,
    /// in the order they did, each with what it set.
    touches: Vec<(usize, Touch)>,
}

/// What an operation set in an object.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Touch {
    /// The whole object, which it added.
    Whole,
    /// These keys, such as `layer` or `attributes.REV`.
    Keys(Vec<String>),
    /// These places, each with the key of the operation that gave its
    /// value, such as a table's cell `cells[2][1]` that an add_row's
    /// `cells[1]` gave. A place moves when a later edit moves it; the
    /// operation's key does not.
    Given(Vec<(String, String)>),
}

/// Whether setting the value at `set` set the value at `key`, each a path
/// within an object such as `layer`, `points[2]` or `attributes.REV`.
fn path_covers(set: &str, key: &str) -> bool {
    key == set
        || key.starts_with(&format!("{set}."))
        || key.starts_with(&format!("{set}["))
        || set.starts_with(&format!("{key}."))
}

impl Touch {
    /// Whether it set the value at `key`, a path within the object.
    fn covers(&self, key: &str) -> bool {
        match self {
            Touch::Whole => true,
            Touch::Keys(keys) => keys.iter().any(|set| path_covers(set, key)),
            Touch::Given(given) => given.iter().any(|(set, _)| path_covers(set, key)),
        }
    }
}

/// The place within an object an operation set that covers a place
/// blamed on it, and the key of the operation that gave its value, when
/// the touch keeps one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Matched {
    pub path: String,
    pub given: Option<String>,
}

/// Where values added to a row go among the values the file writes there:
/// before the value at a place, or after it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ValueAnchor {
    Before(usize),
    After(usize),
}

/// A row's value an edit set: where its old text was written.
struct ValueEdit {
    row: usize,
    name: String,
    source: Source,
    key_end: usize,
    key_column: usize,
    in_flow: bool,
}

impl RecordFile {
    /// The record whose text, read from `path`, is `text`.
    pub(crate) fn from_text(path: &Path, text: String) -> Result<Self, Error> {
        let bom = text.starts_with('\u{FEFF}');
        let text = if bom {
            text['\u{FEFF}'.len_utf8()..].to_owned()
        } else {
            text
        };
        let root = strict_yaml::read(&text)
            .map_err(|e| e.or_in_file(path))?
            .ok_or_else(|| Error::new(ErrorCode::MissingKey, "the file is empty").in_file(path))?;
        let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
        Ok(Self {
            path: path.to_owned(),
            text,
            bom,
            newline,
            root,
            lists: Vec::new(),
            values: Vec::new(),
            added_values: Vec::new(),
            tables: Vec::new(),
            rewritten: Vec::new(),
            row_groups: Vec::new(),
            blocks: Vec::new(),
        })
    }

    /// Whether any edit has been made.
    pub(crate) fn changed(&self) -> bool {
        !self.values.is_empty()
            || !self.added_values.is_empty()
            || !self.tables.is_empty()
            || !self.row_groups.is_empty()
            || !self.blocks.is_empty()
            || self.lists.iter().any(|(_, state)| state.dirty())
    }

    /// The type name of the object of `list` at `index`, such as `line` or
    /// `table`, as the record writes it now.
    pub(crate) fn object_kind(&self, list: ObjectList, index: usize) -> Option<&str> {
        self.items(list)?
            .get(index)
            .and_then(|item| object_parts(item).0)
    }

    /// The objects of `list` as the record writes them now. A row with no
    /// objects has none.
    pub(crate) fn objects(&self, list: ObjectList) -> Vec<Listed> {
        let Some(items) = self.items(list) else {
            return Vec::new();
        };
        items
            .iter()
            .enumerate()
            .map(|(i, item)| {
                let (kind, keys) = object_parts(item);
                let id = keys.and_then(|k| scalar_of(k, ID_KEY));
                Listed {
                    written: id.is_some(),
                    id: id.map_or_else(|| list.place(i), str::to_owned),
                    name: keys.and_then(|k| scalar_of(k, NAME_KEY)).map(str::to_owned),
                    kind: kind.unwrap_or_default().to_owned(),
                }
            })
            .collect()
    }

    /// The names `table`, such as `layers`, defines, in the file's order.
    pub(crate) fn table_names(&self, table: &str) -> Vec<String> {
        match mapping_entry(&self.root, table).map(|t| &t.kind) {
            Some(Kind::Mapping(entries)) => entries.iter().map(|e| e.key.clone()).collect(),
            _ => Vec::new(),
        }
    }

    /// The entry `name` of `table` as one line of the record's YAML, such
    /// as `{color: red}`; none when the table does not define it.
    pub(crate) fn table_entry_text(&self, table: &str, name: &str) -> Option<String> {
        let Some(Kind::Mapping(entries)) = mapping_entry(&self.root, table).map(|t| &t.kind) else {
            return None;
        };
        entries
            .iter()
            .find(|e| e.key == name)
            .map(|e| self.emitter().flow(&e.value))
    }

    /// The text value of `key` in the entry `name` of `table`, such as a
    /// layer's `locked`.
    pub(crate) fn table_value(&self, table: &str, name: &str, key: &str) -> Option<String> {
        let Some(Kind::Mapping(entries)) = mapping_entry(&self.root, table).map(|t| &t.kind) else {
            return None;
        };
        let entry = entries.iter().find(|e| e.key == name)?;
        let Kind::Mapping(keys) = &entry.value.kind else {
            return None;
        };
        scalar_of(keys, key).map(str::to_owned)
    }

    /// The names of the entries of `table` whose `key` is `value`, such as
    /// the layers whose linetype is `DASHED`.
    pub(crate) fn table_users(&self, table: &str, key: &str, value: &str) -> Vec<String> {
        let Some(Kind::Mapping(entries)) = mapping_entry(&self.root, table).map(|t| &t.kind) else {
            return Vec::new();
        };
        entries
            .iter()
            .filter(|e| match &e.value.kind {
                Kind::Mapping(keys) => scalar_of(keys, key) == Some(value),
                _ => false,
            })
            .map(|e| e.key.clone())
            .collect()
    }

    /// Adds the entry `name`, with `keys` written in the order of
    /// `order`, to `table` at the top of the file, making the table when
    /// the file has none.
    pub(crate) fn table_add(
        &mut self,
        table: &str,
        order: &[&str],
        name: &str,
        keys: &Map<String, Value>,
    ) -> Result<(), Error> {
        let mut ordered: Vec<(&String, &Value)> = keys.iter().collect();
        ordered.sort_by_key(|(key, _)| order.iter().position(|k| k == key).unwrap_or(order.len()));
        let value = Node::new(Kind::Mapping(
            ordered
                .into_iter()
                .map(|(key, value)| new_entry(key, node_of(value)))
                .collect(),
        ));
        self.table_mut(table)?.push(new_entry(name, value));
        self.note_table(table);
        Ok(())
    }

    /// Sets keys of the entry `name` of `table`: each key of `set` to its
    /// new value, and a null takes a key away. An entry the file does not
    /// write, such as layer `0`, is made.
    pub(crate) fn table_change(
        &mut self,
        table: &str,
        order: &[&str],
        name: &str,
        set: &Map<String, Value>,
    ) -> Result<(), Error> {
        let entries = self.table_mut(table)?;
        if !entries.iter().any(|e| e.key == name) {
            entries.push(new_entry(name, Node::new(Kind::Mapping(Vec::new()))));
        }
        let entry = entries
            .iter_mut()
            .find(|e| e.key == name)
            .expect("just made");
        if !matches!(entry.value.kind, Kind::Mapping(_)) {
            entry.value = Node::new(Kind::Mapping(Vec::new()));
        }
        let Kind::Mapping(keys) = &mut entry.value.kind else {
            unreachable!("a mapping")
        };
        for (key, value) in set {
            let position = keys.iter().position(|e| e.key == *key);
            match (value, position) {
                (Value::Null, Some(p)) => {
                    keys.remove(p);
                }
                (Value::Null, None) => {}
                (value, Some(p)) => keys[p].value = node_of(value),
                (value, None) => keys.push(new_entry(key, node_of(value))),
            }
        }
        keys.sort_by_key(|k| {
            order
                .iter()
                .position(|o| *o == k.key)
                .unwrap_or(order.len())
        });
        self.note_rewrite(table);
        Ok(())
    }

    /// Sets keys of the template's or named layout's `page_setup` (`PAGESETUP`):
    /// each key of `set` takes its new value, and `null` takes a key away.
    pub(crate) fn set_page_setup(
        &mut self,
        layout: Option<&str>,
        set: &Map<String, Value>,
    ) -> Result<String, Error> {
        use super::page_setup::{PAGE_SETUP_KEY, PAGE_SETUP_KEYS};
        fn apply_patch(entries: &mut Vec<Entry>, set: &Map<String, Value>) {
            // Switching away from `window` drops a carried `window`; setting
            // `center: true` clears a carried non-zero `offset`.
            if matches!(
                set.get("area").and_then(Value::as_str),
                Some("extents" | "layout")
            ) && !set.contains_key("window")
            {
                entries.retain(|e| e.key != "window");
            }
            if set.get("center") == Some(&Value::Bool(true)) && !set.contains_key("offset") {
                entries.retain(|e| e.key != "offset");
            }
            for (key, value) in set {
                let pos = entries.iter().position(|e| e.key == *key);
                match (value, pos) {
                    (Value::Null, Some(p)) => {
                        entries.remove(p);
                    }
                    (Value::Null, None) => {}
                    (value, Some(p)) => entries[p].value = node_of(value),
                    (value, None) => entries.push(new_entry(key, node_of(value))),
                }
            }
            entries.sort_by_key(|k| {
                PAGE_SETUP_KEYS
                    .iter()
                    .position(|o| *o == k.key)
                    .unwrap_or(PAGE_SETUP_KEYS.len())
            });
        }
        let Some(target_layout) = layout else {
            let entries = self.table_mut(PAGE_SETUP_KEY)?;
            apply_patch(entries, set);
            self.note_rewrite(PAGE_SETUP_KEY);
            return Ok("page setup".to_owned());
        };
        let path = self.path.clone();
        let Kind::Mapping(root_entries) = &mut self.root.kind else {
            return Err(record_shape_in("a mapping", &path));
        };
        if let Some(layouts_entry) = root_entries.iter_mut().find(|e| e.key == "layouts") {
            let Kind::Sequence(items) = &mut layouts_entry.value.kind else {
                return Err(record_shape_in("a list under `layouts`", &path));
            };
            let mut names = Vec::new();
            let mut found = None;
            for (i, item) in items.iter().enumerate() {
                let item_name = match &item.kind {
                    Kind::Scalar(s) => Some(s.as_str()),
                    Kind::Mapping(m) => scalar_of(m, "name"),
                    _ => None,
                };
                if let Some(n) = item_name {
                    names.push(n.to_owned());
                    if n.eq_ignore_ascii_case(target_layout) {
                        found = Some((i, n.to_owned()));
                    }
                }
            }
            let Some((idx, resolved)) = found else {
                return Err(Error::new(
                    ErrorCode::UnknownName,
                    format!(
                        "the template has no layout `{target_layout}`; its layouts: {}",
                        names.join(", ")
                    ),
                )
                .at_field("layout"));
            };
            if let Kind::Scalar(s) = &items[idx].kind {
                let owned = s.clone();
                items[idx] = Node::new(Kind::Mapping(vec![new_entry(
                    "name",
                    Node::new(Kind::Scalar(owned)),
                )]));
            }
            let Kind::Mapping(layout_map) = &mut items[idx].kind else {
                return Err(record_shape_in("a layout mapping", &path));
            };
            if !layout_map.iter().any(|e| e.key == PAGE_SETUP_KEY) {
                layout_map.push(new_entry(
                    PAGE_SETUP_KEY,
                    Node::new(Kind::Mapping(Vec::new())),
                ));
            }
            let ps_entry = layout_map
                .iter_mut()
                .find(|e| e.key == PAGE_SETUP_KEY)
                .expect("just made");
            if ps_entry.value.is_bare_null() || !matches!(ps_entry.value.kind, Kind::Mapping(_)) {
                ps_entry.value = Node::new(Kind::Mapping(Vec::new()));
            }
            let Kind::Mapping(ps_entries) = &mut ps_entry.value.kind else {
                unreachable!()
            };
            apply_patch(ps_entries, set);
            self.note_rewrite("layouts");
            return Ok(format!("layout `{resolved}`'s page setup"));
        }
        if let Some(layout_entry) = root_entries.iter_mut().find(|e| e.key == "layout") {
            let existing_name = match &layout_entry.value.kind {
                Kind::Scalar(s) => Some(s.clone()),
                Kind::Mapping(m) => scalar_of(m, "name").map(str::to_owned),
                _ => None,
            };
            let Some(resolved) = existing_name else {
                return Err(record_shape_in(
                    "a layout name or mapping under `layout`",
                    &path,
                ));
            };
            if !resolved.eq_ignore_ascii_case(target_layout) {
                return Err(Error::new(
                    ErrorCode::UnknownName,
                    format!(
                        "the template has no layout `{target_layout}`; its layout is `{resolved}`"
                    ),
                )
                .at_field("layout"));
            }
            if matches!(layout_entry.value.kind, Kind::Scalar(_)) {
                layout_entry.value = Node::new(Kind::Mapping(vec![new_entry(
                    "name",
                    Node::new(Kind::Scalar(resolved.clone())),
                )]));
            }
            let Kind::Mapping(layout_map) = &mut layout_entry.value.kind else {
                unreachable!()
            };
            if !layout_map.iter().any(|e| e.key == PAGE_SETUP_KEY) {
                layout_map.push(new_entry(
                    PAGE_SETUP_KEY,
                    Node::new(Kind::Mapping(Vec::new())),
                ));
            }
            let ps_entry = layout_map
                .iter_mut()
                .find(|e| e.key == PAGE_SETUP_KEY)
                .expect("just made");
            if ps_entry.value.is_bare_null() || !matches!(ps_entry.value.kind, Kind::Mapping(_)) {
                ps_entry.value = Node::new(Kind::Mapping(Vec::new()));
            }
            let Kind::Mapping(ps_entries) = &mut ps_entry.value.kind else {
                unreachable!()
            };
            apply_patch(ps_entries, set);
            self.note_rewrite("layout");
            return Ok(format!("layout `{resolved}`'s page setup"));
        }
        Err(Error::new(
            ErrorCode::UnknownName,
            format!(
                "the template has no layout `{target_layout}`; it is drawn in model space alone \
                 (omit `layout` to set the sheet's model-space page setup)"
            ),
        )
        .at_field("layout"))
    }

    /// Renames the entry `name` of `table` to `to`.
    pub(crate) fn table_rename(&mut self, table: &str, name: &str, to: &str) -> Result<(), Error> {
        let entries = self.table_mut(table)?;
        if let Some(entry) = entries.iter_mut().find(|e| e.key == name) {
            to.clone_into(&mut entry.key);
        }
        self.note_rewrite(table);
        Ok(())
    }

    /// Sets `key` to `to` in every entry of `table` where it is `from`,
    /// such as each layer's linetype when the linetype is renamed.
    pub(crate) fn table_rename_values(&mut self, table: &str, key: &str, from: &str, to: &str) {
        if self.table_users(table, key, from).is_empty() {
            return;
        }
        let Some(Kind::Mapping(entries)) =
            mapping_entry_mut(&mut self.root, table).map(|t| &mut t.kind)
        else {
            return;
        };
        for entry in entries {
            if let Kind::Mapping(keys) = &mut entry.value.kind {
                for k in keys.iter_mut().filter(|k| k.key == key) {
                    if matches!(&k.value.kind, Kind::Scalar(text) if text == from) {
                        k.value = Node::scalar(to.to_owned());
                    }
                }
            }
        }
        self.note_rewrite(table);
    }

    /// Takes the entry `name` away from `table`.
    pub(crate) fn table_delete(&mut self, table: &str, name: &str) -> Result<(), Error> {
        self.table_mut(table)?.retain(|e| e.key != name);
        self.note_rewrite(table);
        Ok(())
    }

    /// Reads a top-level scalar key from the file, if present.
    pub(crate) fn top_scalar(&self, key: &str) -> Option<String> {
        let Kind::Mapping(entries) = &self.root.kind else {
            return None;
        };
        scalar_of(entries, key).map(str::to_owned)
    }

    /// Sets or updates a top-level scalar key in the file (such as
    /// `annotation_scale` or `anno_all_visible`), creating it before `objects`
    /// when not yet written.
    pub(crate) fn set_top_scalar(&mut self, key: &str, value: Value) -> Result<(), Error> {
        let path = self.path.clone();
        let Kind::Mapping(entries) = &mut self.root.kind else {
            return Err(record_shape_in("a mapping", &path));
        };
        let node = node_of(&value);
        if let Some(entry) = entries.iter_mut().find(|e| e.key == key) {
            entry.value = node;
        } else {
            let pos = entries
                .iter()
                .position(|e| e.key == "objects")
                .unwrap_or(entries.len());
            entries.insert(pos, new_entry(key, node));
        }
        self.note_rewrite(key);
        Ok(())
    }

    /// Updates a template's annotation scale settings (`CANNOSCALE`,
    /// `ANNOALLVISIBLE`, `SCALELISTEDIT`): adds or removes entries in
    /// `annotation_scales`, sets `annotation_scale`, and sets `anno_all_visible`.
    pub(crate) fn set_annotation_scale(
        &mut self,
        scale: Option<&str>,
        anno_all_visible: Option<bool>,
        add_scales: &std::collections::BTreeMap<String, [f64; 2]>,
        remove_scales: &[String],
    ) -> Result<String, Error> {
        use super::annotation_scale::{
            ANNOTATION_SCALES_KEY, ANNOTATION_SCALE_KEY, ANNO_ALL_VISIBLE_KEY,
        };
        let mut parts: Vec<String> = Vec::new();
        if !add_scales.is_empty() || !remove_scales.is_empty() {
            let entries = self.table_mut(ANNOTATION_SCALES_KEY)?;
            for (name, [paper, drawing]) in add_scales {
                let pair = node_of(&serde_json::json!([paper, drawing]));
                if let Some(existing) = entries
                    .iter_mut()
                    .find(|e| e.key.eq_ignore_ascii_case(name))
                {
                    existing.key = name.clone();
                    existing.value = pair;
                } else {
                    entries.push(new_entry(name, pair));
                }
            }
            for name in remove_scales {
                if !entries.iter().any(|e| e.key.eq_ignore_ascii_case(name)) {
                    return Err(Error::new(
                        ErrorCode::UnknownName,
                        format!("unknown annotation scale `{name}` in `annotation_scales`"),
                    )
                    .at_field("remove_scales"));
                }
                entries.retain(|e| !e.key.eq_ignore_ascii_case(name));
            }
            self.note_rewrite(ANNOTATION_SCALES_KEY);
            if !add_scales.is_empty() {
                let names: Vec<&str> = add_scales.keys().map(String::as_str).collect();
                parts.push(format!("scales added/updated: {}", names.join(", ")));
            }
            if !remove_scales.is_empty() {
                parts.push(format!("scales removed: {}", remove_scales.join(", ")));
            }
        }
        if let Some(scale_name) = scale {
            self.set_top_scalar(ANNOTATION_SCALE_KEY, Value::String(scale_name.to_owned()))?;
            parts.push(format!("annotation_scale = `{scale_name}`"));
        }
        if let Some(visible) = anno_all_visible {
            self.set_top_scalar(ANNO_ALL_VISIBLE_KEY, Value::Bool(visible))?;
            parts.push(format!("anno_all_visible = {visible}"));
        }
        Ok(parts.join("; "))
    }

    /// Updates a template's drawing-wide point display style (`PDMODE` /
    /// `PDSIZE` via `set_point_style` / `DDPTYPE`).
    pub(crate) fn set_point_style(
        &mut self,
        pdmode: Option<i16>,
        pdsize: Option<f64>,
    ) -> Result<String, Error> {
        use super::extra::{PDMODE_KEY, PDSIZE_KEY};
        let mut parts: Vec<String> = Vec::new();
        if let Some(mode) = pdmode {
            self.set_top_scalar(PDMODE_KEY, Value::Number(mode.into()))?;
            parts.push(format!("pdmode = {mode}"));
        }
        if let Some(size) = pdsize {
            self.set_top_scalar(PDSIZE_KEY, serde_json::json!(size))?;
            parts.push(format!("pdsize = {size}"));
        }
        Ok(parts.join("; "))
    }

    /// Adds or updates a named multiline style under `mline_styles:`
    /// (`add_mline_style` / `MLSTYLE`). Returns `true` if an existing style
    /// with the same name was updated, `false` if a new style was added.
    pub(crate) fn add_mline_style(
        &mut self,
        name: &str,
        style: &Map<String, Value>,
    ) -> Result<bool, Error> {
        use super::extra::{MLINE_STYLES_KEY, MLINE_STYLE_KEYS};
        let mut ordered: Vec<(&String, &Value)> = style.iter().collect();
        ordered.sort_by_key(|(key, _)| {
            MLINE_STYLE_KEYS
                .iter()
                .position(|k| k == key)
                .unwrap_or(MLINE_STYLE_KEYS.len())
        });
        let value = Node::new(Kind::Mapping(
            ordered
                .into_iter()
                .map(|(k, v)| new_entry(k, node_of(v)))
                .collect(),
        ));
        let entries = self.table_mut(MLINE_STYLES_KEY)?;
        let updated = if let Some(existing) = entries
            .iter_mut()
            .find(|e| e.key.eq_ignore_ascii_case(name))
        {
            existing.key = name.to_owned();
            existing.value = value;
            true
        } else {
            entries.push(new_entry(name, value));
            false
        };
        self.note_rewrite(MLINE_STYLES_KEY);
        Ok(updated)
    }

    /// Reads an object's explicit `annotative` flag (if written) and
    /// `annotation_scales` list (if written).
    pub(crate) fn object_annotation_state(
        &self,
        list: ObjectList,
        index: usize,
    ) -> (Option<bool>, Vec<String>) {
        use super::annotation_scale::{ANNOTATION_SCALES_KEY, ANNOTATIVE_KEY};
        let Some(keys) = self
            .items(list)
            .and_then(|items| items.get(index))
            .and_then(|item| object_parts(item).1)
        else {
            return (None, Vec::new());
        };
        let annotative = scalar_of(keys, ANNOTATIVE_KEY).and_then(|s| match s {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        });
        let scales = keys
            .iter()
            .find(|e| e.key == ANNOTATION_SCALES_KEY)
            .and_then(|e| match &e.value.kind {
                Kind::Sequence(items) => Some(
                    items
                        .iter()
                        .filter_map(|n| match &n.kind {
                            Kind::Scalar(s) => Some(s.clone()),
                            _ => None,
                        })
                        .collect(),
                ),
                _ => None,
            })
            .unwrap_or_default();
        (annotative, scales)
    }

    /// Updates `annotative` and `annotation_scales` on the object of `list` at
    /// `index` (`OBJECTSCALE`).
    pub(crate) fn set_object_scales(
        &mut self,
        list: ObjectList,
        index: usize,
        annotative: Option<bool>,
        scales: Option<&[String]>,
        operation: usize,
    ) -> Result<(), Error> {
        use super::annotation_scale::{ANNOTATION_SCALES_KEY, ANNOTATIVE_KEY};
        self.state(list);
        let items = self.items_mut(list)?;
        let item = &mut items[index];
        let kind = object_parts(item).0.unwrap_or_default().to_owned();
        let keys = object_keys_mut(item).ok_or_else(|| record_shape(&kind))?;
        let mut touched: Vec<String> = Vec::new();
        if let Some(flag) = annotative {
            if let Some(entry) = keys.iter_mut().find(|k| k.key == ANNOTATIVE_KEY) {
                entry.value = node_of(&Value::Bool(flag));
            } else {
                keys.push(new_entry(ANNOTATIVE_KEY, node_of(&Value::Bool(flag))));
            }
            touched.push(ANNOTATIVE_KEY.to_owned());
        }
        match scales {
            Some(list_vals) if !list_vals.is_empty() => {
                let arr =
                    Value::Array(list_vals.iter().map(|s| Value::String(s.clone())).collect());
                if let Some(entry) = keys.iter_mut().find(|k| k.key == ANNOTATION_SCALES_KEY) {
                    entry.value = node_of(&arr);
                } else {
                    keys.push(new_entry(ANNOTATION_SCALES_KEY, node_of(&arr)));
                }
                touched.push(ANNOTATION_SCALES_KEY.to_owned());
            }
            Some(_) if keys.iter().any(|k| k.key == ANNOTATION_SCALES_KEY) => {
                keys.retain(|k| k.key != ANNOTATION_SCALES_KEY);
                touched.push(ANNOTATION_SCALES_KEY.to_owned());
            }
            _ => {}
        }
        if !touched.is_empty() {
            self.touch(list, index, operation, Touch::Keys(touched));
        }
        Ok(())
    }

    /// The names of the groups defined on `row` (when `Some(row)`) or at the
    /// top level of the template (when `None`), in order.
    pub(crate) fn group_names(&self, row: Option<usize>) -> Vec<String> {
        let parent = match row {
            None => &self.root,
            Some(r) => match self.row_node(r) {
                Some(n) => n,
                None => return Vec::new(),
            },
        };
        match mapping_entry(parent, super::group::GROUPS_KEY).map(|g| &g.kind) {
            Some(Kind::Mapping(entries)) => entries.iter().map(|e| e.key.clone()).collect(),
            _ => Vec::new(),
        }
    }

    /// Reads `(canonical_name, objects, description, selectable)` for group
    /// `name` (case-insensitive) from `row` (`Some`) or top-level template
    /// (`None`).
    pub(crate) fn group_entry(
        &self,
        row: Option<usize>,
        name: &str,
    ) -> Option<(String, Vec<String>, String, bool)> {
        let parent = match row {
            None => &self.root,
            Some(r) => self.row_node(r)?,
        };
        let Kind::Mapping(entries) = &mapping_entry(parent, super::group::GROUPS_KEY)?.kind else {
            return None;
        };
        let entry = entries.iter().find(|e| e.key.eq_ignore_ascii_case(name))?;
        let Kind::Mapping(keys) = &entry.value.kind else {
            return None;
        };
        let objects = match keys
            .iter()
            .find(|k| k.key == "objects")
            .map(|k| &k.value.kind)
        {
            Some(Kind::Sequence(items)) => items
                .iter()
                .filter_map(|item| match &item.kind {
                    Kind::Scalar(s) => Some(s.clone()),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        };
        let description = scalar_of(keys, "description")
            .unwrap_or_default()
            .to_owned();
        let selectable = scalar_of(keys, "selectable")
            .map(|s| !s.eq_ignore_ascii_case("false"))
            .unwrap_or(true);
        Some((entry.key.clone(), objects, description, selectable))
    }

    /// Adds a group entry `name` with `keys` to `row`'s `groups:` mapping.
    pub(crate) fn row_group_add(
        &mut self,
        row: usize,
        name: &str,
        keys: &Map<String, Value>,
    ) -> Result<(), Error> {
        let order = &super::group::GROUP_KEYS;
        let mut ordered: Vec<(&String, &Value)> = keys.iter().collect();
        ordered.sort_by_key(|(key, _)| order.iter().position(|k| k == key).unwrap_or(order.len()));
        let value = Node::new(Kind::Mapping(
            ordered
                .into_iter()
                .map(|(key, value)| new_entry(key, node_of(value)))
                .collect(),
        ));
        self.row_groups_mut(row)?.push(new_entry(name, value));
        self.note_row_groups(row);
        Ok(())
    }

    /// Updates keys of group `name` on `row`'s `groups:` mapping.
    pub(crate) fn row_group_change(
        &mut self,
        row: usize,
        name: &str,
        set: &Map<String, Value>,
    ) -> Result<(), Error> {
        let order = &super::group::GROUP_KEYS;
        let entries = self.row_groups_mut(row)?;
        let Some(entry) = entries.iter_mut().find(|e| e.key == name) else {
            return Ok(());
        };
        if !matches!(entry.value.kind, Kind::Mapping(_)) {
            entry.value = Node::new(Kind::Mapping(Vec::new()));
        }
        let Kind::Mapping(keys) = &mut entry.value.kind else {
            unreachable!("a mapping")
        };
        for (key, value) in set {
            let pos = keys.iter().position(|e| e.key == *key);
            match (value, pos) {
                (Value::Null, Some(p)) => {
                    keys.remove(p);
                }
                (Value::Null, None) => {}
                (value, Some(p)) => keys[p].value = node_of(value),
                (value, None) => keys.push(new_entry(key, node_of(value))),
            }
        }
        keys.sort_by_key(|k| {
            order
                .iter()
                .position(|o| *o == k.key)
                .unwrap_or(order.len())
        });
        self.note_row_groups(row);
        Ok(())
    }

    /// Renames group `name` to `to` in `row`'s `groups:` mapping.
    pub(crate) fn row_group_rename(
        &mut self,
        row: usize,
        name: &str,
        to: &str,
    ) -> Result<(), Error> {
        let entries = self.row_groups_mut(row)?;
        if let Some(entry) = entries.iter_mut().find(|e| e.key == name) {
            to.clone_into(&mut entry.key);
        }
        self.note_row_groups(row);
        Ok(())
    }

    /// Removes group `name` from `row`'s `groups:` mapping.
    pub(crate) fn row_group_delete(&mut self, row: usize, name: &str) -> Result<(), Error> {
        self.row_groups_mut(row)?.retain(|e| e.key != name);
        self.note_row_groups(row);
        Ok(())
    }

    /// Prunes any references matching `deleted_refs` (case-insensitive) from
    /// every group in `row` (`Some(r)`) or top-level template (`None`). Any
    /// group left with zero members is removed so the record remains valid.
    pub(crate) fn prune_group_members(&mut self, row: Option<usize>, deleted_refs: &[String]) {
        if deleted_refs.is_empty() {
            return;
        }
        let matches_deleted = |s: &str| deleted_refs.iter().any(|d| d.eq_ignore_ascii_case(s));
        let parent = match row {
            None => &mut self.root,
            Some(r) => match self.row_node_mut(r) {
                Some(n) => n,
                None => return,
            },
        };
        let Some(Kind::Mapping(entries)) =
            mapping_entry_mut(parent, super::group::GROUPS_KEY).map(|g| &mut g.kind)
        else {
            return;
        };
        let mut changed = false;
        let mut empty_names: Vec<String> = Vec::new();
        for entry in entries.iter_mut() {
            if let Kind::Mapping(keys) = &mut entry.value.kind {
                if let Some(obj_entry) = keys.iter_mut().find(|k| k.key == "objects") {
                    if let Kind::Sequence(items) = &mut obj_entry.value.kind {
                        let before = items.len();
                        items.retain(|item| match &item.kind {
                            Kind::Scalar(s) => !matches_deleted(s),
                            _ => true,
                        });
                        if items.len() != before {
                            changed = true;
                            if items.is_empty() {
                                empty_names.push(entry.key.clone());
                            }
                        }
                    }
                }
            }
        }
        if !empty_names.is_empty() {
            entries.retain(|e| !empty_names.contains(&e.key));
        }
        if changed {
            match row {
                None => self.note_rewrite(super::group::GROUPS_KEY),
                Some(r) => self.note_row_groups(r),
            }
        }
    }

    fn note_row_groups(&mut self, row: usize) {
        if !self.row_groups.contains(&row) {
            self.row_groups.push(row);
        }
    }

    fn row_groups_mut(&mut self, row: usize) -> Result<&mut Vec<Entry>, Error> {
        let path = self.path.clone();
        let parent = self
            .row_node_mut(row)
            .ok_or_else(|| record_shape_in("a row", &path))?;
        let Kind::Mapping(entries) = &mut parent.kind else {
            return Err(record_shape_in("a mapping", &path));
        };
        if !entries.iter().any(|e| e.key == super::group::GROUPS_KEY) {
            entries.push(new_entry(
                super::group::GROUPS_KEY,
                Node::new(Kind::Mapping(Vec::new())),
            ));
        }
        let entry = entries
            .iter_mut()
            .find(|e| e.key == super::group::GROUPS_KEY)
            .expect("just made");
        if entry.value.is_bare_null() {
            entry.value = Node::new(Kind::Mapping(Vec::new()));
        }
        match &mut entry.value.kind {
            Kind::Mapping(entries) => Ok(entries),
            _ => Err(record_shape_in("a mapping under `groups`", &path)),
        }
    }

    /// The IDs in its file of each object of `list` whose `key` is
    /// `value`, such as every object on a layer.
    pub(crate) fn object_users(&self, list: ObjectList, key: &str, value: &str) -> Vec<String> {
        let listed = self.objects(list);
        self.items(list)
            .unwrap_or_default()
            .iter()
            .enumerate()
            .filter(|(_, item)| uses_value(item, key, value))
            .map(|(i, _)| listed[i].id.clone())
            .collect()
    }

    /// The text value of `key` in the object of `list` at `index`, such
    /// as its `layer`; none when it does not write it.
    pub(crate) fn object_value(&self, list: ObjectList, index: usize, key: &str) -> Option<String> {
        let item = self.items(list)?.get(index)?;
        object_parts(item)
            .1
            .and_then(|keys| scalar_of(keys, key))
            .map(str::to_owned)
    }

    /// A clipped viewport's separate layer, for checking the layer lock.
    /// A change to individual keys affects the boundary only if it replaces
    /// the clip or changes a pen setting the boundary inherits.
    pub(crate) fn clip_layer(
        &self,
        list: ObjectList,
        index: usize,
        set: Option<&Map<String, Value>>,
    ) -> Option<String> {
        let viewport = mapping_entry(self.items(list)?.get(index)?, "viewport")?;
        let clip = mapping_entry(viewport, "clip")?;
        let Kind::Mapping(keys) = &clip.kind else {
            return None;
        };
        if let Some(set) = set {
            let inherits = super::layers::PROPERTY_KEYS.iter().any(|&key| {
                set.contains_key(key) && mapping_entry(clip, key).is_none_or(Node::is_bare_null)
            });
            if !set.contains_key("clip") && !inherits {
                return None;
            }
        }
        scalar_of(keys, "layer").map(str::to_owned)
    }

    /// The IDs in its file of each object of `list` whose list `key` holds
    /// `value`, such as every viewport that freezes a layer.
    pub(crate) fn list_users(&self, list: ObjectList, key: &str, value: &str) -> Vec<String> {
        let listed = self.objects(list);
        self.items(list)
            .unwrap_or_default()
            .iter()
            .enumerate()
            .filter(|(_, item)| {
                object_parts(item)
                    .1
                    .is_some_and(|keys| list_holds(keys, key, value))
            })
            .map(|(i, _)| listed[i].id.clone())
            .collect()
    }

    /// Sets each item of the list `key` that is `from` to `to`, in every
    /// object of `list` whose list holds it, such as a viewport's frozen
    /// layers when a layer is renamed, as operation `operation`, and gives
    /// how many objects it set.
    pub(crate) fn rename_in_lists(
        &mut self,
        list: ObjectList,
        key: &str,
        from: &str,
        to: &str,
        operation: usize,
    ) -> usize {
        let users: Vec<usize> = self
            .items(list)
            .unwrap_or_default()
            .iter()
            .enumerate()
            .filter(|(_, item)| {
                object_parts(item)
                    .1
                    .is_some_and(|keys| list_holds(keys, key, from))
            })
            .map(|(i, _)| i)
            .collect();
        if users.is_empty() {
            return 0;
        }
        self.state(list);
        for &index in &users {
            if let Ok(items) = self.items_mut(list) {
                if let Some(keys) = object_keys_mut(&mut items[index]) {
                    for k in keys.iter_mut().filter(|k| k.key == key) {
                        if let Kind::Sequence(names) = &mut k.value.kind {
                            for name in names.iter_mut() {
                                if matches!(&name.kind, Kind::Scalar(text) if text == from) {
                                    *name = Node::scalar(to.to_owned());
                                }
                            }
                        }
                    }
                }
            }
            self.touch(list, index, operation, Touch::Keys(vec![key.to_owned()]));
        }
        users.len()
    }

    /// Sets `key` to `to` in every object of `list` where it is `from`, as
    /// operation `operation`, and gives how many it set.
    pub(crate) fn rename_values(
        &mut self,
        list: ObjectList,
        key: &str,
        from: &str,
        to: &str,
        operation: usize,
    ) -> usize {
        let users: Vec<usize> = self
            .items(list)
            .unwrap_or_default()
            .iter()
            .enumerate()
            .filter(|(_, item)| uses_value(item, key, from))
            .map(|(i, _)| i)
            .collect();
        if users.is_empty() {
            return 0;
        }
        self.state(list);
        for &index in &users {
            let mut changed = Vec::new();
            if let Ok(items) = self.items_mut(list) {
                if let Some(keys) = object_keys_mut(&mut items[index]) {
                    for entry in keys {
                        if entry.key == key
                            && matches!(&entry.value.kind, Kind::Scalar(v) if v == from)
                        {
                            entry.value = Node::scalar(to);
                            changed.push(key.to_owned());
                        } else if entry.key == "clip" {
                            if let Some(value) = mapping_entry_mut(&mut entry.value, key) {
                                if matches!(&value.kind, Kind::Scalar(v) if v == from) {
                                    *value = Node::scalar(to);
                                    changed.push("clip".to_owned());
                                }
                            }
                        }
                    }
                }
            }
            self.touch(list, index, operation, Touch::Keys(changed));
        }
        users.len()
    }

    /// Each insert of `list`, with the attribute values it gives as the
    /// record writes them.
    pub(crate) fn inserts(&self, list: ObjectList) -> Vec<InsertValues> {
        self.items(list)
            .unwrap_or_default()
            .iter()
            .enumerate()
            .filter_map(|(index, item)| self.insert_values(index, item))
            .collect()
    }

    /// Fits the value the insert of `list` at `index` gives under `key` to
    /// a block that carries its tag `carried` times, as operation
    /// `operation`, as [`GivenValue::unfitted`] says: taking it away, with
    /// `attributes` when no value is left, cutting its list short, or
    /// making it a list or a single value.
    pub(crate) fn fit_attribute(
        &mut self,
        list: ObjectList,
        index: usize,
        key: &str,
        carried: usize,
        operation: usize,
    ) -> Result<(), Error> {
        self.state(list);
        let items = self.items_mut(list)?;
        let keys = object_keys_mut(&mut items[index]).ok_or_else(|| record_shape("insert"))?;
        fit_attribute_value(keys, key, carried);
        let touched = key_path("attributes", key);
        self.touch(list, index, operation, Touch::Keys(vec![touched]));
        Ok(())
    }

    /// The names of a block library's blocks, in the file's order.
    pub(crate) fn block_names(&self) -> Vec<String> {
        self.table_names(BLOCKS_KEY)
    }

    /// The block `name` of a block library as one line of its YAML; none
    /// when the library does not define it.
    pub(crate) fn block_text(&self, name: &str) -> Option<String> {
        self.table_entry_text(BLOCKS_KEY, name)
    }

    /// The tags each insert of the block `name` carries, as the library
    /// writes the block now, in capitals and in the block's order: its
    /// attribute definitions' tags, but a constant one's, whose value is the
    /// definition's on every insert. A tag the block defines more than once
    /// is there more than once. None when the library does not define the
    /// block.
    pub(crate) fn block_carried_tags(&self, name: &str) -> Option<Vec<String>> {
        self.block_carried(name)
            .map(|carried| carried.into_iter().map(|(tag, _)| tag).collect())
    }

    /// The attributes each insert of the block `name` carries, as
    /// [`RecordFile::block_carried_tags`] gives them, each with its
    /// definition's default as the library writes it.
    pub(crate) fn block_carried(&self, name: &str) -> Option<Vec<(String, String)>> {
        let block = self.block_node(name)?;
        let mut carried = Vec::new();
        for item in block_items_of(block) {
            if let (Some("attdef"), Some(keys)) = object_parts(item) {
                if scalar_of(keys, "constant") == Some("true") {
                    continue;
                }
                if let Some(tag) = scalar_of(keys, "tag") {
                    let default = scalar_of(keys, "default").unwrap_or_default();
                    carried.push((tag_in_capitals(tag), default.to_owned()));
                }
            }
        }
        Some(carried)
    }

    /// Each insert among the objects of each block of a block library, with
    /// the block whose definition holds it.
    pub(crate) fn block_inserts(&self) -> Vec<(String, InsertValues)> {
        let Some(Kind::Mapping(blocks)) = mapping_entry(&self.root, BLOCKS_KEY).map(|b| &b.kind)
        else {
            return Vec::new();
        };
        let mut found = Vec::new();
        for block in blocks {
            for (index, item) in block_items_of(&block.value).iter().enumerate() {
                if let Some(insert) = self.insert_values(index, item) {
                    found.push((block.key.clone(), insert));
                }
            }
        }
        found
    }

    /// Sets the block `name` of a block library to `objects`, at
    /// `base_point` when one is given: a block it has is replaced whole,
    /// and one it has not is added after its last. Each object is written
    /// with its keys in the order its type lists them.
    pub(crate) fn block_set(
        &mut self,
        name: &str,
        base_point: Option<&Value>,
        objects: &[Value],
    ) -> Result<(), Error> {
        let mut keys = Vec::new();
        if let Some(point) = base_point {
            keys.push(new_entry("base_point", node_of(point)));
        }
        keys.push(new_entry(
            "objects",
            Node::new(Kind::Sequence(objects.iter().map(block_object).collect())),
        ));
        let value = Node::new(Kind::Mapping(keys));
        self.note_block(name)?;
        let blocks = self.table_mut(BLOCKS_KEY)?;
        match blocks.iter_mut().find(|e| e.key == name) {
            Some(entry) => entry.value = value,
            None => blocks.push(new_entry(name, value)),
        }
        Ok(())
    }

    /// Fits the value the insert at `index` among the objects of the block
    /// `block` gives under `key` to a block that carries its tag `carried`
    /// times, as [`RecordFile::fit_attribute`] does.
    pub(crate) fn fit_block_attribute(
        &mut self,
        block: &str,
        index: usize,
        key: &str,
        carried: usize,
    ) -> Result<(), Error> {
        self.note_block(block)?;
        let shape = || record_shape_in("a block's list of objects", &self.path);
        let node = mapping_entry_mut(&mut self.root, BLOCKS_KEY)
            .and_then(|blocks| mapping_entry_mut(blocks, block))
            .and_then(|block| mapping_entry_mut(block, "objects"));
        let Some(Node {
            kind: Kind::Sequence(items),
            ..
        }) = node
        else {
            return Err(shape());
        };
        let keys = items
            .get_mut(index)
            .and_then(object_keys_mut)
            .ok_or_else(|| record_shape("insert"))?;
        fit_attribute_value(keys, key, carried);
        Ok(())
    }

    /// The block `name` of a block library, as the record holds it now.
    fn block_node(&self, name: &str) -> Option<&Node> {
        mapping_entry(mapping_entry(&self.root, BLOCKS_KEY)?, name)
    }

    /// Notes that an edit sets the block `name`, before it does, keeping
    /// where the file wrote its entry.
    fn note_block(&mut self, name: &str) -> Result<(), Error> {
        if self.blocks.iter().any(|b| b.name == name) {
            return Ok(());
        }
        let blocks = mapping_entry(&self.root, BLOCKS_KEY);
        // Blocks written `{}` take their first block a key to a line in
        // their place; blocks written in braces that hold any, or anything
        // but spaces and line breaks, such as a comment, are not rewritten,
        // so that nothing the file wrote is lost.
        let braces = blocks
            .and_then(|b| b.source)
            .filter(|s| s.style == Style::Flow);
        let any_written = matches!(
            blocks.map(|b| &b.kind),
            Some(Kind::Mapping(entries)) if entries.iter().any(|e| e.key_end > 0)
        );
        let only_braces = braces.is_some_and(|s| {
            self.text[s.start..s.end]
                .chars()
                .all(|c| c == '{' || c == '}' || c.is_whitespace())
        });
        if braces.is_some() && (any_written || !only_braces) {
            return Err(self.cannot_write("its blocks are written in braces"));
        }
        let lines = match blocks.map(|b| &b.kind) {
            Some(Kind::Mapping(entries)) => entries
                .iter()
                .find(|e| e.key == name && e.key_end > 0)
                .map(|e| {
                    let start = line_start(&self.text, e.key_end);
                    let end = e.value.source.map_or_else(
                        || line_end(&self.text, e.key_end),
                        |s| line_end(&self.text, s.end),
                    );
                    (start, end, e.key_at.column.saturating_sub(1))
                }),
            _ => None,
        };
        self.blocks.push(BlockEdit {
            name: name.to_owned(),
            lines,
        });
        Ok(())
    }

    /// The block `name` written whole, a key to a line, its key at
    /// `column`: its base point in brackets and its objects an item to a
    /// line, ending with a line break.
    fn block_lines(&self, name: &str, value: &Node, column: usize) -> String {
        let nl = self.newline;
        let emitter = self.emitter();
        let indent = " ".repeat(column);
        let key = scalar_text(name, Context::Flow, column, nl);
        let Kind::Mapping(keys) = &value.kind else {
            return format!("{indent}{key}: {}{nl}", emitter.flow(value));
        };
        let mut out = format!("{indent}{key}:{nl}");
        for entry in keys {
            out.push_str(&" ".repeat(column + 2));
            out.push_str(&scalar_text(&entry.key, Context::Flow, column + 2, nl));
            match &entry.value.kind {
                Kind::Sequence(items) if entry.key == "objects" && !items.is_empty() => {
                    out.push(':');
                    out.push_str(nl);
                    for item in items {
                        out.push_str(&" ".repeat(column + 4));
                        out.push_str("- ");
                        out.push_str(&emitter.item(item, column + 6));
                        out.push_str(nl);
                    }
                }
                _ => {
                    out.push_str(": ");
                    out.push_str(&emitter.flow(&entry.value));
                    out.push_str(nl);
                }
            }
        }
        out
    }

    /// The splices that write each block an edit set again, where the file
    /// wrote it, and each block added after the last the file wrote.
    fn block_splices(&self, splices: &mut Vec<(usize, usize, String)>) -> Result<(), Error> {
        if self.blocks.is_empty() {
            return Ok(());
        }
        let Some(Kind::Mapping(entries)) = mapping_entry(&self.root, BLOCKS_KEY).map(|b| &b.kind)
        else {
            return Err(record_shape_in("a mapping under `blocks`", &self.path));
        };
        let nl = self.newline;
        // Blocks the file wrote `{}`: every block is new, written a key to
        // a line under `blocks:` in place of the braces.
        let root_entry = match &self.root.kind {
            Kind::Mapping(root) => root.iter().find(|e| e.key == BLOCKS_KEY && e.key_end > 0),
            _ => None,
        };
        if let Some(entry) = root_entry {
            if let Some(source) = entry.value.source.filter(|s| s.style == Style::Flow) {
                let column = entry.key_at.column.saturating_sub(1) + 2;
                let mut with = format!(":{nl}");
                for edit in &self.blocks {
                    if let Some(block) = entries.iter().find(|e| e.key == edit.name) {
                        with.push_str(&self.block_lines(&edit.name, &block.value, column));
                    }
                }
                with.truncate(with.len() - nl.len());
                splices.push((entry.key_end, source.end, with));
                return Ok(());
            }
        }
        // The end of the last block the file wrote, and the column of its
        // blocks' names.
        let written: Vec<(usize, usize)> = entries
            .iter()
            .filter(|e| e.key_end > 0)
            .map(|e| {
                let end = match self.blocks.iter().find(|b| b.name == e.key) {
                    Some(BlockEdit {
                        lines: Some((_, end, _)),
                        ..
                    }) => *end,
                    _ => e.value.source.map_or_else(
                        || line_end(&self.text, e.key_end),
                        |s| line_end(&self.text, s.end),
                    ),
                };
                (end, e.key_at.column.saturating_sub(1))
            })
            .collect();
        let Some(&(last_end, column)) = written.iter().max_by_key(|(end, _)| *end) else {
            return Err(self.cannot_write("its blocks are not written a block to a line"));
        };
        let mut added = String::new();
        for edit in &self.blocks {
            let Some(entry) = entries.iter().find(|e| e.key == edit.name) else {
                continue;
            };
            match edit.lines {
                Some((start, end, column)) => {
                    let mut with = self.block_lines(&edit.name, &entry.value, column);
                    if end == self.text.len() && !self.text.ends_with('\n') {
                        with.truncate(with.len() - nl.len());
                    }
                    splices.push((start, end, with));
                }
                None => added.push_str(&self.block_lines(&edit.name, &entry.value, column)),
            }
        }
        if !added.is_empty() {
            let mut with = String::new();
            if last_end == self.text.len() && !self.text.ends_with('\n') {
                with.push_str(nl);
            }
            with.push_str(&added);
            splices.push((last_end, last_end, with));
        }
        Ok(())
    }

    /// The insert `item`, at `index` in its list, with its block and the
    /// attribute values it gives; none when it is not an insert.
    fn insert_values(&self, index: usize, item: &Node) -> Option<InsertValues> {
        let (Some("insert"), Some(keys)) = object_parts(item) else {
            return None;
        };
        let block = scalar_of(keys, "block")?.to_owned();
        let values = match keys
            .iter()
            .find(|k| k.key == "attributes")
            .map(|k| &k.value.kind)
        {
            Some(Kind::Mapping(values)) => values
                .iter()
                .map(|v| {
                    let text_of = |node: &Node| match &node.kind {
                        Kind::Scalar(text) => text.clone(),
                        _ => self.emitter().flow(node),
                    };
                    let items = match &v.value.kind {
                        Kind::Sequence(items) => Some(
                            items
                                .iter()
                                .map(|item| (!item.is_bare_null()).then(|| text_of(item)))
                                .collect(),
                        ),
                        _ => None,
                    };
                    GivenValue {
                        key: v.key.clone(),
                        tag: tag_in_capitals(&v.key),
                        text: text_of(&v.value),
                        null: v.value.is_bare_null(),
                        items,
                        parts: parts_of(&v.value).is_some(),
                    }
                })
                .collect(),
            _ => Vec::new(),
        };
        Some(InsertValues {
            index,
            block,
            values,
        })
    }

    /// The entries of `table` at the top of the file, to edit, made when
    /// the file has none.
    fn table_mut(&mut self, table: &str) -> Result<&mut Vec<Entry>, Error> {
        let path = self.path.clone();
        let Kind::Mapping(entries) = &mut self.root.kind else {
            return Err(record_shape_in("a mapping", &path));
        };
        if !entries.iter().any(|e| e.key == table) {
            // Before the objects, where the text writes it.
            let at = entries
                .iter()
                .position(|e| e.key == "objects")
                .unwrap_or(entries.len());
            entries.insert(at, new_entry(table, Node::new(Kind::Mapping(Vec::new()))));
        }
        let entry = entries
            .iter_mut()
            .find(|e| e.key == table)
            .expect("just made");
        if entry.value.is_bare_null() {
            entry.value = Node::new(Kind::Mapping(Vec::new()));
        }
        match &mut entry.value.kind {
            Kind::Mapping(entries) => Ok(entries),
            _ => Err(record_shape_in(
                &format!("a mapping under `{table}`"),
                &path,
            )),
        }
    }

    fn note_table(&mut self, table: &str) {
        if !self.tables.iter().any(|t| t == table) {
            self.tables.push(table.to_owned());
        }
    }

    /// Notes that an edit changed `table` otherwise than by adding to it,
    /// so it is written again whole.
    fn note_rewrite(&mut self, table: &str) {
        self.note_table(table);
        if !self.rewritten.iter().any(|t| t == table) {
            self.rewritten.push(table.to_owned());
        }
    }

    /// The splice that adds a table's new entries, an entry to a line, after
    /// the last line of the entries the file wrote, when the file writes the
    /// table an entry to a line and the edits only added to it: so nothing
    /// the file wrote in the table, a comment among it, changes. None when
    /// the table is to be written again whole.
    fn table_append(&self, table: &Entry) -> Option<(usize, usize, String)> {
        if self.rewritten.contains(&table.key)
            || table.key_end == 0
            || table.value.source.map(|s| s.style) != Some(Style::Block)
        {
            return None;
        }
        let Kind::Mapping(entries) = &table.value.kind else {
            return None;
        };
        let added = entries.iter().position(|e| e.key_end == 0)?;
        if added == 0 || entries[added..].iter().any(|e| e.key_end > 0) {
            return None;
        }
        let end = entries[..added]
            .iter()
            .map(|e| {
                e.value.source.map_or_else(
                    || line_end(&self.text, e.key_end),
                    |s| line_end(&self.text, s.end),
                )
            })
            .max()?;
        let column = entries[0].key_at.column.saturating_sub(1);
        let nl = self.newline;
        let emitter = self.emitter();
        let mut with = String::new();
        if end == self.text.len() && !self.text.ends_with('\n') {
            with.push_str(nl);
        }
        for e in &entries[added..] {
            with.push_str(&" ".repeat(column));
            with.push_str(&scalar_text(&e.key, Context::Flow, column, nl));
            with.push_str(": ");
            with.push_str(&emitter.flow(&e.value));
            with.push_str(nl);
        }
        Some((end, end, with))
    }

    /// The splice that writes `table` again whole, one entry to a line, in
    /// the place the file wrote it, or else before the file's `objects`.
    fn table_splice(&self, table: &str) -> Result<(usize, usize, String), Error> {
        let Kind::Mapping(root) = &self.root.kind else {
            return Err(record_shape_in("a mapping", &self.path));
        };
        if self.root.source.is_some_and(|s| s.style == Style::Flow) {
            return Err(self.cannot_write("the file is written in braces"));
        }
        let entry = root
            .iter()
            .find(|e| e.key == table)
            .expect("an edited table is in the file");
        if let Some(appended) = self.table_append(entry) {
            return Ok(appended);
        }
        let nl = self.newline;
        let emitter = self.emitter();
        let render = |column: usize| -> Result<String, Error> {
            let indent = " ".repeat(column);
            match &entry.value.kind {
                Kind::Mapping(entries) => {
                    if entries.is_empty() {
                        return Ok(format!("{indent}{table}: {{}}{nl}"));
                    }
                    let mut with = format!("{indent}{table}:{nl}");
                    for e in entries {
                        with.push_str(&" ".repeat(column + 2));
                        with.push_str(&scalar_text(&e.key, Context::Flow, column + 2, nl));
                        with.push_str(": ");
                        with.push_str(&emitter.flow(&e.value));
                        with.push_str(nl);
                    }
                    Ok(with)
                }
                Kind::Sequence(items) => {
                    if items.is_empty() {
                        return Ok(format!("{indent}{table}: []{nl}"));
                    }
                    let mut with = format!("{indent}{table}:{nl}");
                    for item in items {
                        with.push_str(&" ".repeat(column + 2));
                        with.push_str("- ");
                        with.push_str(&emitter.flow(item));
                        with.push_str(nl);
                    }
                    Ok(with)
                }
                Kind::Scalar(text) => Ok(format!(
                    "{indent}{table}: {}{nl}",
                    scalar_text(text, Context::Flow, column, nl)
                )),
            }
        };
        if entry.key_end > 0 {
            let column = entry.key_at.column.saturating_sub(1);
            let start = line_start(&self.text, entry.key_end);
            let end = entry.value.source.map_or_else(
                || line_end(&self.text, entry.key_end),
                |s| line_end(&self.text, s.end),
            );
            // A table in braces is written again an entry to a line, which
            // would lose a comment among its entries: it is refused instead,
            // as blocks in braces are.
            let braces = entry.value.source.is_some_and(|s| s.style == Style::Flow);
            if braces && self.holds_comment(table, start, end) {
                return Err(Error::new(
                    ErrorCode::WriteFailed,
                    format!(
                        "could not rewrite the record in place: its {} are written in braces \
                         with a comment; nothing was written, so write the table one entry to a \
                         line and try again",
                        table.replace('_', " ")
                    ),
                )
                .in_file(&self.path));
            }
            let mut with = render(column)?;
            if end == self.text.len() && !self.text.ends_with('\n') {
                with.truncate(with.len() - nl.len());
            }
            return Ok((start, end, with));
        }
        // A table the file did not write goes before its objects.
        let column = root
            .first()
            .map_or(0, |e| e.key_at.column.saturating_sub(1));
        match root.iter().find(|e| e.key == "objects" && e.key_end > 0) {
            Some(objects) => {
                let at = line_start(&self.text, objects.key_end);
                Ok((at, at, render(column)?))
            }
            None => {
                let at = self.text.len();
                let lead = if self.text.ends_with('\n') { "" } else { nl };
                Ok((at, at, format!("{lead}{}", render(column)?)))
            }
        }
    }

    /// Whether the text from `start` to `end`, which holds the table, holds a
    /// comment: a `#` at the start of a line or after a space, outside the
    /// quoted scalars, keys among them, of the table `table` as the file
    /// wrote it. The file is read again for them, so that an edit to the
    /// table never changes what counts as a comment.
    fn holds_comment(&self, table: &str, start: usize, end: usize) -> bool {
        let mut quoted = Vec::new();
        if let Ok(Some(read)) = strict_yaml::read(&self.text) {
            if let Some(node) = mapping_entry(&read, table) {
                quoted_spans(node, &self.text, &mut quoted);
            }
        }
        let bytes = self.text.as_bytes();
        (start..end).any(|at| {
            bytes[at] == b'#'
                && (at == 0 || matches!(bytes[at - 1], b' ' | b'\t' | b'\n' | b'\r'))
                && !quoted.iter().any(|&(from, to)| (from..to).contains(&at))
        })
    }

    /// The operation to blame for what is wrong at `within` in the object
    /// of `list` at `index`, such as `circle.layer`: the last that set that
    /// value, or else the last that touched the object at all. `None` when
    /// no operation touched it.
    /// With it, the place within the object that operation set that covers
    /// `within`, such as `cells[2][0].style`, when one does.
    pub(crate) fn blame_at(
        &self,
        list: ObjectList,
        index: usize,
        within: &str,
    ) -> Option<(usize, Option<Matched>)> {
        let item = self
            .lists
            .iter()
            .find(|(l, _)| *l == list)
            .and_then(|(_, state)| state.items.get(index))?;
        // The path within the object, after its type: `circle.layer` is
        // `layer`.
        let key = within.split_once('.').map_or("", |(_, key)| key);
        let set_it = item
            .touches
            .iter()
            .rev()
            .find(|(_, touch)| !key.is_empty() && touch.covers(key));
        match set_it {
            Some((op, Touch::Keys(keys))) => {
                let matched = keys.iter().find(|set| path_covers(set, key));
                Some((
                    *op,
                    matched.map(|path| Matched {
                        path: path.clone(),
                        given: None,
                    }),
                ))
            }
            Some((op, Touch::Given(given))) => {
                let matched = given.iter().find(|(set, _)| path_covers(set, key));
                Some((
                    *op,
                    matched.map(|(path, given)| Matched {
                        path: path.clone(),
                        given: Some(given.clone()),
                    }),
                ))
            }
            Some((op, Touch::Whole)) => Some((*op, None)),
            None => item.touches.last().map(|(op, _)| (*op, None)),
        }
    }

    /// The object of `list` at `index` as one line of the record's YAML,
    /// such as `line: {from: [0, 0, 0], to: [1, 1, 0], id: a}`.
    pub(crate) fn object_text(&self, list: ObjectList, index: usize) -> String {
        self.items(list)
            .and_then(|items| items.get(index))
            .map(|item| self.emitter().flow(item))
            .map(|text| {
                text.strip_prefix('{')
                    .and_then(|t| t.strip_suffix('}'))
                    .map_or(text.clone(), str::to_owned)
            })
            .unwrap_or_default()
    }

    /// Adds an object of type `kind` with `keys` at the end of `list`, as
    /// operation `operation`, and gives its place in the list. The keys are
    /// written in the order the object's type lists them.
    pub(crate) fn add(
        &mut self,
        list: ObjectList,
        kind: &str,
        keys: &Map<String, Value>,
        operation: usize,
    ) -> Result<usize, Error> {
        self.add_at(list, kind, keys, None, operation)
            .map(|(index, _)| index)
    }

    /// Replaces the object at `index` in `list` with an object of type `kind`
    /// and `keys` (used by `trim` and `extend`, e.g. trimming a `circle` into
    /// an `arc`), preserving its position in the list.
    pub(crate) fn replace_object(
        &mut self,
        list: ObjectList,
        index: usize,
        kind: &str,
        keys: &Map<String, Value>,
        operation: usize,
    ) -> Result<(), Error> {
        let order: Vec<&str> = OBJECT_TYPES
            .iter()
            .find(|(name, _)| *name == kind)
            .map(|(_, keys)| keys.iter().copied().chain([ID_KEY, NAME_KEY]).collect())
            .unwrap_or_default();
        let mut ordered: Vec<(&String, &Value)> = keys.iter().collect();
        ordered.sort_by_key(|(key, _)| order.iter().position(|k| k == key).unwrap_or(order.len()));
        let mut entries = Vec::with_capacity(ordered.len());
        for (key, value) in ordered {
            let mut node = node_of(value);
            if kind == "polyline" && key == "points" {
                order_vertices(&mut node);
            }
            entries.push(new_entry(key, node));
        }
        let object = Node::new(Kind::Mapping(vec![new_entry(
            kind,
            Node::new(Kind::Mapping(entries)),
        )]));
        self.state(list);
        let items = self.items_mut(list)?;
        let Some(slot) = items.get_mut(index) else {
            return Err(Error::new(
                ErrorCode::UnknownName,
                format!("no object at index {index}"),
            ));
        };
        *slot = object;
        self.touch(list, index, operation, Touch::Whole);
        Ok(())
    }

    /// Adds an object of type `kind` with `keys` to `list`, inserted at
    /// `insert_at` (or at the end when `None` or past the end). Any existing
    /// object whose index shifts and which carries no explicit `id` has its
    /// prior place written into `id` so its ID never moves; those written IDs
    /// are returned beside the inserted object's index.
    pub(crate) fn add_at(
        &mut self,
        list: ObjectList,
        kind: &str,
        keys: &Map<String, Value>,
        insert_at: Option<usize>,
        operation: usize,
    ) -> Result<(usize, Vec<String>), Error> {
        let order: Vec<&str> = OBJECT_TYPES
            .iter()
            .find(|(name, _)| *name == kind)
            .map(|(_, keys)| keys.iter().copied().chain([ID_KEY, NAME_KEY]).collect())
            .unwrap_or_default();
        let mut ordered: Vec<(&String, &Value)> = keys.iter().collect();
        ordered.sort_by_key(|(key, _)| order.iter().position(|k| k == key).unwrap_or(order.len()));
        let mut entries = Vec::with_capacity(ordered.len());
        for (key, value) in ordered {
            let mut node = node_of(value);
            if kind == "polyline" && key == "points" {
                order_vertices(&mut node);
            }
            entries.push(new_entry(key, node));
        }
        let object = Node::new(Kind::Mapping(vec![new_entry(
            kind,
            Node::new(Kind::Mapping(entries)),
        )]));
        self.state(list);
        let items = self.items_mut(list)?;
        let pos = insert_at.map_or(items.len(), |at| at.min(items.len()));
        let mut kept: Vec<(usize, String)> = Vec::new();
        if pos < items.len() {
            for (old_i, item) in items.iter_mut().enumerate().skip(pos) {
                let place = list.place(old_i);
                if let Some(obj_keys) = object_keys_mut(item) {
                    match obj_keys.iter_mut().find(|e| e.key == ID_KEY) {
                        Some(id) if id.value.is_bare_null() => {
                            id.value = Node::scalar(place.clone());
                            kept.push((old_i + 1, place));
                        }
                        Some(_) => {}
                        None => {
                            obj_keys.push(new_entry(ID_KEY, Node::scalar(place.clone())));
                            kept.push((old_i + 1, place));
                        }
                    }
                }
            }
            items.insert(pos, object);
        } else {
            items.push(object);
        }
        let state = self.list_state(list);
        state.items.insert(
            pos,
            Item {
                origin: None,
                edited: true,
                touches: vec![(operation, Touch::Whole)],
            },
        );
        for (new_i, _) in &kept {
            let item = &mut state.items[*new_i];
            item.edited = true;
            item.touches
                .push((operation, Touch::Keys(vec![ID_KEY.to_owned()])));
        }
        Ok((pos, kept.into_iter().map(|(_, place)| place).collect()))
    }

    /// Reorders the objects of `list` into `new_order`, a permutation of
    /// `0..len` giving the old index for each new position. Any object whose
    /// index moves and which carries no explicit `id` has its prior place
    /// written into `id` so its ID stays fixed; those written IDs are returned.
    pub(crate) fn reorder(
        &mut self,
        list: ObjectList,
        new_order: &[usize],
        operation: usize,
    ) -> Result<Vec<String>, Error> {
        self.state(list);
        let items = self.items_mut(list)?;
        if new_order.len() != items.len() {
            return Err(record_shape("draw order permutation"));
        }
        let mut kept: Vec<(usize, String)> = Vec::new();
        for (new_i, &old_i) in new_order.iter().enumerate() {
            if old_i != new_i {
                let place = list.place(old_i);
                if let Some(obj_keys) = object_keys_mut(&mut items[old_i]) {
                    match obj_keys.iter_mut().find(|e| e.key == ID_KEY) {
                        Some(id) if id.value.is_bare_null() => {
                            id.value = Node::scalar(place.clone());
                            kept.push((new_i, place));
                        }
                        Some(_) => {}
                        None => {
                            obj_keys.push(new_entry(ID_KEY, Node::scalar(place.clone())));
                            kept.push((new_i, place));
                        }
                    }
                }
            }
        }
        let old_nodes = std::mem::take(items);
        let mut slots: Vec<Option<Node>> = old_nodes.into_iter().map(Some).collect();
        for &old_i in new_order {
            items.push(slots[old_i].take().expect("valid permutation"));
        }
        let state = self.list_state(list);
        let old_items = std::mem::take(&mut state.items);
        let mut item_slots: Vec<Option<Item>> = old_items.into_iter().map(Some).collect();
        for &old_i in new_order {
            state
                .items
                .push(item_slots[old_i].take().expect("valid permutation"));
        }
        for (new_i, _) in &kept {
            let item = &mut state.items[*new_i];
            item.edited = true;
            item.touches
                .push((operation, Touch::Keys(vec![ID_KEY.to_owned()])));
        }
        Ok(kept.into_iter().map(|(_, place)| place).collect())
    }

    /// Deletes the object of `list` at `index`, as operation `operation`.
    /// Each later object of the list that has no `id` is given its place as
    /// its `id`, so that its ID does not move; their IDs in the file are
    /// returned.
    pub(crate) fn delete(
        &mut self,
        list: ObjectList,
        index: usize,
        operation: usize,
    ) -> Vec<String> {
        self.state(list);
        let deleted_id = self.objects(list).get(index).map(|l| l.id.to_lowercase());
        let mut kept = Vec::new();
        let mut relinked: Vec<usize> = Vec::new();
        if let Ok(items) = self.items_mut(list) {
            items.remove(index);
            for (i, item) in items.iter_mut().enumerate().skip(index) {
                let place = list.place(i + 1);
                if let Some(keys) = object_keys_mut(item) {
                    // An `id` that is a bare null is left out, so the
                    // object takes its place: write that in its stead.
                    match keys.iter_mut().find(|e| e.key == ID_KEY) {
                        Some(id) if id.value.is_bare_null() => {
                            id.value = Node::scalar(place.clone());
                            kept.push((i, place));
                        }
                        Some(_) => {}
                        None => {
                            keys.push(new_entry(ID_KEY, Node::scalar(place.clone())));
                            kept.push((i, place));
                        }
                    }
                }
            }
            // If the deleted object was the source of a copy family, promote the
            // first surviving copy to be the new family head (removing its
            // `copy_of`) and repoint any remaining copies to it so a later
            // unrelated object reusing the deleted ID cannot join the family (#241).
            if let Some(deleted_id) = deleted_id {
                let survivors: Vec<usize> = items
                    .iter()
                    .enumerate()
                    .filter_map(|(i, item)| {
                        let (_, Some(keys)) = object_parts(item) else {
                            return None;
                        };
                        let copy_of = scalar_of(keys, COPY_OF_KEY)?;
                        (copy_of.to_lowercase() == deleted_id).then_some(i)
                    })
                    .collect();
                if let Some((&head, rest)) = survivors.split_first() {
                    let head_id = object_parts(&items[head])
                        .1
                        .and_then(|keys| scalar_of(keys, ID_KEY))
                        .map(str::to_owned)
                        .unwrap_or_else(|| list.place(head));
                    if let Some(keys) = object_keys_mut(&mut items[head]) {
                        keys.retain(|e| e.key != COPY_OF_KEY);
                        relinked.push(head);
                    }
                    for &other in rest {
                        if let Some(keys) = object_keys_mut(&mut items[other]) {
                            if let Some(entry) = keys.iter_mut().find(|e| e.key == COPY_OF_KEY) {
                                entry.value = Node::scalar(head_id.clone());
                                relinked.push(other);
                            }
                        }
                    }
                }
            }
        }
        let state = self.list_state(list);
        state.items.remove(index);
        for (i, _) in &kept {
            let item = &mut state.items[*i];
            item.edited = true;
            item.touches
                .push((operation, Touch::Keys(vec![ID_KEY.to_owned()])));
        }
        for i in relinked {
            let item = &mut state.items[i];
            item.edited = true;
            item.touches
                .push((operation, Touch::Keys(vec![COPY_OF_KEY.to_owned()])));
        }
        kept.into_iter().map(|(_, place)| place).collect()
    }

    /// Sets the keys of the object of `list` at `index`, in the declared
    /// unit `units`, as operation `operation`: each value in `set` replaces the key's, and `null`
    /// takes the key away. A text's contents the template takes from the
    /// row are not set here: the row's value and its new text are returned,
    /// for the caller to set in the sheet's row. So is the text of a
    /// multileader's content or an older leader's annotation that the
    /// template takes from the row, when the new content or annotation
    /// differs from it in its text alone.
    pub(crate) fn change(
        &mut self,
        list: ObjectList,
        index: usize,
        set: &Map<String, Value>,
        units: Unit,
        operation: usize,
    ) -> Result<Changed, Error> {
        self.state(list);
        let items = self.items_mut(list)?;
        let item = &mut items[index];
        let kind = object_parts(item).0.unwrap_or_default().to_owned();
        let own: Vec<&str> = OBJECT_TYPES
            .iter()
            .find(|(name, _)| *name == kind)
            .map(|(_, keys)| keys.to_vec())
            .unwrap_or_default();
        let mut allowed: Vec<&str> = own
            .iter()
            .copied()
            .filter(|k| !(kind == "insert" && *k == "attributes"))
            .collect();
        allowed.push(NAME_KEY);
        // An object moves to the other space of a sheet drawn in a layout
        // as it stands, unscaled.
        allowed.push(super::layout::SPACE_KEY);
        let keys = object_keys_mut(item).ok_or_else(|| record_shape(&kind))?;
        let mut from_row = None;
        // The key whose text the row's value is, when it is not `contents`.
        let mut from_row_key = "contents";
        let mut edited = false;
        for (key, value) in set {
            let field = key_path("set", key);
            if key == ID_KEY {
                return Err(Error::new(
                    ErrorCode::BadValue,
                    "an object's ID is fixed for its life, so `change` does not set `id`; delete \
                     the object and add it again with the new `id` to give it another",
                )
                .at_field(field));
            }
            if kind == "insert" && key == "attributes" {
                return Err(Error::new(
                    ErrorCode::UnknownKey,
                    format!(
                        "`change` does not set an insert's `attributes`; set each with \
                         `set_attribute`. An insert's change takes {}",
                        allowed.join(", ")
                    ),
                )
                .at_field(field));
            }
            if !allowed.contains(&key.as_str()) {
                return Err(Error::new(
                    ErrorCode::UnknownKey,
                    format!(
                        "unknown key `{key}`; `change` sets keys {} {kind} takes: {}",
                        article(&kind),
                        allowed.join(", ")
                    ),
                )
                .at_field(field));
            }
            let position = keys.iter().position(|e| e.key == *key);
            if key == "contents" {
                // Contents the template takes from the row, whole or in a
                // list of parts.
                let written = position.and_then(|p| {
                    let now = &keys[p].value;
                    row_value_name(now)
                        .map(FromRow::Whole)
                        .or_else(|| parts_of(now).map(FromRow::Parts))
                });
                if let Some(written) = written {
                    let text = match value {
                        Value::String(s) => s.clone(),
                        Value::Number(n) => n.to_string(),
                        Value::Bool(b) => b.to_string(),
                        _ => {
                            let message = match &written {
                                FromRow::Whole(name) => format!(
                                    "the template takes this text's contents from the row's \
                                     value `{name}`, which is text; give the new contents as text"
                                ),
                                FromRow::Parts(parts) => format!(
                                    "the template joins this text's contents from the parts {}, \
                                     with values from the row; give the new contents as text, \
                                     which is matched to the parts",
                                    super::parts::pattern(parts)
                                ),
                            };
                            return Err(Error::new(ErrorCode::WrongType, message).at_field(field));
                        }
                    };
                    from_row = Some((written, text));
                    continue;
                }
            }
            if (kind == "mleader" && key == "content") || (kind == "leader" && key == "annotation")
            {
                let takes: &[&str] = if kind == "mleader" {
                    &TEXT_CONTENT_KEYS
                } else {
                    &ANNOTATION_KEYS
                };
                if let Some(found) =
                    position.and_then(|p| text_from_row(&keys[p].value, value, takes, units))
                {
                    from_row = Some((FromRow::Whole(found.0), found.1));
                    from_row_key = if kind == "mleader" {
                        "content"
                    } else {
                        "annotation"
                    };
                    continue;
                }
            }
            match (value, position) {
                (Value::Null, Some(p)) => {
                    keys.remove(p);
                }
                (Value::Null, None) => continue,
                (value, position) => {
                    let mut node = node_of(value);
                    if kind == "polyline" && key == "points" {
                        order_vertices(&mut node);
                    }
                    match position {
                        Some(p) => keys[p].value = node,
                        None => keys.push(new_entry(key, node)),
                    }
                }
            }
            edited = true;
        }
        if edited {
            let keys: Vec<String> = set
                .keys()
                .filter(|k| from_row.is_none() || k.as_str() != from_row_key)
                .cloned()
                .collect();
            self.touch(list, index, operation, Touch::Keys(keys));
        }
        Ok(Changed {
            edited,
            from_row_key: from_row.is_some().then_some(from_row_key),
            from_row,
        })
    }

    /// Moves the object of `list` at `index` by `by`, in the declared unit
    /// `units`, as operation `operation`: every point it is drawn through
    /// moves, and a coordinate along an axis it does not move along is
    /// left as written.
    pub(crate) fn move_by(
        &mut self,
        list: ObjectList,
        index: usize,
        by: [f64; 3],
        units: Unit,
        operation: usize,
    ) -> Result<(), Error> {
        self.state(list);
        let path = list.place(index);
        let items = self.items_mut(list)?;
        let item = &mut items[index];
        let kind = object_parts(item).0.unwrap_or_default().to_owned();
        let keys = object_keys_mut(item).ok_or_else(|| record_shape(&kind))?;
        let object_path = key_path(&path, &kind);
        let mut moved = Vec::new();
        for entry in keys.iter_mut() {
            let field = key_path(&object_path, &entry.key);
            match (kind.as_str(), entry.key.as_str()) {
                ("line" | "center_line", "from" | "to")
                | ("arc" | "circle" | "ellipse" | "center_mark", "center")
                | (
                    "text" | "mtext" | "insert" | "table" | "image" | "pdf_underlay" | "point"
                    | "tolerance" | "shape",
                    "position",
                )
                | ("xline", "through")
                | ("ray", "from")
                | ("solid3d", "origin" | "base" | "center" | "axis_origin") => {
                    move_point(&mut entry.value, by, units, &field)?;
                }
                ("solid3d", "profile" | "vertices") => {
                    move_points(&mut entry.value, by, units, &field)?;
                }
                ("solid3d", "operands") => {
                    move_solid_operands(&mut entry.value, by, units, &field)?;
                }
                ("donut", "center") => move_point(&mut entry.value, by, units, &field)?,
                // A viewport moves on the paper; its view moves with it.
                ("viewport", "center") => move_point(&mut entry.value, by, units, &field)?,
                // A clipped viewport's boundary moves with it.
                ("viewport", "clip") => {
                    let Kind::Mapping(parts) = &mut entry.value.kind else {
                        return Err(not_a_point(&field));
                    };
                    for part in parts.iter_mut() {
                        let at = key_path(&field, &part.key);
                        match part.key.as_str() {
                            "points" => move_points(&mut part.value, by, units, &at)?,
                            "center" => move_point(&mut part.value, by, units, &at)?,
                            _ => {}
                        }
                    }
                }
                ("dimension", "center" | "point" | "location" | "feature") => {
                    move_point(&mut entry.value, by, units, &field)?;
                }
                ("polyline" | "leader" | "dimension" | "wipeout" | "mline", "points")
                | ("image" | "pdf_underlay", "clip")
                | ("spline", "fit_points" | "control_points")
                | ("solid", "corners")
                | ("revision_cloud", "polygon") => {
                    move_points(&mut entry.value, by, units, &field)?;
                }
                ("revision_cloud", "rectangle") => {
                    let Kind::Mapping(parts) = &mut entry.value.kind else {
                        return Err(not_a_point(&field));
                    };
                    for part in parts.iter_mut() {
                        if matches!(part.key.as_str(), "from" | "to") {
                            let at = key_path(&field, &part.key);
                            move_point(&mut part.value, by, units, &at)?;
                        }
                    }
                }
                ("mleader", "leaders") | ("dimension", "lines") => {
                    let Kind::Sequence(lines) = &mut entry.value.kind else {
                        return Err(not_a_point(&field));
                    };
                    for (i, line) in lines.iter_mut().enumerate() {
                        move_points(line, by, units, &index_path(&field, i))?;
                    }
                }
                ("hatch", "boundary") => move_boundary(&mut entry.value, by, units, &field)?,
                // A patterned hatch's pattern moves with its boundary.
                ("hatch", "origin") => move_point(&mut entry.value, by, units, &field)?,
                _ => continue,
            }
            moved.push(entry.key.clone());
        }
        // A patterned hatch laid from the origin, written without one,
        // takes the distance as its origin, so its pattern moves with it.
        if kind == "hatch"
            && !hatch_is_solid(keys)
            && !keys.iter().any(|e| e.key == "origin")
            && (by[0] != 0.0 || by[1] != 0.0)
        {
            let origin = [by[0], by[1], 0.0].map(|c| Node::scalar(number_text(c)));
            keys.push(new_entry(
                "origin",
                Node::new(Kind::Sequence(origin.to_vec())),
            ));
            moved.push("origin".to_owned());
        }
        self.touch(list, index, operation, Touch::Keys(moved));
        Ok(())
    }

    /// Adds a copy of the object of `list` at `index` at the end of the
    /// list, as operation `operation`, and gives its place: every key the
    /// object has, written as it was, values from the row among them, but
    /// its name, which is given once on a sheet, its `id`, which is `id`,
    /// and its `copy_of`, which is `copy_of`, the first object of the
    /// copies.
    pub(crate) fn duplicate(
        &mut self,
        list: ObjectList,
        index: usize,
        id: &str,
        copy_of: &str,
        operation: usize,
    ) -> Result<usize, Error> {
        self.state(list);
        let items = self.items_mut(list)?;
        let mut copy = items
            .get(index)
            .cloned()
            .ok_or_else(|| record_shape("object"))?;
        let kind = object_parts(&copy).0.unwrap_or_default().to_owned();
        let keys = object_keys_mut(&mut copy).ok_or_else(|| record_shape(&kind))?;
        keys.retain(|e| e.key != NAME_KEY && e.key != COPY_OF_KEY);
        match keys.iter_mut().find(|e| e.key == ID_KEY) {
            Some(entry) => entry.value = Node::scalar(id.to_owned()),
            None => keys.push(new_entry(ID_KEY, Node::scalar(id.to_owned()))),
        }
        keys.push(new_entry(COPY_OF_KEY, Node::scalar(copy_of.to_owned())));
        items.push(copy);
        let index = items.len() - 1;
        self.list_state(list).items.push(Item {
            origin: None,
            edited: true,
            touches: vec![(operation, Touch::Whole)],
        });
        Ok(index)
    }

    /// Gives the object of `list` at `index` the row values `renamed`
    /// names, each `(old, new)`: every place in it that takes `old` from
    /// the row, whole or in a list of parts, takes `new` instead, as
    /// operation `operation`.
    pub(crate) fn rename_row_values(
        &mut self,
        list: ObjectList,
        index: usize,
        renamed: &[(String, String)],
        operation: usize,
    ) -> Result<(), Error> {
        self.state(list);
        let items = self.items_mut(list)?;
        let item = items.get_mut(index).ok_or_else(|| record_shape("object"))?;
        let mut places: Vec<String> = Vec::new();
        let rename = |node: &mut Node| -> bool {
            let Some(name) = row_value_name(node) else {
                return false;
            };
            let Some((_, new)) = renamed.iter().find(|(old, _)| *old == name) else {
                return false;
            };
            *node = Node::new(Kind::Mapping(vec![new_entry(
                ROW_KEY,
                Node::scalar(new.clone()),
            )]));
            true
        };
        super::template::places_in(
            item,
            "",
            &super::template::no_blocks,
            &mut |node, place, _| {
                let changed = if let Kind::Sequence(items) = &mut node.kind {
                    // Every item of a list of parts, not only the first.
                    items
                        .iter_mut()
                        .map(rename)
                        .filter(|renamed| *renamed)
                        .count()
                        > 0
                } else {
                    rename(node)
                };
                if changed {
                    let within = place.split_once('.').map_or("", |(_, rest)| rest);
                    places.push(within.to_owned());
                }
                Ok(())
            },
        )?;
        self.touch(list, index, operation, Touch::Keys(places));
        Ok(())
    }

    /// Turns the object of `list` at `index` by `degrees`, anticlockwise,
    /// about the point `about`, in the declared unit `units`, as operation
    /// `operation`: every point it is drawn through turns about it, and so
    /// does every direction it is drawn in ([`Transform`]).
    pub(crate) fn turn_by(
        &mut self,
        list: ObjectList,
        index: usize,
        about: [f64; 3],
        degrees: f64,
        units: Unit,
        operation: usize,
    ) -> Result<(), Error> {
        self.transform(
            list,
            index,
            &Transform::rotate(about, degrees),
            &Resolved::default(),
            units,
            operation,
        )
    }

    /// Sets the attribute `tag`, in capitals, of the insert of `list` at
    /// `index` to `value`, as operation `operation`: its single value, or
    /// for a tag the block defines more than once, item `slot` of its list,
    /// counted from 0, growing the list with bare nulls, which take their
    /// defaults, when it is shorter. A value the record gives under the tag
    /// in lowercase is set where it is. An attribute the template takes
    /// from the row is not set here: the row's value is returned, for the
    /// caller to set in the sheet's row.
    pub(crate) fn set_attribute(
        &mut self,
        list: ObjectList,
        index: usize,
        tag: &str,
        slot: Option<usize>,
        value: &str,
        operation: usize,
    ) -> Result<AttributeSet, Error> {
        self.state(list);
        let items = self.items_mut(list)?;
        let item = &mut items[index];
        let kind = object_parts(item).0.unwrap_or_default().to_owned();
        if kind != "insert" {
            return Err(Error::new(
                ErrorCode::BadValue,
                format!(
                    "the object is {} {kind}, and only an insert has attributes",
                    article(&kind)
                ),
            )
            .at_field("target"));
        }
        let keys = object_keys_mut(item).ok_or_else(|| record_shape(&kind))?;
        let attributes = match keys.iter().position(|e| e.key == "attributes") {
            Some(p) => &mut keys[p].value,
            None => {
                keys.push(new_entry(
                    "attributes",
                    Node::new(Kind::Mapping(Vec::new())),
                ));
                &mut keys.last_mut().expect("just pushed").value
            }
        };
        let Kind::Mapping(values) = &mut attributes.kind else {
            return Err(record_shape(&kind));
        };
        let p = match values.iter().position(|e| tag_in_capitals(&e.key) == tag) {
            Some(p) => p,
            None => {
                values.push(new_entry(tag, Node::bare_null()));
                values.len() - 1
            }
        };
        let given = &mut values[p].value;
        match slot {
            None => {
                if let Some(name) = row_value_name(given) {
                    return Ok(AttributeSet::FromRow(FromRow::Whole(name)));
                }
                // A list given for a tag carried once is a list of parts.
                if let Some(parts) = parts_of(given) {
                    return Ok(AttributeSet::FromRow(FromRow::Parts(parts)));
                }
                *given = Node::scalar(value);
            }
            Some(i) => {
                if !matches!(given.kind, Kind::Sequence(_)) {
                    // A single value, which a tag defined more than once
                    // does not take, becomes the list's first item.
                    let single = std::mem::replace(given, Node::new(Kind::Sequence(Vec::new())));
                    let first = if single.is_bare_null() {
                        Vec::new()
                    } else {
                        vec![single]
                    };
                    given.kind = Kind::Sequence(first);
                }
                let Kind::Sequence(items) = &mut given.kind else {
                    unreachable!("made a list above")
                };
                if let Some(name) = items.get(i).and_then(row_value_name) {
                    return Ok(AttributeSet::FromRow(FromRow::Whole(name)));
                }
                while items.len() <= i {
                    items.push(Node::bare_null());
                }
                items[i] = Node::scalar(value);
            }
        }
        // A repeated tag's occurrence is its own place, so an error in one
        // occurrence is not laid on an edit of another.
        let tag_key = key_path("attributes", &values[p].key);
        let key = match slot {
            Some(i) => index_path(&tag_key, i),
            None => tag_key,
        };
        self.touch(list, index, operation, Touch::Keys(vec![key]));
        Ok(AttributeSet::Written)
    }

    /// Returns the row-value binding (`{row: NAME}` or list of parts) for a
    /// text/mtext's `contents` (`attr == None`) or an insert attribute
    /// (`attr == Some((cap_tag, slot))`), without mutating the record. Returns
    /// `None` when the value is written literally (or absent/default).
    pub(crate) fn text_binding(
        &self,
        list: ObjectList,
        index: usize,
        attr: Option<(&str, Option<usize>)>,
    ) -> Option<FromRow> {
        let items = self.items(list)?;
        let item = items.get(index)?;
        let keys = object_parts(item).1?;
        match attr {
            None => {
                let entry = keys.iter().find(|e| e.key == "contents")?;
                row_value_name(&entry.value)
                    .map(FromRow::Whole)
                    .or_else(|| parts_of(&entry.value).map(FromRow::Parts))
            }
            Some((tag, slot)) => {
                let attrs = keys.iter().find(|e| e.key == "attributes")?;
                let Kind::Mapping(values) = &attrs.value.kind else {
                    return None;
                };
                let entry = values.iter().find(|e| tag_in_capitals(&e.key) == tag)?;
                match slot {
                    None => row_value_name(&entry.value)
                        .map(FromRow::Whole)
                        .or_else(|| parts_of(&entry.value).map(FromRow::Parts)),
                    Some(i) => {
                        let Kind::Sequence(seq) = &entry.value.kind else {
                            return None;
                        };
                        seq.get(i).and_then(row_value_name).map(FromRow::Whole)
                    }
                }
            }
        }
    }

    /// Sets one or more dynamic block parameters under `state:` of the insert
    /// of `list` at `index`, as operation `operation`. A `Value::Null` value
    /// removes that parameter from `state:` so it falls back to its default.
    pub(crate) fn set_block_state(
        &mut self,
        list: ObjectList,
        index: usize,
        state: &Map<String, Value>,
        operation: usize,
    ) -> Result<(), Error> {
        self.state(list);
        let items = self.items_mut(list)?;
        let item = &mut items[index];
        let kind = object_parts(item).0.unwrap_or_default().to_owned();
        if kind != "insert" {
            return Err(Error::new(
                ErrorCode::BadValue,
                format!(
                    "the object is {} {kind}, and only an insert has dynamic block state",
                    article(&kind)
                ),
            )
            .at_field("target"));
        }
        let keys = object_keys_mut(item).ok_or_else(|| record_shape(&kind))?;
        let state_pos = match keys.iter().position(|e| e.key == "state") {
            Some(p) => p,
            None => {
                keys.push(new_entry("state", Node::new(Kind::Mapping(Vec::new()))));
                keys.len() - 1
            }
        };
        let Kind::Mapping(entries) = &mut keys[state_pos].value.kind else {
            return Err(record_shape(&kind));
        };
        let mut touched = Vec::with_capacity(state.len());
        for (param, value) in state {
            let entry_key = key_path("state", param);
            touched.push(entry_key);
            if value.is_null() {
                if let Some(p) = entries.iter().position(|e| e.key == *param) {
                    entries.remove(p);
                }
                continue;
            }
            let node = node_of(value);
            match entries.iter().position(|e| e.key == *param) {
                Some(p) => entries[p].value = node,
                None => entries.push(new_entry(param, node)),
            }
        }
        if entries.is_empty() {
            keys.remove(state_pos);
        }
        self.touch(list, index, operation, Touch::Keys(touched));
        Ok(())
    }
}

/// Updates or removes one attribute slot under an insert's `attributes` mapping.
fn set_insert_attr_entry(
    keys: &mut Vec<Entry>,
    capitals: &str,
    slot: Option<usize>,
    value: Option<&str>,
) {
    match value {
        Some(v) => {
            let att_pos = match keys.iter().position(|e| e.key == "attributes") {
                Some(p) => p,
                None => {
                    keys.push(new_entry(
                        "attributes",
                        Node::new(Kind::Mapping(Vec::new())),
                    ));
                    keys.len() - 1
                }
            };
            let Kind::Mapping(entries) = &mut keys[att_pos].value.kind else {
                return;
            };
            let existing = entries
                .iter()
                .position(|e| tag_in_capitals(&e.key) == capitals);
            let scalar_node = Node::new(Kind::Scalar(v.to_owned()));
            match slot {
                None => match existing {
                    Some(p) => entries[p].value = scalar_node,
                    None => entries.push(new_entry(capitals, scalar_node)),
                },
                Some(s) => {
                    let seq_pos = match existing {
                        Some(p) => p,
                        None => {
                            entries
                                .push(new_entry(capitals, Node::new(Kind::Sequence(Vec::new()))));
                            entries.len() - 1
                        }
                    };
                    if !matches!(entries[seq_pos].value.kind, Kind::Sequence(_)) {
                        entries[seq_pos].value = Node::new(Kind::Sequence(Vec::new()));
                    }
                    if let Kind::Sequence(seq) = &mut entries[seq_pos].value.kind {
                        while seq.len() <= s {
                            seq.push(Node::bare_null());
                        }
                        seq[s] = scalar_node;
                    }
                }
            }
        }
        None => {
            let Some(att_pos) = keys.iter().position(|e| e.key == "attributes") else {
                return;
            };
            let mut remove_att = false;
            if let Kind::Mapping(entries) = &mut keys[att_pos].value.kind {
                if let Some(p) = entries
                    .iter()
                    .position(|e| tag_in_capitals(&e.key) == capitals)
                {
                    match slot {
                        None => {
                            entries.remove(p);
                        }
                        Some(s) => {
                            if let Kind::Sequence(seq) = &mut entries[p].value.kind {
                                if s < seq.len() {
                                    seq[s] = Node::bare_null();
                                }
                                while seq.last().is_some_and(Node::is_bare_null) {
                                    seq.pop();
                                }
                                if seq.is_empty() {
                                    entries.remove(p);
                                }
                            }
                        }
                    }
                }
                remove_att = entries.is_empty();
            }
            if remove_att {
                keys.remove(att_pos);
            }
        }
    }
}

impl RecordFile {
    /// Attaches, replaces, or clears an AutoCAD field (`FIELD`) on the object
    /// of `list` at `index`: `field` on a `text` or `mtext`, or
    /// `attribute_fields.<TAG>` on an `insert`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn set_field(
        &mut self,
        list: ObjectList,
        index: usize,
        tag: Option<&str>,
        slot: Option<usize>,
        field: Option<&crate::model::TextField>,
        value: Option<&str>,
        fallback_text: Option<&str>,
        operation: usize,
    ) -> Result<(), Error> {
        self.state(list);
        let items = self.items_mut(list)?;
        let item = &mut items[index];
        let kind = object_parts(item).0.unwrap_or_default().to_owned();
        let keys = object_keys_mut(item).ok_or_else(|| record_shape(&kind))?;

        match kind.as_str() {
            "text" | "mtext" => {
                if tag.is_some() {
                    return Err(Error::new(
                        ErrorCode::BadValue,
                        "`tag` belongs to an insert's attribute, not a text or mtext",
                    )
                    .at_field("tag"));
                }
                let mut touched = vec!["field".to_owned()];
                match field {
                    Some(tf) => {
                        let node = node_of(&super::field::text_field_to_json(tf));
                        if let Some(p) = keys.iter().position(|e| e.key == "field") {
                            keys[p].value = node;
                        } else {
                            keys.push(new_entry("field", node));
                        }
                        if let Some(v) = value {
                            let val_node = Node::new(Kind::Scalar(v.to_owned()));
                            if let Some(p) = keys.iter().position(|e| e.key == "contents") {
                                keys[p].value = val_node;
                            } else {
                                keys.push(new_entry("contents", val_node));
                            }
                            touched.push("contents".to_owned());
                        } else if let Some(p) = keys.iter().position(|e| e.key == "contents") {
                            keys.remove(p);
                            touched.push("contents".to_owned());
                        }
                    }
                    None => {
                        if let Some(p) = keys.iter().position(|e| e.key == "field") {
                            keys.remove(p);
                        }
                        let new_contents = value.or_else(|| {
                            if keys.iter().any(|e| e.key == "contents") {
                                None
                            } else {
                                fallback_text
                            }
                        });
                        if let Some(v) = new_contents {
                            let val_node = Node::new(Kind::Scalar(v.to_owned()));
                            if let Some(p) = keys.iter().position(|e| e.key == "contents") {
                                keys[p].value = val_node;
                            } else {
                                keys.push(new_entry("contents", val_node));
                            }
                            touched.push("contents".to_owned());
                        }
                    }
                }
                self.touch(list, index, operation, Touch::Keys(touched));
                Ok(())
            }
            "insert" => {
                let Some(tag) = tag else {
                    return Err(Error::new(
                        ErrorCode::MissingKey,
                        "setting a field on an insert requires `tag`, the attribute tag to attach \
                         the field to",
                    )
                    .at_field("tag"));
                };
                let capitals = tag_in_capitals(tag);
                let mut touched = vec![key_path("attribute_fields", &capitals)];
                match field {
                    Some(tf) => {
                        let node = node_of(&super::field::text_field_to_json(tf));
                        let af_pos = match keys.iter().position(|e| e.key == "attribute_fields") {
                            Some(p) => p,
                            None => {
                                keys.push(new_entry(
                                    "attribute_fields",
                                    Node::new(Kind::Mapping(Vec::new())),
                                ));
                                keys.len() - 1
                            }
                        };
                        let Kind::Mapping(entries) = &mut keys[af_pos].value.kind else {
                            return Err(record_shape(&kind));
                        };
                        let existing_pos = entries
                            .iter()
                            .position(|e| tag_in_capitals(&e.key) == capitals);
                        match slot {
                            None => match existing_pos {
                                Some(p) => entries[p].value = node,
                                None => entries.push(new_entry(&capitals, node)),
                            },
                            Some(s) => {
                                let seq_pos = match existing_pos {
                                    Some(p) => p,
                                    None => {
                                        entries.push(new_entry(
                                            &capitals,
                                            Node::new(Kind::Sequence(Vec::new())),
                                        ));
                                        entries.len() - 1
                                    }
                                };
                                if !matches!(entries[seq_pos].value.kind, Kind::Sequence(_)) {
                                    entries[seq_pos].value = Node::new(Kind::Sequence(Vec::new()));
                                }
                                if let Kind::Sequence(seq) = &mut entries[seq_pos].value.kind {
                                    while seq.len() <= s {
                                        seq.push(Node::bare_null());
                                    }
                                    seq[s] = node;
                                }
                            }
                        }
                        // Update or clear explicit static attribute value.
                        if let Some(v) = value {
                            set_insert_attr_entry(keys, &capitals, slot, Some(v));
                            touched.push(key_path("attributes", &capitals));
                        } else {
                            set_insert_attr_entry(keys, &capitals, slot, None);
                            touched.push(key_path("attributes", &capitals));
                        }
                    }
                    None => {
                        if let Some(af_pos) = keys.iter().position(|e| e.key == "attribute_fields")
                        {
                            let mut remove_af = false;
                            if let Kind::Mapping(entries) = &mut keys[af_pos].value.kind {
                                if let Some(p) = entries
                                    .iter()
                                    .position(|e| tag_in_capitals(&e.key) == capitals)
                                {
                                    match slot {
                                        None => {
                                            entries.remove(p);
                                        }
                                        Some(s) => {
                                            if let Kind::Sequence(seq) = &mut entries[p].value.kind
                                            {
                                                if s < seq.len() {
                                                    seq[s] = Node::bare_null();
                                                }
                                                while seq.last().is_some_and(Node::is_bare_null) {
                                                    seq.pop();
                                                }
                                                if seq.is_empty() {
                                                    entries.remove(p);
                                                }
                                            }
                                        }
                                    }
                                }
                                remove_af = entries.is_empty();
                            }
                            if remove_af {
                                keys.remove(af_pos);
                            }
                        }
                        if let Some(v) = value.or(fallback_text) {
                            set_insert_attr_entry(keys, &capitals, slot, Some(v));
                            touched.push(key_path("attributes", &capitals));
                        }
                    }
                }
                self.touch(list, index, operation, Touch::Keys(touched));
                Ok(())
            }
            _ => Err(Error::new(
                ErrorCode::BadValue,
                format!(
                    "the object is {} {kind}; `set_field` works on a text, mtext, or insert \
                     attribute",
                    article(&kind)
                ),
            )
            .at_field("target")),
        }
    }

    /// Edits the grid of the table of `list` at `index`, as operation
    /// `operation`: sets a cell's keys, or adds or deletes a row or a
    /// column, keeping its merges, title and header in line. A cell's text
    /// the template takes from the row is not set here: the row's value and
    /// its new text are returned, for the caller to set in the sheet's row.
    /// An error's field is in the operation, such as `set.merge` or `at`.
    pub(crate) fn table_edit(
        &mut self,
        list: ObjectList,
        index: usize,
        edit: &TableEdit,
        operation: usize,
    ) -> Result<TableEdited, Error> {
        self.state(list);
        let items = self.items_mut(list)?;
        let item = &mut items[index];
        let kind = object_parts(item).0.unwrap_or_default().to_owned();
        if kind != "table" {
            return Err(Error::new(
                ErrorCode::BadValue,
                format!(
                    "the object is {} {kind}, and only a table has cells, rows and columns",
                    article(&kind)
                ),
            )
            .at_field("target"));
        }
        let keys = object_keys_mut(item).ok_or_else(|| record_shape(&kind))?;
        let edited = cells::edit_table(keys, edit)?;
        // A row or column inserted or deleted moves the cells after it, so
        // the places earlier edits touched follow their cells.
        if let Some(shift) = edited.shift {
            let item = &mut self.list_state(list).items[index];
            for (_, touch) in &mut item.touches {
                match touch {
                    Touch::Keys(keys) => {
                        *keys = keys.iter().filter_map(|k| shift.path(k)).collect();
                    }
                    // The place moves, or goes with its cell; the
                    // operation's own key stays as it sent it.
                    Touch::Given(given) => {
                        *given = given
                            .iter()
                            .filter_map(|(k, by)| shift.path(k).map(|k| (k, by.clone())))
                            .collect();
                    }
                    Touch::Whole => {}
                }
            }
        }
        if edited.edited {
            self.touch(list, index, operation, Touch::Keys(edited.touched.clone()));
            if !edited.given.is_empty() {
                self.touch(list, index, operation, Touch::Given(edited.given.clone()));
            }
        }
        Ok(edited)
    }

    /// Adds a leader line to the multileader of `list` at `index`, or
    /// deletes one, as operation `operation`, and says what it did, such as
    /// "adds leader line 2". A new leader line ends where the multileader's
    /// first one does, written as it is written there.
    pub(crate) fn leader_line_edit(
        &mut self,
        list: ObjectList,
        index: usize,
        edit: &LeaderLineEdit,
        units: Unit,
        operation: usize,
    ) -> Result<String, Error> {
        self.state(list);
        let items = self.items_mut(list)?;
        let item = &mut items[index];
        let kind = object_parts(item).0.unwrap_or_default().to_owned();
        if kind != "mleader" {
            return Err(Error::new(
                ErrorCode::BadValue,
                format!(
                    "the object is {} {kind}, and only a multileader has leader lines to add \
                     and delete; an older leader is one leader line, whose points `change` sets",
                    article(&kind)
                ),
            )
            .at_field("target"));
        }
        let keys = object_keys_mut(item).ok_or_else(|| record_shape(&kind))?;
        let leaders = keys
            .iter_mut()
            .find(|k| k.key == "leaders")
            .and_then(|k| match &mut k.value.kind {
                Kind::Sequence(lines) => Some(lines),
                _ => None,
            })
            .ok_or_else(|| record_shape(&kind))?;
        let words = match edit {
            LeaderLineEdit::Add { points } => {
                // Where every leader line meets the landing, as the first
                // one writes it.
                let landing = leaders
                    .first()
                    .and_then(|line| match &line.kind {
                        Kind::Sequence(points) => points.last().cloned(),
                        _ => None,
                    })
                    .ok_or_else(|| record_shape(&kind))?;
                // Each point is apart from that one, which the operation
                // appends, as from the one before it.
                if let Some(at) = point_in(&landing, units) {
                    if let Some(i) = points.iter().position(|p| *p == at) {
                        return Err(Error::new(
                            ErrorCode::BadValue,
                            format!(
                                "point {i} of the new leader line is [{}], the point where the \
                                 multileader's leader lines meet its landing, which the operation \
                                 appends; each point is apart from it",
                                at.map(super::number_text).join(", ")
                            ),
                        )
                        .at_field("points"));
                    }
                }
                let mut line: Vec<Node> = points
                    .iter()
                    .map(|p| {
                        let mut point = node_of(&serde_json::json!([]));
                        point.kind = Kind::Sequence(
                            p.iter()
                                .map(|x| Node::scalar(super::number_text(*x)))
                                .collect(),
                        );
                        point
                    })
                    .collect();
                line.push(landing);
                let mut written = node_of(&serde_json::json!([]));
                written.kind = Kind::Sequence(line);
                leaders.push(written);
                format!("adds leader line {}", leaders.len() - 1)
            }
            LeaderLineEdit::Delete { leader } => {
                let count = leaders.len();
                if *leader >= count {
                    return Err(Error::new(
                        ErrorCode::BadValue,
                        format!(
                            "the multileader has {count} leader line{}, counted from 0, so there is \
                             no leader line {leader}",
                            if count == 1 { "" } else { "s" }
                        ),
                    )
                    .at_field("leader"));
                }
                if count == 1 {
                    return Err(Error::new(
                        ErrorCode::BadValue,
                        "this is the multileader's last leader line, and a multileader has at \
                         least one; delete the multileader instead",
                    )
                    .at_field("leader"));
                }
                leaders.remove(*leader);
                format!("deletes leader line {leader}")
            }
        };
        self.touch(
            list,
            index,
            operation,
            Touch::Keys(vec!["leaders".to_owned()]),
        );
        Ok(words)
    }

    /// Whether the object of `list` at `index` takes its `key` from the
    /// row, whole, `{row: NAME}`, or in a list of parts.
    pub(crate) fn takes_from_row(&self, list: ObjectList, index: usize, key: &str) -> bool {
        self.items(list)
            .and_then(|items| items.get(index))
            .and_then(|item| object_parts(item).1)
            .and_then(|keys| keys.iter().find(|e| e.key == key))
            .is_some_and(|e| row_value_name(&e.value).is_some() || parts_of(&e.value).is_some())
    }

    /// The text of row `row`'s value `name`, if the row gives it.
    pub(crate) fn row_value(&self, row: usize, name: &str) -> Option<String> {
        let values = mapping_entry(self.row_node(row)?, "values")?;
        let Kind::Mapping(entries) = &values.kind else {
            return None;
        };
        entries
            .iter()
            .find(|e| e.key == name && !e.value.is_bare_null())
            .and_then(|e| match &e.value.kind {
                Kind::Scalar(text) => Some(text.clone()),
                _ => None,
            })
    }

    /// Sets row `row`'s value `name`, which it gives, to `text`.
    pub(crate) fn set_row_value(
        &mut self,
        row: usize,
        name: &str,
        text: &str,
    ) -> Result<(), Error> {
        let field = key_path(&key_path(&index_path("rows", row), "values"), name);
        let missing = || {
            Error::new(
                ErrorCode::MissingValue,
                format!("the row gives no value `{name}` to set"),
            )
            .at_field(field.clone())
        };
        // A value an edit added is written whole where it goes.
        let added = self
            .added_values
            .iter()
            .any(|(r, n)| *r == row && n == name);
        let first = !added && !self.values.iter().any(|v| v.row == row && v.name == name);
        if first {
            let values = self
                .row_node(row)
                .and_then(|node| mapping_entry(node, "values"))
                .ok_or_else(missing)?;
            let in_flow = values.source.is_some_and(|s| s.style == Style::Flow);
            let Kind::Mapping(entries) = &values.kind else {
                return Err(missing());
            };
            let entry = entries.iter().find(|e| e.key == name).ok_or_else(missing)?;
            let source = entry.value.source.ok_or_else(missing)?;
            let key_column = if in_flow {
                entry.key_at.column.saturating_sub(1)
            } else {
                self.entry_line_start_and_indent(entry).1
            };
            let edit = ValueEdit {
                row,
                name: name.to_owned(),
                source,
                key_end: entry.key_end,
                key_column,
                in_flow,
            };
            self.values.push(edit);
        }
        let values = self
            .row_node_mut(row)
            .and_then(|node| mapping_entry_mut(node, "values"))
            .ok_or_else(missing)?;
        let Kind::Mapping(entries) = &mut values.kind else {
            return Err(missing());
        };
        let entry = entries
            .iter_mut()
            .find(|e| e.key == name)
            .ok_or_else(missing)?;
        entry.value = Node::scalar(text);
        Ok(())
    }

    /// Adds the value `name`, `text`, to row `row`'s values, where
    /// [`RecordFile::value_anchor`] puts it: after the values the row
    /// gives, or before the first written as a block of lines. The row must
    /// give values already, and not `name`. When the file would then not
    /// write, the value is taken away again and the error given, so the
    /// record stays as it was.
    pub(crate) fn add_row_value(
        &mut self,
        row: usize,
        name: &str,
        text: &str,
    ) -> Result<(), Error> {
        let field = key_path(&key_path(&index_path("rows", row), "values"), name);
        let anchor = self.value_anchor(row);
        let values = self
            .row_node_mut(row)
            .and_then(|node| mapping_entry_mut(node, "values"))
            .ok_or_else(|| {
                Error::new(
                    ErrorCode::MissingValue,
                    "the row gives no values to add one to",
                )
                .at_field(field.clone())
            })?;
        let Kind::Mapping(entries) = &mut values.kind else {
            return Err(record_shape("row's values"));
        };
        if entries.iter().any(|e| e.key == name) {
            return Err(Error::new(
                ErrorCode::DuplicateName,
                format!("the row gives a value `{name}` already"),
            )
            .at_field(field));
        }
        // After the values added already at the same place, in order.
        let at = match anchor {
            Some(ValueAnchor::Before(j)) => j,
            Some(ValueAnchor::After(j)) => {
                let mut at = j + 1;
                while at < entries.len() && entries[at].key_end == 0 {
                    at += 1;
                }
                at
            }
            None => entries.len(),
        };
        entries.insert(at, new_entry(name, Node::scalar(text.to_owned())));
        self.added_values.push((row, name.to_owned()));
        if let Err(e) = self.new_text() {
            if let Some(Kind::Mapping(entries)) = self
                .row_node_mut(row)
                .and_then(|node| mapping_entry_mut(node, "values"))
                .map(|values| &mut values.kind)
            {
                entries.retain(|e| !(e.key_end == 0 && e.key == name));
            }
            self.added_values.retain(|(r, n)| !(*r == row && n == name));
            return Err(e.at_field(field));
        }
        Ok(())
    }

    /// Where values added to row `row` go, among the values the file
    /// writes there: before the first written as a block of lines, such as
    /// `NOTES: |`, which a value after it would read as part of; or else
    /// after the last. None when the row writes no value.
    fn value_anchor(&self, row: usize) -> Option<ValueAnchor> {
        let values = self
            .row_node(row)
            .and_then(|n| mapping_entry(n, "values"))?;
        let Kind::Mapping(entries) = &values.kind else {
            return None;
        };
        let style = |e: &Entry| {
            self.values
                .iter()
                .find(|v| v.row == row && v.name == e.key)
                .map(|v| v.source.style)
                .or(e.value.source.map(|s| s.style))
        };
        let written: Vec<usize> = (0..entries.len())
            .filter(|&j| entries[j].key_end != 0)
            .collect();
        match written
            .iter()
            .find(|&&j| style(&entries[j]) == Some(Style::BlockScalar))
        {
            Some(&j) => Some(ValueAnchor::Before(j)),
            None => written.last().map(|&j| ValueAnchor::After(j)),
        }
    }

    /// The names of the values row `row` gives.
    pub(crate) fn row_value_names(&self, row: usize) -> Vec<String> {
        let Some(values) = self.row_node(row).and_then(|n| mapping_entry(n, "values")) else {
            return Vec::new();
        };
        match &values.kind {
            Kind::Mapping(entries) => entries.iter().map(|e| e.key.clone()).collect(),
            _ => Vec::new(),
        }
    }

    /// The splices that write the values edits added to each row, where
    /// [`RecordFile::value_anchor`] puts them: in the row's braces after the
    /// last value; or a key to a line, at the values' own indent, at the
    /// start of the line of the first value written as a block of lines,
    /// or at the end of the last value's line, after any comment on it.
    fn added_value_splices(&self, splices: &mut Vec<(usize, usize, String)>) -> Result<(), Error> {
        let mut rows: Vec<usize> = Vec::new();
        for (row, _) in &self.added_values {
            if !rows.contains(row) {
                rows.push(*row);
            }
        }
        for row in rows {
            let lost = || self.cannot_write("a row's values are not where the file wrote them");
            let values = self
                .row_node(row)
                .and_then(|n| mapping_entry(n, "values"))
                .ok_or_else(lost)?;
            let Kind::Mapping(entries) = &values.kind else {
                return Err(lost());
            };
            let in_flow = values.source.is_some_and(|s| s.style == Style::Flow);
            let anchor = self.value_anchor(row);
            // The values added at the anchor, in the order they are given.
            let added: Vec<&Entry> = match anchor {
                Some(ValueAnchor::Before(j)) => {
                    let mut first = j;
                    while first > 0 && entries[first - 1].key_end == 0 {
                        first -= 1;
                    }
                    entries[first..j].iter().collect()
                }
                Some(ValueAnchor::After(j)) => entries[j + 1..]
                    .iter()
                    .take_while(|e| e.key_end == 0)
                    .collect(),
                None => entries.iter().filter(|e| e.key_end == 0).collect(),
            };
            let text_of = |e: &Entry| match &e.value.kind {
                Kind::Scalar(text) => text.clone(),
                _ => String::new(),
            };
            match (anchor, in_flow) {
                (Some(ValueAnchor::After(j)), true) => {
                    let end = self.value_end(row, &entries[j]).ok_or_else(lost)?;
                    let with: String = added
                        .iter()
                        .map(|e| {
                            format!(
                                ", {}: {}",
                                e.key,
                                scalar_text(&text_of(e), Context::Flow, 0, self.newline)
                            )
                        })
                        .collect();
                    splices.push((end, end, with));
                }
                (None, true) => {
                    // Braces that hold no value yet: inside them.
                    let source = values.source.ok_or_else(lost)?;
                    let close = self.text[..source.end].rfind('}').ok_or_else(lost)?;
                    let with: Vec<String> = added
                        .iter()
                        .map(|e| {
                            format!(
                                "{}: {}",
                                e.key,
                                scalar_text(&text_of(e), Context::Flow, 0, self.newline)
                            )
                        })
                        .collect();
                    splices.push((close, close, with.join(", ")));
                }
                (Some(ValueAnchor::Before(j)), _) => {
                    let (start, indent) = self.entry_line_start_and_indent(&entries[j]);
                    let with: String = added
                        .iter()
                        .map(|e| {
                            format!(
                                "{}{}: {}{}",
                                " ".repeat(indent),
                                e.key,
                                scalar_text(&text_of(e), Context::Block, indent + 2, self.newline),
                                self.newline
                            )
                        })
                        .collect();
                    splices.push((start, start, with));
                }
                (Some(ValueAnchor::After(j)), false) => {
                    let (_, indent) = self.entry_line_start_and_indent(&entries[j]);
                    let end = self.value_end(row, &entries[j]).ok_or_else(lost)?;
                    // The end of its line: after a comment on it, before the
                    // line break.
                    let line_end = self.text[end..]
                        .find(['\r', '\n'])
                        .map_or(self.text.len(), |p| end + p);
                    let with: String = added
                        .iter()
                        .map(|e| {
                            format!(
                                "{}{}{}: {}",
                                self.newline,
                                " ".repeat(indent),
                                e.key,
                                scalar_text(&text_of(e), Context::Block, indent + 2, self.newline)
                            )
                        })
                        .collect();
                    splices.push((line_end, line_end, with));
                }
                (None, false) => return Err(lost()),
            }
        }
        Ok(())
    }

    /// The byte offset of the start of `entry`'s first line and its leading
    /// space indentation, handling YAML explicit-key syntax (`? KEY` or
    /// `?\n  KEY`) so insertions align with the mapping rather than the key
    /// token after `? ` (#241).
    fn entry_line_start_and_indent(&self, entry: &Entry) -> (usize, usize) {
        let mut start = self.text[..entry.key_end].rfind('\n').map_or(0, |p| p + 1);
        let prefix = self.text[start..entry.key_end].trim_start_matches(' ');
        if !prefix.starts_with('?') && start > 0 {
            let mut cursor = start;
            while cursor > 0 {
                let prev_end = if self.text.as_bytes()[cursor - 1] == b'\n' {
                    if cursor >= 2 && self.text.as_bytes()[cursor - 2] == b'\r' {
                        cursor - 2
                    } else {
                        cursor - 1
                    }
                } else {
                    cursor
                };
                let prev_start = self.text[..prev_end].rfind('\n').map_or(0, |p| p + 1);
                let trimmed = self.text[prev_start..prev_end].trim();
                if trimmed.is_empty() || trimmed.starts_with('#') {
                    cursor = prev_start;
                    continue;
                }
                if trimmed == "?"
                    || (trimmed.starts_with("? ") && trimmed[1..].trim().starts_with('#'))
                {
                    start = prev_start;
                }
                break;
            }
        }
        let indent = self.text[start..]
            .bytes()
            .take_while(|&b| b == b' ')
            .count();
        (start, indent)
    }

    /// Where the file wrote the value `entry` of row `row` ends, before an
    /// edit set it.
    fn value_end(&self, row: usize, entry: &Entry) -> Option<usize> {
        self.values
            .iter()
            .find(|v| v.row == row && v.name == entry.key)
            .map(|v| v.source.end)
            .or(entry.value.source.map(|s| s.end))
    }

    /// The places among the template's objects where it puts the row's
    /// value `name`, whole or in a list of parts: each object's place in
    /// the list and where in it, such as `attributes.TITLE` or `contents`.
    /// `carries` says how many times an insert's block carries a tag, so a
    /// list given for one is read as its block reads it.
    pub(crate) fn row_value_places(&self, name: &str, carries: Carries) -> Vec<(usize, String)> {
        let mut places = Vec::new();
        let Some(items) = self.items(ObjectList::Template) else {
            return places;
        };
        for (i, item) in items.iter().enumerate() {
            let mut item = item.clone();
            let _ =
                super::template::places_in(&mut item, "", carries, &mut |node, place, parts| {
                    let fills = row_value_name(node).as_deref() == Some(name)
                        || (parts.take()
                            && parts_of(node)
                                .is_some_and(|p| p.contains(&Part::Row(name.to_owned()))));
                    if fills {
                        let within = place.split_once('.').map_or("", |(_, rest)| rest);
                        places.push((i, within.to_owned()));
                    }
                    Ok(())
                });
        }
        places
    }

    /// The file's new text, with every edit made, or `None` when nothing
    /// was edited. The text is read back and must read as the edits made
    /// it.
    pub(crate) fn new_text(&self) -> Result<Option<String>, Error> {
        if !self.changed() {
            return Ok(None);
        }
        let mut splices = self.splices()?;
        splices.sort_by_key(|s| std::cmp::Reverse((s.0, s.1)));
        let mut text = self.text.clone();
        let mut floor = usize::MAX;
        for (start, end, with) in splices {
            if end > floor {
                return Err(self.cannot_write("two edits would rewrite the same text"));
            }
            text.replace_range(start..end, &with);
            floor = start;
        }
        match strict_yaml::read(&text) {
            Ok(Some(back)) if back.same_as(&self.root) => {}
            _ => {
                return Err(self.cannot_write(
                    "the text it would write does not read back as the edit made it",
                ))
            }
        }
        if self.bom {
            text.insert(0, '\u{FEFF}');
        }
        Ok(Some(text))
    }

    /// The record's text as its edits leave it, without a byte-order mark:
    /// the text as read when no edit has been made.
    pub(crate) fn current_text(&self) -> Result<String, Error> {
        Ok(match self.new_text()? {
            Some(text) => match text.strip_prefix('\u{FEFF}') {
                Some(bare) => bare.to_owned(),
                None => text,
            },
            None => self.text.clone(),
        })
    }

    fn cannot_write(&self, why: &str) -> Error {
        Error::new(
            ErrorCode::WriteFailed,
            format!(
                "could not rewrite the record in place: {why}; nothing was written, so write the \
                 objects of this file as a list, one to an item, and try again"
            ),
        )
        .in_file(&self.path)
    }

    fn emitter(&self) -> Emitter<'_> {
        Emitter {
            text: &self.text,
            newline: self.newline,
        }
    }

    /// Notes that operation `operation` set `what` in the object of `list`
    /// at `index`.
    fn touch(&mut self, list: ObjectList, index: usize, operation: usize, what: Touch) {
        let item = &mut self.list_state(list).items[index];
        item.edited = true;
        item.touches.push((operation, what));
    }

    /// Starts keeping track of `list`, before its first edit.
    fn state(&mut self, list: ObjectList) {
        if self.lists.iter().any(|(l, _)| *l == list) {
            return;
        }
        let (existed, sources) = match self.items(list) {
            Some(items) => (true, items.iter().map(|i| i.source).collect::<Vec<_>>()),
            None => (false, Vec::new()),
        };
        let items = (0..sources.len())
            .map(|i| Item {
                origin: Some(i),
                edited: false,
                touches: Vec::new(),
            })
            .collect();
        self.lists.push((
            list,
            ListState {
                existed,
                sources,
                items,
            },
        ));
    }

    fn list_state(&mut self, list: ObjectList) -> &mut ListState {
        &mut self
            .lists
            .iter_mut()
            .find(|(l, _)| *l == list)
            .expect("a list is tracked before it is edited")
            .1
    }

    fn row_node(&self, row: usize) -> Option<&Node> {
        let Kind::Sequence(rows) = &mapping_entry(&self.root, "rows")?.kind else {
            return None;
        };
        rows.get(row)
    }

    fn row_node_mut(&mut self, row: usize) -> Option<&mut Node> {
        let Kind::Sequence(rows) = &mut mapping_entry_mut(&mut self.root, "rows")?.kind else {
            return None;
        };
        rows.get_mut(row)
    }

    /// The list's objects, or `None` when the file does not write the list.
    fn items(&self, list: ObjectList) -> Option<&[Node]> {
        let parent = match list {
            ObjectList::Template => &self.root,
            ObjectList::Row(row) => self.row_node(row)?,
        };
        match &mapping_entry(parent, "objects")?.kind {
            Kind::Sequence(items) => Some(items),
            _ => None,
        }
    }

    /// The list's objects, to edit. A row that has no objects is given an
    /// empty list.
    fn items_mut(&mut self, list: ObjectList) -> Result<&mut Vec<Node>, Error> {
        let path = self.path.clone();
        let parent = match list {
            ObjectList::Template => &mut self.root,
            ObjectList::Row(row) => self
                .row_node_mut(row)
                .ok_or_else(|| record_shape_in("a row", &path))?,
        };
        let Kind::Mapping(entries) = &mut parent.kind else {
            return Err(record_shape_in("a mapping", &path));
        };
        if !entries.iter().any(|e| e.key == "objects") {
            entries.push(new_entry("objects", Node::new(Kind::Sequence(Vec::new()))));
        }
        let entry = entries
            .iter_mut()
            .find(|e| e.key == "objects")
            .expect("just made");
        match &mut entry.value.kind {
            Kind::Sequence(items) => Ok(items),
            _ => Err(record_shape_in("a list of objects", &path)),
        }
    }

    /// Where the text changes: each a range of bytes and what replaces it.
    fn splices(&self) -> Result<Vec<(usize, usize, String)>, Error> {
        let mut splices: Vec<(usize, usize, String)> = Vec::new();
        // Tables are taken in the order the file holds them, so that two
        // new ones inserted at one place go in that order.
        let mut tables: Vec<&String> = self.tables.iter().collect();
        if let Kind::Mapping(root) = &self.root.kind {
            tables.sort_by_key(|t| root.iter().position(|e| &e.key == *t));
        }
        for table in tables {
            let (start, end, with) = self.table_splice(table)?;
            match splices
                .iter_mut()
                .find(|s| s.0 == start && s.1 == end && start == end)
            {
                Some(same) => same.2.push_str(&with),
                None => splices.push((start, end, with)),
            }
        }
        for (list, state) in &self.lists {
            if state.dirty() {
                self.list_splices(*list, state, &mut splices)?;
            }
        }
        self.row_groups_splices(&mut splices)?;
        self.block_splices(&mut splices)?;
        self.added_value_splices(&mut splices)?;
        for edit in &self.values {
            let start = if edit.source.style == Style::BlockScalar {
                value_start(&self.text, edit.key_end).unwrap_or(edit.source.start)
            } else {
                edit.source.start
            };
            let text = self
                .row_value(edit.row, &edit.name)
                .expect("a value set is in its row");
            let context = if edit.in_flow {
                Context::Flow
            } else {
                Context::Block
            };
            let with = scalar_text(&text, context, edit.key_column + 2, self.newline);
            splices.push((start, edit.source.end, with));
        }
        Ok(splices)
    }

    fn list_splices(
        &self,
        list: ObjectList,
        state: &ListState,
        splices: &mut Vec<(usize, usize, String)>,
    ) -> Result<(), Error> {
        let parent = match list {
            ObjectList::Template => &self.root,
            ObjectList::Row(row) => self.row_node(row).expect("a row edited is in the file"),
        };
        let Kind::Mapping(parent_entries) = &parent.kind else {
            return Err(record_shape_in("a mapping", &self.path));
        };
        let parent_flow = parent.source.is_some_and(|s| s.style == Style::Flow);
        let items = self.items(list).unwrap_or_default();
        let nl = self.newline;
        let emitter = self.emitter();
        let entry = parent_entries.iter().find(|e| e.key == "objects");
        let entry_source = entry.and_then(|e| e.value.source);

        // A row that had no objects gains `objects:`.
        if !state.existed || entry_source.is_none() {
            if items.is_empty() {
                return Ok(());
            }
            let Some(parent_source) = parent.source else {
                return Err(self.cannot_write("the row is not where the file wrote it"));
            };
            let list_node = &entry.expect("the list was made").value;
            if parent_flow {
                splices.push((
                    parent_source.end - 1,
                    parent_source.end - 1,
                    format!(", objects: {}", emitter.flow(list_node)),
                ));
            } else {
                let column = parent_entries
                    .first()
                    .map_or(0, |e| e.key_at.column.saturating_sub(1));
                let at = line_end(&self.text, parent_source.end);
                let mut with = String::new();
                if at == self.text.len() && !self.text.ends_with('\n') {
                    with.push_str(nl);
                }
                with.push_str(&" ".repeat(column));
                with.push_str("objects:");
                with.push_str(nl);
                with.push_str(&block_items(&emitter, items, column + 2, nl));
                with.push_str(nl);
                splices.push((at, at, with));
            }
            return Ok(());
        }
        let entry = entry.expect("the list is in the file");
        let source = entry_source.expect("the list is in the file");
        let key_column = entry.key_at.column.saturating_sub(1);

        // A list in brackets is written again whole.
        if source.style == Style::Flow {
            if parent_flow {
                splices.push((source.start, source.end, emitter.flow(&entry.value)));
            } else if items.is_empty() {
                splices.push((entry.key_end, source.end, ": []".to_owned()));
            } else {
                let with = format!(":{nl}{}", block_items(&emitter, items, key_column + 2, nl));
                splices.push((entry.key_end, source.end, with));
            }
            return Ok(());
        }

        // A list an item to a line: each object rewritten, taken away or
        // added on lines of its own.
        if items.is_empty() {
            splices.push((entry.key_end, source.end, ": []".to_owned()));
            return Ok(());
        }
        let mut column = None;
        let mut ranges = Vec::with_capacity(state.sources.len());
        for item_source in &state.sources {
            let item_source =
                item_source.ok_or_else(|| self.cannot_write("an object has no place"))?;
            let dash = dash_before(&self.text, item_source.start)
                .ok_or_else(|| self.cannot_write("an object is not an item of its list"))?;
            let start = line_start(&self.text, dash);
            if !self.text[start..dash].bytes().all(|b| b == b' ') {
                return Err(self.cannot_write("an object shares its line with another"));
            }
            column.get_or_insert(dash - start);
            ranges.push((
                start,
                item_source.start,
                line_end(&self.text, item_source.end),
            ));
        }
        let column = column.unwrap_or(key_column + 2);
        let item_text = |node: &Node, origin: Option<usize>| {
            // Keep the dash and everything up to the mapping, including
            // comments between them, even when the object itself changes.
            if let Some(i) = origin {
                let (start, mapping, _) = ranges[i];
                let prefix = &self.text[start..mapping];
                let indent = mapping - line_start(&self.text, mapping);
                return format!("{prefix}{}{nl}", emitter.item(node, indent));
            }
            format!(
                "{}- {}{nl}",
                " ".repeat(column),
                emitter.item(node, column + 2)
            )
        };
        // Detect whether existing items were reordered or a new item was
        // inserted before an existing one. When so, rewrite the list's span in
        // its new order while keeping unedited original items byte-for-byte.
        let mut saw_added = false;
        let mut prev_origin: Option<usize> = None;
        let mut reordered = false;
        for item in &state.items {
            match item.origin {
                Some(origin) => {
                    if saw_added || prev_origin.is_some_and(|p| origin <= p) {
                        reordered = true;
                        break;
                    }
                    prev_origin = Some(origin);
                }
                None => saw_added = true,
            }
        }
        if reordered && !ranges.is_empty() {
            let span_start = ranges.first().unwrap().0;
            let span_end = ranges.last().unwrap().2;
            let trailing_nl = span_end < self.text.len() || self.text.ends_with('\n');
            let mut out = String::new();
            for (idx, (node, item)) in items.iter().zip(&state.items).enumerate() {
                let is_last = idx + 1 == items.len();
                let chunk = match item.origin {
                    Some(origin) if !item.edited => {
                        let (s, _, e) = ranges[origin];
                        let raw = &self.text[s..e];
                        if raw.ends_with('\n') {
                            raw.to_owned()
                        } else {
                            format!("{raw}{nl}")
                        }
                    }
                    _ => item_text(node, item.origin),
                };
                if is_last && !trailing_nl {
                    out.push_str(chunk.strip_suffix(nl).unwrap_or(&chunk));
                } else {
                    out.push_str(&chunk);
                }
            }
            splices.push((span_start, span_end, out));
            return Ok(());
        }
        let mut kept = vec![false; ranges.len()];
        for (node, item) in items.iter().zip(&state.items) {
            if let Some(origin) = item.origin {
                kept[origin] = true;
                if item.edited {
                    let (start, _, end) = ranges[origin];
                    let mut with = item_text(node, item.origin);
                    if end == self.text.len() && !self.text.ends_with('\n') {
                        with.truncate(with.len() - nl.len());
                    }
                    splices.push((start, end, with));
                }
            }
        }
        for (origin, kept) in kept.iter().enumerate() {
            if !kept {
                let (start, _, end) = ranges[origin];
                splices.push((start, end, String::new()));
            }
        }
        let added: String = items
            .iter()
            .zip(&state.items)
            .filter(|(_, item)| item.origin.is_none())
            .map(|(node, _)| item_text(node, None))
            .collect();
        if !added.is_empty() {
            let at = ranges.last().map_or(source.end, |r| r.2);
            let mut with = String::new();
            if at == self.text.len() && !self.text.ends_with('\n') {
                with.push_str(nl);
            }
            with.push_str(&added);
            splices.push((at, at, with));
        }
        Ok(())
    }

    /// Emits splices for any row whose `groups:` mapping was added or modified.
    fn row_groups_splices(&self, splices: &mut Vec<(usize, usize, String)>) -> Result<(), Error> {
        let nl = self.newline;
        let emitter = self.emitter();
        for &row in &self.row_groups {
            let parent = self
                .row_node(row)
                .ok_or_else(|| record_shape_in("a row", &self.path))?;
            let Kind::Mapping(parent_entries) = &parent.kind else {
                return Err(record_shape_in("a mapping", &self.path));
            };
            let Some(entry) = parent_entries
                .iter()
                .find(|e| e.key == super::group::GROUPS_KEY)
            else {
                continue;
            };
            let Kind::Mapping(entries) = &entry.value.kind else {
                return Err(record_shape_in("a mapping under `groups`", &self.path));
            };
            let parent_flow = parent.source.is_some_and(|s| s.style == Style::Flow);
            let render = |column: usize| -> String {
                let indent = " ".repeat(column);
                if entries.is_empty() {
                    return format!("{indent}groups: {{}}{nl}");
                }
                let mut with = format!("{indent}groups:{nl}");
                for e in entries {
                    with.push_str(&" ".repeat(column + 2));
                    with.push_str(&scalar_text(&e.key, Context::Flow, column + 2, nl));
                    with.push_str(": ");
                    with.push_str(&emitter.flow(&e.value));
                    with.push_str(nl);
                }
                with
            };
            if entry.key_end > 0 {
                if parent_flow {
                    let source = entry.value.source.ok_or_else(|| {
                        self.cannot_write("a row's groups are not where the file wrote them")
                    })?;
                    splices.push((source.start, source.end, emitter.flow(&entry.value)));
                } else {
                    let column = entry.key_at.column.saturating_sub(1);
                    let start = line_start(&self.text, entry.key_end);
                    let end = entry.value.source.map_or_else(
                        || line_end(&self.text, entry.key_end),
                        |s| line_end(&self.text, s.end),
                    );
                    let mut with = render(column);
                    if end == self.text.len() && !self.text.ends_with('\n') {
                        with.truncate(with.len() - nl.len());
                    }
                    splices.push((start, end, with));
                }
            } else {
                let Some(parent_source) = parent.source else {
                    return Err(self.cannot_write("the row is not where the file wrote it"));
                };
                if parent_flow {
                    let at = parent_source.end - 1;
                    let with = format!(", groups: {}", emitter.flow(&entry.value));
                    if let Some(same) = splices.iter_mut().find(|s| s.0 == at && s.1 == at) {
                        same.2.push_str(&with);
                    } else {
                        splices.push((at, at, with));
                    }
                } else {
                    let column = parent_entries
                        .first()
                        .map_or(0, |e| e.key_at.column.saturating_sub(1));
                    let at = line_end(&self.text, parent_source.end);
                    let mut with = String::new();
                    if at == self.text.len() && !self.text.ends_with('\n') {
                        with.push_str(nl);
                    }
                    with.push_str(&render(column));
                    if let Some(same) = splices.iter_mut().find(|s| s.0 == at && s.1 == at) {
                        same.2.push_str(&with);
                    } else {
                        splices.push((at, at, with));
                    }
                }
            }
        }
        Ok(())
    }
}

impl ListState {
    /// Whether any object of the list was edited, added or taken away.
    fn dirty(&self) -> bool {
        self.items.len() != self.sources.len()
            || self
                .items
                .iter()
                .enumerate()
                .any(|(i, item)| item.edited || item.origin != Some(i))
    }
}

/// The key a block library writes its blocks under.
const BLOCKS_KEY: &str = "blocks";

/// The objects of the block `block`, as a block library writes them; none
/// when it writes no list.
fn block_items_of(block: &Node) -> &[Node] {
    match mapping_entry(block, "objects").map(|o| &o.kind) {
        Some(Kind::Sequence(items)) => items,
        _ => &[],
    }
}

/// Fits the value an insert's `keys` give under `key` to a block that
/// carries its tag `carried` times, as [`GivenValue::unfitted`] says: none
/// takes it away, and the `attributes` with it when no value is left; one
/// makes a list its first item, or takes it away when that is a bare null
/// or missing; more cut a longer list short, and make a single value the
/// first item of a list.
fn fit_attribute_value(keys: &mut Vec<Entry>, key: &str, carried: usize) {
    let Some(p) = keys.iter().position(|e| e.key == "attributes") else {
        return;
    };
    let Kind::Mapping(values) = &mut keys[p].value.kind else {
        return;
    };
    let Some(v) = values.iter().position(|e| e.key == key) else {
        return;
    };
    let value = &mut values[v].value;
    let null = value.is_bare_null();
    let keep = match (carried, &mut value.kind) {
        (0, _) => false,
        (1, Kind::Sequence(items)) => match items.first() {
            Some(first) if !first.is_bare_null() => {
                let first = first.clone();
                *value = first;
                true
            }
            _ => false,
        },
        (1, _) => true,
        (n, Kind::Sequence(items)) => {
            items.truncate(n);
            true
        }
        _ if null => true,
        _ => {
            let single = std::mem::replace(value, Node::new(Kind::Sequence(Vec::new())));
            value.kind = Kind::Sequence(vec![single]);
            true
        }
    };
    if !keep {
        values.remove(v);
        if values.is_empty() {
            keys.remove(p);
        }
    }
}

/// The node a block's object sent as JSON writes: a mapping of one key, its
/// type, whose keys are written in the order the type lists them, then its
/// ID and its name.
fn block_object(value: &Value) -> Node {
    let Value::Object(object) = value else {
        return node_of(value);
    };
    let [(kind, Value::Object(keys))] = object.iter().collect::<Vec<_>>()[..] else {
        return node_of(value);
    };
    let order: Vec<&str> = BLOCK_OBJECT_TYPES
        .iter()
        .find(|(name, _)| name == kind)
        .map(|(_, keys)| keys.iter().copied().chain([ID_KEY, NAME_KEY]).collect())
        .unwrap_or_default();
    let mut ordered: Vec<(&String, &Value)> = keys.iter().collect();
    ordered.sort_by_key(|(key, _)| order.iter().position(|k| k == key).unwrap_or(order.len()));
    let entries = ordered
        .into_iter()
        .map(|(key, value)| {
            let mut node = node_of(value);
            if kind == "polyline" && key == "points" {
                order_vertices(&mut node);
            }
            new_entry(key, node)
        })
        .collect();
    Node::new(Kind::Mapping(vec![new_entry(
        kind,
        Node::new(Kind::Mapping(entries)),
    )]))
}

/// `items` written an item to a line, each `- ` at `column`, with line
/// breaks between them and none at the end.
fn block_items(emitter: &Emitter, items: &[Node], column: usize, nl: &str) -> String {
    items
        .iter()
        .map(|node| format!("{}- {}", " ".repeat(column), emitter.item(node, column + 2)))
        .collect::<Vec<_>>()
        .join(nl)
}

/// The start of the line `at` is on.
fn line_start(text: &str, at: usize) -> usize {
    text[..at].rfind('\n').map_or(0, |i| i + 1)
}

/// Just after the line break that ends the line `at` is on, or the end of
/// the text.
fn line_end(text: &str, at: usize) -> usize {
    text[at..].find('\n').map_or(text.len(), |i| at + i + 1)
}

/// The `-` introducing an item, on the mapping's line or separated from
/// it by blank lines and comments. A dash in a comment never starts an item.
fn dash_before(text: &str, start: usize) -> Option<usize> {
    let mut at = line_start(text, start);
    let before = text[at..start].trim_end_matches([' ', '\t']);
    if !before.is_empty() {
        return before.strip_suffix('-').map(|prefix| at + prefix.len());
    }
    while at > 0 {
        let end = at - 1;
        at = line_start(text, end);
        let line = &text[at..end];
        let comment = line
            .match_indices('#')
            .find(|&(i, _)| i == 0 || line[..i].ends_with([' ', '\t']))
            .map_or(line.len(), |(i, _)| i);
        let code = line[..comment].trim_end_matches([' ', '\t', '\r']);
        if !code.is_empty() {
            return (code.trim_start_matches([' ', '\t']) == "-").then_some(at + code.len() - 1);
        }
    }
    None
}

/// The block scalar's `|` or `>`, past any comments after the key's `:`.
fn value_start(text: &str, key_end: usize) -> Option<usize> {
    let mut rest = text[key_end..]
        .trim_start_matches([' ', '\t'])
        .strip_prefix(':')?;
    loop {
        rest = rest.trim_start_matches([' ', '\t', '\r', '\n']);
        if !rest.starts_with('#') {
            return Some(text.len() - rest.len());
        }
        rest = rest.split_once('\n')?.1;
    }
}

/// The value of `key` in the mapping `node`.
fn mapping_entry<'a>(node: &'a Node, key: &str) -> Option<&'a Node> {
    let Kind::Mapping(entries) = &node.kind else {
        return None;
    };
    entries.iter().find(|e| e.key == key).map(|e| &e.value)
}

fn mapping_entry_mut<'a>(node: &'a mut Node, key: &str) -> Option<&'a mut Node> {
    let Kind::Mapping(entries) = &mut node.kind else {
        return None;
    };
    entries
        .iter_mut()
        .find(|e| e.key == key)
        .map(|e| &mut e.value)
}

/// An object's type and its keys: `line` and `{from: ..., to: ...}`.
fn object_parts(item: &Node) -> (Option<&str>, Option<&[Entry]>) {
    let Kind::Mapping(types) = &item.kind else {
        return (None, None);
    };
    let [object] = types.as_slice() else {
        return (None, None);
    };
    match &object.value.kind {
        Kind::Mapping(keys) => (Some(&object.key), Some(keys)),
        _ => (Some(&object.key), None),
    }
}

fn object_keys_mut(item: &mut Node) -> Option<&mut Vec<Entry>> {
    let Kind::Mapping(types) = &mut item.kind else {
        return None;
    };
    let [object] = types.as_mut_slice() else {
        return None;
    };
    match &mut object.value.kind {
        Kind::Mapping(keys) => Some(keys),
        _ => None,
    }
}

fn scalar_of<'a>(keys: &'a [Entry], key: &str) -> Option<&'a str> {
    keys.iter()
        .find(|e| e.key == key && !e.value.is_bare_null())
        .and_then(|e| match &e.value.kind {
            Kind::Scalar(text) => Some(text.as_str()),
            _ => None,
        })
}

/// A table entry used directly on an object or on a viewport's clipping
/// boundary. A viewport counts once even if both entities use that name.
fn uses_value(item: &Node, key: &str, name: &str) -> bool {
    let (kind, Some(keys)) = object_parts(item) else {
        return false;
    };
    scalar_of(keys, key) == Some(name) || (kind == Some("viewport") && keys.iter().any(|entry| {
        entry.key == "clip"
            && matches!(&entry.value.kind, Kind::Mapping(clip) if scalar_of(clip,key) == Some(name))
    }))
}

/// The name of the row's value a template puts at `node`, if it is
/// `{row: NAME}`.
fn row_value_name(node: &Node) -> Option<String> {
    let Kind::Mapping(entries) = &node.kind else {
        return None;
    };
    match entries.as_slice() {
        [entry] if entry.key == ROW_KEY => match &entry.value.kind {
            Kind::Scalar(name) => Some(name.clone()),
            _ => None,
        },
        _ => None,
    }
}

/// When `now`, a multileader's content or an older leader's annotation as
/// the template writes it, takes its `text` from the row, and `new` gives
/// every other key as `now` does and a text of its own: the row value's
/// name and the new text, which the sheet's row is to take. `takes` is the
/// keys the content or annotation takes. A key `new` gives as null is as
/// one left out when `now` has none and it is one of `takes`; a null for
/// a key `now` has takes it away, and a null for one it does not take is
/// a mistake for the template's reader to refuse, so neither is the text
/// alone. A length, the `height`, is compared in the declared unit
/// `units`, so `0.2` and `0.20`, and `5.08` and `0.2 in` on a sheet in
/// millimetres, are the same; every other key is compared as written.
fn text_from_row(now: &Node, new: &Value, takes: &[&str], units: Unit) -> Option<(String, String)> {
    let Kind::Mapping(entries) = &now.kind else {
        return None;
    };
    let Value::Object(set) = new else {
        return None;
    };
    let name = row_value_name(&entries.iter().find(|e| e.key == "text")?.value)?;
    let text = match set.get("text")? {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => return None,
    };
    let others: Vec<&Entry> = entries
        .iter()
        .filter(|e| e.key != "text" && !e.value.is_bare_null())
        .collect();
    for (key, value) in set {
        let has = others.iter().any(|e| e.key == *key);
        if value.is_null() && (has || !takes.contains(&key.as_str())) {
            return None;
        }
    }
    let given = set
        .iter()
        .filter(|(key, value)| key.as_str() != "text" && !value.is_null())
        .count();
    if others.len() != given {
        return None;
    }
    others
        .iter()
        .all(|e| {
            set.get(&e.key)
                .is_some_and(|v| same_value(&e.key, &e.value, v, units))
        })
        .then_some((name, text))
}

/// Whether `value` gives what `node` writes under `key`: the same node,
/// or, for the `height`, the same length in the declared unit `units`.
fn same_value(key: &str, node: &Node, value: &Value, units: Unit) -> bool {
    if node.same_as(&node_of(value)) {
        return true;
    }
    if key != "height" {
        return false;
    }
    let Kind::Scalar(written) = &node.kind else {
        return false;
    };
    let given = match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => return false,
    };
    let in_units = |text: &str| match parse_length(text) {
        Ok((value, None)) => Some(value),
        Ok((value, Some(own))) => Some(own.convert(value, units)),
        Err(_) => None,
    };
    match (in_units(written), in_units(&given)) {
        (Some(a), Some(b)) => (a - b).abs() <= 1e-9 * a.abs().max(b.abs()).max(1.0),
        _ => false,
    }
}

/// The point `node` writes, in the declared unit `units`, if it is a list
/// of three lengths.
fn point_in(node: &Node, units: Unit) -> Option<[f64; 3]> {
    let Kind::Sequence(items) = &node.kind else {
        return None;
    };
    let mut point = [0.0; 3];
    if items.len() != 3 {
        return None;
    }
    for (coordinate, item) in point.iter_mut().zip(items) {
        let Kind::Scalar(text) = &item.kind else {
            return None;
        };
        *coordinate = match parse_length(text).ok()? {
            (value, None) => value,
            (value, Some(own)) => own.convert(value, units),
        };
    }
    Some(point)
}

fn new_entry(key: &str, value: Node) -> Entry {
    Entry {
        key: key.to_owned(),
        key_at: super::strict_yaml::Pos { line: 0, column: 0 },
        key_end: 0,
        value,
    }
}

/// The node a JSON value writes: text for a string, a number or `true` and
/// `false`, a list for an array, a mapping for an object, and a bare null
/// for `null`, which the file's reader then reads as it reads its own
/// (rule 8 of the YAML subset): an optional text or path field so written
/// is left out, and a required one, or any other, is an error.
/// Whether the list `key` of an object's `keys` holds the text `value`.
fn list_holds(keys: &[Entry], key: &str, value: &str) -> bool {
    keys.iter().any(|k| {
        k.key == key
            && matches!(&k.value.kind, Kind::Sequence(items)
                if items.iter().any(|i| matches!(&i.kind, Kind::Scalar(text) if text == value)))
    })
}

pub(super) fn node_of(value: &Value) -> Node {
    match value {
        Value::String(text) => Node::scalar(text.clone()),
        Value::Number(number) => Node::scalar(number.to_string()),
        Value::Bool(b) => Node::scalar(b.to_string()),
        Value::Null => Node::bare_null(),
        Value::Array(items) => Node::new(Kind::Sequence(items.iter().map(node_of).collect())),
        Value::Object(map) => Node::new(Kind::Mapping(
            map.iter()
                .map(|(key, item)| new_entry(key, node_of(item)))
                .collect(),
        )),
    }
}

pub(super) fn node_to_json(node: &Node) -> Value {
    if node.is_bare_null() {
        return Value::Null;
    }
    match &node.kind {
        Kind::Scalar(text) => Value::String(text.clone()),
        Kind::Sequence(items) => Value::Array(items.iter().map(node_to_json).collect()),
        Kind::Mapping(entries) => {
            let mut map = Map::new();
            for e in entries {
                map.insert(e.key.clone(), node_to_json(&e.value));
            }
            Value::Object(map)
        }
    }
}

fn move_solid_operands(
    node: &mut Node,
    by: [f64; 3],
    units: Unit,
    field: &str,
) -> Result<(), Error> {
    let Kind::Sequence(items) = &mut node.kind else {
        return Err(not_a_point(field));
    };
    for (i, item) in items.iter_mut().enumerate() {
        let item_path = index_path(field, i);
        let Kind::Mapping(entries) = &mut item.kind else {
            return Err(not_a_point(&item_path));
        };
        for entry in entries.iter_mut() {
            let sub = key_path(&item_path, &entry.key);
            match entry.key.as_str() {
                "origin" | "base" | "center" | "axis_origin" => {
                    move_point(&mut entry.value, by, units, &sub)?;
                }
                "profile" | "vertices" => {
                    move_points(&mut entry.value, by, units, &sub)?;
                }
                "operands" => {
                    move_solid_operands(&mut entry.value, by, units, &sub)?;
                }
                _ => {}
            }
        }
    }
    Ok(())
}

/// Adds to `spans` where each quoted scalar of `node`, and each quoted key
/// of its mappings, is written in `text`.
fn quoted_spans(node: &Node, text: &str, spans: &mut Vec<(usize, usize)>) {
    match &node.kind {
        Kind::Mapping(entries) => {
            for entry in entries {
                if let Some(span) = quoted_key(text, entry.key_end) {
                    spans.push(span);
                }
                quoted_spans(&entry.value, text, spans);
            }
        }
        Kind::Sequence(items) => {
            for item in items {
                quoted_spans(item, text, spans);
            }
        }
        Kind::Scalar(_) => {
            if let Some(source) = node.source.filter(|s| s.style == Style::Quoted) {
                spans.push((source.start, source.end));
            }
        }
    }
}

/// Where a key that ends just before `key_end` is written, when it is
/// quoted: from its opening quote to just after its closing one.
fn quoted_key(text: &str, key_end: usize) -> Option<(usize, usize)> {
    let bytes = text.as_bytes();
    let quote = *bytes.get(key_end.checked_sub(1)?)?;
    if quote != b'\'' && quote != b'"' {
        return None;
    }
    let mut at = key_end - 1;
    while at > 0 {
        at -= 1;
        if bytes[at] != quote {
            continue;
        }
        if quote == b'\'' {
            // `''` inside single quotes is one quote.
            if at > 0 && bytes[at - 1] == b'\'' {
                at -= 1;
                continue;
            }
            return Some((at, key_end));
        }
        let escapes = bytes[..at]
            .iter()
            .rev()
            .take_while(|&&b| b == b'\\')
            .count();
        if escapes % 2 == 0 {
            return Some((at, key_end));
        }
    }
    None
}

/// Writes the keys of each of a polyline's points that is a mapping in the
/// order a sheet description lists them: its point first.
fn order_vertices(points: &mut Node) {
    let Kind::Sequence(items) = &mut points.kind else {
        return;
    };
    for item in items {
        if let Kind::Mapping(keys) = &mut item.kind {
            keys.sort_by_key(|k| {
                VERTEX_KEYS
                    .iter()
                    .position(|v| *v == k.key)
                    .unwrap_or(VERTEX_KEYS.len())
            });
        }
    }
}

fn move_point(node: &mut Node, by: [f64; 3], units: Unit, field: &str) -> Result<(), Error> {
    let Kind::Sequence(coordinates) = &mut node.kind else {
        return Err(not_a_point(field));
    };
    if coordinates.len() != 3 {
        return Err(not_a_point(field));
    }
    for (axis, coordinate) in coordinates.iter_mut().enumerate() {
        if by[axis] == 0.0 {
            continue;
        }
        let path = index_path(field, axis);
        let Kind::Scalar(text) = &coordinate.kind else {
            return Err(not_a_point(field));
        };
        let value = match parse_length(text) {
            Ok((value, None)) => value,
            Ok((value, Some(own))) => own.convert(value, units),
            Err(
                LengthError::NotANumber | LengthError::OutOfRange | LengthError::UnknownUnit(_),
            ) => {
                return Err(Error::new(
                    ErrorCode::BadNumber,
                    format!("the record's coordinate `{text}` is not a length to move"),
                )
                .at_field(path))
            }
        };
        let moved = value + by[axis];
        if !moved.is_finite() {
            return Err(Error::new(
                ErrorCode::BadNumber,
                "the coordinate would be too large once moved",
            )
            .at_field(path));
        }
        *coordinate = Node::scalar(number_text(moved));
    }
    Ok(())
}

fn move_points(node: &mut Node, by: [f64; 3], units: Unit, field: &str) -> Result<(), Error> {
    let Kind::Sequence(points) = &mut node.kind else {
        return Err(not_a_point(field));
    };
    for (i, point) in points.iter_mut().enumerate() {
        let at = index_path(field, i);
        // A polyline's point may be a mapping that gives its point.
        if let Kind::Mapping(keys) = &mut point.kind {
            for key in keys.iter_mut().filter(|k| k.key == "point") {
                move_point(&mut key.value, by, units, &key_path(&at, "point"))?;
            }
        } else {
            move_point(point, by, units, &at)?;
        }
    }
    Ok(())
}

/// Moves each loop of a hatch's boundary: a polyline's points, and each
/// edge's ends and centre.
fn move_boundary(node: &mut Node, by: [f64; 3], units: Unit, field: &str) -> Result<(), Error> {
    let Kind::Sequence(loops) = &mut node.kind else {
        return Err(not_a_point(field));
    };
    for (i, boundary_loop) in loops.iter_mut().enumerate() {
        let loop_path = index_path(field, i);
        let Kind::Mapping(kinds) = &mut boundary_loop.kind else {
            continue;
        };
        for kind in kinds.iter_mut() {
            let kind_path = key_path(&loop_path, &kind.key);
            match (kind.key.as_str(), &mut kind.value.kind) {
                ("polyline", Kind::Mapping(keys)) => {
                    for key in keys.iter_mut().filter(|k| k.key == "points") {
                        move_points(&mut key.value, by, units, &key_path(&kind_path, "points"))?;
                    }
                }
                ("edges", Kind::Sequence(edges)) => {
                    for (j, edge) in edges.iter_mut().enumerate() {
                        let edge_path = index_path(&kind_path, j);
                        let Kind::Mapping(edge_kinds) = &mut edge.kind else {
                            continue;
                        };
                        for edge_kind in edge_kinds.iter_mut() {
                            let Kind::Mapping(keys) = &mut edge_kind.value.kind else {
                                continue;
                            };
                            for key in keys.iter_mut() {
                                if matches!(key.key.as_str(), "from" | "to" | "center") {
                                    let path =
                                        key_path(&key_path(&edge_path, &edge_kind.key), &key.key);
                                    move_point(&mut key.value, by, units, &path)?;
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
    Ok(())
}

/// The hatch pattern that fills solid, which takes no angle.
const SOLID_PATTERN: &str = "SOLID";

/// Whether a hatch's keys name the solid pattern, which takes no angle and
/// no origin.
fn hatch_is_solid(keys: &[Entry]) -> bool {
    keys.iter().any(|e| {
        e.key == "pattern"
            && matches!(&e.value.kind, Kind::Scalar(p) if p.eq_ignore_ascii_case(SOLID_PATTERN))
    })
}

fn not_a_point(field: &str) -> Error {
    Error::new(
        ErrorCode::WrongType,
        "the record's point here is not a list of three lengths, so the object cannot be moved",
    )
    .at_field(field)
}

fn record_shape(kind: &str) -> Error {
    Error::new(
        ErrorCode::WrongType,
        format!(
            "the record does not write this {kind} as a mapping of its keys, so it cannot be \
             edited"
        ),
    )
}

fn record_shape_in(what: &str, path: &Path) -> Error {
    Error::new(
        ErrorCode::WrongType,
        format!("the record does not hold {what} where an edit needs one"),
    )
    .in_file(path)
}
