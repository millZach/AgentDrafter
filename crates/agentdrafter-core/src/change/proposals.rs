//! Proposals: a change set that waits (#155, drafting app build 7).
//!
//! An agent that wants its work looked at first calls `propose` where it
//! would call `change`. The change set is checked as `change` checks it,
//! by a dry run on the set as it is, and recorded beside the journal, in
//! [`PROPOSALS_FOLDER`], one file per proposal, numbered on their own:
//! who proposed it, when, the journal's newest entry it was made against,
//! the change set and the sheets it reaches. Nothing else is written.
//!
//! A proposal waits until it ends, which the journal records, so that what
//! ends it lands in the same step as the entry that says so:
//!
//! - `keep` lands it through `change`'s own path, on the set as it stands
//!   then, each sheet fully or not at all (ADR-0005). Its change set's
//!   entry names the proposal, who proposed it and who kept it, and is
//!   undone and accepted as any change set's; undoing it does not bring
//!   the proposal back. A keep the core refuses is recorded as `change`
//!   records a failed attempt, naming the proposal too, and the proposal
//!   goes on waiting.
//! - `discard` adds a line to the journal, `discard`, naming the proposal
//!   and who discarded it. It changes no file of the set, so nothing undoes
//!   it, and an undo passes over it.
//!
//! Who proposed, kept or discarded is the caller's own words (`by`), or,
//! when it gives none, the interface it came through, such as `agent
//! (MCP)`. It is recorded and shown, and nothing else differs by it. The
//! names the viewer shows as the drafter, [`DRAFTER`] and `you`, are the
//! viewer's alone: another interface that sends either is refused (#207).

use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::journal::{self, commit_discard, listed, now, Entry, EntryKind, Keeping};
use super::recover::{refuse_unfinished, Unfinished};
use super::{apply, land, ChangeReport, ChangeRequest};
use crate::description::read_set_settings;
use crate::error::{Error, ErrorCode};
use crate::interface::Interface;
use crate::reply::Reply;
use crate::set::SET_SETTINGS_FILE;
use crate::settings::Settings;

/// The folder, relative to a drawing set's folder, that holds its
/// proposals, one file each, `<number>.json`, beside the journal.
pub const PROPOSALS_FOLDER: &str = ".agentdrafter/proposals";

/// The file a process holds locked while it numbers and writes a proposal,
/// so no two take one number. It holds nothing.
const PROPOSALS_LOCK: &str = "proposals.lock";

/// The name the viewer's page gives the drafter, and the one a request
/// through the viewer with no `by` is recorded under.
pub const DRAFTER: &str = "drafter";

/// The name the drafter's assistant proposes under (#156): the MCP server
/// AgentDrafter starts it on records a proposal with no `by` under it, and
/// the journal reads `proposed by Assistant`.
pub const ASSISTANT: &str = "Assistant";

/// The names the viewer shows as the drafter, which `by` may hold only
/// through the viewer, in any case, so no agent is shown as the drafter
/// (#207): [`DRAFTER`], and `you`, which the viewer reads [`DRAFTER`] as.
const RESERVED_BY: [&str; 2] = [DRAFTER, "you"];

/// The most characters `by` may hold.
const MOST_BY: usize = 80;

/// One dry run and up to three more if the journal moves during validation.
const MOST_PROPOSE_ATTEMPTS: usize = 4;

/// A proposal, as its file holds it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Proposal {
    proposal: u64,
    by: String,
    at: String,
    /// The journal's newest entry it was checked against, 0 for an empty journal.
    base_entry: u64,
    change_set: Value,
    /// The sheets it reached when it was made, in the set's order.
    sheets: Vec<String>,
}

/// A request to propose a change set.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProposeRequest {
    /// The drawing set's folder.
    pub set: PathBuf,
    /// The change set, as `change` takes it.
    pub change_set: Value,
    /// Who proposes it, in the caller's words, such as `Assistant`; with
    /// none, the interface it came through.
    #[serde(
        default,
        deserialize_with = "text_given",
        skip_serializing_if = "Option::is_none"
    )]
    pub by: Option<String>,
}

/// A proposal recorded.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ProposeReport {
    /// The drawing set's folder.
    pub set: String,
    /// The proposal's number, which `keep` and `discard` take.
    pub proposal: u64,
    pub by: String,
    pub at: String,
    /// The journal's newest entry it was made against; 0 for an empty
    /// journal.
    pub base_entry: u64,
    /// The sheets it reaches, in the set's order.
    pub sheets: Vec<String>,
    /// Its file.
    pub file: String,
    /// What was recorded, in words.
    pub message: String,
    /// What keeping it would do on the set as it is now: its dry run.
    pub would: ChangeReport,
}

