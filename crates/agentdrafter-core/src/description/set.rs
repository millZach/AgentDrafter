//! Reads a drawing set's settings and its rows.
//!
//! A drawing set is a folder. Its settings, in `set.yaml` at the top of the
//! folder, declare the set's unit, the folder its DWGs go to and the rows
//! files its rows are in: one, a folder of them or a list, built in the order
//! given. Each row names one sheet, the template it is drawn from and the
//! values the template takes from it, and may hold objects of its own, which
//! are on that sheet alone. Sheets' names are unique across the rows files.
//! Every file is written in the same
//! strict YAML as a sheet description, and `docs/drawing-set.md` sets them
//! out.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use super::blocks::{relative_path, RelativePath};
use super::strict_yaml::{self, index_path, key_path, Kind, Node, Pos};
use super::{
    at, bad_value, read_file_in, scalar, sequence, unit, wrong_type, Disk, Fields, ReadFiles,
};
use crate::build::{file_id_of_path, is_same_file, DrawingFormat, FileId};
use crate::change::relative_to;
use crate::convert::DwgVersion;
use crate::error::{Error, ErrorCode};
use crate::set::SET_SETTINGS_FILE;
use crate::units::Unit;

/// The keys of a drawing set's settings.
pub(crate) const SETTINGS_KEYS: [&str; 8] = [
    "id",
    "units",
    "output",
    "rows",
    "clean",
    "plot_style",
    "format",
    "dwg_version",
];

/// Maximum length of a drawing set's explicit `id` in characters (#234).
pub(crate) const SET_ID_MAX_LEN: usize = 128;

/// Regular expression a drawing set's explicit `id` must match (#234).
pub(crate) const SET_ID_PATTERN: &str = "^[A-Za-z0-9][A-Za-z0-9._-]*$";

/// The keys at the top of a set's rows file.
pub(crate) const ROWS_FILE_KEYS: [&str; 1] = ["rows"];

/// The keys a row takes.
pub(crate) const ROW_KEYS: [&str; 5] = [
    "sheet",
    "template",
    "values",
    ROW_OBJECTS_KEY,
    ROW_GROUPS_KEY,
];

/// The key of a row's own objects, which are on its sheet alone.
pub(crate) const ROW_OBJECTS_KEY: &str = "objects";

/// The key of a row's own groups, which are on its sheet alone.
pub(crate) const ROW_GROUPS_KEY: &str = super::group::GROUPS_KEY;

/// The longest sheet name, in characters: with `.dwg` after it, its file
/// name is at most 255 characters, as Windows allows.
pub(crate) const LONGEST_SHEET_NAME: usize = 251;

/// Characters a sheet name cannot hold, since it names a file on Windows,
/// Linux and macOS: `/` and `\`, which separate folders, and the others
/// Windows refuses in a file name.
pub(crate) const FORBIDDEN_IN_SHEET_NAMES: &str = "/\\:*?\"<>|";

/// The names Windows keeps for devices. A file whose name, up to its first
/// `.`, is one of them, in any case, cannot be made there.
pub(crate) const DEVICE_NAMES: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// A drawing set's settings.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SetSettings {
    /// Optional stable identifier for this drawing set, recorded in its DWGs'
    /// build marks and its PDFs' stamps so sets sharing a folder (including
    /// via links) never claim each other's outputs (#234).
    pub id: Option<String>,
    /// The set's declared unit: every template, sheet description and block
    /// library in the set is in it.
    pub units: Unit,
    /// The folder the set's DWGs go to, relative to the set's folder, as the
    /// settings write it.
    pub output: String,
    /// Each path `rows` names, relative to the set's folder, as the
    /// settings write it: a rows file or a folder of them. One, unless
    /// `rows` is a list.
    pub rows: Vec<RowsNamed>,
    /// Whether a build or a plot of the set moves its leftover outputs into
    /// `superseded/` unless a run asks otherwise: `clean: true`. False when
    /// the settings leave it out.
    pub clean: bool,
    /// The CTB or STB plot style file name the set plots with unless a plot
    /// request names another.
    pub plot_style: Option<String>,
    /// The drawing format the set builds (`dwg`, ASCII `dxf`, or `dxf_binary`),
    /// unless a build asks for another. `dwg` when the settings leave it out.
    pub format: DrawingFormat,
    /// The DWG version the set builds (`AC1009`..`AC1032`, or release names
    /// `R12`..`2018`), unless a build asks for another. `AC1032` (2018) when
    /// the settings leave it out.
    pub dwg_version: DwgVersion,
}

