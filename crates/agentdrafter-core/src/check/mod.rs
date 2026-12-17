//! The checker: re-reads a drawing set's saved files, or one sheet
//! description, and reports each check a sheet fails.
//!
//! It is separate from whatever made a change (`docs/plan.md`): it reads
//! the records on disk, as a build reads them, and never another module's
//! records in memory, so whatever made a change never marks its own work. A
//! change set's reply carries its report on the sheets the change set
//! landed on, read back once they were written.
//!
//! The default checks are the ones a reviewer would otherwise catch by eye
//! ([`Rule`]): the exact paper size, nothing off the sheet, no text
//! overflowing its cell, and no text sitting on other text. Each sheet is
//! drawn through the one drawing pipeline (ADR-0011), as `query extents`
//! draws it, so text is measured as its font draws it. A failed check is
//! reported, not refused: it does not stop a change set from landing, and
//! the reviewer can accept a set after a warning that lists them.

mod ink;
mod rules;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::description::{read_sheet_record, ReadFiles, SavedSet, SheetRecord};
use crate::error::{Error, ErrorCode};
use crate::model::{Paper, RecordsOfKind};
use crate::original::{is_drawing_file, kinds_in_words, plural, read_dwg_record};
use crate::query::{Extents, WrittenAt};
use crate::settings::Settings;
use crate::text::fonts::FontSubstitution;
use crate::text::placement::SheetFonts;
use crate::units::Unit;
use crate::warning::Warnings;

/// How far past a limit counts, in millimetres on paper: a sheet is drawn
/// at its paper's size, so a length on it is a length on paper. Within it,
/// a sheet is its paper's size, an object is on the paper, a text is in its
/// cell and two texts do not sit on each other.
pub const CHECK_TOLERANCE_MM: f64 = 0.01;

/// A request to check a drawing set, or one sheet description.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckRequest {
    /// A drawing set's folder, which holds its settings, or one sheet
    /// description.
    pub source: PathBuf,
    /// Only the sheets of these names, in any case. Without them, every
    /// sheet.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sheets: Vec<String>,
}

/// A rule a sheet is checked against.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Rule {
    /// The sheet's extents are its declared paper's size, within the
    /// tolerance. A sheet that declares no paper fails it once, saying so.
    PaperSize,
    /// Each object draws on the paper, whose lower left corner is at the
    /// origin, within the tolerance.
    OffSheet,
    /// Each text and attribute of an insert whose block declares its cell
    /// draws within the cell, placed by the insert, and each table cell's
    /// text keeps inside the cell's margins.
    TextOverflow,
    /// No two texts on a sheet, the text inserts draw among them, have
    /// drawn boxes that overlap by more than the tolerance.
    TextOnText,
    /// No line touches a text's letters as they print, by more than the
    /// tolerance, but the lines of the text's own insert.
    TextOnLine,
}

impl Rule {
    /// The rule's name as the reply writes it, such as `paper_size`.
    pub const fn name(self) -> &'static str {
        match self {
            Rule::PaperSize => "paper_size",
            Rule::OffSheet => "off_sheet",
            Rule::TextOverflow => "text_overflow",
            Rule::TextOnText => "text_on_text",
            Rule::TextOnLine => "text_on_line",
        }
    }
}

