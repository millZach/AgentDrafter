//! The drawing pipeline: a sheet becomes drawn geometry, a display list,
//! which the PNG draws from now and the PDF and the viewer draw from later
//! (ADR-0011). Text, linetypes and hatches are laid out here once, for
//! every output.
//!
//! What is drawn follows AutoCAD's plot of the same DWG, seen in AutoCAD
//! 2026's plots of made-up sheets:
//!
//! - Each object draws with its own colour, linetype and lineweight where
//!   it gives them, and its layer's where they are `ByLayer`. One drawn by
//!   an insert takes the insert's where they are `ByBlock`; one on the
//!   sheet draws `ByBlock` white, continuous and at the default
//!   lineweight, as AutoCAD draws it. A layer with no lineweight of its
//!   own draws with AutoCAD's default, 0.25 mm. A lineweight is a width on
//!   paper, so the display list keeps it in millimetres and each output
//!   turns it into its own units.
//! - A linetype's dashes and gaps are enlarged by the sheet's `ltscale`
//!   times the object's own linetype scale, AutoCAD's LTSCALE and
//!   CELTSCALE.
//! - A linetype repeats along each line, arc, circle, ellipse and spline,
//!   and along each segment of a flat polyline, laid out so that both ends
//!   draw alike ([`linetype`]). A 3D polyline draws continuous, as AutoCAD
//!   draws it.
//! - Text draws in its font: an SHX font's strokes with the layer's pen,
//!   and a TrueType font's outlines filled ([`text`]). Each line of text
//!   also gives a run of its characters along its baseline, which draws
//!   nothing, so an output can keep the text searchable where it draws.
//! - A hatch fills its area solid, or draws its pattern's lines inside its
//!   boundary ([`hatch`]).
//! - An insert draws its block's objects moved, scaled and turned. Hatch
//!   patterns and text are enlarged and turned with them, but a linetype
//!   keeps its own lengths, laid out along each object where the insert
//!   puts it. An object on layer `0` draws with the insert's layer. Each
//!   visible attribute draws as single-line text saying its value; an
//!   invisible one, and the block's attribute definitions, draw nothing.
//!   The extents take in the block's box, placed, as AutoCAD's do. Each
//!   shape an insert draws says which object of its block drew it, so the
//!   checker can measure a title block's texts and attributes apart.
//! - A table draws its borders and each cell's text as AutoCAD lays a
//!   table out ([`Drawer::table`]): each cell's text is multiline text in
//!   the cell's margins, so it wraps and is justified as an mtext is.
//! - A multileader draws its leader lines, each behind its arrowhead, its
//!   landing and its text, and an older leader its line, hooked as AutoCAD
//!   hooks it, and its annotation ([`Drawer::mleader`], [`Drawer::leader`]),
//!   as AutoCAD 2026 laid out and exploded made-up leaders. Its text is
//!   multiline text, and each shape and line of text it draws is its
//!   `part` 0, so the checker tells its letters from its lines. A
//!   multileader's block content draws as an insert of its block, placed
//!   where AutoCAD places it, each of the block's objects its part.
//! - The sheet is seen from above: `z` is dropped.
//!
//! Everything here is plain computation. It opens no window and uses no
//! GPU, file system, thread or clock, so it builds for
//! `wasm32-unknown-unknown` and the viewer can run it in the page. A test
//! keeps it that way.

mod clip;
pub(crate) mod color;
pub(crate) mod curves;
pub(crate) mod extra;
pub(crate) mod hatch;
mod layout;
mod linetype;
mod pick;
pub(crate) mod polyline;
pub(crate) mod text;

use serde::{Deserialize, Serialize};

use crate::model::block::{definition_text, Placement};
use crate::model::leader::{arrowhead_shapes, trimmed};
use crate::model::{
    attribute_text, Arrowhead, Block, Clip, Dimension, Insert, LaidContent, Layer, Leader,
    Lettered, MLeader, MLeaderStyle, Object, ObjectColor, ObjectLinetype, ObjectLineweight,
    ObjectPlotStyle, ObjectTransparency, PlotArea, Point3, Polyline, Properties, Sheet, Table,
    TableStyle, CONTINUOUS, LAYER_ZERO, WHITE,
};
use crate::text::placement::SheetFonts;

pub(crate) use clip::{
    clip_polygon, clip_to_convex, inside_outline, inside_viewport, is_convex, outlines_cross,
    retraced_span, triangles, viewport_strips,
};
pub use color::Color;
pub(crate) use hatch::{MOST_DASHES as MOST_HATCH_DASHES, MOST_LINES as MOST_HATCH_LINES};
pub(crate) use pick::inside;
pub use pick::{nearest, object_bounds, outlines, pick, Outline};
pub(crate) use polyline::bulge_of;
pub(crate) use text::{mtext_box, mtext_lines};

/// AutoCAD's default lineweight, which a layer with none of its own plots
/// with: 0.25 mm, AutoCAD's `LWDEFAULT` as installed.
pub const DEFAULT_LINEWEIGHT: f64 = 0.25;

/// What an output's page covers: the paper its sheet declares, or, when it
/// declares none, the box round everything it draws. Zach decided on
/// 2026-11-13 that a plot and a render cover the declared paper, what lies
/// off it cut at its edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PageFrom {
    Paper,
    Extents,
    Window,
}

/// The box an output of `sheet` covers, drawn as `list`, and what it is:
/// the sheet's paper, its lower left corner at the origin, when it declares
/// one, and otherwise `list`'s extents. None when the sheet declares no
/// paper and draws nothing.
pub fn page_of(sheet: &Sheet, list: &DisplayList) -> Option<(Bounds, PageFrom)> {
    if let Some(ps) = sheet.effective_page_setup() {
        let effective_paper = ps.paper.as_ref().or(sheet.paper.as_ref());
        match ps.area {
            Some(PlotArea::Window { min, max }) => {
                return Some((Bounds { min, max }, PageFrom::Window));
            }
            Some(PlotArea::Extents) => {
                return list.extents().map(|e| (e, PageFrom::Extents));
            }
            Some(PlotArea::Layout) | None => {
                if let Some(paper) = effective_paper {
                    return Some((
                        Bounds {
                            min: [0.0, 0.0],
                            max: [paper.width, paper.height],
                        },
                        PageFrom::Paper,
                    ));
                }
                return list.extents().map(|e| (e, PageFrom::Extents));
            }
        }
    }
    match &sheet.paper {
        Some(paper) => Some((
            Bounds {
                min: [0.0, 0.0],
                max: [paper.width, paper.height],
            },
            PageFrom::Paper,
        )),
        None => list.extents().map(|e| (e, PageFrom::Extents)),
    }
}

/// A point in the drawing's own units, seen from above: `[x, y]`.
pub type Point2 = [f64; 2];

/// What a sheet draws: shapes in drawing order, each with the colour and
/// pen it draws with. Coordinates are in the drawing's units; lineweights
/// are millimetres on paper.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DisplayList {
    pub items: Vec<Item>,
    /// Each line of text the items draw, as the characters it reads, laid
    /// along its baseline. A run draws nothing: the items draw the text.
    /// It lets an output keep the text searchable where it draws, as the
    /// PDF does.
    pub text: Vec<TextRun>,
    /// The box round what counts towards the extents but draws nothing of
    /// its own: the boundaries of patterned hatches, whose lines may stop
    /// short of them, and the boxes of inserts' blocks. AutoCAD's extents
    /// take in both.
    pub reach: Option<Bounds>,
    /// The box round each patterned hatch's boundary, which counts towards
    /// the extents though the hatch's lines may stop short of it, with the
    /// sheet's object that draws the hatch: its place in the sheet's
    /// objects, counted from 0. An insert whose block holds a hatch draws it.
    pub boundaries: Vec<(usize, Bounds)>,
    /// The hatches whose pattern needed more lines or dashes than one hatch
    /// draws, and so are not drawn in full.
    pub hatches_cut_short: Vec<HatchCutShort>,
    /// Each hatch's boundary loops, each closed, with the sheet's object
    /// that draws the hatch, as `boundaries` gives its box: what a query's
    /// box selects a hatch by, its edges and the area they fill. Not part
    /// of the list an output reads, so not written with it.
    #[serde(skip)]
    pub hatch_loops: Vec<(usize, Vec<Vec<Point2>>)>,
    /// The band each wide arc segment of a polyline or a donut fills, a
    /// closed contour, with the sheet's object that draws it, wherever it
    /// is drawn: AutoCAD 2026's crossing took a wide arc by a box anywhere
    /// inside its band. Not written.
    #[serde(skip)]
    pub wide_arcs: Vec<(usize, Vec<Point2>)>,
    /// The boundary of each clipped viewport the list draws through, on
    /// the paper: a closed outline, its arcs as chords, which the items
    /// seen through it name under `clip_boundary`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clip_boundaries: Vec<Vec<Point2>>,
    /// Raster images and rasterised PDF underlay pages drawn by `Shape::Image`
    /// items, stored once per unique attachment as canonical base64-encoded
    /// straight-RGBA8 PNG bytes so PNG, PDF and the WebGL2 viewer draw the
    /// exact same pixels (ADR-0011).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<DisplayImage>,
}

/// One resolved raster image or PDF underlay page carried in a [`DisplayList`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DisplayImage {
    pub width: u32,
    pub height: u32,
    /// Canonical straight-RGBA8 PNG bytes encoded as RFC 4648 base64.
    pub png_base64: String,
}

/// A hatch whose pattern needed more lines or dashes than one hatch draws:
/// only the first of them are drawn.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HatchCutShort {
    /// The place in the sheet's objects, counted from 0, of the hatch, or
    /// of the insert whose block holds it.
    pub object: usize,
    /// The block that holds the hatch, when an insert draws it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub block: Option<String>,
    /// The hatch's pattern.
    pub pattern: String,
    /// The hatch's own layer.
    pub layer: String,
    /// Why it was not drawn in full.
    pub why: String,
}