/// A path the settings' `rows` names: a rows file or a folder of them.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RowsNamed {
    /// The path as the settings write it, relative to the set's folder.
    pub written: String,
    /// Where the settings write it, such as `rows` or `rows[1]`.
    pub field: String,
    pub line: usize,
    pub column: usize,
}

/// One rows file of a drawing set, as it is read.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RowsFile {
    /// Its path relative to the set's folder, as the settings reach it,
    /// with `/` between folders: `rows.yaml`, or `rows/loops.yaml` for the
    /// file `loops.yaml` of the folder `rows`.
    pub written: String,
    /// Its path joined onto the set's folder.
    pub path: PathBuf,
    /// Its text.
    pub text: String,
}

/// One row of a drawing set: one sheet, the template it is drawn from and
/// the values the template takes from it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Row {
    /// The sheet's name, which names its DWG.
    pub sheet: String,
    /// The template, relative to the set's folder, as the row writes it.
    pub template: String,
    /// The rows file the row is in, joined onto the set's folder.
    pub file: PathBuf,
    /// The place of the row's rows file among the set's, counted from 0.
    pub(crate) file_index: usize,
    /// Where the row is in its rows file, counted from 0.
    pub(crate) index: usize,
    /// Where the row's values are written, or the row itself when it has none.
    pub(super) at: Pos,
    /// The row's values, in the order it writes them.
    pub(super) values: Vec<RowValue>,
    /// The row's own objects, as the rows file writes them: they are on
    /// this sheet alone, after its template's objects. They are read with
    /// the sheet, since what they may name is in its template.
    pub(super) objects: Vec<Node>,
    /// The row's own groups, on this sheet alone, referencing objects on the
    /// sheet (from its template or from this row).
    pub(super) groups: Vec<super::group::RawGroup>,
}

/// One value of a row: the text a template's `{row: NAME}` stands for.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct RowValue {
    pub name: String,
    pub text: String,
    pub key_at: Pos,
    pub at: Pos,
}

impl Row {
    pub(super) fn value(&self, name: &str) -> Option<&RowValue> {
        self.values.iter().find(|v| v.name == name)
    }

    /// The path of the row's value `name` in the rows file, such as
    /// `rows[2].values.TITLE`.
    pub(super) fn value_path(&self, name: &str) -> String {
        key_path(&key_path(&index_path("rows", self.index), "values"), name)
    }

    /// The path of the row's objects in the rows file, such as
    /// `rows[2].objects`.
    pub(super) fn objects_path(&self) -> String {
        key_path(&index_path("rows", self.index), ROW_OBJECTS_KEY)
    }
}

/// The file `row`'s template is in, for a set whose folder is `folder`:
/// the path the row writes, relative to the set's folder. Every reader of a
/// set finds a sheet's template here.
pub(crate) fn template_path(folder: &Path, row: &Row) -> PathBuf {
    folder.join(&row.template)
}

/// Reads the drawing set's settings in the file at `path`.
pub(crate) fn read_set_settings(path: &Path) -> Result<SetSettings, Error> {
    read_set_settings_in(&Disk, path)
}

/// Reads the drawing set's settings in the file at `path`, from `files`.
pub(crate) fn read_set_settings_in(
    files: &dyn ReadFiles,
    path: &Path,
) -> Result<SetSettings, Error> {
    let text = read_file_in(files, path, "the drawing set's settings")?;
    parse_set_settings(&text).map_err(|e| e.or_in_file(path))
}

