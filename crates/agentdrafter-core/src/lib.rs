//! AgentDrafter's core: the library that knows drawings.
//!
//! Every interface is a thin layer over the entry points here: the command
//! line, the HTTP API and the MCP server now, and the Python library later.
//! The entry points take and return plain data, so an operation behaves the
//! same through each interface and none of them holds drawing logic
//! (ADR-0007).
//!
//! - [`commands`] is the registry every interface takes its commands from:
//!   each command's name, what it does, the JSON Schema of its input and
//!   how the core carries it out, so that a command added here reaches
//!   every interface at once.
//! - [`build`] turns a sheet description into a DWG in the 2018 format, and
//!   [`build_set`] builds every sheet of a drawing set, each a template
//!   plus one row of data.
//! - [`read_sheet_description`] reads a sheet description's file, with the
//!   block library it names, into a [`Sheet`]; [`parse_sheet_description`]
//!   reads the text of one that names no block library.
//! - [`parse_block_library`] reads a block library into a [`BlockLibrary`].
//! - [`sheet_description_schema`], [`block_library_schema`], [`template_schema`],
//!   [`set_schema`] and [`rows_schema`] state what a sheet description, a
//!   block library, a template and a drawing set's settings and rows may
//!   hold, as JSON Schemas.
//! - [`read_dwg`] reads a DWG's linetypes, layers, text styles, block
//!   definitions and model-space objects.
//! - [`read_original`] reads an original, a DWG someone else drew, whole:
//!   whether the DWG library decoded every record, the records it did not
//!   and the objects the core has no model for, each by kind and handle,
//!   with an ID for every object it reads, and writes its text mirror
//!   beside it.
//! - [`measure_text`] measures how wide a line of text draws in a font.
//! - [`render`] draws a sheet description or a DWG to a PNG, stamped with
//!   every file it was drawn from, and [`check_stale`] says whether any of
//!   them has moved on.
//! - [`display_list`] draws a sheet of a drawing set, a sheet description
//!   or a DWG to its [`DisplayList`], the shapes every output draws from,
//!   as plain data, for the viewer to draw in the page.
//! - [`plot`] draws a sheet description or a DWG to a PDF at its sheet
//!   size, through a CTB plot style, with searchable text, stamped as a PNG
//!   is; [`plot_set`] plots every sheet of a drawing set.
//! - [`query`] asks a drawing set, or one sheet description, what is on its
//!   sheets: objects by ID, name, block, attribute or text, the blocks
//!   inserted, inserts' attributes, a distance and a sheet's extents.
//! - [`change`] applies a change set of typed operations to a drawing set's
//!   working revision, its own files, or reports what it would do in a dry
//!   run; [`operations`] lists the operations with their AutoCAD aliases
//!   and schemas, and [`change_set_schema`] states what a change set holds.
//! - [`journal`] reads a drawing set's journal, the record in its folder of
//!   every change set and failed attempt, and [`undo`] undoes a change set,
//!   with every later one, from it, in a later session as in the same one.
//! - [`accept_with`] issues a drawing set's working revision: every change
//!   set still in place, which can then no longer be undone, recorded in
//!   the journal with the [`Interface`] it came through.
//! - [`check`] re-reads a drawing set's saved files, or one sheet
//!   description, and reports each default check a sheet fails: the exact
//!   paper size, nothing off the sheet, no text overflowing its cell and no
//!   text sitting on other text. A change set's reply carries its report on
//!   the sheets it landed on.
//! - [`import_blocks`] reads a DWG's or a DXF's blocks into a block library
//!   of its own, as AutoCAD's DesignCenter does; a drawing set's library
//!   takes them through a change set's `import_blocks` operation.
//!
//! [`Settings`] say where the machine keeps its fonts and plot styles;
//! [`build`], [`measure_text`], [`render`] and [`plot`] read them from the
//! environment, and [`build_with`], [`measure_text_with`], [`render_with`]
//! and [`plot_with`] take them as given.
//!
//! DWG is read and written through acadrust, behind one seam in the `dwg`
//! module. Every coordinate in the core is 3D. A sheet is drawn by one
//! pipeline, the `draw` module, whose display list every output draws
//! from (ADR-0011).