/// A request to list a drawing set's waiting proposals.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProposalsRequest {
    /// The drawing set's folder.
    pub set: PathBuf,
}

/// A drawing set's waiting proposals.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ProposalsReport {
    /// The drawing set's folder.
    pub set: String,
    /// The folder the proposals are kept in.
    pub folder: String,
    /// What is waiting, in words.
    pub message: String,
    /// Each proposal still waiting, the oldest first.
    pub proposals: Vec<ProposalListed>,
}

/// One waiting proposal.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ProposalListed {
    pub proposal: u64,
    pub by: String,
    pub at: String,
    pub base_entry: u64,
    /// The change sets and undos that landed after it was made, by their
    /// entries, the oldest first: keeping it applies it to the set as it
    /// stands, with them.
    pub changed_since: Vec<u64>,
    /// The change set, with its operations, as `change` and `display-list`
    /// take it.
    pub change_set: Value,
    /// The sheets it reaches on the set as it stands, in the set's order,
    /// or those it reached when made if the set now refuses it whole.
    pub sheets: Vec<String>,
}

/// A request to keep a proposal.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeepRequest {
    /// The drawing set's folder.
    pub set: PathBuf,
    /// The proposal, by its number.
    #[serde(deserialize_with = "proposal_given")]
    pub proposal: u64,
    /// Who keeps it, in the caller's words; with none, the interface it
    /// came through.
    #[serde(
        default,
        deserialize_with = "text_given",
        skip_serializing_if = "Option::is_none"
    )]
    pub by: Option<String>,
}

/// A proposal kept: `change`'s reply, with the proposal and who proposed
/// and kept it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct KeepReport {
    pub proposal: u64,
    pub proposed_by: String,
    pub kept_by: String,
    #[serde(flatten)]
    pub change: ChangeReport,
}

/// A request to discard a proposal.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscardRequest {
    /// The drawing set's folder.
    pub set: PathBuf,
    /// The proposal, by its number.
    #[serde(deserialize_with = "proposal_given")]
    pub proposal: u64,
    /// Who discards it, in the caller's words; with none, the interface it
    /// came through.
    #[serde(
        default,
        deserialize_with = "text_given",
        skip_serializing_if = "Option::is_none"
    )]
    pub by: Option<String>,
}

/// A proposal discarded.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct DiscardReport {
    /// The drawing set's folder.
    pub set: String,
    pub proposal: u64,
    pub proposed_by: String,
    pub discarded_by: String,
    /// The discard's entry in the journal, which nothing undoes.
    pub journal_entry: u64,
    pub message: String,
}

/// `by` as given: text, never `null`, which the input's schema refuses
/// too; left out, it is `None`.
pub(super) fn text_given<'de, D: serde::Deserializer<'de>>(
    given: D,
) -> Result<Option<String>, D::Error> {
    String::deserialize(given).map(Some)
}

/// The pattern of `by` in the input's schema, which [`who`] holds it to:
/// no control character, and something besides spaces.
pub(crate) const BY_PATTERN: &str =
    r"^[^\x00-\x1f\x7f-\x9f]*[^\s\x00-\x1f\x7f-\x9f][^\x00-\x1f\x7f-\x9f]*$";

/// The most characters `by` may hold, spaces round it among them.
pub(crate) const BY_LONGEST: usize = MOST_BY;

/// Who a request is recorded as made by: its own `by`, trimmed, or the
/// interface it came through. `by` is refused as the input's schema
/// refuses it: more than [`MOST_BY`] characters, a control character, or
/// nothing but spaces; and, through any interface but the viewer, one of
/// [`RESERVED_BY`], in any case.
pub(super) fn who(by: Option<&str>, via: Interface) -> Result<String, Error> {
    let Some(by) = by else {
        return Ok(match via {
            Interface::Cli => "agent (command line)",
            Interface::Http => "agent (HTTP API)",
            Interface::Mcp => "agent (MCP)",
            Interface::Python => "agent (Python)",
            Interface::Viewer => DRAFTER,
        }
        .to_owned());
    };
    if by.chars().count() > MOST_BY || by.chars().any(char::is_control) || by.trim().is_empty() {
        return Err(Error::usage(format!(
            "`by` is who it is, in up to {MOST_BY} characters on one line, such as `Assistant`"
        ))
        .at_field("by"));
    }
    let by = by.trim();
    if via != Interface::Viewer && RESERVED_BY.iter().any(|name| by.eq_ignore_ascii_case(name)) {
        return Err(Error::usage(format!(
            "`by` cannot be `{by}`: `drafter` and `you` are reserved for the viewer, which shows \
             the drafter by them; name who it is, such as `Assistant`"
        ))
        .at_field("by"));
    }
    Ok(by.to_owned())
}