/// Reads the text of a drawing set's settings.
pub(super) fn parse_set_settings(text: &str) -> Result<SetSettings, Error> {
    let Some(root) = strict_yaml::read(text)? else {
        return Err(Error::new(
            ErrorCode::MissingKey,
            "the drawing set's settings are empty; they need `units`, `output` and `rows`",
        ));
    };
    let fields = Fields::of(&root, "", &SETTINGS_KEYS, "a drawing set's settings")?;
    let id = match fields.get("id") {
        Some(node) => Some(set_id(node, "id")?),
        None => None,
    };
    let units = match fields.get("units") {
        Some(node) => unit(node, "units")?,
        None => {
            return Err(Error::new(
                ErrorCode::MissingUnit,
                format!(
                    "the drawing set declares no unit; add `units:` with one of {}",
                    Unit::symbols()
                ),
            )
            .at_field("units")
            .at_position(root.at.line, root.at.column))
        }
    };
    let output = relative_path(
        fields.require_text("output")?,
        "output",
        &RelativePath {
            shape: "the folder the set's DWGs go to, such as `dwg`",
            whose: "the output folder's path",
            from: "the drawing set's folder",
            names: "a folder",
        },
    )?;
    let given = fields.require_text("rows")?;
    let rows = if matches!(given.kind, Kind::Sequence(_)) {
        let items = sequence(given, "rows", "a list of rows files and folders of them")?;
        if items.is_empty() {
            return Err(bad_value(
                given,
                "rows",
                "`rows` lists no rows file; list one or more, each the path of a rows file or \
                 of a folder of them, such as `rows/loops.yaml` or `rows`",
            ));
        }
        let named = items
            .iter()
            .enumerate()
            .map(|(i, item)| {
                rows_named(
                    item,
                    index_path("rows", i),
                    &RelativePath {
                        shape: "the path of a rows file or of a folder of them, such as \
                                `rows/loops.yaml` or `rows`",
                        whose: "a rows file's or folder's path",
                        from: "the drawing set's folder",
                        names: "a file or a folder",
                    },
                )
            })
            .collect::<Result<Vec<_>, Error>>()?;
        for (i, later) in named.iter().enumerate() {
            if let Some(first) = named[..i].iter().find(|n| n.written == later.written) {
                return Err(Error::new(
                    ErrorCode::DuplicateName,
                    format!(
                        "the rows file `{}` is named twice, by `{}` and by `{}`; each rows file \
                         is named once, so that each of its rows is one sheet",
                        later.written, first.field, later.field
                    ),
                )
                .at_field(&later.field)
                .at_position(later.line, later.column));
            }
        }
        named
    } else {
        vec![rows_named(
            given,
            "rows".to_owned(),
            &RelativePath {
                shape: "the path of the file the set's rows are in, such as `rows.yaml`",
                whose: "the rows file's path",
                from: "the drawing set's folder",
                names: "a file",
            },
        )?]
    };
    let clean = match fields.get("clean") {
        Some(node) => super::boolean(node, "clean")?,
        None => false,
    };
    let plot_style = match fields.get("plot_style") {
        Some(node) => Some(super::page_setup::plot_style_file(node, "plot_style")?),
        None => None,
    };
    let format = match fields.get("format") {
        Some(node) => {
            let text = scalar(
                node,
                "format",
                "a drawing format: `dwg`, `dxf` (ASCII DXF) or `dxf_binary`",
            )?;
            DrawingFormat::from_name(text).ok_or_else(|| {
                bad_value(
                    node,
                    "format",
                    format!("unknown drawing format `{text}`; choose `dwg`, `dxf` or `dxf_binary`"),
                )
            })?
        }
        None => DrawingFormat::Dwg,
    };
    let dwg_version = match fields.get("dwg_version") {
        Some(node) => {
            if node.is_bare_null() {
                return Err(wrong_type(
                    node,
                    "dwg_version",
                    "a DWG version code or release name, such as `AC1032` or `2010`",
                ));
            }
            let text = scalar(
                node,
                "dwg_version",
                "a DWG version code or release name, such as `AC1032` or `2010`",
            )?;
            DwgVersion::parse_strict(text).ok_or_else(|| {
                bad_value(
                    node,
                    "dwg_version",
                    format!(
                        "unknown DWG version `{text}`; choose one of {}",
                        DwgVersion::list_choices()
                    ),
                )
            })?
        }
        None => DwgVersion::default(),
    };
    Ok(SetSettings {
        id,
        units,
        output: output.to_owned(),
        rows,
        clean,
        plot_style,
        format,
        dwg_version,
    })
}