/// One line of text as it reads: its characters, laid along its baseline
/// as the font advances them.
///
/// The line's frame maps the font's own units to drawing units: a point
/// `(u, v)` of the font, `u` along the line in the font's advances and `v`
/// up in heights of its capitals, is at `origin + u * across + v * up`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TextRun {
    /// Which object of the sheet draws it: its place in the sheet's
    /// objects, counted from 0.
    pub object: usize,
    /// When an insert draws it, which object of the insert's block, as for
    /// an [`Item`]. None for an object of the sheet's own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub part: Option<usize>,
    /// When the object at `part` is itself an insert, a block nested in the
    /// insert's: the object that draws it of each block nested in turn, from the
    /// outermost in, counted from 0 in that block's objects. Empty for an
    /// object of the sheet's own, or of the insert's block.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub nested: Vec<usize>,
    /// When a table draws it, the cell whose text it is: its row and its
    /// column, counted from 0 from the top left.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cell: Option<[usize; 2]>,
    /// When it is model space seen through a viewport of the sheet's
    /// layout, that viewport: its place in the sheet's objects, counted
    /// from 0. None for paper space, and on a sheet with no layout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewport: Option<usize>,
    /// The box round what its characters draw, in the line's frame: its
    /// lower left and upper right corners `(u, v)`. None when they draw
    /// nothing, as spaces do.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub drawn: Option<[Point2; 2]>,
    /// Where the first character's pen starts, on the baseline.
    pub origin: Point2,
    /// One unit of the font's advances along the baseline: the text's
    /// height times its width factor, turned with it.
    pub across: Point2,
    /// From the baseline to the top of the capitals: the text's height,
    /// turned with it.
    pub up: Point2,
    /// Each character the line draws, with how far the pen moves along the
    /// baseline after it, in units of `across`.
    pub characters: Vec<(char, f64)>,
}

/// One shape of one object.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Item {
    /// Which object of the sheet draws it: its place in the sheet's
    /// objects, counted from 0.
    pub object: usize,
    /// When an insert draws it, which object of the insert's block: its
    /// place in the block's objects, counted from 0, an attribute's being
    /// its attribute definition's. None for an object of the sheet's own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub part: Option<usize>,
    /// When the object at `part` is itself an insert, a block nested in the
    /// insert's: the object that draws it of each block nested in turn, from the
    /// outermost in, counted from 0 in that block's objects. Empty for an
    /// object of the sheet's own, or of the insert's block.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub nested: Vec<usize>,
    /// When a table draws it, the cell whose text it draws: its row and its
    /// column, counted from 0 from the top left. None for its borders and
    /// for every other object.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cell: Option<[usize; 2]>,
    /// When it is model space seen through a viewport of the sheet's
    /// layout, that viewport: its place in the sheet's objects, counted
    /// from 0. None for paper space, and on a sheet with no layout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewport: Option<usize>,
    /// The box its ink is cut at, in drawing units: the window of the
    /// viewport it shows through. An output draws none of its ink outside
    /// it, a pen's width and round ends among it, as AutoCAD 2026's plot
    /// cuts a viewport's contents at its edge. None for an item drawn
    /// whole.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip: Option<Bounds>,
    /// When the viewport it shows through is clipped to a boundary, which
    /// of the list's `clip_boundaries` its ink is cut at, within `clip`:
    /// its place there, counted from 0. An output draws none of its ink
    /// outside it, as AutoCAD 2026's plot cut a clipped viewport's
    /// contents at its boundary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip_boundary: Option<usize>,
    /// The AutoCAD colour index it draws in.
    pub color: Color,
    /// The 24-bit true colour `[r, g, b]` when the object has a true colour
    /// rather than an AutoCAD colour index (#106).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub true_color: Option<[u8; 3]>,
    /// The resolved named plot style (for STB drawings), when set on the
    /// object or its layer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plot_style: Option<String>,
    /// The resolved transparency percentage (`0` opaque to `90` transparent).
    #[serde(default, skip_serializing_if = "crate::model::page_setup::is_zero_u8")]
    pub transparency: u8,
    pub shape: Shape,
}

/// A shape: lines drawn with a pen, or an area filled.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Shape {
    /// Lines drawn with a pen `lineweight` millimetres wide on paper, with
    /// round ends and corners. Each run is a polyline; a run of one point
    /// is a dot as wide as the pen.
    Stroke {
        lineweight: f64,
        runs: Vec<Vec<Point2>>,
    },
    /// An area filled solid. Each contour is closed, its last point joining
    /// its first.
    Fill {
        rule: FillRule,
        contours: Vec<Vec<Point2>>,
    },
    /// An opaque background mask that hides everything drawn before it, as
    /// AutoCAD's WIPEOUT does: white on paper (PNG, PDF, paper look) and the
    /// canvas background on a dark screen.
    Mask { contours: Vec<Vec<Point2>> },
    /// A raster image or rasterised PDF underlay page placed at `origin` with
    /// full horizontal span `u_axis` and full vertical span `v_axis`.
    Image {
        /// Index into [`DisplayList::images`].
        image: usize,
        /// Lower-left corner in drawing units.
        origin: Point2,
        /// Vector from lower-left to lower-right in drawing units.
        u_axis: Point2,
        /// Vector from lower-left to upper-left in drawing units.
        v_axis: Point2,
        /// Optional polygonal clip boundary in drawing units.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        clip: Option<Vec<Point2>>,
        #[serde(default, skip_serializing_if = "crate::model::media::is_false")]
        clip_inverted: bool,
        #[serde(default = "crate::model::media::default_image_brightness")]
        brightness: u8,
        #[serde(default = "crate::model::media::default_image_contrast")]
        contrast: u8,
        #[serde(default = "crate::model::media::default_image_contrast")]
        contrast_neutral: u8,
        #[serde(default)]
        fade: u8,
        #[serde(default)]
        monochrome: bool,
        #[serde(default = "crate::model::media::default_true")]
        transparent: bool,
    },
}

/// Which points of a fill's contours are inside.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FillRule {
    /// Inside an odd number of contours: a hatch's islands.
    EvenOdd,
    /// Where the contours wind round a point other than zero times: a
    /// TrueType outline.
    NonZero,
}

/// The box around drawn geometry, in drawing units.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Bounds {
    pub min: Point2,
    pub max: Point2,
}

impl Bounds {
    /// The box round `points`; none when there are none.
    pub(crate) fn of(points: impl Iterator<Item = Point2>) -> Option<Bounds> {
        points.fold(None, |bounds: Option<Bounds>, p| {
            Some(match bounds {
                None => Bounds { min: p, max: p },
                Some(b) => Bounds {
                    min: [b.min[0].min(p[0]), b.min[1].min(p[1])],
                    max: [b.max[0].max(p[0]), b.max[1].max(p[1])],
                },
            })
        })
    }

    pub fn width(&self) -> f64 {
        self.max[0] - self.min[0]
    }

    pub fn height(&self) -> f64 {
        self.max[1] - self.min[1]
    }
}

impl Shape {
    /// Outer boundary polygon of an image shape (the clip polygon when clipped
    /// outside, or its four corners).
    pub fn image_outline(
        origin: Point2,
        u_axis: Point2,
        v_axis: Point2,
        clip: Option<&[Point2]>,
        clip_inverted: bool,
    ) -> Vec<Point2> {
        if !clip_inverted {
            if let Some(c) = clip {
                if c.len() >= 3 {
                    return c.to_vec();
                }
            }
        }
        vec![
            origin,
            [origin[0] + u_axis[0], origin[1] + u_axis[1]],
            [
                origin[0] + u_axis[0] + v_axis[0],
                origin[1] + u_axis[1] + v_axis[1],
            ],
            [origin[0] + v_axis[0], origin[1] + v_axis[1]],
        ]
    }

    /// Every point the shape is drawn through.
    pub fn points(&self) -> impl Iterator<Item = Point2> + '_ {
        let owned: Vec<Point2> = match self {
            Shape::Stroke { runs, .. } => runs.iter().flatten().copied().collect(),
            Shape::Fill { contours, .. } | Shape::Mask { contours } => {
                contours.iter().flatten().copied().collect()
            }
            Shape::Image {
                origin,
                u_axis,
                v_axis,
                clip,
                clip_inverted,
                ..
            } => Self::image_outline(*origin, *u_axis, *v_axis, clip.as_deref(), *clip_inverted),
        };
        owned.into_iter()
    }
}

impl Item {
    /// Every point the shape is drawn through.
    pub fn points(&self) -> impl Iterator<Item = Point2> + '_ {
        self.shape.points()
    }
}

impl DisplayList {
    /// The box around everything drawn, as AutoCAD's extents are: the
    /// geometry itself, not the width of its pens. None when nothing draws.
    pub fn extents(&self) -> Option<Bounds> {
        let reach = self.reach.into_iter().flat_map(|b| [b.min, b.max]);
        Bounds::of(self.items.iter().flat_map(Item::points).chain(reach))
    }
}

/// What an output is for, which decides whether a layer that does not
/// plot is drawn: on a screen, a PNG or the viewer, it is, as AutoCAD's
/// screen shows it; on paper, a PDF or a PNG drawn through a plot style to
/// show what prints, it is not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Purpose {
    Screen,
    Plot,
}

/// Whether an object draws, as its layer's states decide.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shown {
    /// It draws.
    Drawn,
    /// It draws nothing and counts towards the extents: a layer that is
    /// off, or one that does not plot, on paper.
    Counted,
    /// It draws nothing and does not count: a frozen layer.
    Hidden,
}

/// How an object draws, resolved from its own properties, its layer's and
/// its insert's.
#[derive(Clone, Copy)]
struct Pen<'a> {
    color: Color,
    /// Optional 24-bit RGB true colour (#106), overriding `color` when set.
    true_color: Option<[u8; 3]>,
    /// The linetype's pattern, as defined; none for a continuous line.
    pattern: Option<&'a [f64]>,
    /// What the pattern's lengths are enlarged by.
    scale: f64,
    /// Millimetres on paper.
    lineweight: f64,
    /// Named plot style for STB drawings.
    plot_style: Option<&'a str>,
    /// Transparency percentage `0..=90`.
    transparency: u8,
}

impl Pen<'_> {
    /// How a `ByBlock` object on the sheet itself draws, outside any
    /// insert: white, continuous, at the default lineweight, as AutoCAD
    /// draws it.
    const OUTSIDE_A_BLOCK: Pen<'static> = Pen {
        color: Color(WHITE),
        true_color: None,
        pattern: None,
        scale: 1.0,
        lineweight: DEFAULT_LINEWEIGHT,
        plot_style: None,
        transparency: 0,
    };

    /// The pattern with its lengths enlarged by the scale.
    fn dashes(&self) -> Option<Vec<f64>> {
        self.pattern
            .map(|pattern| pattern.iter().map(|l| l * self.scale).collect())
    }
}