/// What the checker found on the sheets it checked.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CheckReport {
    /// The drawing set's folder, sheet description, or DWG checked.
    pub source: String,
    /// The declared unit every length in the report is in; none when a DWG
    /// states no unit the core knows (checked as millimetres).
    pub units: Option<Unit>,
    /// The sheets checked, by name, in the set's order.
    pub sheets: Vec<String>,
    /// What was found, in words.
    pub message: String,
    /// Whether every check passed on every sheet checked.
    pub passed: bool,
    /// How far past a limit counts, in the declared unit:
    /// [`CHECK_TOLERANCE_MM`] on paper.
    pub tolerance: f64,
    /// How many checks failed; 0 when every check passed.
    pub count: usize,
    /// Each failed check, sheet by sheet in the set's order.
    pub findings: Vec<Finding>,
    /// Checks that could not run on a sheet or layout, such as `paper_size`
    /// and `off_sheet` on a model-space original DWG with no declared paper,
    /// or a layout whose page setup cannot be checked at 1:1. Left out when
    /// empty.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub checks_skipped: Vec<SkippedCheck>,
    /// How many objects of a DWG the core has no model for yet, which are
    /// not checked. Left out when 0.
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub objects_not_read: usize,
    /// Those objects of a DWG, by kind, such as `ACAD_PROXY_ENTITY`, with
    /// the handle of each, as `read` names them. Left out when empty.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub not_read: Vec<RecordsOfKind>,
    /// The text styles whose fonts are not in the font folders, and the
    /// look-alike each was measured with: the text checks rest on it.
    pub font_substitutions: Vec<FontSubstitution>,
    /// External references that could not be found or loaded from disk. Left
    /// out when every reference resolved cleanly.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unresolved_xrefs: Vec<crate::model::UnresolvedXref>,
    /// Raster images and PDF underlays that could not be found or decoded
    /// from disk. Left out when every attachment resolved cleanly.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unresolved_media: Vec<crate::model::UnresolvedMedia>,
    /// The drawing set's inconsistent mark, when a change set landed on
    /// some of its sheets and failed on others: the checker reads the
    /// records as they are.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inconsistent: Option<crate::change::Inconsistent>,
    /// Each look-alike with the sheets it stood in on, for the warnings at
    /// the top of the reply; `font_substitutions` lists them for the whole
    /// check.
    #[serde(skip)]
    pub(crate) warnings: Warnings,
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_zero_usize(n: &usize) -> bool {
    *n == 0
}

/// A check rule that could not run on a sheet or layout, and why.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SkippedCheck {
    pub sheet: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layout: Option<String>,
    pub rule: Rule,
    pub reason: String,
}

/// How `paper_size` and `off_sheet` should run on one page being checked.
pub(super) enum PaperCheck {
    /// Check against `paper` placed at `origin` in paper-space drawing units.
    Check(Paper, [f64; 2]),
    /// A sheet description or drawing-set template lacking a `paper` key:
    /// fail `paper_size` once (not skipped).
    MissingYaml,
    /// A DWG sheet or layout whose paper cannot be checked: skip `paper_size`
    /// and `off_sheet` and record `reason` under `checks_skipped`.
    Skipped(String),
}

/// One failed check: the sheet, the rule, the object and what is wrong, in
/// numbers in the declared unit.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Finding {
    pub sheet: String,
    /// On a sheet drawn in a layout, the layout the check was made on:
    /// each layout of a sheet drawn in several is checked on its own paper.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layout: Option<String>,
    /// The unit this finding's lengths are in when it differs from
    /// [`CheckReport::units`] (such as an inch layout in a metric or unitless
    /// DWG). Left out when it matches [`CheckReport::units`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub units: Option<Unit>,
    pub rule: Rule,
    /// What is wrong, in words and numbers.
    pub message: String,
    /// The object that fails the check. None for a check of the whole
    /// sheet: `paper_size`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub object: Option<CheckedObject>,
    /// For `text_on_text`, the text the object sits on: the one drawn
    /// before it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub other: Option<CheckedObject>,
    /// The box round what is drawn: the sheet's extents for `paper_size`,
    /// the object's for `off_sheet`, its hatches' boundaries among it, the
    /// text's in its block's own coordinates for `text_overflow`, and for
    /// `text_on_text` the line's that sits deepest on the other text.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub drawn: Option<Extents>,
    /// For `text_on_text`, the box round what the other text's line draws.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub other_drawn: Option<Extents>,
    /// The paper declared, for `paper_size` and `off_sheet`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paper: Option<Paper>,
    /// For `text_overflow`, the cell, in its block's own coordinates.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cell: Option<Extents>,
    /// For `paper_size`, how much wider and taller the sheet draws than its
    /// paper, `[width, height]`: less than 0 where it is narrower or
    /// shorter.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub off_by: Option<[f64; 2]>,
    /// For `off_sheet` and `text_overflow`, how far what is drawn reaches
    /// past each side of the paper or the cell; 0 on a side it keeps
    /// within. A cell's are in its block's own coordinates.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub past: Option<Sides>,
    /// For `text_on_text`, how far the two drawn boxes overlap: how far one
    /// would move to clear the other.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub overlap: Option<f64>,
    /// For `text_on_line`, a point where the line touches the text's
    /// letters.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<[f64; 2]>,
}