fn set_id(node: &Node, path: &str) -> Result<String, Error> {
    const SHAPE: &str =
        "a drawing set identifier (1 to 128 ASCII letters, digits, `.`, `_` or `-`, starting with \
         a letter or digit, such as `unit-4-loops`)";
    if node.is_bare_null() {
        return Err(wrong_type(node, path, SHAPE));
    }
    let text = scalar(node, path, SHAPE)?;
    let valid = !text.is_empty()
        && text.len() <= SET_ID_MAX_LEN
        && text.as_bytes()[0].is_ascii_alphanumeric()
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    if !valid {
        return Err(bad_value(
            node,
            path,
            format!("`{text}` is not a valid drawing set id; use {SHAPE}"),
        ));
    }
    Ok(text.to_owned())
}

fn rows_named(node: &Node, field: String, what: &RelativePath) -> Result<RowsNamed, Error> {
    if node.is_bare_null() {
        return Err(wrong_type(node, &field, what.shape));
    }
    // The schema's `uniqueItems` must compare paths as text, as we do.
    if node.is_bare_number_or_bool() {
        return Err(wrong_type(
            node,
            &field,
            "a rows path, quoted if it looks like a number or a boolean",
        ));
    }
    let written = relative_path(node, &field, what)?;
    Ok(RowsNamed {
        written: written.to_owned(),
        field,
        line: node.at.line,
        column: node.at.column,
    })
}

/// A rows file in a folder needs a name before its extension.
fn is_rows_file_name(name: &str) -> bool {
    let name = name.as_bytes();
    [".yaml", ".yml"].into_iter().any(|ext| {
        let ext = ext.as_bytes();
        name.len() > ext.len() && name[name.len() - ext.len()..].eq_ignore_ascii_case(ext)
    })
}

/// A rows file the settings of a drawing set reach.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RowsPath {
    /// Its path relative to the set's folder, as the settings reach it,
    /// with `/` between folders, such as `rows/areas.yaml`.
    pub written: String,
    /// Its path joined onto the set's folder.
    pub path: PathBuf,
}

/// Reads the rows files of the drawing set whose folder is `folder` and
/// whose settings are `settings`, as [`rows_paths`] finds them, in the
/// order the set builds them.
pub(crate) fn read_rows_files_in(
    files: &dyn ReadFiles,
    folder: &Path,
    settings: &SetSettings,
) -> Result<Vec<RowsFile>, Error> {
    rows_paths_in(files, folder, settings)?
        .into_iter()
        .map(|found| read_rows_file_in(files, found))
        .collect()
}

/// Reads the rows file `found`, from `files`.
pub(crate) fn read_rows_file_in(files: &dyn ReadFiles, found: RowsPath) -> Result<RowsFile, Error> {
    let text = read_file_in(files, &found.path, "the drawing set's rows")?;
    Ok(RowsFile {
        written: found.written,
        path: found.path,
        text,
    })
}

/// The rows files of the drawing set whose folder is `folder` and whose
/// settings are `settings`, in the order the set builds them, without
/// reading them: each path `rows` names in turn, a rows file itself or a
/// folder's `.yaml` and `.yml` files in any letter case. Only files directly
/// in that folder count, in the byte order of their names, so that every
/// system lists them alike.
///
/// Refuses a folder that holds no rows file, a file reached twice and any
/// path that leads outside the set's folder or through a link. The error
/// names the path in the settings, even for a file found in a folder.
pub(crate) fn rows_paths(folder: &Path, settings: &SetSettings) -> Result<Vec<RowsPath>, Error> {
    rows_paths_in(&Disk, folder, settings)
}