/// JSON Schema counts integral floats such as `1.0` as integers too.
fn proposal_given<'de, D: serde::Deserializer<'de>>(given: D) -> Result<u64, D::Error> {
    let number = serde_json::Number::deserialize(given)?;
    if let Some(n) = number.as_u64().filter(|&n| n > 0) {
        return Ok(n);
    }
    // u64::MAX rounds up to 2^64 as an f64, so the upper bound is exclusive.
    number
        .as_f64()
        .filter(|n| (1.0..u64::MAX as f64).contains(n) && n.fract() == 0.0)
        .map(|n| n as u64)
        .ok_or_else(|| {
            serde::de::Error::custom(format_args!(
                "`proposal` must be an integer from 1 to {}",
                u64::MAX
            ))
        })
}

/// Refuses a proposal's number below 1, as the input's schema does.
fn numbered(proposal: u64) -> Result<(), Error> {
    if proposal == 0 {
        return Err(
            Error::usage("`proposal` is a proposal's number, counted from 1").at_field("proposal"),
        );
    }
    Ok(())
}

/// Records a change set as a proposal of the drawing set in `request.set`,
/// once a dry run on the set as it is finds it would land: a change set
/// the core refuses whole, or that a sheet would refuse for its records,
/// is not recorded. A sheet whose DWG cannot be written now, such as one
/// open in AutoCAD, does not stop it: that is for whoever keeps it.
pub fn propose_with(
    request: &ProposeRequest,
    settings: &Settings,
    via: Interface,
) -> Result<ProposeReport, Error> {
    let _fonts = crate::text::fonts::cache_folders();
    propose_inner(request, settings, via, |_| {})
}

fn proposal_base(folder: &Path) -> Result<u64, Error> {
    // A proposal writes nothing to the set, so it rolls nothing back.
    refuse_unfinished(folder, Unfinished::Proposals)?;
    let entries = journal::read_entries(folder)?;
    // A commit may have started between the two reads. Its entry number
    // will stay the same when it finishes.
    if let Some(entry) = journal::pending(&entries) {
        return Err(journal::left_pending(entry));
    }
    Ok(newest(&entries))
}

