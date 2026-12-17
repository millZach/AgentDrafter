//! Reads a sheet description into a [`Sheet`], and the files of a drawing
//! set: its settings, its rows and its templates.
//!
//! A sheet description is a strict subset of YAML, written down in
//! `docs/sheet-description.md`. [`strict_yaml`] reads the subset into a tree
//! of text; this module gives the text its meaning and refuses anything the
//! sheet description does not know. Every error names the field it is about,
//! and an error about a choice lists the valid choices.
//!
//! [`layers`] reads linetypes and layers, [`objects`] reads the objects,
//! [`hatch`] reads hatch patterns and hatches, [`text`] reads text styles
//! and text, [`table`] reads table styles and tables, [`blocks`] reads
//! block libraries, their blocks and inserts of them, [`ids`] reads each object's ID, [`records`] gives a sheet with its
//! objects' IDs, and [`schema`] states the same keys as a JSON Schema for
//! agents to read. [`set`] reads a drawing set's settings and rows, [`template`] fills
//! a template in from a row, and [`set_schema`] states their schemas.

pub(crate) mod annotation_scale;
mod block_schema;
pub(crate) mod blocks;
mod dimension;
mod dimension_schema;
pub(crate) mod dynamic_block;
pub(crate) mod edit;
mod emit;
pub(crate) mod extra;
pub(crate) mod field;
pub(crate) mod group;
mod hatch;
mod hatch_schema;
pub(crate) mod ids;
mod layers;
pub(crate) mod layout;
pub(crate) use layers::{one_name, LAYER_KEYS, LINETYPE_KEYS};
pub(crate) use layout::clip_from;
mod leader;
mod leader_schema;
mod mark;
pub(crate) mod media;
mod objects;
pub(crate) mod page_setup;
pub(crate) mod paper;
pub(crate) mod parts;
mod polyline;
mod records;
mod revision_cloud;
pub(crate) mod schema;
mod set;
mod set_schema;
pub(crate) mod solid3d;
mod strict_yaml;
mod table;
mod table_schema;
mod template;
mod text;
pub(crate) use text::{shown_mtext, TEXT_STYLE_KEYS};
mod wipeout;
mod written;
pub(crate) mod xref;
pub(crate) use written::{ObjectSources, SheetSources, Source};

use std::fs;
use std::path::{Path, PathBuf};

use objects::{Place, Tables};
use strict_yaml::{index_path, key_path, Entry, Kind, Node, Pos};

use crate::error::{Error, ErrorCode};
use crate::model::{BlockLibrary, Layout, Paper, Point3, Sheet};
use crate::units::{parse_length, LengthError, Unit};

pub use blocks::parse_block_library;
pub(crate) use dimension::{kind_keys, DIMENSION_STYLE_KEYS};
pub(crate) use edit::{
    AttributeSet, Axis, FromRow, GivenValue, How, LeaderLineEdit, Listed, Matched, ObjectList,
    RecordFile, Resolved, TableEdit, Transform,
};
pub(crate) use emit::number_text;
pub(crate) use ids::{ObjectRecord, Written, COPY_OF_KEY, ID_SEPARATOR, LONGEST_ID};
pub(crate) use mark::{mark_text, parse_mark, MarkFailure};
pub(crate) use objects::article;
pub(crate) use records::{
    read_sheet_record, read_sheet_record_noting, DwgOrigin, SavedSet, SheetRecord,
};
pub(crate) use set::{
    read_rows_file_in, read_rows_files_in, read_set_rows, read_set_rows_in, read_set_settings,
    read_set_settings_in, rows_folders_of, rows_of, rows_paths, template_path, value_name_problem,
    Row, RowsFile, SetSettings,
};
pub(crate) use set_schema::{rows_schema, set_schema, template_schema, VALUE_NAME};
pub(crate) use table::CELL_KEYS;
pub(crate) use template::{
    library_named, read_template, read_template_in, template_at, template_in,
    template_in_with_failure, FailedPlace, SheetResult,
};

/// The keys at the top of a sheet description.
pub(crate) const SHEET_KEYS: [&str; 26] = [
    "units",
    "block_library",
    "ltscale",
    "wipeout_frame",
    media::IMAGE_FRAME_KEY,
    extra::PDMODE_KEY,
    extra::PDSIZE_KEY,
    field::CUSTOM_PROPERTIES_KEY,
    annotation_scale::ANNOTATION_SCALES_KEY,
    annotation_scale::ANNOTATION_SCALE_KEY,
    annotation_scale::ANNO_ALL_VISIBLE_KEY,
    "linetypes",
    "layers",
    "hatch_patterns",
    "text_styles",
    "table_styles",
    "mleader_styles",
    "dimension_styles",
    extra::MLINE_STYLES_KEY,
    xref::XREFS_KEY,
    "objects",
    group::GROUPS_KEY,
    paper::PAPER_KEY,
    page_setup::PAGE_SETUP_KEY,
    layout::LAYOUT_KEY,
    layout::LAYOUTS_KEY,
];

/// The keys an object of type `object` takes on a sheet: its own, then its
/// ID and its name. Empty for a type a sheet does not hold.
pub(crate) fn objects_table(object: &str) -> Vec<&'static str> {
    objects::OBJECT_TYPES
        .iter()
        .find(|(name, _)| *name == object)
        .map(|(_, keys)| {
            keys.iter()
                .chain(&ids::SHEET_OBJECT_KEYS)
                .copied()
                .collect()
        })
        .unwrap_or_default()
}

/// Every object type a sheet holds, in the order the schema lists them.
#[cfg(test)]
pub(crate) fn object_types() -> Vec<&'static str> {
    objects::OBJECT_TYPES
        .iter()
        .map(|(name, _)| *name)
        .collect()
}