/// As [`rows_paths`], using the folder listings recorded at a journal
/// entry when reading the set as it was then.
pub(crate) fn rows_paths_in(
    files: &dyn ReadFiles,
    folder: &Path,
    settings: &SetSettings,
) -> Result<Vec<RowsPath>, Error> {
    // Keep each identity so comparing a new path doesn't reopen earlier files.
    struct Reached<'a> {
        rows: RowsPath,
        plain: String,
        id: Option<FileId>,
        by: &'a RowsNamed,
    }

    let settings_file = folder.join(SET_SETTINGS_FILE);
    let mut reached: Vec<Reached> = Vec::new();
    for named in &settings.rows {
        let place = |error: Error| {
            error
                .at_field(&named.field)
                .at_position(named.line, named.column)
                .in_file(&settings_file)
        };
        let path = folder.join(&named.written);
        let outside = relative_to(folder, &path).split('/').next() == Some("..");
        if outside {
            return Err(place(Error::new(
                ErrorCode::BadValue,
                format!(
                    "`{}` is outside the drawing set's folder. Use a rows file or folder inside it",
                    named.written
                ),
            )));
        }
        plain_in_set(folder, &named.written).map_err(place)?;
        let listed;
        let names = if let Some(recorded) = files.rows_folder(&path) {
            // A journal, like the settings, can be edited by hand. Only a
            // bare file name can be joined onto the folder.
            if let Some(name) = recorded.iter().find(|name| {
                !is_rows_file_name(name) || Path::new(name).file_name() != Some(name.as_ref())
            }) {
                return Err(place(Error::new(
                    ErrorCode::BadValue,
                    format!("the journal lists an invalid rows file name `{name}`"),
                )));
            }
            Some(recorded)
        } else if path.is_dir() {
            listed = folder_members(&path).map_err(|e| {
                place(Error::new(
                    ErrorCode::ReadFailed,
                    format!("could not list the folder `{}`: {e}", named.written),
                ))
            })?;
            Some(listed.as_slice())
        } else {
            None
        };
        let members = if let Some(names) = names {
            if names.is_empty() {
                return Err(place(Error::new(
                    ErrorCode::BadValue,
                    format!(
                        "the folder `{}` holds no rows file. Put a file directly in it with a \
                         name before the `.yaml` or `.yml` extension, in any letter case",
                        named.written
                    ),
                )));
            }
            let mut members = Vec::with_capacity(names.len());
            for name in names {
                let written = format!("{}/{name}", named.written);
                plain_in_set(folder, &written).map_err(place)?;
                members.push((written, path.join(name)));
            }
            members
        } else {
            vec![(named.written.clone(), path)]
        };
        for (written, path) in members {
            let plain = relative_to(folder, &path);
            let id = file_id_of_path(&path);
            let first = reached.iter().find(|entry| {
                entry.plain == plain
                    || match (entry.id, id) {
                        (Some(a), Some(b)) => a == b,
                        _ => is_same_file(&entry.rows.path, &path),
                    }
            });
            if let Some(first) = first {
                let how = |n: &RowsNamed, w: &str| {
                    if n.written == w {
                        format!("`{}`", n.field)
                    } else {
                        format!("`{}`, the folder `{}`", n.field, n.written)
                    }
                };
                return Err(place(Error::new(
                    ErrorCode::DuplicateName,
                    format!(
                        "the rows file `{written}` is reached twice, by {} and by {}; each rows \
                         file is named once, so that each of its rows is one sheet",
                        how(first.by, &first.rows.written),
                        how(named, &written),
                    ),
                )));
            }
            reached.push(Reached {
                rows: RowsPath { written, path },
                plain,
                id,
                by: named,
            });
        }
    }
    Ok(reached.into_iter().map(|entry| entry.rows).collect())
}