fn propose_inner(
    request: &ProposeRequest,
    settings: &Settings,
    via: Interface,
    mut after_validate: impl FnMut(usize),
) -> Result<ProposeReport, Error> {
    let by = who(request.by.as_deref(), via)?;
    let folder = &request.set;
    let dry = ChangeRequest {
        set: folder.clone(),
        change_set: request.change_set.clone(),
        newest_seen: None,
        dry_run: true,
    };
    let mut attempt = 0;
    let (base_entry, would) = loop {
        let before = proposal_base(folder)?;
        super::guides::check_mark(folder, &request.change_set)?;
        // As `keep` would land it: on every sheet it reaches or on none.
        let would = apply::apply(&dry, settings, &mut None, None, None, true, None, None);
        after_validate(attempt);

        // Even an error can come from reading files across two entries.
        let after = proposal_base(folder)?;
        if after == before {
            break (before, would?);
        }
        attempt += 1;
        if attempt == MOST_PROPOSE_ATTEMPTS {
            return Err(Error::new(
                ErrorCode::WriteFailed,
                "the drawing set kept changing while the proposal was checked. \
                 Nothing was recorded. Try again",
            ));
        }
    };
    // What its records would be is checked, not whether each output can be
    // written now: a DWG open in AutoCAD, and the sheets of its template it
    // holds back, which would take a template edit with it, do not stop it.
    let refused: Vec<String> = would
        .sheets
        .iter()
        .filter_map(|s| {
            let e = s.error.as_ref()?;
            (!matches!(e.code, ErrorCode::WriteFailed | ErrorCode::SharedEditFailed))
                .then(|| format!("`{}`: {}", s.sheet, e.message))
        })
        .collect();
    if !refused.is_empty() {
        return Err(Error::new(
            ErrorCode::SheetsFailed,
            format!(
                "the proposal was not recorded, since the set as it is would refuse it on {}; \
                 nothing was changed",
                refused.join("; ")
            ),
        ));
    }
    let sheets: Vec<String> = would.sheets.iter().map(|s| s.sheet.clone()).collect();

    let store = folder.join(PROPOSALS_FOLDER);
    let failed = |what: &str, path: &Path, e: std::io::Error| {
        Error::new(
            ErrorCode::WriteFailed,
            format!("could not {what}: {e}; the proposal was not recorded"),
        )
        .in_file(path)
    };
    fs::create_dir_all(&store).map_err(|e| failed("make the proposals' folder", &store, e))?;
    let lock_path = store.join(PROPOSALS_LOCK);
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|e| failed("open the proposals' lock", &lock_path, e))?;
    lock.lock()
        .map_err(|e| failed("take the proposals' lock", &lock_path, e))?;
    // An accept may have removed the file with the highest number.
    let from_disk = numbers(&store)?.last().copied().unwrap_or(0);
    let from_journal = journal::read_entries(folder)?
        .iter()
        .filter_map(|e| e.proposal)
        .max()
        .unwrap_or(0);
    let number = from_disk.max(from_journal) + 1;
    let proposal = Proposal {
        proposal: number,
        by: by.clone(),
        at: now(),
        base_entry,
        change_set: request.change_set.clone(),
        sheets: sheets.clone(),
    };
    let path = store.join(format!("{number}.json"));
    let mut text = serde_json::to_string_pretty(&proposal).expect("a proposal serializes to JSON");
    text.push('\n');
    // Written beside it and moved into place, so a proposal is never read
    // in part.
    let part = store.join(format!("{number}.json.part"));
    let written = fs::File::create(&part)
        .and_then(|mut file| {
            file.write_all(text.as_bytes())?;
            file.sync_all()
        })
        .and_then(|()| fs::rename(&part, &path));
    if let Err(e) = written {
        let _ = fs::remove_file(&part);
        return Err(failed("write the proposal", &path, e));
    }
    drop(lock);

    let reach = match sheets.as_slice() {
        [one] => format!("`{one}`"),
        more => format!("{} sheets", more.len()),
    };
    let failing = |code: ErrorCode| -> Vec<String> {
        would
            .sheets
            .iter()
            .filter(|s| s.error.as_ref().is_some_and(|e| e.code == code))
            .map(|s| format!("`{}`", s.sheet))
            .collect()
    };
    let (unwritable, held) = (
        failing(ErrorCode::WriteFailed),
        failing(ErrorCode::SharedEditFailed),
    );
    let note = match (unwritable.as_slice(), held.len()) {
        ([], _) => String::new(),
        (one, held) => format!(
            " ({} cannot be written now, such as a DWG open in AutoCAD{}, and must be by the \
             time it is kept)",
            if one.len() == 1 {
                format!("the DWG of {}", one[0])
            } else {
                format!("the DWGs of {}", one.join(", "))
            },
            match held {
                0 => String::new(),
                1 => ", which holds back 1 other sheet it reaches".to_owned(),
                n => format!(", which holds back {n} other sheets it reaches"),
            }
        ),
    };
    Ok(ProposeReport {
        set: folder.display().to_string(),
        proposal: number,
        message: format!(
            "proposal {number} recorded, by {by}: it would land on {reach}{note}. Nothing has \
             changed: `keep` lands it, on the set as it stands then, and `discard` ends it"
        ),
        by,
        at: proposal.at,
        base_entry,
        sheets,
        file: path.display().to_string(),
        would,
    })
}

/// Lists the drawing set's waiting proposals: those no change set has
/// kept and no discard has ended.
pub fn proposals(request: &ProposalsRequest) -> Result<ProposalsReport, Error> {
    proposals_with(request, &Settings::default())
}