/// Reads the text of a sheet description into a [`Sheet`].
///
/// Every length comes back in the sheet's declared unit; a number that
/// carries its own unit is converted to it. A sheet description that names
/// a block library is read with [`read_sheet_description`], which finds the
/// library beside it.
pub fn parse_sheet_description(text: &str) -> Result<Sheet, Error> {
    on_its_own(text, &mut no_library)
}

/// Reads the sheet description in the file at `path` into a [`Sheet`],
/// with the block library it names, if it names one. The library's path is
/// relative to the sheet description's folder.
///
/// An error in the block library names the library's file; any other names
/// the sheet description's.
pub fn read_sheet_description(path: &Path) -> Result<Sheet, Error> {
    let text = read_file(path, "the sheet description")?;
    sheet_description_at(&text, path).map(|(sheet, _)| sheet)
}

/// A block library's file as a sheet description's reading read it.
pub(crate) struct LibraryFile {
    /// Where it was read from.
    pub path: PathBuf,
    /// Its bytes.
    pub bytes: Vec<u8>,
    /// What reading it noticed, each placed in it.
    pub noticed: Vec<blocks::Noticed>,
}

/// Reads `text`, the sheet description in the file at `path`, as
/// [`read_sheet_description`] does, with the block library it names, and
/// gives the library's file as it was read, if it names one.
pub(crate) fn sheet_description_at(
    text: &str,
    path: &Path,
) -> Result<(Sheet, Option<LibraryFile>), Error> {
    let mut library = None;
    let stem = path.file_stem().and_then(|s| s.to_str());
    let sheet = on_its_own_named(text, &mut library_beside(path, &mut library), stem)
        .map_err(|e| e.or_in_file(path))?;
    Ok((sheet, library))
}

/// Reads the text of a sheet description built on its own, which takes no
/// value from a row, with `load` reading the block library it names.
fn on_its_own(
    text: &str,
    load: &mut dyn FnMut(&str) -> Result<BlockLibrary, Error>,
) -> Result<Sheet, Error> {
    on_its_own_named(text, load, None)
}

fn on_its_own_named(
    text: &str,
    load: &mut dyn FnMut(&str) -> Result<BlockLibrary, Error>,
    sheet_name: Option<&str>,
) -> Result<Sheet, Error> {
    on_its_own_with_records(text, load, sheet_name, &mut Vec::new()).map(|(sheet, _)| sheet)
}

/// Reads a sheet description built on its own as [`on_its_own`] does, with
/// the record of each of its objects, adding what reading its objects
/// noticed to `noticed`.
fn on_its_own_with_records(
    text: &str,
    load: &mut dyn FnMut(&str) -> Result<BlockLibrary, Error>,
    sheet_name: Option<&str>,
    noticed: &mut Vec<blocks::Noticed>,
) -> Result<(Sheet, Vec<ObjectRecord>), Error> {
    let mut root = strict_yaml::read(text)?;
    template::refuse_row_values(root.as_mut())?;
    sheet_and_records(root, load, None, None, sheet_name, noticed)
}

/// A row's own objects, which a sheet of a drawing set holds after its
/// template's: where they are in the rows file, and the file.
struct RowObjects<'a> {
    pub(super) items: &'a [Node],
    /// Their path in the rows file, such as `rows[1].objects`.
    pub(super) path: String,
    pub(super) file: &'a Path,
    pub(super) groups: &'a [group::RawGroup],
}

/// Where a drawing set's files are read from: the disk, or, for the set as
/// it was at an entry of its journal, the files as they were then.
pub(crate) trait ReadFiles {
    /// The text of the file at `path`.
    fn text(&self, path: &Path) -> std::io::Result<String>;

    /// The rows file names directly inside the folder `path`, when a
    /// historical snapshot recorded them (#195). `None` reads the folder
    /// from disk as usual.
    fn rows_folder(&self, _path: &Path) -> Option<&[String]> {
        None
    }
}

/// The files as they are on disk.
pub(crate) struct Disk;

impl ReadFiles for Disk {
    fn text(&self, path: &Path) -> std::io::Result<String> {
        fs::read_to_string(path)
    }
}

/// The text of the file at `path`. `what` names it in the error, such as
/// "the sheet description".
pub(crate) fn read_file(path: &Path, what: &str) -> Result<String, Error> {
    read_file_in(&Disk, path, what)
}

/// The text of the file at `path`, read from `files`.
pub(crate) fn read_file_in(
    files: &dyn ReadFiles,
    path: &Path,
    what: &str,
) -> Result<String, Error> {
    files.text(path).map_err(|e| {
        Error::new(ErrorCode::ReadFailed, format!("could not read {what}: {e}")).in_file(path)
    })
}

/// A loader for a sheet description that names no block library.
fn no_library(_: &str) -> Result<BlockLibrary, Error> {
    Err(Error::usage(
        "this sheet description names a block library, which is found from the sheet \
         description's folder; read it from its file",
    ))
}

/// A loader that reads the block library a sheet description or template
/// at `path` names, from the path it writes relative to its folder, and
/// keeps the library's file as it was read in `read`.
fn library_beside<'a>(
    path: &'a Path,
    read: &'a mut Option<LibraryFile>,
) -> impl FnMut(&str) -> Result<BlockLibrary, Error> + 'a {
    library_beside_in(&Disk, path, read)
}

