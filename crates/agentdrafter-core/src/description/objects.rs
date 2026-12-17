//! Reads the objects on a sheet and in a block: each is a mapping with one
//! key, its type.
//!
//! A sheet and a block hold the same drawn objects. A sheet also holds
//! inserts of blocks, and a block also holds attribute definitions;
//! `blocks.rs` reads both.

use super::blocks::{
    attribute_definition, insert, Noticed, ATTDEF_KEYS, BLOCK_TEXT_KEYS, INSERT_KEYS,
};
use super::dimension::{dimension, DIMENSION_KEYS};
use super::extra::{
    read_center_line, read_center_mark, read_mline, read_point, read_ray, read_shape,
    read_tolerance, read_xline, CENTER_LINE_KEYS, CENTER_MARK_KEYS, MLINE_KEYS, POINT_KEYS,
    RAY_KEYS, SHAPE_KEYS, TOLERANCE_KEYS, XLINE_KEYS,
};
use super::hatch::{self, HATCH_KEYS};
use super::ids::{object_record, ObjectRecord, SHEET_OBJECT_KEYS};
use super::layers::{layer_name, properties};
use super::layout::{space, viewport, VIEWPORT_KEYS};
use super::leader::{leader, mleader, LEADER_KEYS, MLEADER_KEYS};
use super::media::{pdf_underlay, raster_image, IMAGE_KEYS, PDF_UNDERLAY_KEYS};
use super::polyline;
use super::revision_cloud::{revision_cloud, REVISION_CLOUD_KEYS};
use super::solid3d::{read_solid3d, SOLID3D_KEYS};
use super::strict_yaml::{index_path, key_path, Kind, Node};
use super::table::{table, TABLE_KEYS};
use super::text::{mtext, text, MTEXT_KEYS, TEXT_KEYS};
use super::wipeout::{wipeout, WIPEOUT_KEYS};
use super::{
    angle, at, bad_value, length, plain_number, point, points, scalar, unknown_key, wrong_type,
    Fields,
};
use crate::error::{Error, ErrorCode};
use crate::model::{
    Arc, BlockLibrary, Circle, DimensionStyle, Ellipse, HatchPattern, Layer, Line, Linetype,
    MLeaderStyle, Object, Spline, TableStyle, Xref, FIT_DEGREE, LAYER_ZERO,
};
use crate::text::TextStyle;
use crate::units::Unit;