/// Lists waiting proposals with their reach on the current set.
pub fn proposals_with(
    request: &ProposalsRequest,
    settings: &Settings,
) -> Result<ProposalsReport, Error> {
    let _fonts = crate::text::fonts::cache_folders();
    let folder = &request.set;
    refuse_unfinished(folder, Unfinished::Proposals)?;
    let entries = journal::read_entries(folder)?;
    let ended = ended(&entries);
    let store = folder.join(PROPOSALS_FOLDER);
    let mut waiting = Vec::new();
    for number in numbers(&store)? {
        if ended.contains(&number) {
            continue;
        }
        let p = read(folder, number)?;
        let changed_since = entries
            .iter()
            .filter(|e| e.entry > p.base_entry && e.finished())
            .filter(|e| matches!(e.kind, EntryKind::ChangeSet | EntryKind::Undo))
            .map(|e| e.entry)
            .collect();
        waiting.push(ProposalListed {
            proposal: p.proposal,
            by: p.by,
            at: p.at,
            base_entry: p.base_entry,
            changed_since,
            change_set: p.change_set,
            sheets: p.sheets,
        });
    }
    // Read the set once for all proposals. Leave the saved sheets in the
    // listing when reach cannot be resolved, so Discard stays available.
    if waiting.is_empty() {
        read_set_settings(&folder.join(SET_SETTINGS_FILE))?;
    } else if let (Ok(files), Ok(mark)) = (apply::SetFiles::load(folder), super::read_mark(folder))
    {
        for p in &mut waiting {
            if let Some(sheets) = apply::reached_sheets(&files, &mark, &p.change_set, settings) {
                p.sheets = sheets;
            }
        }
    }
    let numbers: Vec<u64> = waiting.iter().map(|p| p.proposal).collect();
    let message = match numbers.as_slice() {
        [] => "no proposal is waiting".to_owned(),
        [one] => format!("proposal {one} is waiting: `keep` lands it, `discard` ends it"),
        more => format!(
            "proposals {} are waiting: `keep` lands one, `discard` ends one",
            listed(more)
        ),
    };
    Ok(ProposalsReport {
        set: folder.display().to_string(),
        folder: store.display().to_string(),
        message,
        proposals: waiting,
    })
}

/// Keeps a proposal: lands its change set through `change`'s own path, on
/// the set as it stands, each sheet fully or not at all. The reply is
/// `change`'s, with the proposal; refused, the attempt is recorded as
/// `change` records one, and the proposal goes on waiting. A proposal that
/// has ended is refused (`proposal_ended`), and nothing is recorded.
pub fn keep_with(request: &KeepRequest, settings: &Settings, via: Interface) -> Reply<KeepReport> {
    let _fonts = crate::text::fonts::cache_folders();
    keep_inner(request, settings, via, || {})
}

fn keep_inner(
    request: &KeepRequest,
    settings: &Settings,
    via: Interface,
    mut after_waiting: impl FnMut(),
) -> Reply<KeepReport> {
    let kept_by = match who(request.by.as_deref(), via).and_then(|by| {
        numbered(request.proposal)?;
        Ok(by)
    }) {
        Ok(by) => by,
        Err(error) => return Reply::from(Err(error)),
    };
    let folder = &request.set;
    let proposal = match waiting(folder, request.proposal) {
        Ok(p) => p,
        Err(error) => return Reply::from(Err(error)),
    };
    after_waiting();
    let keeping = Keeping {
        proposal: proposal.proposal,
        proposed_by: proposal.by.clone(),
        kept_by: kept_by.clone(),
    };
    let change = ChangeRequest {
        set: folder.clone(),
        change_set: proposal.change_set,
        newest_seen: None,
        dry_run: false,
    };
    let reply = land(&change, settings, Some(&keeping));
    Reply {
        ok: reply.ok,
        rolled_back: reply.rolled_back,
        warnings: reply.warnings,
        result: reply.result.map(|change| KeepReport {
            proposal: proposal.proposal,
            proposed_by: proposal.by,
            kept_by,
            change,
        }),
        error: reply.error,
    }
}

/// Discards a proposal: it ends without landing, and the journal records
/// it, with no file changed and nothing to undo. A proposal that has ended
/// is refused (`proposal_ended`).
pub fn discard(request: &DiscardRequest, via: Interface) -> Result<DiscardReport, Error> {
    let by = who(request.by.as_deref(), via)?;
    numbered(request.proposal)?;
    let folder = &request.set;
    let proposal = waiting(folder, request.proposal)?;
    let locked = journal::lock(folder)?;
    let entry = commit_discard(folder, &locked, proposal.proposal, &proposal.by, &by)?;
    drop(locked);
    Ok(DiscardReport {
        set: folder.display().to_string(),
        proposal: proposal.proposal,
        message: format!(
            "proposal {}, by {}, discarded by {by}, recorded in entry {entry} of the journal: \
             nothing changed, and nothing undoes a discard",
            proposal.proposal, proposal.by
        ),
        proposed_by: proposal.by,
        discarded_by: by,
        journal_entry: entry,
    })
}