/// A change set writes a rows file where it is. Refuse any symbolic link
/// or junction along its path and any path the file system resolves
/// outside the set's folder.
fn plain_in_set(folder: &Path, written: &str) -> Result<(), Error> {
    let mut at = folder.to_owned();
    for part in written.split('/') {
        at.push(part);
        if part == "." || part == ".." {
            continue;
        }
        if fs::symlink_metadata(&at).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(Error::new(
                ErrorCode::BadValue,
                format!(
                    "`{written}` leads through a link, `{}`. Use a plain rows file or folder \
                     in the drawing set's folder, reached through no link",
                    relative_to(folder, &at)
                ),
            ));
        }
    }
    if let (Ok(set), Ok(file)) = (fs::canonicalize(folder), fs::canonicalize(&at)) {
        if !file.starts_with(&set) {
            return Err(Error::new(
                ErrorCode::BadValue,
                format!(
                    "`{written}` resolves to a path outside the drawing set's folder. \
                     Use a rows file or folder inside the set"
                ),
            ));
        }
    }
    Ok(())
}

/// The rows file names each folder gives now, for the journal. A failed
/// attempt can name a folder that cannot be listed.
pub(crate) fn rows_folders_of(
    folder: &Path,
    settings: &SetSettings,
) -> BTreeMap<String, Vec<String>> {
    let mut folders = BTreeMap::new();
    for named in &settings.rows {
        let path = folder.join(&named.written);
        let relative = relative_to(folder, &path);
        if relative.split('/').next() == Some("..")
            || plain_in_set(folder, &named.written).is_err()
            || !path.is_dir()
        {
            continue;
        }
        if let Ok(names) = folder_members(&path) {
            folders.insert(relative, names);
        }
    }
    folders
}

/// Lists the `.yaml` and `.yml` files directly in `path` in any letter case,
/// in the byte order of their names. Skips names that are not Unicode.
fn folder_members(path: &Path) -> std::io::Result<Vec<String>> {
    let mut names: Vec<String> = Vec::new();
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let is_file = fs::metadata(entry.path()).is_ok_and(|m| m.is_file());
        if is_file && is_rows_file_name(&name) {
            names.push(name);
        }
    }
    names.sort_unstable();
    Ok(names)
}

/// Reads the rows of the drawing set whose folder is `folder` and whose
/// settings are `settings`: the rows of each of its rows files in turn.
pub(crate) fn read_set_rows(folder: &Path, settings: &SetSettings) -> Result<Vec<Row>, Error> {
    read_set_rows_in(&Disk, folder, settings)
}

/// Reads the rows of a drawing set as [`read_set_rows`] does, from `files`.
pub(crate) fn read_set_rows_in(
    files: &dyn ReadFiles,
    folder: &Path,
    settings: &SetSettings,
) -> Result<Vec<Row>, Error> {
    rows_of(&read_rows_files_in(files, folder, settings)?)
}

/// The rows of a drawing set's rows files, read as [`read_rows_files_in`]
/// reads them, each file's in turn: the set's rows in the order it builds
/// them. A sheet is named once in the set, across its rows files as in one.
pub(crate) fn rows_of(files: &[RowsFile]) -> Result<Vec<Row>, Error> {
    let written: Vec<&str> = files.iter().map(|f| f.written.as_str()).collect();
    let mut sheets: Vec<SheetNamed> = Vec::new();
    let mut rows = Vec::new();
    for (f, file) in files.iter().enumerate() {
        let read = parse_rows_of(&file.text, &file.path, f, &written, &mut sheets)
            .map_err(|e| e.or_in_file(&file.path))?;
        rows.extend(read);
    }
    Ok(rows)
}

/// Reads the text of a drawing set's rows file.
#[cfg(test)]
pub(super) fn parse_rows(text: &str) -> Result<Vec<Row>, Error> {
    parse_rows_of(text, Path::new(""), 0, &[""], &mut Vec::new())
}