/// An object type and the keys it takes.
type ObjectType = (&'static str, &'static [&'static str]);

/// The drawn objects both a sheet and a block hold, and the keys each takes.
const DRAWN_OBJECT_TYPES: [ObjectType; 24] = [
    ("line", &LINE_KEYS),
    ("polyline", &POLYLINE_KEYS),
    ("arc", &ARC_KEYS),
    ("circle", &CIRCLE_KEYS),
    ("ellipse", &ELLIPSE_KEYS),
    ("spline", &SPLINE_KEYS),
    ("hatch", &HATCH_KEYS),
    ("text", &TEXT_KEYS),
    ("mtext", &MTEXT_KEYS),
    ("donut", &DONUT_KEYS),
    ("solid", &SOLID_KEYS),
    ("revision_cloud", &REVISION_CLOUD_KEYS),
    ("wipeout", &WIPEOUT_KEYS),
    ("image", &IMAGE_KEYS),
    ("pdf_underlay", &PDF_UNDERLAY_KEYS),
    ("point", &POINT_KEYS),
    ("xline", &XLINE_KEYS),
    ("ray", &RAY_KEYS),
    ("mline", &MLINE_KEYS),
    ("tolerance", &TOLERANCE_KEYS),
    ("center_mark", &CENTER_MARK_KEYS),
    ("center_line", &CENTER_LINE_KEYS),
    ("shape", &SHAPE_KEYS),
    ("solid3d", &SOLID3D_KEYS),
];

/// The drawn objects followed by one more object type.
const fn drawn_and(last: ObjectType) -> [ObjectType; 25] {
    let mut types = [last; 25];
    let mut i = 0;
    while i < DRAWN_OBJECT_TYPES.len() {
        types[i] = DRAWN_OBJECT_TYPES[i];
        i += 1;
    }
    types
}

/// Every object type a sheet description can hold, and the keys each takes:
/// the drawn objects, inserts, tables, multileaders, older leaders,
/// dimensions and viewports.
pub(crate) const OBJECT_TYPES: [ObjectType; 30] = {
    let drawn = drawn_and(("insert", &INSERT_KEYS));
    let mut types = [("table", &TABLE_KEYS as &[&str]); 30];
    let mut i = 0;
    while i < drawn.len() {
        types[i] = drawn[i];
        i += 1;
    }
    types[26] = ("mleader", &MLEADER_KEYS);
    types[27] = ("leader", &LEADER_KEYS);
    types[28] = ("dimension", &DIMENSION_KEYS);
    types[29] = ("viewport", &VIEWPORT_KEYS);
    types
};

/// Every object type a block in a block library can hold, and the keys
/// each takes: the drawn objects a sheet holds, attribute definitions, and
/// inserts of the library's other blocks. A text in a block takes its cell
/// as well.
pub(crate) const BLOCK_OBJECT_TYPES: [ObjectType; 26] = {
    let drawn = drawn_and(("attdef", &ATTDEF_KEYS));
    let mut types = [("insert", &INSERT_KEYS as &[&str]); 26];
    let mut i = 0;
    while i < drawn.len() {
        types[i] = drawn[i];
        i += 1;
    }
    types[TEXT_TYPE] = ("text", &BLOCK_TEXT_KEYS);
    types
};

/// The place of `text` among [`DRAWN_OBJECT_TYPES`].
const TEXT_TYPE: usize = 7;
const _: () = assert!(same_name(DRAWN_OBJECT_TYPES[TEXT_TYPE].0, "text"));

/// Whether two names are the same, where a constant needs to know.
const fn same_name(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// What the objects of one sheet or one block may name: the declared unit
/// and the layers, hatch patterns, text styles and table styles defined
/// beside them.
pub(super) struct Tables<'a> {
    pub units: Unit,
    pub linetypes: &'a [Linetype],
    pub layers: &'a [Layer],
    pub hatch_patterns: &'a [HatchPattern],
    pub styles: &'a [TextStyle],
    /// The table styles a sheet's tables may name; none in a block.
    pub table_styles: &'a [TableStyle],
    /// The multileader styles a sheet's multileaders may name; none in a
    /// block.
    pub mleader_styles: &'a [MLeaderStyle],
    /// The dimension styles a sheet's dimensions may name; none in a block.
    pub dimension_styles: &'a [DimensionStyle],
    /// The multiline styles a sheet's multilines may name; none in a block.
    pub mline_styles: &'a [crate::model::MLineStyle],
    /// The names of the layouts the sheet is drawn in, in order, so that
    /// its objects may be in one's paper space; none in a block.
    pub layouts: &'a [String],
    /// The named annotation scales declared on the sheet; empty in a block.
    pub annotation_scales: &'a [crate::model::AnnotationScale],
}

/// Where an object is: on a sheet, which may insert blocks from its block
/// library and gives each object an ID and each name once, or in a block,
/// which defines attributes. Each keeps what its reading noticed.
pub(super) enum Place<'a> {
    Sheet {
        library: Option<&'a BlockLibrary>,
        /// The external references declared on this sheet, which an insert on
        /// the sheet may place without a block library entry.
        xrefs: &'a [Xref],
        /// The record of each object read so far, with its ID and name.
        objects: Vec<ObjectRecord>,
        /// What reading the objects so far noticed, such as an attribute
        /// tag written in lowercase.
        noticed: Vec<Noticed>,
        /// For each object read so far, the place of the layout whose
        /// paper space it is in; none for model space.
        spaces: Vec<Option<usize>>,
        /// Viewport index, field path and list to resolve once the inserted
        /// blocks have brought their layers into the drawing. A single
        /// object added to an existing drawing has its full layer table.
        freezes: Option<Vec<(usize, String, Node)>>,
    },
    Block {
        /// What reading the block's objects so far noticed.
        noticed: Vec<Noticed>,
        /// The library's blocks read so far, which an insert in this block
        /// may place: every block it inserts is read before it.
        library: Option<&'a BlockLibrary>,
    },
}

impl Place<'_> {
    fn types(&self) -> &'static [(&'static str, &'static [&'static str])] {
        match self {
            Place::Sheet { .. } => &OBJECT_TYPES,
            Place::Block { .. } => &BLOCK_OBJECT_TYPES,
        }
    }

    /// Why an object type belongs elsewhere, for the error that refuses it.
    fn elsewhere(&self, kind: &str) -> Option<&'static str> {
        match (self, kind) {
            (Place::Sheet { .. }, "attdef") => {
                Some("an attribute definition belongs in a block in the block library")
            }
            (Place::Block { .. }, "table") => Some("a table belongs on a sheet, not in a block"),
            (Place::Block { .. }, "mleader") => {
                Some("a multileader belongs on a sheet, not in a block")
            }
            (Place::Block { .. }, "leader") => Some("a leader belongs on a sheet, not in a block"),
            (Place::Block { .. }, "dimension") => {
                Some("a dimension belongs on a sheet, not in a block")
            }
            (Place::Block { .. }, "viewport") => {
                Some("a viewport belongs in a sheet's paper space, not in a block")
            }
            _ => None,
        }
    }
}