/// A loader as [`library_beside`] gives, that reads from `files`.
fn library_beside_in<'a>(
    files: &'a dyn ReadFiles,
    path: &'a Path,
    read: &'a mut Option<LibraryFile>,
) -> impl FnMut(&str) -> Result<BlockLibrary, Error> + 'a {
    let folder = path.parent().unwrap_or(Path::new(""));
    move |written| {
        let file = folder.join(written);
        let text = files.text(&file).map_err(|e| {
            Error::new(
                ErrorCode::ReadFailed,
                format!(
                    "could not read the block library `{written}`, looked for at `{}`: {e}",
                    file.display()
                ),
            )
        })?;
        let (parsed, mut noticed) =
            blocks::read_block_library(&text).map_err(|e| e.in_file(&file))?;
        for n in &mut noticed {
            n.file = Some(file.clone());
        }
        *read = Some(LibraryFile {
            path: file,
            bytes: text.into_bytes(),
            noticed,
        });
        Ok(parsed)
    }
}

/// Reads a sheet as [`sheet_and_records`] does, without its objects' records.
#[cfg(test)]
fn sheet(
    root: Option<Node>,
    load: &mut dyn FnMut(&str) -> Result<BlockLibrary, Error>,
    set_units: Option<Unit>,
) -> Result<Sheet, Error> {
    sheet_and_records(root, load, set_units, None, None, &mut Vec::new()).map(|(sheet, _)| sheet)
}