/// A sheet's name given in a set's rows, folded to lower case, with where
/// it is given: the place of its rows file, its row and its place there.
struct SheetNamed {
    folded: String,
    file: usize,
    row: usize,
    at: Pos,
}

/// Reads the text of the rows file at `path`, the set's rows file `f`, of
/// those the set writes as `written`. `sheets` holds the sheets' names the
/// set's rows files before it give.
fn parse_rows_of(
    text: &str,
    path: &Path,
    f: usize,
    written: &[&str],
    sheets: &mut Vec<SheetNamed>,
) -> Result<Vec<Row>, Error> {
    let Some(root) = strict_yaml::read(text)? else {
        return Err(Error::new(
            ErrorCode::MissingKey,
            "the rows file is empty; it needs `rows`",
        ));
    };
    let fields = Fields::of(&root, "", &ROWS_FILE_KEYS, "a rows file")?;
    let items = sequence(fields.require("rows")?, "rows", "a list of rows")?;
    let place = RowPlace { path, f, written };
    items
        .iter()
        .enumerate()
        .map(|(index, node)| row(node, index, &place, sheets))
        .collect()
}

/// The rows file a row is read from.
struct RowPlace<'a> {
    path: &'a Path,
    f: usize,
    /// The paths of the set's rows files, as the set writes them.
    written: &'a [&'a str],
}
fn row(
    node: &Node,
    index: usize,
    place: &RowPlace,
    sheets: &mut Vec<SheetNamed>,
) -> Result<Row, Error> {
    let path = index_path("rows", index);
    let fields = Fields::of(node, &path, &ROW_KEYS, "a row")?;
    let sheet = sheet_name(
        fields.require_text("sheet")?,
        &fields.path_of("sheet"),
        index,
        place,
        sheets,
    )?;
    let template = relative_path(
        fields.require_text("template")?,
        &fields.path_of("template"),
        &RelativePath {
            shape: "the path of the sheet's template, such as `templates/border.yaml`",
            whose: "the template's path",
            from: "the drawing set's folder",
            names: "a file",
        },
    )?;
    let (values, at) = match fields.get("values") {
        Some(values) => (row_values(values, &fields.path_of("values"))?, values.at),
        None => (Vec::new(), node.at),
    };
    let objects = match fields.get(ROW_OBJECTS_KEY) {
        Some(list) => sequence(
            list,
            &fields.path_of(ROW_OBJECTS_KEY),
            "a list of objects, which are on this sheet alone",
        )?
        .to_vec(),
        None => Vec::new(),
    };
    let groups = match fields.get(ROW_GROUPS_KEY) {
        Some(node) => super::group::read_raw_groups(node, &fields.path_of(ROW_GROUPS_KEY))?,
        None => Vec::new(),
    };
    Ok(Row {
        sheet,
        template: template.to_owned(),
        file: place.path.to_owned(),
        file_index: place.f,
        index,
        at,
        values,
        objects,
        groups,
    })
}

fn row_values(node: &Node, path: &str) -> Result<Vec<RowValue>, Error> {
    let Kind::Mapping(entries) = &node.kind else {
        return Err(wrong_type(
            node,
            path,
            "a mapping from the names of values to their text",
        ));
    };
    let mut values = Vec::with_capacity(entries.len());
    for entry in entries {
        let value_path = key_path(path, &entry.key);
        if let Some(problem) = value_name_problem(&entry.key) {
            return Err(Error::new(ErrorCode::BadValue, problem)
                .at_field(&value_path)
                .at_position(entry.key_at.line, entry.key_at.column));
        }
        // A bare null leaves the value out: the row does not give it.
        if entry.value.is_bare_null() {
            continue;
        }
        let text = scalar(&entry.value, &value_path, "the value's text")?;
        values.push(RowValue {
            name: entry.key.clone(),
            text: text.to_owned(),
            key_at: entry.key_at,
            at: entry.value.at,
        });
    }
    Ok(values)
}