const LINE_KEYS: [&str; 9] = [
    "from",
    "to",
    "layer",
    "color",
    "linetype",
    "lineweight",
    "linetype_scale",
    "plot_style",
    "transparency",
];
const POLYLINE_KEYS: [&str; 10] = [
    "points",
    "closed",
    "width",
    "layer",
    "color",
    "linetype",
    "lineweight",
    "linetype_scale",
    "plot_style",
    "transparency",
];
const DONUT_KEYS: [&str; 10] = [
    "center",
    "inside_diameter",
    "outside_diameter",
    "layer",
    "color",
    "linetype",
    "lineweight",
    "linetype_scale",
    "plot_style",
    "transparency",
];
const SOLID_KEYS: [&str; 8] = [
    "corners",
    "layer",
    "color",
    "linetype",
    "lineweight",
    "linetype_scale",
    "plot_style",
    "transparency",
];
const ARC_KEYS: [&str; 11] = [
    "center",
    "radius",
    "start_angle",
    "end_angle",
    "layer",
    "color",
    "linetype",
    "lineweight",
    "linetype_scale",
    "plot_style",
    "transparency",
];
const CIRCLE_KEYS: [&str; 9] = [
    "center",
    "radius",
    "layer",
    "color",
    "linetype",
    "lineweight",
    "linetype_scale",
    "plot_style",
    "transparency",
];
const ELLIPSE_KEYS: [&str; 12] = [
    "center",
    "major_axis",
    "ratio",
    "start_angle",
    "end_angle",
    "layer",
    "color",
    "linetype",
    "lineweight",
    "linetype_scale",
    "plot_style",
    "transparency",
];
const SPLINE_KEYS: [&str; 10] = [
    "fit_points",
    "control_points",
    "degree",
    "layer",
    "color",
    "linetype",
    "lineweight",
    "linetype_scale",
    "plot_style",
    "transparency",
];

/// The article an object type takes in a message: `an` for `arc`,
/// `ellipse`, `insert` and `mtext`, `a` for the others.
pub(crate) fn article(object: &str) -> &'static str {
    if object.starts_with(['a', 'e', 'i', 'o', 'u'])
        || matches!(object, "mtext" | "mleader" | "xline" | "mline")
    {
        "an"
    } else {
        "a"
    }
}