/// Reads a sheet description, or a template once a row has filled it in,
/// from its tree, with the record of each of its objects, in the same
/// order: where it is written and the ID it carries there. `load` reads the
/// block library at the path the sheet writes, if it names one: an error it
/// returns about a file is the library's own, and one about no file is
/// placed at `block_library`. `set_units` is the declared unit of the
/// drawing set the sheet is built in, if it is built in one: the sheet must
/// be in it too. `row_objects` are the sheet's row's own objects, if it has
/// any: they follow the template's, name what the template defines, and an
/// error in one is placed in the rows file. What reading the objects
/// noticed, such as an attribute tag written in lowercase, is added to
/// `noticed`; what reading the block library noticed is kept with its file.
fn sheet_and_records(
    root: Option<Node>,
    load: &mut dyn FnMut(&str) -> Result<BlockLibrary, Error>,
    set_units: Option<Unit>,
    row_objects: Option<RowObjects>,
    sheet_name: Option<&str>,
    noticed: &mut Vec<blocks::Noticed>,
) -> Result<(Sheet, Vec<ObjectRecord>), Error> {
    let Some(root) = root else {
        return Err(Error::new(
            ErrorCode::MissingKey,
            "the sheet description is empty; it needs `units` and `objects`",
        ));
    };
    let fields = Fields::of(&root, "", &SHEET_KEYS, "a sheet description")?;
    let units = match fields.get("units") {
        Some(node) => unit(node, "units")?,
        None => {
            return Err(Error::new(
                ErrorCode::MissingUnit,
                format!(
                    "the sheet declares no unit; add `units:` with one of {}",
                    Unit::symbols()
                ),
            )
            .at_field("units")
            .at_position(root.at.line, root.at.column))
        }
    };
    if let Some(set_units) = set_units.filter(|&set| set != units) {
        return Err(bad_value(
            fields.require("units")?,
            "units",
            format!(
                "the template is in {units} and the drawing set in {set_units}; every template, \
                 sheet description and block library in a set is in the set's declared unit"
            ),
        ));
    }
    let (block_library, library) = match fields.text("block_library") {
        Some(node) => {
            let path = "block_library";
            let written = blocks::library_path(node, path)?;
            let library = load(written).map_err(|e| {
                if e.file.is_some() {
                    e
                } else {
                    at(e, path, node.at)
                }
            })?;
            if library.units != units {
                return Err(bad_value(
                    node,
                    path,
                    format!(
                        "the block library is in {} and the sheet in {units}; a sheet draws on a block library in its own declared unit",
                        library.units
                    ),
                ));
            }
            (Some(written.to_owned()), Some(library))
        }
        None => (None, None),
    };
    let linetypes = match fields.get("linetypes") {
        Some(node) => layers::linetypes(node, units)?,
        None => Vec::new(),
    };
    let layers = match fields.get("layers") {
        Some(node) => layers::layers(node, &linetypes)?,
        None => Vec::new(),
    };
    let hatch_patterns = match fields.get("hatch_patterns") {
        Some(node) => hatch::hatch_patterns(node, units)?,
        None => Vec::new(),
    };
    let text_styles = match fields.get("text_styles") {
        Some(node) => text::text_styles(node)?,
        None => Vec::new(),
    };
    let table_styles = match fields.get("table_styles") {
        Some(node) => table::table_styles(node, units, &text_styles)?,
        None => Vec::new(),
    };
    let mleader_styles = match fields.get("mleader_styles") {
        Some(node) => leader::mleader_styles(node, units, &text_styles)?,
        None => Vec::new(),
    };
    let dimension_styles = match fields.get("dimension_styles") {
        Some(node) => dimension::dimension_styles(node, units, &text_styles)?,
        None => Vec::new(),
    };
    let mline_styles = match fields.get(extra::MLINE_STYLES_KEY) {
        Some(node) => extra::read_mline_styles(node, units, &linetypes)?,
        None => Vec::new(),
    };
    let pdmode = match fields.get(extra::PDMODE_KEY) {
        Some(node) => extra::read_pdmode(node, extra::PDMODE_KEY)?,
        None => 0,
    };
    let pdsize = match fields.get(extra::PDSIZE_KEY) {
        Some(node) => extra::read_pdsize(node, extra::PDSIZE_KEY, units)?,
        None => 0.0,
    };
    let xrefs = match fields.get(xref::XREFS_KEY) {
        Some(node) => xref::xrefs(node, library.as_ref())?,
        None => Vec::new(),
    };
    let ltscale = match fields.get("ltscale") {
        Some(node) => layers::linetype_scale(node, "ltscale")?,
        None => 1.0,
    };
    let wipeout_frame = match fields.get("wipeout_frame") {
        Some(node) => wipeout::wipeout_frame(node, "wipeout_frame")?,
        None => crate::model::WipeoutFrame::Off,
    };
    let image_frame = match fields.get(media::IMAGE_FRAME_KEY) {
        Some(node) => media::image_frame(node, media::IMAGE_FRAME_KEY)?,
        None => crate::model::WipeoutFrame::Off,
    };
    let custom_properties = match fields.get(field::CUSTOM_PROPERTIES_KEY) {
        Some(node) => field::custom_properties(node)?,
        None => std::collections::BTreeMap::new(),
    };
    let mut annotation_scales = match fields.get(annotation_scale::ANNOTATION_SCALES_KEY) {
        Some(node) => annotation_scale::annotation_scales(node)?,
        None => Vec::new(),
    };
    let annotation_scale = match fields.text(annotation_scale::ANNOTATION_SCALE_KEY) {
        Some(node) => Some(annotation_scale::resolve_scale_name(
            node,
            annotation_scale::ANNOTATION_SCALE_KEY,
            &annotation_scales,
        )?),
        None => None,
    };
    let anno_all_visible = match fields.get(annotation_scale::ANNO_ALL_VISIBLE_KEY) {
        Some(node) => Some(boolean(node, annotation_scale::ANNO_ALL_VISIBLE_KEY)?),
        None => None,
    };
    let paper = match fields.get(paper::PAPER_KEY) {
        Some(node) => Some(paper::paper(node, paper::PAPER_KEY, units)?),
        None => None,
    };
    let has_layout =
        fields.get(layout::LAYOUT_KEY).is_some() || fields.get(layout::LAYOUTS_KEY).is_some();
    let sheet_page_setup = match fields.get(page_setup::PAGE_SETUP_KEY) {
        Some(node) => Some(page_setup::page_setup(
            node,
            page_setup::PAGE_SETUP_KEY,
            units,
            has_layout,
        )?),
        None => None,
    };
    // The layouts the sheet is drawn in, each with its name, paper and
    // optional page setup: one under `layout`, on the sheet's paper, or
    // two or more under `layouts`.
    let layouts: Vec<(String, Paper, Option<crate::model::PageSetup>)> = match (
        fields.get(layout::LAYOUT_KEY),
        fields.get(layout::LAYOUTS_KEY),
    ) {
        (Some(_), Some(node)) => {
            return Err(bad_value(
                node,
                layout::LAYOUTS_KEY,
                "a sheet is drawn in one layout, under `layout`, or in several, under \
                     `layouts`, not both",
            ))
        }
        (Some(node), None) => {
            let (name, layout_ps) = layout::layout(
                node,
                layout::LAYOUT_KEY,
                units,
                paper.as_ref().zip(fields.get(paper::PAPER_KEY)),
            )?;
            let paper = paper.clone().expect("a layout's paper is declared");
            vec![(name, paper, layout_ps)]
        }
        (None, Some(node)) => layout::layouts(node, layout::LAYOUTS_KEY, units, paper.as_ref())?,
        (None, None) => Vec::new(),
    };
    let layout_names: Vec<String> = layouts.iter().map(|(name, _, _)| name.clone()).collect();
    let list = sequence(fields.require("objects")?, "objects", "a list of objects")?;
    let tables = Tables {
        units,
        linetypes: &linetypes,
        layers: &layers,
        hatch_patterns: &hatch_patterns,
        styles: &text_styles,
        table_styles: &table_styles,
        mleader_styles: &mleader_styles,
        dimension_styles: &dimension_styles,
        mline_styles: &mline_styles,
        layouts: &layout_names,
        annotation_scales: &annotation_scales,
    };
    let mut place = Place::Sheet {
        library: library.as_ref(),
        xrefs: &xrefs,
        freezes: library.as_ref().map(|_| Vec::new()),
        objects: Vec::new(),
        noticed: Vec::new(),
        spaces: Vec::new(),
    };
    let mut objects = list
        .iter()
        .enumerate()
        .map(|(i, node)| objects::object(node, &index_path("objects", i), &tables, &mut place))
        .collect::<Result<Vec<_>, _>>()?;
    let in_template = objects.len();
    let Place::Sheet {
        noticed: template_noticed,
        ..
    } = &mut place
    else {
        unreachable!("a sheet's objects are read on a sheet")
    };
    noticed.append(template_noticed);
    let raw_sheet_groups = match fields.get(group::GROUPS_KEY) {
        Some(node) => group::read_raw_groups(node, group::GROUPS_KEY)?,
        None => Vec::new(),
    };
    let row_objects_file = row_objects.as_ref().map(|row| row.file.to_owned());
    let row_groups_raw: Option<(Vec<group::RawGroup>, &Path)> = row_objects
        .as_ref()
        .filter(|row| !row.groups.is_empty())
        .map(|row| (row.groups.to_vec(), row.file));
    if let Some(row) = row_objects {
        for (j, node) in row.items.iter().enumerate() {
            let path = index_path(&row.path, j);
            template::refuse_row_values_in(node, &path).map_err(|e| e.in_file(row.file))?;
            let object = objects::object(node, &path, &tables, &mut place)
                .map_err(|e| e.or_in_file(row.file))?;
            objects.push(object);
        }
    }
    let Place::Sheet {
        objects: mut records,
        noticed: in_rows,
        spaces,
        freezes,
        ..
    } = place
    else {
        unreachable!("a sheet's objects are read on a sheet")
    };
    noticed.extend(in_rows.into_iter().map(|n| blocks::Noticed {
        file: row_objects_file.clone(),
        ..n
    }));
    for record in &mut records[in_template..] {
        record.in_row = true;
    }
    let groups = group::resolve_groups(raw_sheet_groups, row_groups_raw, &records, sheet_name)?;
    let mut layouts = layouts
        .into_iter()
        .enumerate()
        .map(|(k, (name, paper, layout_ps))| Layout {
            name,
            paper: Some(paper),
            page_setup: layout_ps,
            paper_space: spaces.iter().map(|s| *s == Some(k)).collect(),
        });
    let layout = layouts.next();
    let other_layouts: Vec<Layout> = layouts.collect();
    annotation_scale::collect_referenced_scales(
        &mut annotation_scales,
        annotation_scale.as_deref(),
        &objects,
    );
    let mut sheet = Sheet {
        units,
        block_library,
        linetypes,
        layers,
        text_styles,
        table_styles,
        mleader_styles,
        dimension_styles,
        mline_styles,
        pdmode,
        pdsize,
        blocks: Vec::new(),
        xrefs,
        resolved_xrefs: Vec::new(),
        resolved_media: Vec::new(),
        resolved_shapes: Vec::new(),
        objects,
        // A sheet drawn in layouts is on its first layout's paper.
        paper: layout.as_ref().and_then(|l| l.paper.clone()).or(paper),
        page_setup: sheet_page_setup,
        ltscale,
        layout,
        other_layouts,
        wipeout_frame,
        image_frame,
        custom_properties,
        groups,
        annotation_scales,
        annotation_scale,
        anno_all_visible,
    };
    if let Some(library) = &library {
        blocks::take_from_library(&mut sheet, library, &fields)?;
    }
    // Only inserted blocks contribute layers, even when the viewport
    // precedes the insert or the insert comes from the sheet's row.
    for (i, path, node) in freezes.into_iter().flatten() {
        let crate::model::Object::Viewport(view) = &mut sheet.objects[i] else {
            unreachable!("only a viewport freezes layers")
        };
        view.frozen_layers =
            layout::frozen_layers(&node, &path, &sheet.layers).map_err(
                |e| match row_objects_file.as_deref() {
                    Some(file) if records[i].in_row => e.or_in_file(file),
                    _ => e,
                },
            )?;
    }
    field::resolve_sheet_fields(&mut sheet, &records, sheet_name)?;
    Ok((sheet, records))
}