/// Resolves an [`ObjectColor`] against its layer and enclosing block pens.
fn resolve_color(
    color: ObjectColor,
    by_layer: Pen<'_>,
    by_block: Pen<'_>,
) -> (Color, Option<[u8; 3]>) {
    match color {
        ObjectColor::ByLayer => (by_layer.color, by_layer.true_color),
        ObjectColor::ByBlock => (by_block.color, by_block.true_color),
        ObjectColor::Index(index) => (Color(index), None),
        ObjectColor::Rgb(rgb) => (Color(WHITE), Some(rgb)),
    }
}

/// What one object draws, in its own coordinates.
#[derive(Default)]
struct Drawn {
    shapes: Vec<Shape>,
    /// Shapes with an inline colour override (such as MTEXT `\C<n>;` / `\c<bgr>;` runs, #61, #106).
    colored: Vec<(Color, Option<[u8; 3]>, Shape)>,
    /// The lines of text it draws, as they read.
    runs: Vec<TextRun>,
    /// The points that count towards the extents without drawing: a
    /// patterned hatch's boundary.
    reach: Vec<Point2>,
    /// A hatch's boundary loops, placed on the sheet.
    loops: Vec<Vec<Point2>>,
    /// The bands of its wide arc segments, placed on the sheet.
    arcs: Vec<Vec<Point2>>,
    /// Whether it is a hatch whose pattern was cut short.
    cut_short: bool,
}

/// What leader lines draw with `pen`: each line from its arrow's point,
/// started behind its arrowhead, and the arrowhead itself, as AutoCAD 2026
/// exploded made-up leaders: a closed filled arrowhead filled, a dot
/// filled with its stub behind it, an open arrowhead's lines stroked.
fn leader_lines(
    lines: &[Vec<Point2>],
    arrowhead: Arrowhead,
    size: f64,
    pen: Pen<'_>,
    tolerance: f64,
) -> Drawn {
    let dashes = pen.dashes();
    let pattern = dashes.as_deref();
    let mut runs = Vec::new();
    let mut fills = Vec::new();
    for points in lines {
        if points.len() < 2 {
            continue;
        }
        let line = trimmed(points, arrowhead, size);
        if line.len() >= 2 {
            runs.extend(linetype::along(&line, pattern, false));
        }
        let Some(arrow) = arrowhead_shapes(arrowhead, points[0], points[1], size) else {
            continue;
        };
        for triangle in arrow.fills {
            fills.push(polyline::anticlockwise(triangle));
        }
        if let Some((center, radius)) = arrow.dot {
            fills.push(curves::circle(center, radius, tolerance));
        }
        for line in arrow.lines {
            runs.extend(linetype::along(&line, pattern, false));
        }
    }
    let mut drawn = Drawn::default();
    add_stroke(&mut drawn, pen.lineweight, runs);
    if !fills.is_empty() {
        drawn.shapes.push(Shape::Fill {
            rule: FillRule::NonZero,
            contours: fills,
        });
    }
    drawn
}

/// Adds `runs` to `drawn` as one stroke, when there are any.
fn add_stroke(drawn: &mut Drawn, lineweight: f64, runs: Vec<Vec<Point2>>) {
    if !runs.is_empty() {
        drawn.shapes.push(Shape::Stroke { lineweight, runs });
    }
}

/// Where an insert puts its block's points, by the one placement rule.
/// An insert nested in another's block is placed by its own placement and
/// then by every enclosing insert's, innermost first.
pub(crate) struct Placed(Vec<Placement>);

impl Placed {
    pub(crate) fn of(insert: &Insert, block: &Block) -> Placed {
        Placed(vec![Placement::of(insert, block.base_point)])
    }

    /// An insert of `block` inside the block this places.
    pub(crate) fn within(&self, insert: &Insert, block: &Block) -> Placed {
        let mut chain = vec![Placement::of(insert, block.base_point)];
        chain.extend(self.0.iter().cloned());
        Placed(chain)
    }

    /// How much the chain enlarges what it places.
    pub(crate) fn scale(&self) -> f64 {
        self.0.iter().map(Placement::scale).product()
    }

    fn point(&self, p: Point2) -> Point2 {
        let mut at = Point3::new(p[0], p[1], 0.0);
        for placement in &self.0 {
            at = placement.point(at);
        }
        flat(at)
    }

    /// Where a placed point is in the block's own coordinates.
    pub(crate) fn back(&self, p: Point2) -> Point2 {
        let mut at = p;
        for placement in self.0.iter().rev() {
            at = placement.back(at[0], at[1]);
        }
        at
    }

    fn shape(&self, shape: Shape) -> Shape {
        let place = |lists: Vec<Vec<Point2>>| -> Vec<Vec<Point2>> {
            lists
                .into_iter()
                .map(|list| list.into_iter().map(|p| self.point(p)).collect())
                .collect()
        };
        match shape {
            Shape::Stroke { lineweight, runs } => Shape::Stroke {
                lineweight,
                runs: place(runs),
            },
            Shape::Fill { rule, contours } => Shape::Fill {
                rule,
                contours: place(contours),
            },
            Shape::Mask { contours } => Shape::Mask {
                contours: place(contours),
            },
            Shape::Image {
                image,
                origin,
                u_axis,
                v_axis,
                clip,
                clip_inverted,
                brightness,
                contrast,
                contrast_neutral,
                fade,
                monochrome,
                transparent,
            } => {
                let p0 = self.point(origin);
                let pu = self.point([origin[0] + u_axis[0], origin[1] + u_axis[1]]);
                let pv = self.point([origin[0] + v_axis[0], origin[1] + v_axis[1]]);
                Shape::Image {
                    image,
                    origin: p0,
                    u_axis: [pu[0] - p0[0], pu[1] - p0[1]],
                    v_axis: [pv[0] - p0[0], pv[1] - p0[1]],
                    clip: clip.map(|pts| pts.into_iter().map(|p| self.point(p)).collect()),
                    clip_inverted,
                    brightness,
                    contrast,
                    contrast_neutral,
                    fade,
                    monochrome,
                    transparent,
                }
            }
        }
    }

    /// A line of text placed: its frame moved, scaled and turned.
    fn run(&self, run: TextRun) -> TextRun {
        let origin = self.point(run.origin);
        let vector = |v: Point2| {
            let tip = self.point([run.origin[0] + v[0], run.origin[1] + v[1]]);
            [tip[0] - origin[0], tip[1] - origin[1]]
        };
        TextRun {
            origin,
            across: vector(run.across),
            up: vector(run.up),
            ..run
        }
    }
}

/// What draws a sheet's objects: its layers, linetypes, blocks and fonts.
struct Drawer<'a> {
    sheet: &'a Sheet,
    fonts: &'a SheetFonts,
    most_dashes: usize,
    layer_zero: Layer,
    purpose: Purpose,
    /// What every linetype's dashes are enlarged by besides the sheet's
    /// and the object's own linetype scale: 1, but for model space seen
    /// through a viewport, one over its scale, so its dashes are as long
    /// on the paper as paper space's, as AutoCAD's PSLTSCALE 1 draws them.
    linetype_factor: f64,
    /// The layers frozen where it draws besides those frozen everywhere:
    /// for model space seen through a viewport, the layers frozen in it,
    /// as AutoCAD's VPLAYER freezes them; none elsewhere.
    frozen_here: &'a [String],
    /// Active annotation scale factor (`paper_units / drawing_units`) for
    /// annotative model-space objects.
    annotation_scale: f64,
    /// Whether annotative model-space objects draw even when their supported
    /// scale list does not match `annotation_scale` (`ANNOALLVISIBLE`).
    anno_all_visible: bool,
    /// Optional explicit viewport bounds in model coordinates (for clipping
    /// `xline`/`ray` and sizing `pdsize <= 0` points).
    view_bounds: Option<Bounds>,
    /// Orthographic 3D projection camera (top-down XY plan unless looking
    /// through a viewport with a custom `view_direction`).
    view: crate::geometry::solid3d::OrthoView,
}