/// How far something reaches past each side of a box.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Sides {
    pub left: f64,
    pub bottom: f64,
    pub right: f64,
    pub top: f64,
}

/// The object a check names: one of the sheet's objects, by its ID and
/// its name, and where it is written; for text an insert draws, which of
/// its block's objects.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CheckedObject {
    /// The object's ID, such as `DEMO-001/heading`.
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The object's type, such as `insert`.
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(flatten)]
    pub written_at: WrittenAt,
    /// When the check is about text an insert draws: which of its block's
    /// objects draws it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub in_block: Option<BlockPart>,
    /// When the check is about a table's cell: its row and its column,
    /// counted from 0 from the top left.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub table_cell: Option<[usize; 2]>,
    /// What the text says, when the check is about text: a text's or an
    /// mtext's contents, an attribute's value, or a table cell's text.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// On a sheet drawn in a layout, the viewport a model-space object is
    /// checked through, by its ID: where it shows on the paper.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub viewport: Option<String>,
}

/// One object of an insert's block, as its block library or DWG defines it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BlockPart {
    pub block: String,
    /// The full path from the sheet's insert to this object, such as
    /// `objects[2].objects[0]`. Omitted for an object of the outer block.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// The block library that defines the block, or the DWG.
    pub file: String,
    /// The object's place in the block definition, such as
    /// `blocks.TITLE_BLOCK.objects[13]`. Absent for a DWG.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    /// The object's handle in the DWG, in hexadecimal. Absent for a block library.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub handle: Option<String>,
    /// The object's type: `attdef` for an attribute, `text` or `mtext`.
    #[serde(rename = "type")]
    pub kind: String,
    /// The attribute's tag, for an attribute.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
}

/// Checks a drawing set or a sheet description, reading fonts from the
/// font folders the environment names ([`Settings::from_env`]). See
/// [`check_with`].
pub fn check(request: &CheckRequest) -> Result<CheckReport, Error> {
    check_with(request, &Settings::from_env())
}

/// Checks a drawing set, or one sheet description, from its saved files,
/// reading fonts from the font folders `settings` names to measure text.
///
/// A sheet that cannot be read stops the check with its error, placed in
/// its file: a report that left a sheet out could say it passed.
pub fn check_with(request: &CheckRequest, settings: &Settings) -> Result<CheckReport, Error> {
    let _fonts = crate::text::fonts::cache_folders();
    check_in(request, settings, None)
}

/// Checks a DWG already in memory (such as a revision DWG just serialized)
/// without reopening the file on disk.
pub(crate) fn check_dwg_bytes(
    source: &Path,
    sheet_name: String,
    bytes: &[u8],
    settings: &Settings,
) -> Result<CheckReport, Error> {
    let loaded = crate::original::read_dwg_record_bytes(source, sheet_name, bytes)?;
    let loaded = Loaded {
        units: loaded.units,
        records: vec![loaded.record],
        objects_not_read: loaded.objects_not_read,
        not_read: loaded.not_read,
        unresolved_xrefs: loaded.unresolved_xrefs,
        unresolved_media: loaded.unresolved_media,
    };
    Ok(check_loaded(source, loaded, settings))
}