fn point(node: &Node, path: &str, units: Unit) -> Result<Point3, Error> {
    const SHAPE: &str = "a point, a list of three lengths [x, y, z]";
    let items = sequence(node, path, SHAPE)?;
    let [x, y, z] = items else {
        return Err(at(
            Error::new(
                ErrorCode::WrongType,
                format!(
                    "a point has three coordinates [x, y, z]; this one has {}",
                    items.len()
                ),
            ),
            path,
            node.at,
        ));
    };
    Ok(Point3::new(
        length(x, &index_path(path, 0), units)?,
        length(y, &index_path(path, 1), units)?,
        length(z, &index_path(path, 2), units)?,
    ))
}

/// A list of at least `fewest` points.
fn points(node: &Node, path: &str, units: Unit, fewest: usize) -> Result<Vec<Point3>, Error> {
    let items = sequence(node, path, "a list of points")?;
    if items.len() < fewest {
        return Err(at(
            Error::new(
                ErrorCode::WrongType,
                format!("expected at least {fewest} points, found {}", items.len()),
            ),
            path,
            node.at,
        ));
    }
    items
        .iter()
        .enumerate()
        .map(|(i, item)| point(item, &index_path(path, i), units))
        .collect()
}

/// A length in the declared unit. A number that carries its own unit is converted.
fn length(node: &Node, path: &str, declared: Unit) -> Result<f64, Error> {
    const SHAPE: &str = "a length such as `100` or `4 in`";
    let text = scalar(node, path, SHAPE)?;
    let error = match parse_length(text) {
        Ok((value, None)) => return Ok(value),
        Ok((value, Some(own))) => match own.convert(value, declared) {
            converted if converted.is_finite() => return Ok(converted),
            _ => Error::new(
                ErrorCode::BadNumber,
                format!("`{text}` is too large once converted to {declared}"),
            ),
        },
        Err(LengthError::NotANumber) => Error::new(
            ErrorCode::BadNumber,
            format!("expected {SHAPE}, found {}", describe(node)),
        ),
        Err(LengthError::OutOfRange) => {
            Error::new(ErrorCode::BadNumber, format!("`{text}` is too large"))
        }
        Err(LengthError::UnknownUnit(unit)) => unknown_unit(&unit),
    };
    Err(at(error, path, node.at))
}

/// A number with no unit, such as an angle or a ratio. `shape` says what
/// is expected, such as "an angle in degrees, a number such as `90`".
fn plain_number(node: &Node, path: &str, shape: &str) -> Result<f64, Error> {
    let text = scalar(node, path, shape)?;
    let error = match parse_length(text) {
        Ok((value, None)) => return Ok(value),
        Err(LengthError::OutOfRange) => {
            Error::new(ErrorCode::BadNumber, format!("`{text}` is too large"))
        }
        Ok((_, Some(_))) | Err(LengthError::NotANumber | LengthError::UnknownUnit(_)) => {
            Error::new(
                ErrorCode::BadNumber,
                format!("expected {shape}, with no unit, found {}", describe(node)),
            )
        }
    };
    Err(at(error, path, node.at))
}

/// An angle in degrees, anticlockwise, brought into `[0, 360)`.
fn angle(node: &Node, path: &str) -> Result<f64, Error> {
    let degrees = plain_number(node, path, "an angle in degrees, a number such as `90`")?;
    Ok(normalize_degrees(degrees))
}