/// Refuses a keep or a discard of proposal `number` when an entry of
/// `entries` ended it: a change set that kept it, undone since or not, or
/// a discard.
pub(super) fn refuse_ended(entries: &[Entry], number: u64) -> Result<(), Error> {
    let Some(end) = entries.iter().find(|e| ends(e, number)) else {
        return Ok(());
    };
    let how = match end.kind {
        EntryKind::Discard => format!(
            "it was discarded, by {}, in entry {} of the journal",
            end.discarded_by.as_deref().unwrap_or("someone"),
            end.entry
        ),
        _ => format!(
            "it was kept, by {}, as change set {}",
            end.kept_by.as_deref().unwrap_or("someone"),
            end.entry
        ),
    };
    Err(Error::new(
        ErrorCode::ProposalEnded,
        format!("proposal {number} has ended: {how}; nothing was changed"),
    )
    .at_field("proposal"))
}

/// Whether `entry` ended proposal `number`.
fn ends(entry: &Entry, number: u64) -> bool {
    entry.proposal == Some(number)
        && entry.finished()
        && matches!(entry.kind, EntryKind::ChangeSet | EntryKind::Discard)
}

/// The proposals `entries` ended.
fn ended<'a>(entries: impl IntoIterator<Item = &'a Entry>) -> BTreeSet<u64> {
    entries
        .into_iter()
        .filter(|e| e.finished() && matches!(e.kind, EntryKind::ChangeSet | EntryKind::Discard))
        .filter_map(|e| e.proposal)
        .collect()
}

/// Removes the files of proposals that ended before the latest finished accept.
/// The journal keeps their numbers and who kept or discarded them.
pub(super) fn prune_accepted(folder: &Path, entries: &[Entry]) {
    let Some(accepted_at) = entries
        .iter()
        .filter(|e| e.kind == EntryKind::Accept && e.finished())
        .map(|e| e.entry)
        .max()
    else {
        return;
    };
    let ended = ended(entries.iter().filter(|e| e.entry <= accepted_at));
    if ended.is_empty() {
        return;
    }
    let store = folder.join(PROPOSALS_FOLDER);
    let Ok(meta) = fs::symlink_metadata(&store) else {
        return;
    };
    if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
        return;
    }
    for n in ended {
        let path = store.join(format!("{n}.json"));
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.file_type().is_symlink() && meta.file_type().is_file() {
            let _ = fs::remove_file(&path);
        }
    }
}

/// The journal's newest entry, 0 for none.
pub(super) fn newest(entries: &[Entry]) -> u64 {
    entries.iter().map(|e| e.entry).max().unwrap_or(0)
}

/// Proposal `number` of the set in `folder`, while it waits.
fn waiting(folder: &Path, number: u64) -> Result<Proposal, Error> {
    read_set_settings(&folder.join(SET_SETTINGS_FILE))?;
    let store = folder.join(PROPOSALS_FOLDER);
    let all = numbers(&store)?;
    let entries = journal::read_entries(folder)?;
    refuse_ended(&entries, number)?;
    if !all.contains(&number) {
        let ended = ended(&entries);
        let open: Vec<u64> = all.into_iter().filter(|n| !ended.contains(n)).collect();
        let which = match open.as_slice() {
            [] => "none is waiting".to_owned(),
            [one] => format!("proposal {one} is waiting"),
            more => format!("proposals {} are waiting", listed(more)),
        };
        return Err(Error::new(
            ErrorCode::UnknownName,
            format!("the set has no proposal {number}; {which}"),
        )
        .at_field("proposal"));
    }
    read(folder, number)
}

/// The numbers of the proposals kept in `store`, the lowest first; none
/// when there is no such folder.
pub(super) fn numbers(store: &Path) -> Result<Vec<u64>, Error> {
    let listing = match fs::read_dir(store) {
        Ok(listing) => listing,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => {
            return Err(Error::new(
                ErrorCode::ReadFailed,
                format!("could not read the set's proposals: {e}"),
            )
            .in_file(store))
        }
    };
    let mut found: Vec<u64> = listing
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name();
            let stem = name.to_str()?.strip_suffix(".json")?;
            (!stem.is_empty() && stem.bytes().all(|b| b.is_ascii_digit()))
                .then(|| stem.parse().ok())
                .flatten()
        })
        .collect();
    found.sort_unstable();
    Ok(found)
}

/// Reads proposal `number` of the set in `folder`.
fn read(folder: &Path, number: u64) -> Result<Proposal, Error> {
    let path = folder.join(PROPOSALS_FOLDER).join(format!("{number}.json"));
    let text = fs::read_to_string(&path).map_err(|e| {
        Error::new(
            ErrorCode::ReadFailed,
            format!("could not read proposal {number}: {e}"),
        )
        .in_file(&path)
    })?;
    let proposal: Proposal = serde_json::from_str(&text).map_err(|e| {
        Error::new(
            ErrorCode::ReadFailed,
            format!("proposal {number} cannot be read: {e}"),
        )
        .in_file(&path)
    })?;
    if proposal.proposal != number {
        return Err(Error::new(
            ErrorCode::ReadFailed,
            format!(
                "the file of proposal {number} holds proposal {}",
                proposal.proposal
            ),
        )
        .in_file(&path));
    }
    Ok(proposal)
}