/// The highest degree a spline by control points can have, as in AutoCAD.
pub(crate) const HIGHEST_DEGREE: u8 = 10;

/// The fewest fit points a spline takes. Through two points it would be a line.
pub(crate) const FEWEST_FIT_POINTS: usize = 3;

pub(super) fn object(
    node: &Node,
    path: &str,
    tables: &Tables,
    place: &mut Place,
) -> Result<Object, Error> {
    const SHAPE: &str = "a mapping with one key naming the object's type, such as `line:`";
    let Kind::Mapping(entries) = &node.kind else {
        return Err(wrong_type(node, path, SHAPE));
    };
    let types = place.types();
    let known = || {
        types
            .iter()
            .map(|(name, _)| *name)
            .collect::<Vec<_>>()
            .join(", ")
    };
    if let Some(entry) = entries
        .iter()
        .find(|e| !types.iter().any(|(name, _)| *name == e.key))
    {
        let what = match place.elsewhere(&entry.key) {
            Some(why) => format!("object type `{}` is not allowed here: {why}", entry.key),
            None => format!("unknown object type `{}`", entry.key),
        };
        return Err(unknown_key(
            entry,
            path,
            &what,
            &format!("known types: {}", known()),
        ));
    }
    let [entry] = entries.as_slice() else {
        return Err(wrong_type(node, path, SHAPE));
    };
    let place_in_file = path;
    let path = key_path(path, &entry.key);
    let own_keys = types
        .iter()
        .find(|(name, _)| *name == entry.key)
        .map(|(_, keys)| *keys)
        .unwrap_or_default();
    // An object on a sheet takes an ID and a name besides its own keys.
    let keys: Vec<&str> = match place {
        Place::Sheet { .. } => own_keys.iter().chain(&SHEET_OBJECT_KEYS).copied().collect(),
        Place::Block { .. } => own_keys.to_vec(),
    };
    let keys = keys.as_slice();
    let article = article(&entry.key);
    let fields = Fields::of(
        &entry.value,
        &path,
        keys,
        &format!("{article} {}", entry.key),
    )?;
    let layer = match fields.text("layer") {
        Some(node) => layer_name(node, &fields.path_of("layer"), tables.layers)?,
        None => LAYER_ZERO.to_owned(),
    };
    let properties = properties(&fields, tables.linetypes)?;
    let units = tables.units;
    let mut object = match (entry.key.as_str(), &mut *place) {
        ("line", _) => line(&fields, units, layer).map(Object::Line),
        ("polyline", _) => polyline::polyline(&fields, units, layer).map(Object::Polyline),
        ("donut", _) => polyline::donut(&fields, units, layer).map(Object::Donut),
        ("solid", _) => polyline::solid(&fields, units, layer).map(Object::Solid),
        ("revision_cloud", _) => revision_cloud(&fields, units, layer).map(Object::RevisionCloud),
        ("wipeout", _) => wipeout(&fields, units, layer).map(Object::Wipeout),
        ("image", _) => raster_image(&fields, units, layer).map(Object::RasterImage),
        ("pdf_underlay", _) => pdf_underlay(&fields, units, layer).map(Object::PdfUnderlay),
        ("point", _) => read_point(&fields, units, layer).map(Object::Point),
        ("xline", _) => read_xline(&fields, units, layer).map(Object::XLine),
        ("ray", _) => read_ray(&fields, units, layer).map(Object::Ray),
        ("mline", _) => read_mline(&fields, units, layer, tables.mline_styles).map(Object::MLine),
        ("tolerance", _) => {
            read_tolerance(&fields, units, layer, tables.dimension_styles).map(Object::Tolerance)
        }
        ("center_mark", _) => read_center_mark(&fields, units, layer).map(Object::CenterMark),
        ("center_line", _) => read_center_line(&fields, units, layer).map(Object::CenterLine),
        ("shape", _) => read_shape(&fields, units, layer).map(Object::Shape),
        ("solid3d", _) => read_solid3d(&fields, units, layer).map(Object::Solid3D),
        ("arc", _) => arc(&fields, units, layer).map(Object::Arc),
        ("circle", _) => circle(&fields, units, layer).map(Object::Circle),
        ("ellipse", _) => ellipse(&fields, units, layer).map(Object::Ellipse),
        ("spline", _) => spline(&fields, units, layer).map(Object::Spline),
        ("hatch", _) => hatch::hatch(
            &fields,
            units,
            layer,
            tables.hatch_patterns,
            tables.annotation_scales,
        )
        .map(Object::Hatch),
        ("text", _) => text(
            &fields,
            units,
            layer,
            tables.styles,
            tables.annotation_scales,
        )
        .map(Object::Text),
        ("mtext", _) => mtext(
            &fields,
            units,
            layer,
            tables.styles,
            tables.annotation_scales,
        )
        .map(Object::MText),
        ("table", Place::Sheet { .. }) => {
            table(&fields, units, layer, tables.styles, tables.table_styles).map(Object::Table)
        }
        (
            "mleader",
            Place::Sheet {
                library, noticed, ..
            },
        ) => mleader(
            &fields,
            units,
            layer,
            tables.styles,
            tables.mleader_styles,
            *library,
            tables.annotation_scales,
            noticed,
        )
        .map(Object::MLeader),
        ("leader", Place::Sheet { .. }) => {
            leader(&fields, units, layer, tables.styles).map(Object::Leader)
        }
        ("dimension", Place::Sheet { .. }) => dimension(
            &fields,
            units,
            layer,
            tables.dimension_styles,
            tables.annotation_scales,
        )
        .map(Object::Dimension),
        (
            "viewport",
            Place::Sheet {
                objects, freezes, ..
            },
        ) => {
            let mut view = viewport(&fields, units, layer, tables.annotation_scales)?;
            if let Some(node) = fields.get("frozen_layers") {
                let path = fields.path_of("frozen_layers");
                if let Some(pending) = freezes {
                    pending.push((objects.len(), path, node.clone()));
                } else {
                    view.frozen_layers = super::layout::frozen_layers(node, &path, tables.layers)?;
                }
            }
            Ok(Object::Viewport(view))
        }
        ("attdef", Place::Block { noticed, .. }) => {
            attribute_definition(&fields, tables, layer, noticed).map(Object::AttributeDefinition)
        }
        (
            "insert",
            Place::Sheet {
                library,
                xrefs,
                noticed,
                ..
            },
        ) => insert(
            &fields,
            units,
            layer,
            *library,
            xrefs,
            tables.annotation_scales,
            noticed,
        )
        .map(Object::Insert),
        (
            "insert",
            Place::Block {
                library, noticed, ..
            },
        ) => insert(
            &fields,
            units,
            layer,
            *library,
            &[],
            tables.annotation_scales,
            noticed,
        )
        .map(Object::Insert),
        (other, _) => unreachable!("object type `{other}` is listed but not read"),
    }?;
    *object.properties_mut() = properties;
    if let Place::Sheet {
        objects, spaces, ..
    } = place
    {
        let viewport = matches!(object, Object::Viewport(_));
        spaces.push(space(&fields, tables.layouts, viewport)?);
        let record = object_record(&fields, node, place_in_file, objects)?;
        // An insert keeps its name in the model too, as it has since blocks.
        if let Object::Insert(insert) = &mut object {
            insert.name.clone_from(&record.name);
        }
        objects.push(record);
    }
    Ok(object)
}