/// `degrees` brought into `[0, 360)`, so that 360, -90 and 450 read as 0,
/// 270 and 90.
pub(crate) fn normalize_degrees(degrees: f64) -> f64 {
    let turned = degrees.rem_euclid(360.0);
    // Rounding can land a tiny negative angle on 360; adding 0 turns -0 into 0.
    if turned >= 360.0 {
        0.0
    } else {
        turned + 0.0
    }
}

/// The sine and cosine of `degrees`: exact for multiples of 45°, and
/// computed portably with [`libm::sincos`] elsewhere, so that angled hatch
/// patterns and rotated geometry write the same bytes on every system (#243).
pub(crate) fn sin_cos_degrees(degrees: f64) -> (f64, f64) {
    if !degrees.is_finite() {
        return (f64::NAN, f64::NAN);
    }
    let turned = normalize_degrees(degrees);
    let eighth = turned / 45.0;
    if eighth.fract() == 0.0 {
        use std::f64::consts::FRAC_1_SQRT_2 as H;
        return match (eighth as u8) % 8 {
            0 => (0.0, 1.0),
            1 => (H, H),
            2 => (1.0, 0.0),
            3 => (H, -H),
            4 => (0.0, -1.0),
            5 => (-H, -H),
            6 => (-1.0, 0.0),
            _ => (-H, H),
        };
    }
    libm::sincos(turned.to_radians())
}

fn boolean(node: &Node, path: &str) -> Result<bool, Error> {
    match scalar(node, path, "`true` or `false`")? {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(wrong_type(node, path, "`true` or `false`")),
    }
}

/// A scalar's text. `expected` names what belongs there, for the error.
fn scalar<'a>(node: &'a Node, path: &str, expected: &str) -> Result<&'a str, Error> {
    match &node.kind {
        Kind::Scalar(text) => Ok(text),
        _ => Err(wrong_type(node, path, expected)),
    }
}

/// A scalar's text where one of a set of choices belongs. A value of
/// another shape is an error that lists `choices`, as the error for a wrong
/// choice does.
fn choice<'a>(node: &'a Node, path: &str, expected: &str, choices: &str) -> Result<&'a str, Error> {
    match &node.kind {
        Kind::Scalar(text) => Ok(text),
        _ => Err(at(
            Error::new(
                ErrorCode::WrongType,
                format!("expected {expected}, found {}; {choices}", describe(node)),
            ),
            path,
            node.at,
        )),
    }
}

fn unit(node: &Node, path: &str) -> Result<Unit, Error> {
    let text = choice(
        node,
        path,
        "a unit",
        &format!("known units: {}", Unit::symbols()),
    )?;
    let error = if text.is_empty() {
        Error::new(
            ErrorCode::MissingUnit,
            format!(
                "the sheet declares no unit; give `units:` one of {}",
                Unit::symbols()
            ),
        )
    } else if let Some(unit) = Unit::from_symbol(text) {
        return Ok(unit);
    } else {
        unknown_unit(text)
    };
    Err(at(error, path, node.at))
}

fn unknown_unit(unit: &str) -> Error {
    Error::new(
        ErrorCode::UnknownUnit,
        format!("unknown unit `{unit}`; known units: {}", Unit::symbols()),
    )
}

fn sequence<'a>(node: &'a Node, path: &str, expected: &str) -> Result<&'a [Node], Error> {
    match &node.kind {
        Kind::Sequence(items) => Ok(items),
        _ => Err(wrong_type(node, path, expected)),
    }
}

/// The keys of one mapping, checked against the keys it may have.
struct Fields<'a> {
    path: &'a str,
    at: Pos,
    entries: &'a [Entry],
}

impl<'a> Fields<'a> {
    /// Reads `node` as a mapping that may hold only the `known` keys.
    /// `what` names the mapping in messages, such as "a line".
    fn of(node: &'a Node, path: &'a str, known: &[&str], what: &str) -> Result<Self, Error> {
        let Kind::Mapping(entries) = &node.kind else {
            return Err(wrong_type(node, path, &format!("{what}, a mapping")));
        };
        if let Some(entry) = entries.iter().find(|e| !known.contains(&e.key.as_str())) {
            return Err(unknown_key(
                entry,
                path,
                &format!("unknown key `{}`", entry.key),
                &format!("{what} takes {}", known.join(", ")),
            ));
        }
        Ok(Self {
            path,
            at: node.at,
            entries,
        })
    }

    fn get(&self, key: &str) -> Option<&'a Node> {
        self.entries.iter().find(|e| e.key == key).map(|e| &e.value)
    }

    fn require(&self, key: &str) -> Result<&'a Node, Error> {
        self.get(key).ok_or_else(|| {
            Error::new(ErrorCode::MissingKey, format!("missing key `{key}`"))
                .at_field(key_path(self.path, key))
                .at_position(self.at.line, self.at.column)
        })
    }

    /// The value of the optional text or path field `key`: `None` when it
    /// is not written or is a bare null ([`Node::is_bare_null`]), which
    /// Zach decided on 2026-11-11 means the field is left out.
    fn text(&self, key: &str) -> Option<&'a Node> {
        self.get(key).filter(|node| !node.is_bare_null())
    }

    /// The value of the required text or path field `key`. Not written, or
    /// a bare null, which means it is left out, it is the `missing_key`
    /// error.
    fn require_text(&self, key: &str) -> Result<&'a Node, Error> {
        let node = self.require(key)?;
        if !node.is_bare_null() {
            return Ok(node);
        }
        let Kind::Scalar(written) = &node.kind else {
            unreachable!("a bare null is a scalar")
        };
        let message = if written.is_empty() {
            format!("`{key}` is left empty, which leaves it out, and it is required")
        } else {
            format!(
                "`{key}` is a bare `{written}`, which leaves it out, and it is required; to \
                 mean the text `{written}`, quote it: `'{written}'`"
            )
        };
        Err(at(
            Error::new(ErrorCode::MissingKey, message),
            &self.path_of(key),
            node.at,
        ))
    }

    /// Where `key` itself is written, if it is.
    fn key_at(&self, key: &str) -> Option<Pos> {
        self.entries.iter().find(|e| e.key == key).map(|e| e.key_at)
    }

    /// The path of the value under `key`.
    fn path_of(&self, key: &str) -> String {
        key_path(self.path, key)
    }
}