/// Checks a drawing set from its files as `files` reads them, such as the
/// records as a change set would write them, for a preview: the checker
/// reads them with its own reader, as it reads the saved files, never the
/// records the change set held. With none, from the saved files.
pub(crate) fn check_in(
    request: &CheckRequest,
    settings: &Settings,
    files: Option<Arc<dyn ReadFiles + Send + Sync>>,
) -> Result<CheckReport, Error> {
    let source = request.source.as_path();
    let loaded = load(source, &request.sheets, files)?;
    Ok(check_loaded(source, loaded, settings))
}

fn check_loaded(source: &Path, loaded: Loaded, settings: &Settings) -> CheckReport {
    let Loaded {
        units,
        records,
        objects_not_read,
        not_read,
        unresolved_xrefs,
        unresolved_media,
    } = loaded;
    let tolerance = Unit::Mm.convert(CHECK_TOLERANCE_MM, units.unwrap_or(Unit::Mm));
    let mut findings = Vec::new();
    let mut checks_skipped = Vec::new();
    let mut substitutions: Vec<FontSubstitution> = Vec::new();
    let mut warnings = Warnings::default();
    for record in &records {
        let fonts = SheetFonts::find(&record.sheet, settings);
        warnings.sheet(&record.name, &fonts.substitutions());
        for substitution in fonts.substitutions() {
            if !substitutions.contains(&substitution) {
                substitutions.push(substitution);
            }
        }
        // Each layout of a sheet drawn in several is checked on its own.
        // Never mutate `sheet.units` (ADR-0011): the drawing pipeline must
        // render model space identically to `plot` and `render`, while
        // `page_unit` sets only paper-space tolerance, pen widths and
        // paper-space finding units.
        for (layout_index, page) in record.sheet.pages().into_iter().enumerate() {
            let paper_check = paper_check_for(record, &page, layout_index);
            let page_unit = page_unit_for(record, &page, layout_index, units);
            let page_tolerance =
                Unit::Mm.convert(CHECK_TOLERANCE_MM, page_unit.unwrap_or(Unit::Mm));
            let (page_findings, page_skipped) = match page {
                std::borrow::Cow::Borrowed(_) => rules::check_sheet(
                    record,
                    &fonts,
                    units,
                    page_unit,
                    page_tolerance,
                    paper_check,
                ),
                std::borrow::Cow::Owned(sheet) => {
                    let on_layout = SheetRecord {
                        sheet,
                        ..record.clone()
                    };
                    rules::check_sheet(
                        &on_layout,
                        &fonts,
                        units,
                        page_unit,
                        page_tolerance,
                        paper_check,
                    )
                }
            };
            findings.extend(page_findings);
            checks_skipped.extend(page_skipped);
        }
    }
    let sheets: Vec<String> = records.iter().map(|r| r.name.clone()).collect();
    for sheet in &sheets {
        warnings.unresolved_xrefs(sheet, &unresolved_xrefs);
        warnings.unresolved_medias(sheet, &unresolved_media);
    }
    let mut report_message = message(&sheets, &findings, &checks_skipped);
    if objects_not_read > 0 {
        report_message.push_str(&format!(
            "; {objects_not_read} object{} the core has no model for not checked: {}",
            plural(objects_not_read),
            kinds_in_words(&not_read)
        ));
    }
    CheckReport {
        source: source.display().to_string(),
        units,
        message: report_message,
        sheets,
        passed: findings.is_empty(),
        tolerance,
        count: findings.len(),
        findings,
        checks_skipped,
        objects_not_read,
        not_read,
        font_substitutions: substitutions,
        unresolved_xrefs,
        unresolved_media,
        inconsistent: if source.is_dir() {
            crate::change::inconsistent(source)
        } else {
            None
        },
        warnings,
    }
}

/// The physical unit of `page`'s paper-space drawing units: for a DWG layout,
/// its checkable paper's unit (from `plot_paper_units`, or the drawing's unit
/// for a cross-unit 1:1 setup such as `1:25.4`), or its `plot_paper_units` even
/// when `check_paper` is `None` (such as an extents-plotted inch layout);
/// otherwise the sheet's declared `units`.
fn page_unit_for(
    record: &SheetRecord,
    page: &crate::model::Sheet,
    layout_index: usize,
    units: Option<Unit>,
) -> Option<Unit> {
    if record.is_dwg() && page.layout.is_some() {
        if let Some(setup) = record.layout_setup(layout_index) {
            if let Some(cp) = &setup.check_paper {
                return Some(cp.unit);
            }
            if let Some(paper_unit) = setup.paper_unit {
                return Some(paper_unit);
            }
        }
    }
    units
}