fn line(fields: &Fields, units: Unit, layer: String) -> Result<Line, Error> {
    Ok(Line {
        from: point(fields.require("from")?, &fields.path_of("from"), units)?,
        to: point(fields.require("to")?, &fields.path_of("to"), units)?,
        layer,
        properties: Default::default(),
    })
}

fn arc(fields: &Fields, units: Unit, layer: String) -> Result<Arc, Error> {
    let center = point(fields.require("center")?, &fields.path_of("center"), units)?;
    let radius = radius(fields, units)?;
    let (start_angle, end_angle) = arc_angles(fields, "for a whole circle use `circle`")?;
    Ok(Arc {
        center,
        radius,
        start_angle,
        end_angle,
        layer,
        properties: Default::default(),
    })
}

/// An arc's `start_angle` and `end_angle`, both required, which must differ
/// once whole turns are taken off. `whole_circle` says what to write for a
/// whole circle instead.
pub(super) fn arc_angles(fields: &Fields, whole_circle: &str) -> Result<(f64, f64), Error> {
    let start_angle = angle(
        fields.require("start_angle")?,
        &fields.path_of("start_angle"),
    )?;
    let end_node = fields.require("end_angle")?;
    let end_angle = angle(end_node, &fields.path_of("end_angle"))?;
    if start_angle == end_angle {
        return Err(bad_value(
            end_node,
            &fields.path_of("end_angle"),
            format!("an arc's end angle must differ from its start angle, counting whole turns as none; {whole_circle}"),
        ));
    }
    Ok((start_angle, end_angle))
}