impl<'a> Drawer<'a> {
    /// Bounds used to clip infinite `xline` / `ray` entities and compute
    /// relative `PDSIZE <= 0` point marker sizes.
    fn effective_view_bounds(&self) -> Bounds {
        if let Some(b) = self.view_bounds {
            return b;
        }
        if let Some(paper) = &self.sheet.paper {
            return Bounds {
                min: [0.0, 0.0],
                max: [paper.width, paper.height],
            };
        }
        let mut bounds: Option<Bounds> = None;
        let mut include = |p: Point2| {
            bounds = Some(match bounds {
                None => Bounds { min: p, max: p },
                Some(b) => Bounds {
                    min: [b.min[0].min(p[0]), b.min[1].min(p[1])],
                    max: [b.max[0].max(p[0]), b.max[1].max(p[1])],
                },
            });
        };
        for obj in &self.sheet.objects {
            match obj {
                Object::Line(o) => {
                    include(flat(o.from));
                    include(flat(o.to));
                }
                Object::Polyline(o) => {
                    for &p in &o.points {
                        include(flat(p));
                    }
                }
                Object::Arc(o) => {
                    let c = flat(o.center);
                    include([c[0] - o.radius, c[1] - o.radius]);
                    include([c[0] + o.radius, c[1] + o.radius]);
                }
                Object::Circle(o) => {
                    let c = flat(o.center);
                    include([c[0] - o.radius, c[1] - o.radius]);
                    include([c[0] + o.radius, c[1] + o.radius]);
                }
                Object::Ellipse(o) => {
                    let c = flat(o.center);
                    let r = o.major_axis.x.hypot(o.major_axis.y);
                    include([c[0] - r, c[1] - r]);
                    include([c[0] + r, c[1] + r]);
                }
                Object::Spline(o) => {
                    for &p in o.fit_points.iter().chain(&o.control_points) {
                        include(flat(p));
                    }
                }
                Object::Point(o) => include(flat(o.position)),
                Object::MLine(o) => {
                    for &p in &o.points {
                        include(flat(p));
                    }
                }
                Object::Tolerance(o) => include(flat(o.position)),
                Object::CenterMark(o) => {
                    let c = flat(o.center);
                    let r = o.radius + o.effective_extension();
                    include([c[0] - r, c[1] - r]);
                    include([c[0] + r, c[1] + r]);
                }
                Object::CenterLine(o) => {
                    let (a, b) = o.extended_endpoints();
                    include(flat(a));
                    include(flat(b));
                }
                Object::Shape(o) => include(flat(o.position)),
                Object::Text(o) => include(flat(o.position)),
                Object::MText(o) => include(flat(o.position)),
                Object::Insert(o) => include(flat(o.position)),
                Object::Solid(o) => {
                    for &p in &o.corners {
                        include(flat(p));
                    }
                }
                Object::Donut(o) => {
                    let c = flat(o.center);
                    let r = o.outside_diameter * 0.5;
                    include([c[0] - r, c[1] - r]);
                    include([c[0] + r, c[1] + r]);
                }
                Object::Wipeout(o) => {
                    for &p in &o.points {
                        include(flat(p));
                    }
                }
                Object::Solid3D(o) => {
                    let m = crate::geometry::solid3d::solid_metrics(&o.body);
                    for &x in &[m.min[0], m.max[0]] {
                        for &y in &[m.min[1], m.max[1]] {
                            for &z in &[m.min[2], m.max[2]] {
                                include(self.view.project([x, y, z]));
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        if let Some(b) = bounds {
            let pad = b.width().max(b.height()).max(10.0) * 0.1;
            return Bounds {
                min: [b.min[0] - pad, b.min[1] - pad],
                max: [b.max[0] + pad, b.max[1] + pad],
            };
        }
        for obj in &self.sheet.objects {
            let p = match obj {
                Object::XLine(x) => Some(flat(x.through)),
                Object::Ray(r) => Some(flat(r.from)),
                _ => None,
            };
            if let Some(c) = p {
                return Bounds {
                    min: [c[0] - 50.0, c[1] - 50.0],
                    max: [c[0] + 50.0, c[1] + 50.0],
                };
            }
        }
        Bounds {
            min: [-50.0, -50.0],
            max: [50.0, 50.0],
        }
    }
    /// How an object with `properties` on the layer named `layer` draws:
    /// with `by_block` where a property is `ByBlock`, the pen of the insert
    /// that draws it, if any.
    fn pen<'b>(
        &'b self,
        layer: &str,
        properties: &'b Properties,
        by_block: Option<Pen<'b>>,
    ) -> Pen<'b> {
        let by_layer = self.layer_pen(layer);
        let by_block = by_block.unwrap_or(Pen::OUTSIDE_A_BLOCK);
        let (color, true_color) = resolve_color(properties.color, by_layer, by_block);
        let pattern = match &properties.linetype {
            ObjectLinetype::ByLayer => by_layer.pattern,
            ObjectLinetype::ByBlock => by_block.pattern,
            ObjectLinetype::Named(name) => self.pattern(name),
        };
        let lineweight = match properties.lineweight {
            ObjectLineweight::ByLayer => by_layer.lineweight,
            ObjectLineweight::ByBlock => by_block.lineweight,
            ObjectLineweight::Default => DEFAULT_LINEWEIGHT,
            ObjectLineweight::Width(width) => width.millimetres(),
        };
        let plot_style = match &properties.plot_style {
            ObjectPlotStyle::ByLayer => by_layer.plot_style,
            ObjectPlotStyle::ByBlock => by_block.plot_style,
            ObjectPlotStyle::Named(name) => Some(name.as_str()),
        };
        let transparency = match properties.transparency {
            ObjectTransparency::ByLayer => by_layer.transparency,
            ObjectTransparency::ByBlock => by_block.transparency,
            ObjectTransparency::Percent(p) => p,
        };
        Pen {
            color,
            true_color,
            pattern,
            scale: self.sheet.ltscale * properties.linetype_scale * self.linetype_factor,
            lineweight,
            plot_style,
            transparency,
        }
    }

    /// The pattern of the linetype named `name`; none for `Continuous`, or
    /// for a linetype the sheet does not define.
    fn pattern(&self, name: &str) -> Option<&'a [f64]> {
        if name.eq_ignore_ascii_case(CONTINUOUS) {
            return None;
        }
        self.sheet
            .linetypes
            .iter()
            .find(|t| t.name.eq_ignore_ascii_case(name))
            .map(|t| t.pattern.as_slice())
    }

    /// The layer named `name`, layer `0`'s defaults for a layer the sheet
    /// does not define.
    fn layer(&self, name: &str) -> &Layer {
        let sheet = self.sheet;
        sheet
            .layers
            .iter()
            .find(|l| l.name == name)
            .or_else(|| {
                sheet
                    .layers
                    .iter()
                    .find(|l| l.name.eq_ignore_ascii_case(name))
            })
            .unwrap_or(&self.layer_zero)
    }

    /// Whether an object on the layer named `name` draws, as AutoCAD
    /// shows it: nothing of a frozen layer; a layer that is off, or one
    /// that does not plot on paper, counts towards the extents only.
    fn shown(&self, name: &str) -> Shown {
        let layer = self.layer(name);
        if layer.frozen
            || self
                .frozen_here
                .iter()
                .any(|l| l.eq_ignore_ascii_case(name))
        {
            Shown::Hidden
        } else if !layer.on || (self.purpose == Purpose::Plot && !layer.plot) {
            Shown::Counted
        } else {
            Shown::Drawn
        }
    }

    /// How the layer named `name` draws, layer `0`'s defaults for a layer
    /// the sheet does not define.
    fn layer_pen<'b>(&'b self, name: &str) -> Pen<'b> {
        let layer = self.layer(name);
        Pen {
            color: Color(layer.color),
            true_color: None,
            pattern: self.pattern(&layer.linetype),
            scale: 1.0,
            lineweight: layer
                .lineweight
                .map_or(DEFAULT_LINEWEIGHT, |w| w.millimetres()),
            plot_style: layer.plot_style.as_deref(),
            transparency: layer.transparency,
        }
    }

    /// Adds what the sheet's object at `index` draws to `list`.
    fn sheet_object(&self, index: usize, object: &Object, tolerance: f64, list: &mut DisplayList) {
        let in_model = self.sheet.in_model_space(index);
        let is_annotative = in_model && self.sheet.object_is_annotative(object);
        if is_annotative
            && !self.sheet.object_visible_at_scale(
                object,
                self.annotation_scale,
                self.anno_all_visible,
            )
        {
            return;
        }
        let inv = if is_annotative && self.annotation_scale > 0.0 {
            1.0 / self.annotation_scale
        } else {
            1.0
        };
        if let Object::Insert(insert) = object {
            if inv != 1.0 {
                let mut scaled = insert.clone();
                scaled.scale *= inv;
                self.insert(index, &scaled, tolerance, list);
            } else {
                self.insert(index, insert, tolerance, list);
            }
            return;
        }
        if let Object::Table(table) = object {
            self.table(index, table, tolerance, list);
            return;
        }
        if let Object::MLeader(mleader) = object {
            self.mleader(index, mleader, inv, tolerance, list);
            return;
        }
        if let Object::Leader(leader) = object {
            self.leader(index, leader, tolerance, list, true);
            return;
        }
        if let Object::Dimension(dimension) = object {
            self.dimension(index, dimension, inv, tolerance, list);
            return;
        }
        if let Object::MLine(mline) = object {
            extra::draw_mline(
                self,
                index,
                &[],
                mline,
                &mline.layer,
                None,
                tolerance,
                None,
                list,
            );
            return;
        }
        let frame;
        let (layer, properties) = match object {
            Object::Viewport(view) => {
                frame = view.frame_style();
                (frame.0, &frame.1)
            }
            _ => (object.layer(), object.properties()),
        };
        let shown = self.shown(layer);
        if shown == Shown::Hidden {
            return;
        }
        let mut pen = self.pen(layer, properties, None);
        // AutoCAD 2026 plots a rectangular viewport's frame as a hairline.
        // An actual clipping object plots at its own lineweight.
        if matches!(object, Object::Viewport(view) if view.clip.is_none()) {
            pen.lineweight = 0.0;
        }
        let scaled_owned: Option<Object> = if inv != 1.0 {
            match object {
                Object::Text(t) => {
                    let mut s = t.clone();
                    s.height *= inv;
                    Some(Object::Text(s))
                }
                Object::MText(m) => {
                    let mut s = m.clone();
                    s.height *= inv;
                    s.width *= inv;
                    for run in &mut s.runs {
                        if let Some(h) = &mut run.height {
                            *h *= inv;
                        }
                    }
                    Some(Object::MText(s))
                }
                Object::Hatch(h) if !h.is_solid() => {
                    let mut s = h.clone();
                    s.scale *= inv;
                    Some(Object::Hatch(s))
                }
                _ => None,
            }
        } else {
            None
        };
        let target = scaled_owned.as_ref().unwrap_or(object);
        let drawn = self.object(target, pen, tolerance, None);
        // Only a hatch that draws is reported as cut short.
        if drawn.cut_short && shown == Shown::Drawn {
            list.hatches_cut_short
                .push(self.cut_short(index, object, None));
        }
        list.add_shown(shown, index, &[], pen, drawn);
    }

    /// Adds what an insert draws to `list`: its block's objects moved,
    /// scaled and turned, those on layer `0` drawn with the insert's layer,
    /// and each visible attribute as text saying its value, as AutoCAD
    /// plots an insert. The block's attribute definitions themselves draw
    /// nothing on an insert.
    fn insert(&self, index: usize, insert: &Insert, tolerance: f64, list: &mut DisplayList) {
        if let Some(corners) = self.nested(index, &[], insert, None, None, tolerance, list) {
            // AutoCAD's extents take in an insert's block box: the box round
            // the block's objects in its own coordinates, placed whole.
            // Turned, it reaches past what the insert draws.
            list.take_in(corners);
        }
    }

    /// Draws an insert of the sheet's object `index`, and gives the corners
    /// of its block's box, placed on the sheet. `path` is the object that
    /// holds it of the sheet's insert's block and of each block nested in
    /// turn, when it is nested in another insert's block; `outer` is how
    /// that enclosing block is placed, and
    /// `enclosing` that insert's layer and pen, which an object on layer
    /// `0` or `ByBlock` in this block takes in turn, as AutoCAD does.
    #[allow(clippy::too_many_arguments)]
    fn nested(
        &self,
        index: usize,
        path: &[usize],
        insert: &Insert,
        outer: Option<&Placed>,
        enclosing: Option<(&str, Pen<'a>)>,
        tolerance: f64,
        list: &mut DisplayList,
    ) -> Option<[Point2; 4]> {
        let block = self.sheet.block_for_insert(insert)?;
        let block = block.as_ref();
        // An insert on layer `0` in a block takes the enclosing insert's.
        let insert_layer = match (insert.layer.as_str(), enclosing) {
            (LAYER_ZERO, Some((layer, _))) => layer,
            (layer, _) => layer,
        };
        // An insert on a frozen layer draws nothing at all, as in AutoCAD;
        // one on a layer that is off hides only what takes its layer.
        if self.shown(insert_layer) == Shown::Hidden {
            return None;
        }
        let placed = match outer {
            Some(outer) => outer.within(insert, block),
            None => Placed::of(insert, block),
        };
        // What the block's `ByBlock` objects draw with.
        let insert_pen = self.pen(
            insert_layer,
            &insert.properties,
            enclosing.map(|(_, pen)| pen),
        );
        // Curves are made chords in the block's own coordinates, then
        // enlarged: to keep within the tolerance once enlarged, they are
        // made finer.
        let within = tolerance / placed.scale().abs().max(f64::MIN_POSITIVE);
        // The box round the block's objects in its own coordinates.
        let mut own: Option<Bounds> = None;
        for (p, object) in block.objects.iter().enumerate() {
            let here = [path, &[p]].concat();
            if let Object::Insert(inner) = object {
                let corners = self.nested(
                    index,
                    &here,
                    inner,
                    Some(&placed),
                    Some((insert_layer, insert_pen)),
                    tolerance,
                    list,
                );
                if let Some(corners) = corners {
                    let had = own.into_iter().flat_map(|b| [b.min, b.max]);
                    own = Bounds::of(had.chain(corners.map(|c| placed.back(c))));
                }
                continue;
            }
            if matches!(object, Object::AttributeDefinition(_)) {
                continue;
            }
            let layer = match object.layer() {
                LAYER_ZERO => insert_layer,
                layer => layer,
            };
            // What lies on a frozen layer neither draws nor counts towards
            // the block's box.
            let shown = self.shown(layer);
            if shown == Shown::Hidden {
                continue;
            }
            if let Object::MLine(ml) = object {
                let start_len = list.items.len();
                extra::draw_mline(
                    self,
                    index,
                    &here,
                    ml,
                    layer,
                    Some(insert_pen),
                    within,
                    Some(&placed),
                    list,
                );
                let new_pts = list.items[start_len..].iter().flat_map(Item::points);
                let had = own.into_iter().flat_map(|b| [b.min, b.max]);
                own = Bounds::of(had.chain(new_pts.map(|p| placed.back(p))));
                continue;
            }
            let pen = self.pen(layer, object.properties(), Some(insert_pen));
            let drawn = self.object(object, pen, within, Some(&placed));
            if drawn.cut_short && shown == Shown::Drawn {
                let cut = self.cut_short(index, object, Some(&block.name));
                list.hatches_cut_short.push(cut);
            }
            let drawn_points = drawn.shapes.iter().flat_map(Shape::points);
            let points = drawn_points.chain(drawn.reach.iter().copied());
            let had = own.into_iter().flat_map(|b| [b.min, b.max]);
            own = Bounds::of(had.chain(points.map(|p| placed.back(p))));
            list.add_shown(shown, index, &here, pen, drawn);
        }
        for (p, object) in block.objects.iter().enumerate() {
            let Object::AttributeDefinition(definition) = object else {
                continue;
            };
            if definition.invisible {
                continue;
            }
            // Matched by place, since a block may define a tag more than once.
            let value = block
                .attribute_value(insert, p)
                .unwrap_or(definition.default.as_str());
            let scale = outer
                .map_or(1.0, Placed::scale)
                .abs()
                .max(f64::MIN_POSITIVE);
            if definition.multiline {
                let mut mtext = crate::model::attribute_mtext(insert, block, definition, value);
                if definition.layer == LAYER_ZERO {
                    insert_layer.clone_into(&mut mtext.layer);
                }
                let pen = self.pen(&mtext.layer, &mtext.properties, Some(insert_pen));
                let shown = self.shown(&mtext.layer);
                if definition.constant && insert.mirrored {
                    let in_block = crate::text::MText {
                        contents: value.to_owned(),
                        layer: mtext.layer.clone(),
                        ..crate::model::block::definition_mtext(definition)
                    };
                    let drawn = self.object(&Object::MText(in_block), pen, within, Some(&placed));
                    list.add_shown(shown, index, &[path, &[p]].concat(), pen, drawn);
                    continue;
                }
                let lettering =
                    text::draw_mtext(&mtext, self.fonts, pen.lineweight, tolerance / scale);
                let drawn = match outer {
                    Some(outer) => Drawn {
                        shapes: lettering
                            .shapes
                            .into_iter()
                            .map(|s| outer.shape(s))
                            .collect(),
                        colored: lettering
                            .colored
                            .into_iter()
                            .map(|(c, tc, s)| (c, tc, outer.shape(s)))
                            .collect(),
                        runs: lettering.runs.into_iter().map(|r| outer.run(r)).collect(),
                        ..Drawn::default()
                    },
                    None => Drawn {
                        shapes: lettering.shapes,
                        colored: lettering.colored,
                        runs: lettering.runs,
                        ..Drawn::default()
                    },
                };
                list.add_shown(shown, index, &[path, &[p]].concat(), pen, drawn);
                continue;
            }
            // The attribute where the insert puts it: on the sheet, or in
            // the enclosing block, which `outer` then places.
            let mut text = attribute_text(insert, block, definition, value);
            if definition.layer == LAYER_ZERO {
                insert_layer.clone_into(&mut text.layer);
            }
            let pen = self.pen(&text.layer, &text.properties, Some(insert_pen));
            let shown = self.shown(&text.layer);
            // A constant attribute is part of its block, which the insert
            // carries no attribute for, so on a mirrored insert AutoCAD draws
            // it with the block, mirrored: reading backwards and running the
            // other way, where a carried attribute reads forwards.
            if definition.constant && insert.mirrored {
                let in_block = crate::text::Text {
                    contents: value.to_owned(),
                    layer: text.layer.clone(),
                    ..definition_text(definition)
                };
                let drawn = self.object(&Object::Text(in_block), pen, within, Some(&placed));
                list.add_shown(shown, index, &[path, &[p]].concat(), pen, drawn);
                continue;
            }
            let lettering = text::draw_text(&text, self.fonts, pen.lineweight, tolerance / scale);
            let drawn = match outer {
                Some(outer) => Drawn {
                    shapes: lettering
                        .shapes
                        .into_iter()
                        .map(|s| outer.shape(s))
                        .collect(),
                    runs: lettering.runs.into_iter().map(|r| outer.run(r)).collect(),
                    ..Drawn::default()
                },
                None => Drawn {
                    shapes: lettering.shapes,
                    runs: lettering.runs,
                    ..Drawn::default()
                },
            };
            list.add_shown(shown, index, &[path, &[p]].concat(), pen, drawn);
        }
        let b = own?;
        let corners = [b.min, [b.max[0], b.min[1]], b.max, [b.min[0], b.max[1]]];
        Some(corners.map(|c| placed.point(c)))
    }

    /// What one object draws with `pen`, put where `placed` puts it when an
    /// insert draws it. Its path is placed before its linetype is laid out
    /// along it, so that the linetype keeps its own lengths, as AutoCAD
    /// 2026 plotted a made-up probe of inserts scaled and turned; anything
    /// else is drawn and then placed whole. `tolerance` is in the object's
    /// own units. An insert draws nothing here: [`Drawer::insert`] draws it.
    fn object(
        &self,
        object: &Object,
        pen: Pen<'_>,
        tolerance: f64,
        placed: Option<&Placed>,
    ) -> Drawn {
        let dashes = pen.dashes();
        let pattern = dashes.as_deref();
        let path = |points: Vec<Point2>| -> Vec<Point2> {
            match placed {
                Some(placed) => points.into_iter().map(|p| placed.point(p)).collect(),
                None => points,
            }
        };
        let stroke = |runs: Vec<Vec<Point2>>| -> Drawn {
            let shapes = if runs.is_empty() {
                Vec::new()
            } else {
                vec![Shape::Stroke {
                    lineweight: pen.lineweight,
                    runs,
                }]
            };
            Drawn {
                shapes,
                ..Drawn::default()
            }
        };
        let shapes = |shapes: Vec<Shape>| Drawn {
            shapes: match placed {
                Some(placed) => shapes.into_iter().map(|s| placed.shape(s)).collect(),
                None => shapes,
            },
            ..Drawn::default()
        };
        let lettering = |lettering: text::Lettering| Drawn {
            runs: match placed {
                Some(placed) => lettering.runs.into_iter().map(|r| placed.run(r)).collect(),
                None => lettering.runs,
            },
            colored: match placed {
                Some(placed) => lettering
                    .colored
                    .into_iter()
                    .map(|(c, tc, s)| (c, tc, placed.shape(s)))
                    .collect(),
                None => lettering.colored,
            },
            ..shapes(lettering.shapes)
        };
        // A flat polyline: its thin segments stroked, each starting its
        // linetype again, as AutoCAD draws a polyline with PLINEGEN off,
        // and its wide segments filled.
        let flat_polyline = |polyline: &Polyline| -> Drawn {
            let points: Vec<Point2> = polyline.points.iter().map(|&p| flat(p)).collect();
            // Wide dashes are cut in the block's own coordinates and then
            // enlarged with it, so their pattern is shrunk by the insert's
            // scale first, to keep its own lengths, as a thin one does.
            let own = placed.map_or(1.0, Placed::scale);
            let wide_pattern: Option<Vec<f64>> =
                pattern.map(|lengths| lengths.iter().map(|l| l / own).collect());
            let drawn = polyline::draw(
                &points,
                polyline.closed,
                |i| polyline.bulge(i),
                |i| polyline.widths_at(i),
                wide_pattern.as_deref(),
                tolerance,
            );
            let mut runs = Vec::new();
            for segment in drawn.thin {
                runs.extend(linetype::along(&path(segment), pattern, false));
            }
            let mut out = stroke(runs);
            out.arcs = drawn.arcs.into_iter().map(path).collect();
            if !drawn.fills.is_empty() {
                out.shapes.extend(
                    shapes(vec![Shape::Fill {
                        rule: FillRule::NonZero,
                        contours: drawn.fills,
                    }])
                    .shapes,
                );
            }
            out
        };
        match object {
            Object::Line(line) => stroke(linetype::along(
                &path(vec![
                    self.view.project([line.from.x, line.from.y, line.from.z]),
                    self.view.project([line.to.x, line.to.y, line.to.z]),
                ]),
                pattern,
                false,
            )),
            Object::Polyline(polyline) if polyline.is_flat() => flat_polyline(polyline),
            Object::Donut(donut) => flat_polyline(&donut.polyline()),
            Object::RevisionCloud(cloud) => flat_polyline(&cloud.polyline()),
            // A viewport's frame, on the paper: its rectangle, or the
            // boundary it is clipped to.
            Object::Viewport(viewport) => match &viewport.clip {
                None => flat_polyline(&Polyline::through(
                    viewport.frame().to_vec(),
                    true,
                    viewport.layer.clone(),
                )),
                Some(Clip::Polyline { points, bulges, .. }) => flat_polyline(&Polyline {
                    bulges: bulges.clone(),
                    ..Polyline::through(points.clone(), true, viewport.layer.clone())
                }),
                Some(Clip::Circle { center, radius, .. }) => stroke(linetype::along(
                    &path(curves::circle(flat(*center), *radius, tolerance)),
                    pattern,
                    true,
                )),
            },
            Object::Solid(solid) => shapes(vec![Shape::Fill {
                rule: FillRule::NonZero,
                contours: vec![polyline::anticlockwise(
                    solid.corners.iter().map(|&p| flat(p)).collect(),
                )],
            }]),
            Object::Wipeout(wipeout) => {
                let mut out = shapes(vec![Shape::Mask {
                    contours: vec![polyline::anticlockwise(
                        wipeout.points.iter().map(|&p| flat(p)).collect(),
                    )],
                }]);
                let draw_frame = match self.sheet.wipeout_frame {
                    crate::model::WipeoutFrame::Off => false,
                    crate::model::WipeoutFrame::On => true,
                    crate::model::WipeoutFrame::Display => self.purpose == Purpose::Screen,
                };
                if draw_frame {
                    let frame = flat_polyline(&wipeout.boundary_polyline());
                    out.shapes.extend(frame.shapes);
                }
                out
            }
            Object::RasterImage(img) => {
                let media_idx = self.sheet.resolved_media.iter().position(|m| {
                    m.kind == crate::model::MediaKind::Image
                        && m.path == img.path
                        && m.page.is_none()
                });
                let natural_px = media_idx.map(|i| {
                    let m = &self.sheet.resolved_media[i];
                    (m.width_px, m.height_px)
                });
                let (u_axis, v_axis) = img.axes(natural_px);
                let origin = flat(img.position);
                let mut out = Drawn::default();
                let draw_frame = match self.sheet.image_frame {
                    crate::model::WipeoutFrame::Off => false,
                    crate::model::WipeoutFrame::On => true,
                    crate::model::WipeoutFrame::Display => self.purpose == Purpose::Screen,
                };
                if let Some(idx) = media_idx {
                    if img.show {
                        out.shapes.push(Shape::Image {
                            image: idx,
                            origin,
                            u_axis,
                            v_axis,
                            clip: img.clip.clone(),
                            clip_inverted: img.clip_inverted,
                            brightness: img.brightness,
                            contrast: img.contrast,
                            contrast_neutral: crate::model::DEFAULT_IMAGE_CONTRAST,
                            fade: img.fade,
                            monochrome: false,
                            transparent: img.transparent,
                        });
                    }
                } else {
                    // Missing/unresolved image: draw boundary placeholder so
                    // extents and selection reflect where the image sits.
                    let mut ring = img.effective_outline(None);
                    if let Some(&first) = ring.first() {
                        ring.push(first);
                        add_stroke(&mut out, pen.lineweight, vec![ring]);
                    }
                }
                if draw_frame && media_idx.is_some() {
                    let mut ring = img.effective_outline(natural_px);
                    if let Some(&first) = ring.first() {
                        ring.push(first);
                        add_stroke(&mut out, pen.lineweight, vec![ring]);
                    }
                }
                out
            }
            Object::PdfUnderlay(pdf) => {
                let media_idx = if pdf.unloaded {
                    None
                } else {
                    self.sheet.resolved_media.iter().position(|m| {
                        m.kind == crate::model::MediaKind::PdfUnderlay
                            && m.path == pdf.path
                            && m.page.as_deref() == Some(pdf.page.as_str())
                    })
                };
                let page_pt = media_idx.and_then(|i| self.sheet.resolved_media[i].page_pt);
                let (u_axis, v_axis) = pdf.axes(self.sheet.units, page_pt);
                let origin = flat(pdf.position);
                let mut out = Drawn::default();
                let draw_frame = match self.sheet.image_frame {
                    crate::model::WipeoutFrame::Off => false,
                    crate::model::WipeoutFrame::On => true,
                    crate::model::WipeoutFrame::Display => self.purpose == Purpose::Screen,
                };
                if let Some(idx) = media_idx {
                    if pdf.show {
                        out.shapes.push(Shape::Image {
                            image: idx,
                            origin,
                            u_axis,
                            v_axis,
                            clip: pdf.clip.clone(),
                            clip_inverted: pdf.clip_inverted,
                            brightness: crate::model::DEFAULT_IMAGE_BRIGHTNESS,
                            contrast: pdf.contrast,
                            contrast_neutral: crate::model::DEFAULT_PDF_CONTRAST,
                            fade: pdf.fade,
                            monochrome: pdf.monochrome,
                            transparent: true,
                        });
                    }
                } else if !pdf.unloaded {
                    let mut ring = pdf.effective_outline(self.sheet.units, None);
                    if let Some(&first) = ring.first() {
                        ring.push(first);
                        add_stroke(&mut out, pen.lineweight, vec![ring]);
                    }
                }
                if draw_frame && media_idx.is_some() {
                    let mut ring = pdf.effective_outline(self.sheet.units, page_pt);
                    if let Some(&first) = ring.first() {
                        ring.push(first);
                        add_stroke(&mut out, pen.lineweight, vec![ring]);
                    }
                }
                out
            }
            Object::Polyline(polyline) => {
                let mut points = path(
                    polyline
                        .points
                        .iter()
                        .map(|&p| self.view.project([p.x, p.y, p.z]))
                        .collect(),
                );
                if polyline.closed && !points.is_empty() {
                    points.push(points[0]);
                }
                {
                    // AutoCAD draws a 3D polyline continuous, whatever its linetype.
                    stroke(linetype::along(&points, None, false))
                }
            }
            Object::Arc(arc) => stroke(linetype::along(
                &path(curves::arc(
                    flat(arc.center),
                    arc.radius,
                    arc.start_angle,
                    arc.end_angle,
                    tolerance,
                )),
                pattern,
                false,
            )),
            Object::Circle(circle) => stroke(linetype::along(
                &path(curves::circle(
                    flat(circle.center),
                    circle.radius,
                    tolerance,
                )),
                pattern,
                true,
            )),
            Object::Ellipse(ellipse) => stroke(linetype::along(
                &path(curves::ellipse(ellipse, tolerance)),
                pattern,
                ellipse.is_whole(),
            )),
            Object::Spline(spline) => stroke(linetype::along(
                &path(curves::spline(spline, tolerance)),
                pattern,
                false,
            )),
            Object::Hatch(h) => {
                // A hatch's pattern is enlarged and turned with the insert.
                let drawn = hatch::draw(h, pen.lineweight, tolerance, self.most_dashes);
                Drawn {
                    reach: path(drawn.boundary),
                    loops: drawn.loops.into_iter().map(path).collect(),
                    cut_short: drawn.cut_short,
                    ..shapes(drawn.shapes)
                }
            }
            Object::Text(t) => lettering(text::draw_text(t, self.fonts, pen.lineweight, tolerance)),
            Object::MText(t) => {
                lettering(text::draw_mtext(t, self.fonts, pen.lineweight, tolerance))
            }
            // An attribute definition outside a block shows its tag, as
            // AutoCAD shows it.
            Object::AttributeDefinition(d) => {
                if d.multiline {
                    lettering(text::draw_mtext(
                        &crate::model::block::definition_mtext(d),
                        self.fonts,
                        pen.lineweight,
                        tolerance,
                    ))
                } else {
                    lettering(text::draw_text(
                        &definition_text(d),
                        self.fonts,
                        pen.lineweight,
                        tolerance,
                    ))
                }
            }
            Object::Point(pt) => {
                let vh = self.effective_view_bounds().height();
                extra::draw_point(
                    pt,
                    self.sheet.pdmode,
                    self.sheet.pdsize,
                    vh,
                    pen,
                    tolerance,
                    placed,
                )
            }
            Object::XLine(xl) => extra::draw_xline(xl, self.effective_view_bounds(), pen, placed),
            Object::Ray(ray) => extra::draw_ray(ray, self.effective_view_bounds(), pen, placed),
            Object::Tolerance(tol) => extra::draw_tolerance(self, tol, pen, tolerance, placed),
            Object::CenterMark(cm) => extra::draw_center_mark(cm, pen, placed),
            Object::CenterLine(cl) => extra::draw_center_line(cl, pen, placed),
            Object::Shape(sh) => extra::draw_shape(self, sh, pen, placed),
            Object::Solid3D(solid) => {
                let strokes =
                    crate::geometry::solid3d::wireframe_strokes_2d(&solid.body, &self.view);
                let mut runs = Vec::new();
                for seg in strokes {
                    runs.extend(linetype::along(&path(seg), pattern, false));
                }
                stroke(runs)
            }
            // An insert, a table, a leader and a multiline draw nothing here:
            // their own methods of [`Drawer`] draw them.
            Object::Insert(_)
            | Object::Table(_)
            | Object::MLeader(_)
            | Object::Leader(_)
            | Object::Dimension(_)
            | Object::MLine(_) => Drawn::default(),
        }
    }

    /// Adds what a multileader draws to `list`, laid out with its style:
    /// its leader lines, each behind its arrowhead, and its landing, in the
    /// style's leader pen, `ByBlock` taking the multileader's own; and its
    /// text, in the multileader's own pen, as its `part` 0, or its block,
    /// as an insert of the block on the multileader's layer and in its pen
    /// draws it, each of the block's objects its part.
    fn mleader(
        &self,
        index: usize,
        mleader: &MLeader,
        inv: f64,
        tolerance: f64,
        list: &mut DisplayList,
    ) {
        let shown = self.shown(&mleader.layer);
        if shown == Shown::Hidden {
            return;
        }
        let pen = self.pen(&mleader.layer, &mleader.properties, None);
        let style = self
            .sheet
            .mleader_style(&mleader.mleader_style)
            .unwrap_or_else(|| MLeaderStyle::standard(self.sheet.units));
        let scaled = (inv != 1.0).then(|| mleader.scaled_for_annotation(&style, inv));
        let (effective_mleader, effective_style) = match &scaled {
            Some((m, s)) => (m, s),
            None => (mleader, &style),
        };
        let laid = effective_mleader.laid_out(
            effective_style,
            &|t| text::mtext_box(t, self.fonts),
            &self.sheet.blocks,
        );
        let by_layer = self.layer_pen(&mleader.layer);
        let (leader_color, leader_true_color) = resolve_color(style.leader_color, by_layer, pen);
        let line_pen = Pen {
            color: leader_color,
            true_color: leader_true_color,
            lineweight: match style.leader_lineweight {
                ObjectLineweight::ByBlock => pen.lineweight,
                ObjectLineweight::ByLayer => by_layer.lineweight,
                ObjectLineweight::Default => DEFAULT_LINEWEIGHT,
                ObjectLineweight::Width(w) => w.millimetres(),
            },
            ..pen
        };
        let lines: Vec<Vec<Point2>> = laid
            .lines
            .iter()
            .map(|points| points.iter().map(|&p| flat(p)).collect())
            .collect();
        let mut drawn = leader_lines(&lines, laid.arrowhead, laid.arrow_size, line_pen, tolerance);
        if laid.landing > 0.0 {
            let landing = [flat(laid.connection), flat(laid.landing_end())];
            let dashes = line_pen.dashes();
            let runs = linetype::along(&landing, dashes.as_deref(), false);
            add_stroke(&mut drawn, line_pen.lineweight, runs);
        }
        list.add_shown(shown, index, &[], line_pen, drawn);
        match &laid.content {
            LaidContent::Text { text, .. } => {
                let lettering = text::draw_mtext(text, self.fonts, pen.lineweight, tolerance);
                let drawn = Drawn {
                    shapes: lettering.shapes,
                    colored: lettering.colored,
                    runs: lettering.runs,
                    ..Drawn::default()
                };
                list.add_shown(shown, index, &[0], pen, drawn);
            }
            // Block content draws as an insert of its block draws, each
            // of the block's objects as its part, as an insert's are.
            LaidContent::Block { insert, .. } => {
                self.nested(index, &[], insert, None, None, tolerance, list);
            }
        }
    }

    /// Adds what an older leader draws to `list`: its line behind its
    /// arrowhead, hooked as AutoCAD hooks it, in its own pen, and its
    /// annotation, as its `part` 0.
    fn leader(
        &self,
        index: usize,
        leader: &Leader,
        tolerance: f64,
        list: &mut DisplayList,
        with_annotation: bool,
    ) {
        let shown = self.shown(&leader.layer);
        if shown == Shown::Hidden {
            return;
        }
        let pen = self.pen(&leader.layer, &leader.properties, None);
        let path: Vec<Point2> = leader.path().iter().map(|&p| flat(p)).collect();
        let drawn = leader_lines(&[path], leader.arrowhead, leader.arrow_size, pen, tolerance);
        list.add_shown(shown, index, &[], pen, drawn);
        if !with_annotation {
            return;
        }
        if let Some(annotation) = leader.annotation_text() {
            let lettering = text::draw_mtext(&annotation, self.fonts, pen.lineweight, tolerance);
            let drawn = Drawn {
                shapes: lettering.shapes,
                colored: lettering.colored,
                runs: lettering.runs,
                ..Drawn::default()
            };
            list.add_shown(shown, index, &[0], pen, drawn);
        }
    }

    /// Adds what a dimension draws to `list`, laid out with its style as
    /// AutoCAD lays out its block: its extension lines, dimension line and
    /// arrowheads, and its text, as its `part` 0. They draw as an insert's
    /// objects on layer `0` draw, which is how AutoCAD writes them: the
    /// lines `ByBlock` in colour and lineweight and `ByLayer` in linetype,
    /// so in the dimension's own colour and lineweight and its layer's
    /// linetype; the text `ByBlock` in colour and `ByLayer` in lineweight.
    fn dimension(
        &self,
        index: usize,
        dimension: &Dimension,
        inv: f64,
        tolerance: f64,
        list: &mut DisplayList,
    ) {
        let shown = self.shown(&dimension.layer);
        if shown == Shown::Hidden {
            return;
        }
        let Some(mut style) = self.sheet.dimension_style(&dimension.dimension_style) else {
            return;
        };
        if inv != 1.0 {
            style.scale *= inv;
        }
        let own = self.pen(&dimension.layer, &dimension.properties, None);
        let block = |lineweight: ObjectLineweight| Properties {
            color: ObjectColor::ByBlock,
            linetype: ObjectLinetype::ByLayer,
            lineweight,
            linetype_scale: 1.0,
            plot_style: ObjectPlotStyle::ByBlock,
            transparency: ObjectTransparency::ByBlock,
        };
        let line_props = block(ObjectLineweight::ByBlock);
        let text_props = block(ObjectLineweight::ByLayer);
        let line_pen = self.pen(&dimension.layer, &line_props, Some(own));
        let text_pen = self.pen(&dimension.layer, &text_props, Some(own));
        let laid = dimension.laid_out(&style, self.sheet.units, &|t| {
            text::mtext_box(t, self.fonts)
        });
        let dashes = line_pen.dashes();
        let mut runs = Vec::new();
        for [a, b] in laid.lines() {
            runs.extend(linetype::along(
                &[flat(a), flat(b)],
                dashes.as_deref(),
                false,
            ));
        }
        for (center, radius, start, end) in laid.arcs() {
            runs.extend(linetype::along(
                &curves::arc(flat(center), radius, start, end, tolerance),
                dashes.as_deref(),
                false,
            ));
        }
        let mut fills = Vec::new();
        for (tip, base) in laid.arrows() {
            let Some(arrow) =
                arrowhead_shapes(laid.arrowhead, flat(tip), flat(base), laid.arrow_size)
            else {
                continue;
            };
            for triangle in arrow.fills {
                fills.push(polyline::anticlockwise(triangle));
            }
            if let Some((center, radius)) = arrow.dot {
                fills.push(curves::circle(center, radius, tolerance));
            }
            for line in arrow.lines {
                runs.extend(linetype::along(&line, None, false));
            }
        }
        let mut drawn = Drawn::default();
        add_stroke(&mut drawn, line_pen.lineweight, runs);
        if !fills.is_empty() {
            drawn.shapes.push(Shape::Fill {
                rule: FillRule::NonZero,
                contours: fills,
            });
        }
        list.add_shown(shown, index, &[], line_pen, drawn);
        let mut drawn = Drawn::default();
        if laid.lettering.is_empty() {
            let lettering =
                text::draw_mtext(&laid.text, self.fonts, text_pen.lineweight, tolerance);
            drawn.shapes = lettering.shapes;
            drawn.colored = lettering.colored;
            drawn.runs = lettering.runs;
        } else {
            // A stacked fraction draws as AutoCAD draws its MTEXT exploded:
            // a line of text for each piece, and its bar or slash.
            let width_factor = self.fonts.style(&laid.text.style).1;
            let mut bars = Vec::new();
            for piece in &laid.lettering {
                match piece {
                    Lettered::Text { contents, start } => {
                        let line = crate::text::Text {
                            contents: contents.clone(),
                            position: *start,
                            height: laid.text.height,
                            style: laid.text.style.clone(),
                            width_factor,
                            rotation: laid.text.rotation,
                            justify: crate::text::Justify::Left,
                            underline: false,
                            overline: false,
                            layer: laid.text.layer.clone(),
                            field: None,
                            annotative: false,
                            annotation_scales: Vec::new(),
                            properties: laid.text.properties.clone(),
                        };
                        let lettering =
                            text::draw_text(&line, self.fonts, text_pen.lineweight, tolerance);
                        drawn.shapes.extend(lettering.shapes);
                        drawn.runs.extend(lettering.runs);
                    }
                    Lettered::Line([a, b]) => bars.push(vec![flat(*a), flat(*b)]),
                }
            }
            add_stroke(&mut drawn, text_pen.lineweight, bars);
        }
        list.add_shown(shown, index, &[0], text_pen, drawn);
    }

    /// Adds what a table draws to `list`, as AutoCAD 2026 laid out
    /// made-up tables: its borders, every row's boundary and every
    /// column's but inside a merged cell, in the table style's border pen,
    /// `ByBlock` taking the table's own; and each cell's text as multiline
    /// text in the cell's margins, in the table's own colour and its
    /// layer's lineweight, as AutoCAD 2026 wrote a table's texts laying it
    /// out: `ByBlock` in colour, `ByLayer` in lineweight, on the table's
    /// layer. Each shape and line of text a cell's text draws says which
    /// cell it is.
    fn table(&self, index: usize, table: &Table, tolerance: f64, list: &mut DisplayList) {
        let shown = self.shown(&table.layer);
        if shown == Shown::Hidden {
            return;
        }
        let pen = self.pen(&table.layer, &table.properties, None);
        let style = self
            .sheet
            .table_style(&table.table_style)
            .unwrap_or_else(|| TableStyle::standard(self.sheet.units));
        let by_layer = self.layer_pen(&table.layer);
        let (border_color, border_true_color) = resolve_color(style.border_color, by_layer, pen);
        let border = Pen {
            color: border_color,
            true_color: border_true_color,
            lineweight: match style.border_lineweight {
                ObjectLineweight::ByBlock => pen.lineweight,
                ObjectLineweight::ByLayer => by_layer.lineweight,
                ObjectLineweight::Default => DEFAULT_LINEWEIGHT,
                ObjectLineweight::Width(w) => w.millimetres(),
            },
            ..pen
        };
        let dashes = border.dashes();
        let mut runs = Vec::new();
        for [from, to] in table.borders() {
            runs.extend(linetype::along(&[from, to], dashes.as_deref(), false));
        }
        let lines = if runs.is_empty() {
            Vec::new()
        } else {
            vec![Shape::Stroke {
                lineweight: border.lineweight,
                runs,
            }]
        };
        list.add_shown(
            shown,
            index,
            &[],
            border,
            Drawn {
                shapes: lines,
                ..Drawn::default()
            },
        );
        for cell in table.laid_out(&style) {
            let Some(text) = &cell.text else {
                continue;
            };
            let lettering = text::draw_mtext(text, self.fonts, by_layer.lineweight, tolerance);
            let drawn = Drawn {
                shapes: lettering.shapes,
                colored: lettering.colored,
                runs: lettering.runs,
                ..Drawn::default()
            };
            list.add_cell(shown, index, cell.at, pen, drawn);
        }
    }

    /// The record of a hatch cut short: the sheet's object at `index`, or
    /// one of the objects of `block`, which that object inserts.
    fn cut_short(&self, index: usize, object: &Object, block: Option<&str>) -> HatchCutShort {
        let pattern = match object {
            Object::Hatch(h) => h.pattern.name.clone(),
            _ => String::new(),
        };
        HatchCutShort {
            object: index,
            block: block.map(str::to_owned),
            pattern,
            layer: object.layer().to_owned(),
            why: format!(
                "its pattern needs more than the {MOST_HATCH_LINES} lines or {} dashes one \
                 hatch draws; only the first are drawn",
                self.most_dashes
            ),
        }
    }
}

/// An item's `part` and `nested` from the path to the object that draws
/// it: the object of the insert's block, then of each block nested in turn.
fn split_path(path: &[usize]) -> (Option<usize>, Vec<usize>) {
    match path.split_first() {
        Some((&part, nested)) => (Some(part), nested.to_vec()),
        None => (None, Vec::new()),
    }
}

impl DisplayList {
    /// Adds what an object drew, as its layer's states decide: drawn, its
    /// points taken into the extents only, or nothing.
    fn add_shown(
        &mut self,
        shown: Shown,
        index: usize,
        path: &[usize],
        pen: Pen<'_>,
        drawn: Drawn,
    ) {
        match shown {
            Shown::Drawn => {
                if !drawn.loops.is_empty() {
                    self.hatch_loops.push((index, drawn.loops));
                }
                self.wide_arcs
                    .extend(drawn.arcs.into_iter().map(|c| (index, c)));
                self.add(index, path, pen, drawn.shapes, drawn.reach);
                for (color, true_color, shape) in drawn.colored {
                    self.add(
                        index,
                        path,
                        Pen {
                            color,
                            true_color,
                            ..pen
                        },
                        vec![shape],
                        Vec::new(),
                    );
                }
                self.add_text(index, path, drawn.runs);
            }
            Shown::Counted => {
                let points: Vec<Point2> = drawn
                    .shapes
                    .iter()
                    .chain(drawn.colored.iter().map(|(_, _, s)| s))
                    .flat_map(Shape::points)
                    .collect();
                self.take_in(points);
                self.take_in(drawn.reach);
            }
            Shown::Hidden => {}
        }
    }

    /// Adds what the sheet's object at `index` draws with `pen`: the
    /// object of its block at `path`, when it is an insert, as
    /// [`DisplayList::add_shown`] takes it. `reach` is a
    /// patterned hatch's boundary, which draws nothing of its own.
    fn add(
        &mut self,
        index: usize,
        path: &[usize],
        pen: Pen<'_>,
        shapes: Vec<Shape>,
        reach: Vec<Point2>,
    ) {
        if let Some(boundary) = Bounds::of(reach.iter().copied()) {
            self.boundaries.push((index, boundary));
        }
        self.take_in(reach);
        let (part, nested) = split_path(path);
        let plot_style = pen.plot_style.map(str::to_owned);
        self.items.extend(shapes.into_iter().map(|shape| Item {
            object: index,
            part,
            nested: nested.clone(),
            cell: None,
            viewport: None,
            clip: None,
            clip_boundary: None,
            color: pen.color,
            true_color: pen.true_color,
            plot_style: plot_style.clone(),
            transparency: pen.transparency,
            shape,
        }));
    }

    /// Adds the lines of text the sheet's object at `index` draws, as they
    /// read: the object of its block at `path`, when it is an insert.
    fn add_text(&mut self, index: usize, path: &[usize], runs: Vec<TextRun>) {
        let (part, nested) = split_path(path);
        self.text.extend(runs.into_iter().map(|run| TextRun {
            object: index,
            part,
            nested: nested.clone(),
            ..run
        }));
    }

    /// Adds what the text of the cell `cell` of the table at `index`
    /// draws, as its layer's states decide, each shape and line of text
    /// marked with the cell.
    fn add_cell(
        &mut self,
        shown: Shown,
        index: usize,
        cell: [usize; 2],
        pen: Pen<'_>,
        drawn: Drawn,
    ) {
        match shown {
            Shown::Drawn => {
                let plot_style = pen.plot_style.map(str::to_owned);
                self.items
                    .extend(drawn.shapes.into_iter().map(|shape| Item {
                        object: index,
                        part: None,
                        nested: Vec::new(),
                        cell: Some(cell),
                        viewport: None,
                        clip: None,
                        clip_boundary: None,
                        color: pen.color,
                        true_color: pen.true_color,
                        plot_style: plot_style.clone(),
                        transparency: pen.transparency,
                        shape,
                    }));
                self.items
                    .extend(
                        drawn
                            .colored
                            .into_iter()
                            .map(|(color, true_color, shape)| Item {
                                object: index,
                                part: None,
                                nested: Vec::new(),
                                cell: Some(cell),
                                viewport: None,
                                clip: None,
                                clip_boundary: None,
                                color,
                                true_color,
                                plot_style: plot_style.clone(),
                                transparency: pen.transparency,
                                shape,
                            }),
                    );
                self.text.extend(drawn.runs.into_iter().map(|run| TextRun {
                    object: index,
                    cell: Some(cell),
                    ..run
                }));
            }
            Shown::Counted => {
                let points: Vec<Point2> = drawn.shapes.iter().flat_map(Shape::points).collect();
                self.take_in(points);
            }
            Shown::Hidden => {}
        }
    }

    /// Takes `points` into the extents without drawing them.
    fn take_in(&mut self, points: impl IntoIterator<Item = Point2>) {
        let mut points = points.into_iter().peekable();
        if points.peek().is_some() {
            let had = self.reach.into_iter().flat_map(|b| [b.min, b.max]);
            self.reach = Bounds::of(had.chain(points));
        }
    }
}

/// Draws a sheet: every object, in drawing order, as AutoCAD plots it.
/// Curves are drawn as chords that stray at most `tolerance` drawing units
/// from them; text is drawn in the fonts `fonts` holds; each hatch draws
/// at most `most_dashes` dashes, [`MOST_HATCH_DASHES`] but in tests.
pub fn draw_sheet(
    sheet: &Sheet,
    fonts: &SheetFonts,
    tolerance: f64,
    most_dashes: usize,
) -> DisplayList {
    draw_sheet_for(sheet, fonts, tolerance, most_dashes, Purpose::Screen)
}

/// Draws a sheet as [`draw_sheet`] does, for `purpose`: on paper, a layer
/// that does not plot is left out, its objects counted towards the
/// extents.
pub(crate) fn draw_sheet_for(
    sheet: &Sheet,
    fonts: &SheetFonts,
    tolerance: f64,
    most_dashes: usize,
    purpose: Purpose,
) -> DisplayList {
    let tolerance = if tolerance > 0.0 { tolerance } else { 1e-3 };
    let is_layout = sheet.layout.is_some();
    let drawer = Drawer {
        sheet,
        fonts,
        most_dashes,
        layer_zero: Layer::new(LAYER_ZERO),
        purpose,
        linetype_factor: 1.0,
        frozen_here: &[],
        annotation_scale: if is_layout {
            1.0
        } else {
            sheet.active_annotation_scale().factor()
        },
        anno_all_visible: if is_layout {
            true
        } else {
            sheet.anno_all_visible.unwrap_or(true)
        },
        view_bounds: None,
        view: crate::geometry::solid3d::OrthoView::TOP,
    };
    let mut list = DisplayList::default();
    populate_images(sheet, &mut list);
    if is_layout {
        // A sheet drawn in a layout prints its layout.
        layout::draw(&drawer, tolerance, &mut list);
        return list;
    }
    for (index, object) in sheet.objects.iter().enumerate() {
        drawer.sheet_object(index, object, tolerance, &mut list);
    }
    list
}

fn populate_images(sheet: &Sheet, list: &mut DisplayList) {
    if sheet.resolved_media.is_empty() {
        return;
    }
    list.images = sheet
        .resolved_media
        .iter()
        .map(|m| DisplayImage {
            width: m.width_px,
            height: m.height_px,
            png_base64: crate::media::encode_base64(&m.png_bytes),
        })
        .collect();
}

/// Draws each of a sheet's objects in its own coordinates, as
/// [`draw_sheet`] draws a sheet with no layout: model space's at full
/// size, and, on a sheet drawn in a layout, paper space's at the paper's
/// size, each a viewport's frame among them, over one another. A query
/// selects a sheet's objects by where they are in their own space.
pub(crate) fn draw_objects(
    sheet: &Sheet,
    fonts: &SheetFonts,
    tolerance: f64,
    most_dashes: usize,
    included: &[bool],
) -> DisplayList {
    let tolerance = if tolerance > 0.0 { tolerance } else { 1e-3 };
    let drawer = Drawer {
        sheet,
        fonts,
        most_dashes,
        layer_zero: Layer::new(LAYER_ZERO),
        purpose: Purpose::Screen,
        linetype_factor: 1.0,
        frozen_here: &[],
        annotation_scale: sheet.active_annotation_scale().factor(),
        anno_all_visible: sheet.layout.is_some() || sheet.anno_all_visible.unwrap_or(true),
        view_bounds: None,
        view: crate::geometry::solid3d::OrthoView::TOP,
    };
    let mut list = DisplayList::default();
    populate_images(sheet, &mut list);
    for (index, object) in sheet.objects.iter().enumerate() {
        if !included.is_empty() {
            if !included[index] {
                continue;
            }
            // A selection takes an older leader's line, hook and arrow.
            // Its annotation is a separate MTEXT in AutoCAD, so even its
            // font measurements must be left out.
            if let Object::Leader(leader) = object {
                drawer.leader(index, leader, tolerance, &mut list, false);
                continue;
            }
        }
        drawer.sheet_object(index, object, tolerance, &mut list);
    }
    list
}

/// A point seen from above.
fn flat(p: crate::model::Point3) -> Point2 {
    [p.x, p.y]
}

#[cfg(test)]
mod tests;