/// Decides how `paper_size` and `off_sheet` run on `page` (the `layout_index`th
/// layout of `record`, or `0` for model space).
fn paper_check_for(
    record: &SheetRecord,
    page: &crate::model::Sheet,
    layout_index: usize,
) -> PaperCheck {
    if !record.is_dwg() {
        return match &page.paper {
            Some(paper) => PaperCheck::Check(paper.clone(), [0.0, 0.0]),
            None => PaperCheck::MissingYaml,
        };
    }
    if page.layout.is_some() {
        if let Some(setup) = record.layout_setup(layout_index) {
            if let Some(cp) = &setup.check_paper {
                return PaperCheck::Check(cp.paper.clone(), cp.origin);
            }
            if let Some(reason) = &setup.skip_reason {
                return PaperCheck::Skipped(reason.clone());
            }
        }
        return match &page.paper {
            Some(paper) => PaperCheck::Check(paper.clone(), [0.0, 0.0]),
            None => PaperCheck::Skipped("layout declares no checkable paper".to_owned()),
        };
    }
    match &page.paper {
        Some(paper) => PaperCheck::Check(paper.clone(), [0.0, 0.0]),
        None => PaperCheck::Skipped("no paper is declared in this model-space DWG".to_owned()),
    }
}

/// The sheets loaded to check, with their declared unit and any objects of
/// a DWG the core has no model for.
struct Loaded {
    units: Option<Unit>,
    records: Vec<SheetRecord>,
    objects_not_read: usize,
    not_read: Vec<RecordsOfKind>,
    unresolved_xrefs: Vec<crate::model::UnresolvedXref>,
    unresolved_media: Vec<crate::model::UnresolvedMedia>,
}

/// Reads the sheets to check from their saved files, with the declared
/// unit: every sheet of the drawing set whose folder is `source`, the one
/// sheet description `source` is, or the DWG `source` is; or only those
/// `wanted` names, in any case. A sheet that cannot be read stops the check.
fn load(
    source: &Path,
    wanted: &[String],
    files: Option<Arc<dyn ReadFiles + Send + Sync>>,
) -> Result<Loaded, Error> {
    let named = |name: &str| wanted.is_empty() || wanted.iter().any(|w| same_name(w, name));
    let missing = |names: &[&str]| {
        wanted
            .iter()
            .find(|w| !names.iter().any(|name| same_name(w, name)))
            .map(|w| no_such_sheet(w, names))
    };
    if !source.is_dir() {
        if is_drawing_file(source) {
            let loaded = read_dwg_record(source, true)?;
            if let Some(error) = missing(&[loaded.record.name.as_str()]) {
                return Err(error);
            }
            return Ok(Loaded {
                units: loaded.units,
                records: vec![loaded.record],
                objects_not_read: loaded.objects_not_read,
                not_read: loaded.not_read,
                unresolved_xrefs: loaded.unresolved_xrefs,
                unresolved_media: loaded.unresolved_media,
            });
        }
        let mut record = read_sheet_record(source)?;
        if let Some(error) = missing(&[record.name.as_str()]) {
            return Err(error);
        }
        let unresolved_xrefs =
            crate::xref::resolve_sheet_xrefs(&mut record.sheet, source).unresolved;
        let unresolved_media =
            crate::media::resolve_sheet_media_for_host(&mut record.sheet, source).unresolved;
        return Ok(Loaded {
            units: Some(record.sheet.units),
            records: vec![record],
            objects_not_read: 0,
            not_read: Vec::new(),
            unresolved_xrefs,
            unresolved_media,
        });
    }
    let set = match files {
        Some(files) => SavedSet::read_from(source, files)?,
        None => SavedSet::read(source)?,
    };
    if let Some(error) = missing(&set.names()) {
        return Err(error);
    }
    let mut unresolved_xrefs = Vec::new();
    let mut unresolved_media = Vec::new();
    let records = set
        .rows
        .iter()
        .filter(|row| named(&row.sheet))
        .map(|row| {
            let mut record = set.sheet(row).map_err(|e| Error {
                message: format!(
                    "sheet `{}` cannot be read, and the checker checks every sheet it is asked \
                     to: {}",
                    row.sheet, e.message
                ),
                ..e
            })?;
            let host = record.file.clone();
            for u in crate::xref::resolve_sheet_xrefs(&mut record.sheet, &host).unresolved {
                if !unresolved_xrefs.contains(&u) {
                    unresolved_xrefs.push(u);
                }
            }
            for u in crate::media::resolve_sheet_media_for_host(&mut record.sheet, &host).unresolved
            {
                if !unresolved_media.contains(&u) {
                    unresolved_media.push(u);
                }
            }
            Ok(record)
        })
        .collect::<Result<Vec<_>, Error>>()?;
    Ok(Loaded {
        units: Some(set.units),
        records,
        objects_not_read: 0,
        not_read: Vec::new(),
        unresolved_xrefs,
        unresolved_media,
    })
}