fn circle(fields: &Fields, units: Unit, layer: String) -> Result<Circle, Error> {
    Ok(Circle {
        center: point(fields.require("center")?, &fields.path_of("center"), units)?,
        radius: radius(fields, units)?,
        layer,
        properties: Default::default(),
    })
}

/// A radius, a length more than 0.
pub(super) fn radius(fields: &Fields, units: Unit) -> Result<f64, Error> {
    let node = fields.require("radius")?;
    let path = fields.path_of("radius");
    let radius = length(node, &path, units)?;
    if radius > 0.0 {
        Ok(radius)
    } else {
        Err(bad_value(node, &path, "a radius is more than 0"))
    }
}

fn ellipse(fields: &Fields, units: Unit, layer: String) -> Result<Ellipse, Error> {
    let center = point(fields.require("center")?, &fields.path_of("center"), units)?;
    let axis_node = fields.require("major_axis")?;
    let axis_path = fields.path_of("major_axis");
    let major_axis = point(axis_node, &axis_path, units)?;
    if major_axis.z != 0.0 {
        return Err(bad_value(
            axis_node,
            &axis_path,
            "an ellipse lies flat, parallel to the XY plane, so its major axis has 0 for dz",
        ));
    }
    if major_axis.x == 0.0 && major_axis.y == 0.0 {
        return Err(bad_value(
            axis_node,
            &axis_path,
            "the major axis runs from the centre to one end of the ellipse, so it cannot be [0, 0, 0]",
        ));
    }
    let ratio_node = fields.require("ratio")?;
    let ratio_path = fields.path_of("ratio");
    let ratio = plain_number(
        ratio_node,
        &ratio_path,
        "a ratio, the minor axis over the major axis",
    )?;
    if !(ratio > 0.0 && ratio <= 1.0) {
        return Err(bad_value(
            ratio_node,
            &ratio_path,
            "the ratio of the minor axis to the major axis is more than 0 and at most 1",
        ));
    }
    let (start_angle, end_angle) = match (fields.get("start_angle"), fields.get("end_angle")) {
        (None, None) => (0.0, 360.0),
        (Some(start), Some(end)) => {
            let start_angle = angle(start, &fields.path_of("start_angle"))?;
            let end_angle = angle(end, &fields.path_of("end_angle"))?;
            if start_angle == end_angle {
                return Err(bad_value(
                    end,
                    &fields.path_of("end_angle"),
                    "an elliptical arc's end angle must differ from its start angle; for a whole ellipse leave both out",
                ));
            }
            (start_angle, end_angle)
        }
        (Some(_), None) => return Err(missing_partner(fields, "end_angle", "start_angle")),
        (None, Some(_)) => return Err(missing_partner(fields, "start_angle", "end_angle")),
    };
    Ok(Ellipse {
        center,
        major_axis,
        ratio,
        start_angle,
        end_angle,
        layer,
        properties: Default::default(),
    })
}