#[cfg(test)]
#[path = "../../tests/support/demo_set.rs"]
mod demo_set;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::change::change_with;
    use serde_json::json;

    fn move_border(test: &str) -> ProposeRequest {
        let set = std::env::temp_dir()
            .join(format!("agentdrafter-propose-{}", std::process::id()))
            .join(test);
        let _ = fs::remove_dir_all(&set);
        demo_set::copy_demo_set(&set);
        ProposeRequest {
            set,
            change_set: json!({"operations": [
                {"op": "move", "target": {"id": "DEMO-001/border"}, "by": [0.1, 0, 0]}
            ]}),
            by: None,
        }
    }

    fn delete_border() -> Value {
        json!({"operations": [{"op": "delete", "target": {"id": "DEMO-001/border"}}]})
    }

    fn commit(set: &Path, change_set: Value) {
        let reply = change_with(
            &ChangeRequest {
                set: set.to_owned(),
                change_set,
                newest_seen: None,
                dry_run: false,
            },
            &Settings::default(),
        );
        assert!(reply.ok, "{:#?}", reply.error);
    }

    #[test]
    fn a_proposal_records_the_entry_it_retried_against() {
        let request = move_border("retry");
        let mut attempts = 0;
        let report = propose_inner(&request, &Settings::default(), Interface::Cli, |attempt| {
            attempts += 1;
            if attempt == 0 {
                commit(&request.set, request.change_set.clone());
            }
        })
        .unwrap();

        assert_eq!(attempts, 2);
        assert_eq!(report.base_entry, 1);
        let listed = proposals(&ProposalsRequest { set: request.set }).unwrap();
        assert_eq!(listed.proposals.len(), 1);
        assert_eq!(listed.proposals[0].base_entry, 1);
        assert!(listed.proposals[0].changed_since.is_empty());
    }

    #[test]
    fn a_proposal_is_refused_when_a_concurrent_change_deleted_its_target() {
        let request = move_border("deleted");
        let mut attempts = 0;
        let error = propose_inner(&request, &Settings::default(), Interface::Cli, |attempt| {
            attempts += 1;
            if attempt == 0 {
                commit(&request.set, delete_border());
            }
        })
        .unwrap_err();

        assert_eq!(attempts, 2);
        assert_eq!(error.code, ErrorCode::SheetsFailed);
        assert!(error.message.contains("DEMO-001/border"), "{error:?}");
        assert!(!request.set.join(PROPOSALS_FOLDER).exists());
    }

    #[test]
    fn a_proposal_stops_retrying_when_the_set_keeps_changing() {
        let request = move_border("busy");
        let mut attempts = 0;
        let error = propose_inner(&request, &Settings::default(), Interface::Cli, |_| {
            attempts += 1;
            commit(&request.set, request.change_set.clone());
        })
        .unwrap_err();

        assert_eq!(attempts, MOST_PROPOSE_ATTEMPTS);
        assert_eq!(error.code, ErrorCode::WriteFailed);
        assert!(!request.set.join(PROPOSALS_FOLDER).exists());
    }

    #[test]
    fn a_proposal_refuses_a_commit_left_pending_during_validation() {
        let request = move_border("pending");
        let error = propose_inner(&request, &Settings::default(), Interface::Cli, |attempt| {
            assert_eq!(attempt, 0);
            let path = request.set.join(journal::JOURNAL_FILE);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let pending = json!({
                "entry": 1, "kind": "change_set", "state": "pending", "at": now()
            });
            fs::write(path, journal::line_of(None, &pending)).unwrap();
        })
        .unwrap_err();

        assert_eq!(error.code, ErrorCode::RollbackFailed);
        assert!(!request.set.join(PROPOSALS_FOLDER).exists());
    }

    fn propose_for_keep(request: ProposeRequest) -> KeepRequest {
        let report = propose_with(&request, &Settings::default(), Interface::Cli).unwrap();
        KeepRequest {
            set: request.set,
            proposal: report.proposal,
            by: None,
        }
    }

    fn discard_proposal(request: &KeepRequest) {
        discard(
            &DiscardRequest {
                set: request.set.clone(),
                proposal: request.proposal,
                by: None,
            },
            Interface::Cli,
        )
        .unwrap();
    }

    fn assert_ended(reply: Reply<KeepReport>) {
        assert!(!reply.ok);
        assert!(reply.result.is_none(), "{:?}", reply.error);
        assert_eq!(reply.error.unwrap().code, ErrorCode::ProposalEnded);
    }

    #[test]
    fn a_keep_records_no_sheet_failure_after_a_discard() {
        let request = propose_for_keep(move_border("discard-before-sheet-failure"));
        let reply = keep_inner(&request, &Settings::default(), Interface::Cli, || {
            commit(&request.set, delete_border());
            discard_proposal(&request);
        });

        assert_ended(reply);
        let entries = journal::read_entries(&request.set).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[1].kind, EntryKind::Discard);
        assert_eq!(entries[1].proposal, Some(1));
    }

    #[test]
    fn a_keep_records_no_sheet_failure_after_another_keep() {
        let request = propose_for_keep(ProposeRequest {
            change_set: delete_border(),
            ..move_border("keep-before-sheet-failure")
        });
        let settings = Settings::default();
        let reply = keep_inner(&request, &settings, Interface::Cli, || {
            let winner = keep_with(&request, &settings, Interface::Cli);
            assert!(winner.ok, "{:?}", winner.error);
        });

        assert_ended(reply);
        let entries = journal::read_entries(&request.set).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].kind, EntryKind::ChangeSet);
        assert_eq!(entries[0].proposal, Some(1));
    }

    #[test]
    fn a_keep_records_no_whole_set_failure_after_a_discard() {
        let request = propose_for_keep(move_border("discard-before-set-failure"));
        let reply = keep_inner(&request, &Settings::default(), Interface::Cli, || {
            discard_proposal(&request);
            fs::write(request.set.join("rows.yaml"), "rows: [").unwrap();
        });

        assert_ended(reply);
        let entries = journal::read_entries(&request.set).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].kind, EntryKind::Discard);
        assert_eq!(entries[0].proposal, Some(1));
    }

    const EVERY_INTERFACE: [Interface; 5] = [
        Interface::Cli,
        Interface::Http,
        Interface::Mcp,
        Interface::Python,
        Interface::Viewer,
    ];

    #[test]
    fn who_reserves_the_drafter_s_names_for_the_viewer() {
        for via in EVERY_INTERFACE {
            for by in [
                "drafter",
                "DRAFTER",
                "Drafter",
                " Drafter ",
                "you",
                "YOU",
                "You",
                "\u{a0}you ",
            ] {
                let got = who(Some(by), via);
                if via == Interface::Viewer {
                    assert_eq!(got.unwrap(), by.trim(), "{via:?} {by:?}");
                } else {
                    let error = got.unwrap_err();
                    assert_eq!(error.code, ErrorCode::Usage, "{via:?} {by:?}");
                    assert_eq!(error.field.as_deref(), Some("by"), "{via:?} {by:?}");
                    assert!(
                        error.message.contains("reserved for the viewer"),
                        "{via:?} {by:?}: {}",
                        error.message
                    );
                }
            }
        }
    }

    #[test]
    fn who_takes_any_other_name_and_names_the_interface_without_one() {
        for via in EVERY_INTERFACE {
            for (by, recorded) in [
                ("Assistant", "Assistant"),
                (" reviewer ", "reviewer"),
                ("drafters", "drafters"),
                ("you two", "you two"),
                ("the drafter", "the drafter"),
            ] {
                assert_eq!(who(Some(by), via).unwrap(), recorded, "{via:?} {by:?}");
            }
        }
        let unnamed: Vec<String> = EVERY_INTERFACE
            .into_iter()
            .map(|via| who(None, via).unwrap())
            .collect();
        assert_eq!(
            unnamed,
            [
                "agent (command line)",
                "agent (HTTP API)",
                "agent (MCP)",
                "agent (Python)",
                DRAFTER,
            ]
        );
    }

    #[test]
    fn keep_and_discard_read_integral_floats_as_proposal_numbers() {
        for (number, expected) in [("1.0", 1), ("2.0", 2), ("1e0", 1)] {
            let input = format!(r#"{{"set":"demo-set","proposal":{number}}}"#);
            let keep: KeepRequest = serde_json::from_str(&input).unwrap();
            let discard: DiscardRequest = serde_json::from_str(&input).unwrap();
            assert_eq!(keep.proposal, expected);
            assert_eq!(discard.proposal, expected);
        }
    }
}