fn unknown_key(entry: &Entry, path: &str, what: &str, known: &str) -> Error {
    Error::new(ErrorCode::UnknownKey, format!("{what}; {known}"))
        .at_field(key_path(path, &entry.key))
        .at_position(entry.key_at.line, entry.key_at.column)
}

fn wrong_type(node: &Node, path: &str, expected: &str) -> Error {
    at(
        Error::new(
            ErrorCode::WrongType,
            format!("expected {expected}, found {}", describe(node)),
        ),
        path,
        node.at,
    )
}

/// A value of the right shape that is not allowed.
fn bad_value(node: &Node, path: &str, message: impl Into<String>) -> Error {
    at(Error::new(ErrorCode::BadValue, message), path, node.at)
}

/// Places an error at a field and position. The top level has no field name.
fn at(error: Error, path: &str, pos: Pos) -> Error {
    let error = error.at_position(pos.line, pos.column);
    if path.is_empty() {
        error
    } else {
        error.at_field(path)
    }
}

fn describe(node: &Node) -> String {
    match &node.kind {
        Kind::Scalar(text) if text.is_empty() => "nothing".to_owned(),
        Kind::Scalar(text) => format!("`{text}`"),
        Kind::Sequence(_) => "a list".to_owned(),
        Kind::Mapping(_) => "a mapping".to_owned(),
    }
}

/// Converts a JSON value (as sent in a change set) into a strict-YAML [`Node`]
/// so the sheet description's own parsers validate it identically.
fn json_to_node(value: &serde_json::Value) -> Node {
    match value {
        serde_json::Value::Null => Node::bare_null(),
        serde_json::Value::Bool(b) => Node::scalar(b.to_string()),
        serde_json::Value::Number(n) => Node::scalar(n.to_string()),
        serde_json::Value::String(s) => Node::scalar(s.clone()),
        serde_json::Value::Array(items) => {
            Node::new(Kind::Sequence(items.iter().map(json_to_node).collect()))
        }
        serde_json::Value::Object(map) => Node::new(Kind::Mapping(
            map.iter()
                .map(|(k, v)| Entry {
                    key: k.clone(),
                    key_at: Pos { line: 0, column: 0 },
                    key_end: 0,
                    value: json_to_node(v),
                })
                .collect(),
        )),
    }
}

/// One object parsed from a change-set `add_*` operation against an existing
/// DWG's tables, together with any explicit `id`, `name`, and target layout
/// index (`None` for model space).
pub(crate) struct ParsedAddedObject {
    pub object: crate::model::Object,
    pub id: Option<String>,
    pub name: Option<String>,
    pub space: Option<usize>,
}