mod build;
mod change;
mod check;
mod commands;
mod convert;
mod description;
mod display_list;
mod display_snaps;
mod draw;
mod dwg;
mod error;
mod geometry;
mod import;
mod interface;
mod leftovers;
mod looking_at;
mod media;
mod model;
mod original;
mod output;
mod pdf;
mod plot;
mod plot_style;
mod query;
mod raster;
mod render;
mod reply;
mod revise;
mod set;
mod settings;
mod stamp;
mod text;
mod units;
mod warning;
mod xref;

use std::path::Path;

pub use build::{
    build, build_with, build_with_format, build_with_options, BuildReport, BuildRequest,
    DrawingFormat,
};
pub use change::{
    accept_with, AcceptReport, AcceptRequest, CheckFailed, FileIssued, HowChanged, ObjectChanged,
    StampRevision,
};
pub use change::{
    change, change_set_schema, change_with, operation_name, operations, AttributeRemoved,
    AttributeUpdated, ChangeReport, ChangeRequest, Copied, Failure, Fill, Inconsistent,
    OperationInfo, OperationList, OperationOutcome, RowValueSet, SheetChange, SnapResolved,
    TextReplaced, MARK_FILE,
};
pub use change::{
    discard, keep_with, proposals, proposals_with, propose_with, DiscardReport, DiscardRequest,
    KeepReport, KeepRequest, ProposalListed, ProposalsReport, ProposalsRequest, ProposeReport,
    ProposeRequest, ASSISTANT, DRAFTER, PROPOSALS_FOLDER,
};
pub use change::{
    end_guide, guide_with, guides_with, EndGuideReport, EndGuideRequest, GuideChecked, GuideEnded,
    GuideGiven, GuideListed, GuideMark, GuidePoint, GuideReport, GuideRequest, GuidesReport,
    GuidesRequest, PointListed, Setting, SnapNamed, StepGiven, StepListed, GUIDES_FOLDER,
    GUIDE_TOOLS,
};
pub use change::{
    journal, original_journal_file, undo, CommitState, Entry, EntryKind, FileState, FileUndone,
    JournalEntry, JournalReport, JournalRequest, OriginalRevisionMeta, Refusal, RollBack,
    RolledBack, SheetFailed, UndoAction, UndoReport, UndoRequest, UndoState, JOURNAL_FILE,
    KEPT_UNDO_STATES, LOCK_FILE, ORIGINALS_JOURNAL_FOLDER, UNDO_STATES_FOLDER,
};
pub use check::{
    check, check_with, BlockPart, CheckReport, CheckRequest, CheckedObject, Finding, Rule, Sides,
    SkippedCheck, CHECK_TOLERANCE_MM,
};
pub use commands::{
    assistant_commands, commands, find_command, Access, Command, CommandInfo, JsonReply,
};
pub use convert::{
    convert, convert_reply, ConversionLoss, ConversionLossKind, ConvertBatchReport,
    ConvertDrawingOutcome, ConvertDrawingReport, ConvertReport, ConvertRequest, DwgVersion,
};
pub use description::{parse_block_library, parse_sheet_description, read_sheet_description};
pub use display_list::{
    display_list, display_list_with, AttributeValue, Cloud, DisplayListReport, DisplayListRequest,
    ObjectValues, Origin, PartFills, Preview, SheetGroup, SheetObject, TemplateReach, WasDrawn,
    Written, WrittenValue, DISPLAY_LIST_TOLERANCE,
};
pub use display_snaps::DisplaySnap;
pub use draw::{
    nearest, object_bounds, outlines, pick, Bounds, Color, DisplayImage, DisplayList, FillRule,
    Item, Outline, PageFrom, Point2, Shape, TextRun,
};
pub use error::{Error, ErrorCode};
pub use geometry::measure::{Box3, Measures};
pub use geometry::snap::{SnapPoint, Touch};
pub use geometry::{ObjectRef, SnapKind, SnapRef};
pub use import::{
    import_blocks, BlocksImported, ImportBlocksReport, ImportBlocksRequest, ImportNotice,
    ImportNoticeCode, ImportedBlock, NotCarried, SkippedBlock, TablesAdded,
};
pub use interface::Interface;
pub use leftovers::{Leftover, LeftoverKind, SUPERSEDED_FOLDER};
pub use looking_at::{
    look_at, looking_at, looking_at_left_off, LookAtRequest, LookingAtReport, LookingAtRequest,
    LOOKING_AT_FILE, MOST_SELECTED,
};
pub use media::{apply_image_adjustments, decode_base64, decode_png_rgba, encode_base64};
pub use model::{
    attribute_text, Attribute, AttributeDefinition, Block, BlockLibrary, DynamicParameter,
    DynamicParameterKind, DynamicValue, Insert, LookupRow, VisibilityState,
};
pub use model::{
    is_valid_pdmode, CenterLine, CenterMark, MLine, MLineElement, MLineJustification, MLineStyle,
    Point, Ray, ResolvedShape, ShxShape, Tolerance, XLine, STANDARD_MLINE_STYLE,
};
pub use model::{preset_view_direction, BooleanOp, Solid3D, SolidBody, VIEW_DIRECTION_PRESETS};
pub use model::{
    AngularUnit, DecimalSeparator, Dimension, DimensionKind, DimensionPart, DimensionStyle,
    FractionFormat, LaidDimension, Measured, OrdinateAxis, TextPlacement, UnitFormat, DEGREE_SIGN,
    DIAMETER_SIGN, ISO_DIMENSION_STYLE, STANDARD_DIMENSION_STYLE,
};
pub use model::{AnnotationScale, Group, DEFAULT_ANNOTATION_SCALE};
pub use model::{
    Arc, Circle, DecodeReport, Donut, DrawingContents, Ellipse, IdAndName, Layer, Line, Linetype,
    Lineweight, Object, ObjectColor, ObjectLinetype, ObjectLineweight, Point3, Polyline,
    Properties, RecordsOfKind, Sheet, Solid, Spline, BY_BLOCK, BY_LAYER, CONTINUOUS,
    DEFAULT_LINEWEIGHT, LAYER_ZERO,
};
pub use model::{
    Arrowhead, BlockConnection, LaidContent, LaidMLeader, Leader, LeaderAnnotation,
    LeaderAttachment, MLeader, MLeaderBlock, MLeaderContent, MLeaderStyle, MLeaderText, MTextBox,
    STANDARD_MLEADER_STYLE,
};
pub use model::{Cell, Clip, ClipStyle, Layout, Paper, Viewport};
pub use model::{FieldItem, FieldKind, TextField, DEFAULT_FIELD_TEMPLATE, UNEVALUATED_FIELD};
pub use model::{Hatch, HatchEdge, HatchLoop, HatchPattern, HatchPatternLine, SOLID};
pub use model::{
    MediaKind, PdfUnderlay, RasterImage, ResolvedMedia, UnresolvedMedia, DEFAULT_IMAGE_BRIGHTNESS,
    DEFAULT_IMAGE_CONTRAST, DEFAULT_PDF_CONTRAST, MAX_PDF_FADE,
};
pub use model::{
    ObjectPlotStyle, ObjectTransparency, PageSetup, PlotArea, PlotScale, PlotStyleMode,
    MAX_TRANSPARENCY, NORMAL_PLOT_STYLE,
};
pub use model::{
    RevisionCloud, RevisionCloudBoundary, RevisionCloudStyle, MOST_REVCLOUD_ARCS,
    REVCLOUD_APPLICATION, REVCLOUD_BULGE, REVCLOUD_CALLIGRAPHY_WIDTH_FACTOR,
};
pub use model::{RowKind, RowStyle, Table, TableCell, TableStyle, STANDARD_TABLE_STYLE};
pub use model::{UnresolvedXref, Xref, XrefBindMode, XrefKind};
pub use model::{Wipeout, WipeoutFrame};
pub use original::{
    read_original, ReadReport, ReadRequest, HANDLE_ID, MIRROR_EXTENSION, MIRROR_MARK,
};
pub use plot::{
    plot, plot_set, plot_set_with, plot_with, PlotReport, PlotRequest, PlotSetReport,
    PlotSetRequest, PlotStyleUsed, PlottedSheet, SheetSize, BUILT_IN_PLOT_STYLE,
};
pub use plot_style::NotFollowed;
pub use query::{
    query, query_with, AnnotationScaleFound, AnnotativeObjectFound, Answer, AttributeValues,
    BlockInserts, BlockText, End, Extents, FoundObject, GroupFound, GroupMember, InsertAttributes,
    LayerUse, Matching, Measure, MeasuredPoint, ObjectGeometry, PageSetupUsed, Query, QueryReport,
    QueryRequest, Selection, SelectionBox, SheetAnnotationScales, SheetBlocks, SheetExtents,
    SheetGroups, SheetLayers, SheetLayout, SnapObject, SnappedFrom, ViewportFound, WrittenAt,
    EXTENTS_TOLERANCE,
};
pub use render::{render, render_with, DrawnThrough, HatchCutShort, RenderReport, RenderRequest};
pub use reply::Reply;
pub use revise::{
    revise, revise_with, ParentRevision, ReviseRequest, RevisionChangeListFile, RevisionCopy,
    RevisionFile, RevisionOperationOutcome, RevisionReport, RevisionUnexpectedChange,
    RevisionUnexpectedChangeKind, REVISION_CHANGES_EXTENSION,
};
pub use set::{
    build_set, build_set_with, build_set_with_format, build_set_with_options, Notice, NoticeCode,
    SetBuildRequest, SetReport, SheetOutcome, SET_SETTINGS_FILE,
};
pub use settings::SYSTEM_FONTS_VARIABLE;
pub use settings::{system_font_folders, Settings, FONTS_VARIABLE, PLOT_STYLES_VARIABLE};
pub use stamp::{
    check_stale, SourceCheck, SourceKind, SourceStamp, StaleReport, StaleRequest, Stamp,
};
pub use text::fonts::{FontSource, FontSubstitution, FontUsed};
pub use text::measure::{measure_text, measure_text_with, MeasureTextRequest, TextMeasurement};
pub use text::{Attachment, FontKind, Justify, MText, Text, TextStyle, STANDARD};
pub use units::Unit;
pub use warning::{Warning, WarningCode};