/// `missing` is required because `given` is there.
fn missing_partner(fields: &Fields, missing: &str, given: &str) -> Error {
    missing_key(
        fields,
        missing,
        format!(
            "missing key `{missing}`: an elliptical arc takes both `start_angle` and `end_angle`, and `{given}` is given; for a whole ellipse leave both out"
        ),
    )
}

/// A key is missing from the mapping `fields` reads, for a reason `message` gives.
fn missing_key(fields: &Fields, key: &str, message: String) -> Error {
    Error::new(ErrorCode::MissingKey, message)
        .at_field(fields.path_of(key))
        .at_position(fields.at.line, fields.at.column)
}

fn spline(fields: &Fields, units: Unit, layer: String) -> Result<Spline, Error> {
    let degree_node = fields.get("degree");
    match (fields.get("fit_points"), fields.get("control_points")) {
        (Some(fit), None) => {
            if let Some(node) = degree_node {
                return Err(bad_value(
                    node,
                    &fields.path_of("degree"),
                    "a spline through fit points is always cubic; `degree` goes with `control_points`",
                ));
            }
            let path = fields.path_of("fit_points");
            let fit_points = points(fit, &path, units, FEWEST_FIT_POINTS)?;
            if let Some(i) = fit_points.windows(2).position(|pair| pair[0] == pair[1]) {
                let Kind::Sequence(items) = &fit.kind else {
                    unreachable!("the fit points were read as a list")
                };
                return Err(bad_value(
                    &items[i + 1],
                    &index_path(&path, i + 1),
                    format!("a curve cannot pass through the same point twice in a row; fit point {} repeats fit point {i}", i + 1),
                ));
            }
            Ok(Spline {
                fit_points,
                control_points: Vec::new(),
                degree: FIT_DEGREE,
                layer, properties: Default::default(),
            })
        }
        (None, Some(control)) => {
            let degree = match degree_node {
                Some(node) => degree(node, &fields.path_of("degree"))?,
                None => FIT_DEGREE,
            };
            let path = fields.path_of("control_points");
            let fewest = usize::from(degree) + 1;
            let control_points = points(control, &path, units, 2)?;
            if control_points.len() < fewest {
                return Err(bad_value(
                    control,
                    &path,
                    format!(
                        "a spline of degree {degree} needs at least {fewest} control points; this one has {}",
                        control_points.len()
                    ),
                ));
            }
            Ok(Spline {
                fit_points: Vec::new(),
                control_points,
                degree,
                layer, properties: Default::default(),
            })
        }
        (Some(_), Some(control)) => Err(at(
            Error::new(
                ErrorCode::BadValue,
                "a spline takes `fit_points` or `control_points`, not both",
            ),
            &fields.path_of("control_points"),
            control.at,
        )),
        (None, None) => Err(missing_key(
            fields,
            "fit_points",
            "missing key `fit_points`: a spline takes `fit_points`, the points it passes through, or `control_points`".to_owned(),
        )),
    }
}

fn degree(node: &Node, path: &str) -> Result<u8, Error> {
    let text = scalar(node, path, "a whole number")?;
    match text.parse::<u8>() {
        Ok(degree)
            if text.bytes().all(|b| b.is_ascii_digit())
                && (1..=HIGHEST_DEGREE).contains(&degree) =>
        {
            Ok(degree)
        }
        _ if text.bytes().all(|b| b.is_ascii_digit()) && !text.is_empty() => Err(bad_value(
            node,
            path,
            format!("a spline's degree is a whole number from 1 to {HIGHEST_DEGREE}"),
        )),
        _ => Err(at(
            Error::new(
                ErrorCode::BadNumber,
                format!(
                    "expected a degree, a whole number from 1 to {HIGHEST_DEGREE}, found `{text}`"
                ),
            ),
            path,
            node.at,
        )),
    }
}