/// Parses one added object of type `kind` (e.g. `"line"`, `"insert"`) from a
/// JSON key map using the sheet description's own parsers and the drawing's
/// tables.
#[allow(clippy::too_many_arguments)]
pub(crate) fn parse_added_object_json(
    kind: &str,
    keys: &serde_json::Map<String, serde_json::Value>,
    units: Unit,
    layers: &[crate::model::Layer],
    linetypes: &[crate::model::Linetype],
    styles: &[crate::text::TextStyle],
    blocks: &[crate::model::Block],
    layouts: &[String],
    dimension_styles: &[crate::model::DimensionStyle],
    mline_styles: &[crate::model::MLineStyle],
) -> Result<ParsedAddedObject, Error> {
    let wrapper = Node::new(Kind::Mapping(vec![Entry {
        key: kind.to_owned(),
        key_at: Pos { line: 0, column: 0 },
        key_end: 0,
        value: json_to_node(&serde_json::Value::Object(keys.clone())),
    }]));
    let library = crate::model::BlockLibrary {
        units,
        linetypes: linetypes.to_vec(),
        layers: layers.to_vec(),
        text_styles: styles.to_vec(),
        blocks: blocks.to_vec(),
    };
    let tables = objects::Tables {
        units,
        linetypes,
        layers,
        hatch_patterns: &[],
        styles,
        table_styles: &[],
        mleader_styles: &[],
        dimension_styles,
        mline_styles,
        annotation_scales: &[],
        layouts,
    };
    let mut place = objects::Place::Sheet {
        library: Some(&library),
        xrefs: &[],
        freezes: None,
        objects: Vec::new(),
        noticed: Vec::new(),
        spaces: Vec::new(),
    };
    let object = objects::object(&wrapper, "", &tables, &mut place).map_err(strip_zero_pos)?;
    let (id, name, space) = match place {
        objects::Place::Sheet {
            mut objects,
            mut spaces,
            ..
        } => {
            let record = objects.pop();
            let space = spaces.pop().flatten();
            let explicit_id = keys
                .get("id")
                .and_then(serde_json::Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let name = record.and_then(|r| r.name);
            (explicit_id, name, space)
        }
        objects::Place::Block { .. } => (None, None, None),
    };
    Ok(ParsedAddedObject {
        object,
        id,
        name,
        space,
    })
}

/// Parses one multiline style from an `add_mline_style` operation's JSON keys.
pub(crate) fn parse_mline_style_json(
    name: &str,
    keys: &serde_json::Map<String, serde_json::Value>,
    units: Unit,
    linetypes: &[crate::model::Linetype],
) -> Result<crate::model::MLineStyle, Error> {
    let wrapper = Node::new(Kind::Mapping(vec![Entry {
        key: name.to_owned(),
        key_at: Pos { line: 0, column: 0 },
        key_end: 0,
        value: json_to_node(&serde_json::Value::Object(keys.clone())),
    }]));
    let mut styles =
        extra::read_mline_styles(&wrapper, units, linetypes).map_err(strip_zero_pos)?;
    styles.pop().ok_or_else(|| {
        Error::new(
            ErrorCode::BadValue,
            format!("could not parse multiline style `{name}`"),
        )
    })
}

/// Parses a new layer from an `add_layer` operation's JSON keys.
pub(crate) fn parse_new_layer_json(
    name: &str,
    keys: &serde_json::Map<String, serde_json::Value>,
    linetypes: &[crate::model::Linetype],
) -> Result<crate::model::Layer, Error> {
    layers::validate_layer_name(name, "name").map_err(strip_zero_pos)?;
    let mut layer = crate::model::Layer::new(name.to_owned());
    let node = json_to_node(&serde_json::Value::Object(keys.clone()));
    layers::apply_layer_fields(&mut layer, &node, "", linetypes, false).map_err(strip_zero_pos)?;
    Ok(layer)
}

/// Applies a `change_layer` operation's `set` JSON map onto `existing`.
pub(crate) fn parse_layer_patch_json(
    existing: &crate::model::Layer,
    set: &serde_json::Map<String, serde_json::Value>,
    linetypes: &[crate::model::Linetype],
) -> Result<crate::model::Layer, Error> {
    let mut updated = existing.clone();
    let node = json_to_node(&serde_json::Value::Object(set.clone()));
    layers::apply_layer_fields(&mut updated, &node, "set", linetypes, true)
        .map_err(strip_zero_pos)?;
    Ok(updated)
}

/// Parses an object property value from JSON using the sheet description's
/// exact parsers (for `change` on an original DWG).
pub(crate) fn parse_object_color_json(
    value: &serde_json::Value,
    path: &str,
) -> Result<crate::model::ObjectColor, Error> {
    if value.is_null() {
        return Ok(crate::model::ObjectColor::ByLayer);
    }
    let node = json_to_node(value);
    layers::object_color(&node, path).map_err(strip_zero_pos)
}

pub(crate) fn parse_object_lineweight_json(
    value: &serde_json::Value,
    path: &str,
) -> Result<crate::model::ObjectLineweight, Error> {
    if value.is_null() {
        return Ok(crate::model::ObjectLineweight::ByLayer);
    }
    let node = json_to_node(value);
    layers::object_lineweight(&node, path).map_err(strip_zero_pos)
}

pub(crate) fn parse_linetype_scale_json(
    value: &serde_json::Value,
    path: &str,
) -> Result<f64, Error> {
    if value.is_null() {
        return Ok(1.0);
    }
    let node = json_to_node(value);
    layers::linetype_scale(&node, path).map_err(strip_zero_pos)
}

pub(crate) fn parse_object_plot_style_json(
    value: &serde_json::Value,
    path: &str,
) -> Result<crate::model::ObjectPlotStyle, Error> {
    if value.is_null() {
        return Ok(crate::model::ObjectPlotStyle::ByLayer);
    }
    let node = json_to_node(value);
    page_setup::object_plot_style(&node, path).map_err(strip_zero_pos)
}

pub(crate) fn parse_object_transparency_json(
    value: &serde_json::Value,
    path: &str,
) -> Result<crate::model::ObjectTransparency, Error> {
    if value.is_null() {
        return Ok(crate::model::ObjectTransparency::ByLayer);
    }
    let node = json_to_node(value);
    page_setup::object_transparency(&node, path).map_err(strip_zero_pos)
}

pub(crate) fn parse_page_setup_json(
    value: &serde_json::Value,
    path: &str,
    units: Unit,
    is_layout: bool,
) -> Result<crate::model::PageSetup, Error> {
    let node = json_to_node(value);
    page_setup::page_setup(&node, path, units, is_layout).map_err(strip_zero_pos)
}

pub(crate) fn parse_point_json(
    value: &serde_json::Value,
    units: Unit,
    path: &str,
) -> Result<crate::model::Point3, Error> {
    let node = json_to_node(value);
    point(&node, path, units).map_err(strip_zero_pos)
}

pub(crate) fn parse_length_json(
    value: &serde_json::Value,
    units: Unit,
    path: &str,
) -> Result<f64, Error> {
    let node = json_to_node(value);
    length(&node, path, units).map_err(strip_zero_pos)
}

pub(crate) fn parse_angle_json(value: &serde_json::Value, path: &str) -> Result<f64, Error> {
    let node = json_to_node(value);
    angle(&node, path).map_err(strip_zero_pos)
}

pub(crate) fn parse_plain_number_json(
    value: &serde_json::Value,
    path: &str,
    shape: &str,
) -> Result<f64, Error> {
    let node = json_to_node(value);
    plain_number(&node, path, shape).map_err(strip_zero_pos)
}

fn strip_zero_pos(mut err: Error) -> Error {
    if err.line == Some(0) && err.column == Some(0) {
        err.line = None;
        err.column = None;
    }
    err
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod geometry_tests;

#[cfg(test)]
mod hatch_tests;

#[cfg(test)]
mod text_tests;

#[cfg(test)]
mod block_tests;

#[cfg(test)]
mod set_tests;

#[cfg(test)]
mod id_tests;

#[cfg(test)]
mod edit_tests;

#[cfg(test)]
mod property_tests;

#[cfg(test)]
mod polyline_tests;