/// Why `name` cannot name a value of a row, if it cannot: a name is one or
/// more ASCII letters, digits, `_` and `-`.
impl Row {
    /// This row with the values `names` as `other` gives them, and its own
    /// otherwise: a row as it would be had only some of a change set's
    /// edits to its values been made.
    pub(crate) fn with_values_of(&self, other: &Row, names: &[String]) -> Row {
        let mut row = self.clone();
        for value in &mut row.values {
            if names.contains(&value.name) {
                if let Some(theirs) = other.values.iter().find(|v| v.name == value.name) {
                    value.text = theirs.text.clone();
                }
            }
        }
        row
    }
}

pub(crate) fn value_name_problem(name: &str) -> Option<String> {
    if name.is_empty() {
        return Some("the name of a value cannot be empty".to_owned());
    }
    name.chars()
        .find(|&c| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
        .map(|c| {
            format!(
                "the name of a value is ASCII letters, digits, `_` and `-`, so it cannot hold `{}`",
                c.escape_default()
            )
        })
}

/// A sheet's name, which names its DWG and no other sheet's in the set,
/// ignoring case. `sheets` holds the names given before it, in its rows
/// file and the set's rows files before it, each with where it was given.
fn sheet_name(
    node: &Node,
    path: &str,
    row: usize,
    place: &RowPlace,
    sheets: &mut Vec<SheetNamed>,
) -> Result<String, Error> {
    let name = scalar(node, path, "the sheet's name, such as `DEMO-001`")?;
    if let Some(problem) = sheet_name_problem(name) {
        return Err(bad_value(node, path, problem));
    }
    let folded = name.to_lowercase();
    if let Some(first) = sheets.iter().find(|n| n.folded == folded) {
        // Given before in this rows file, or in another of the set's.
        let given = if first.file == place.f {
            format!("at line {}", first.at.line)
        } else {
            format!(
                "in the rows file `{}`, at line {}, `{}`,",
                place.written[first.file],
                first.at.line,
                index_path("rows", first.row)
            )
        };
        return Err(at(
            Error::new(
                ErrorCode::DuplicateName,
                format!(
                    "the sheet `{name}` is named {given} already; a sheet's name names its DWG, so each is given once in a set, and names that differ only in case are one name"
                ),
            ),
            path,
            node.at,
        ));
    }
    sheets.push(SheetNamed {
        folded,
        file: place.f,
        row,
        at: node.at,
    });
    Ok(name.to_owned())
}

/// Why `name` cannot name a sheet, if it cannot. A sheet's name, with
/// `.dwg` after it, is its DWG's file name, so it is one Windows, Linux and
/// macOS all allow.
fn sheet_name_problem(name: &str) -> Option<String> {
    let device = name.split('.').next().unwrap_or(name);
    if name.is_empty() {
        Some("a sheet's name cannot be empty".to_owned())
    } else if name.chars().count() > LONGEST_SHEET_NAME {
        Some(format!(
            "a sheet's name has at most {LONGEST_SHEET_NAME} characters, so that its DWG's file name has at most 255"
        ))
    } else if name.trim() != name {
        Some("a sheet's name cannot start or end with a space".to_owned())
    } else if name.ends_with('.') {
        Some("a sheet's name cannot end with `.`, which Windows drops from a file name".to_owned())
    } else if let Some(c) = name
        .chars()
        .find(|&c| FORBIDDEN_IN_SHEET_NAMES.contains(c) || c.is_control())
    {
        Some(format!(
            "a sheet's name names its DWG, so it cannot hold `{}`: it holds none of {FORBIDDEN_IN_SHEET_NAMES} and no control characters",
            c.escape_default()
        ))
    } else if DEVICE_NAMES.iter().any(|d| d.eq_ignore_ascii_case(device)) {
        Some(format!(
            "`{device}` is a name Windows keeps for a device, so no file can be called `{name}.dwg` there; Windows keeps {}",
            DEVICE_NAMES.join(", ")
        ))
    } else {
        None
    }
}