/// Reads the linetypes, the layers, the text styles, the block definitions
/// and the model-space objects of the DWG or DXF at `path`.
pub fn read_dwg(path: &Path) -> Result<DrawingContents, Error> {
    dwg::read(path)
}

/// Reads the linetypes, the layers, the text styles, the block definitions
/// and the model-space objects of the DXF (ASCII or binary) at `path`.
pub fn read_dxf(path: &Path) -> Result<DrawingContents, Error> {
    dwg::read(path)
}

/// The sheet description's schema: a JSON Schema (draft 2020-12) of every
/// key a sheet description may hold, with what each means.
pub fn sheet_description_schema() -> serde_json::Value {
    description::schema::sheet_description_schema()
}

/// The block library's schema: a JSON Schema (draft 2020-12) of every key a
/// block library may hold, with what each means.
pub fn block_library_schema() -> serde_json::Value {
    description::schema::block_library_schema()
}

/// The schema of a drawing set's settings, `set.yaml`: a JSON Schema
/// (draft 2020-12) of every key they may hold, with what each means.
pub fn set_schema() -> serde_json::Value {
    description::set_schema()
}

/// The schema of a drawing set's rows: a JSON Schema (draft 2020-12) of
/// every key the rows file may hold, with what each means.
pub fn rows_schema() -> serde_json::Value {
    description::rows_schema()
}

/// The template's schema: a JSON Schema (draft 2020-12) of every key a
/// template may hold, with what each means. It is the sheet description's,
/// with values a template takes from a row.
pub fn template_schema() -> serde_json::Value {
    description::template_schema()
}