/// Whether two sheet names are one: names that differ only in case are.
fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// The error for a sheet to check that is not among `names`, the sheets
/// there are.
fn no_such_sheet(sheet: &str, names: &[&str]) -> Error {
    Error::new(
        ErrorCode::UnknownName,
        format!(
            "there is no sheet `{sheet}` to check; the sheets: {}",
            names.join(", ")
        ),
    )
    .at_field("sheets")
}

/// What the checker found, in words.
fn message(sheets: &[String], findings: &[Finding], skipped: &[SkippedCheck]) -> String {
    let checked = match sheets {
        [one] => format!("sheet `{one}`"),
        all => format!("the {} sheets checked", all.len()),
    };
    let skipped_note = if skipped.is_empty() {
        None
    } else {
        let mut rules: Vec<&str> = Vec::new();
        let mut reasons: Vec<&str> = Vec::new();
        for s in skipped {
            let rule = s.rule.name();
            if !rules.contains(&rule) {
                rules.push(rule);
            }
            if !reasons.contains(&s.reason.as_str()) {
                reasons.push(&s.reason);
            }
        }
        Some(format!(
            "skipped {} ({})",
            rules.join(", "),
            reasons.join("; ")
        ))
    };
    if findings.is_empty() {
        return match skipped_note {
            Some(note) => format!("every check run passes on {checked}; {note}"),
            None => format!("every check passes on {checked}"),
        };
    }
    // Each sheet with a failed check, and the rules it failed, in order.
    let mut failed: Vec<(&str, Vec<&str>)> = Vec::new();
    for finding in findings {
        let rule = finding.rule.name();
        match failed.iter_mut().find(|(sheet, _)| *sheet == finding.sheet) {
            Some((_, rules)) if rules.contains(&rule) => {}
            Some((_, rules)) => rules.push(rule),
            None => failed.push((&finding.sheet, vec![rule])),
        }
    }
    let count = if findings.len() == 1 {
        "1 check failed".to_owned()
    } else {
        format!("{} checks failed", findings.len())
    };
    let mut out = if let ([_], [(_, rules)]) = (sheets, failed.as_slice()) {
        format!("{count} on {checked}: {}", rules.join(", "))
    } else {
        let on = if failed.len() == sheets.len() {
            format!("each of {checked}")
        } else {
            format!("{} of {checked}", failed.len())
        };
        let listed: Vec<String> = failed
            .iter()
            .map(|(sheet, rules)| format!("`{sheet}` ({})", rules.join(", ")))
            .collect();
        format!("{count} on {on}: {}", listed.join(", "))
    };
    if let Some(note) = skipped_note {
        out.push_str("; ");
        out.push_str(&note);
    }
    out
}
