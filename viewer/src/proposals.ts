// Proposals as the page shows them (#155), as the prototype Zach picked on
// 2026-11-19 shows them on the drawing (its variant B): the `proposals`
// command's reply, which the server's event stream sends each time one is
// made, kept, discarded or changes reach, and what the page makes of it: what each is
// called, which sheets it reaches, what its card says from the core's
// preview of it on the sheet shown, and where each card goes beside the
// change it marks. Plain functions, tested without a browser.

import { previewVerdicts, type PreviewReport } from './frame.ts';
import { capital, operationsTitle, whoWords, type Entry, type JournalReport, type Operation } from './journal.ts';

/** A waiting proposal, as `proposals` lists it. */
export interface Proposal {
  proposal: number;
  by: string;
  at: string;
  /** The journal's newest entry it was made against. */
  base_entry: number;
  /** The change sets and undos that landed after it was made, by their entries. */
  changed_since: number[];
  change_set: { operations?: Operation[]; fixes?: string[] };
  /** Its current sheets in set order, or its original ones if refused whole. */
  sheets: string[];
}

export interface ProposalsReport {
  set: string;
  message: string;
  proposals: Proposal[];
}

const plural = (n: number, one: string, many = `${one}s`) => `${n} ${n === 1 ? one : many}`;
const listed = (items: string[]) => (items.length <= 1 ? items.join('') : `${items.slice(0, -1).join(', ')} and ${items.at(-1)}`);
const plain = (text: string) => text.replace(/`/g, '');

/** What a proposal does, in a few words, as its card names it: `Move service`. */
export const proposalTitle = (p: Proposal): string => capital(operationsTitle(p.change_set.operations, p.change_set.fixes));

/** A card's preview gives every sheet reached but only one verdict. A full preview gives both together. */
export function proposalSheets(p: Pick<Proposal, 'sheets'>, report?: PreviewReport | null): string[] {
  const reached = report?.sheet_only ? report.reached : report?.change.sheets.map((s) => s.sheet);
  return reached?.length ? reached : p.sheets;
}

/** A preview on any sheet can update all the tabs. Ignore replies from before an edit or refused Keep. */
export function currentProposals(
  listed: readonly Proposal[],
  replies: ReadonlyMap<string, { report: PreviewReport | null }>,
  revisions: ReadonlyMap<number, number>,
  generation: string,
): Proposal[] {
  const reports = new Map<number, PreviewReport>();
  for (const [key, { report }] of replies) {
    const n = Number(key.split('|', 1)[0]);
    if (report && ghostCurrent(key, n, revisions, generation)) reports.set(n, report);
  }
  return listed.map((p) => {
    const sheets = proposalSheets(p, reports.get(p.proposal));
    return sheets === p.sheets ? p : { ...p, sheets };
  });
}

/** The same Keep tip on the drawing and in the chat. */
export const keepTip = (p: Proposal, refused: boolean): string =>
  refused ? 'The set would refuse it now' : `Keep it: it lands on ${p.sheets.length > 1 ? `${p.sheets.length} sheets` : (p.sheets[0] ?? 'its sheet')}`;

/** The proposals that reach `sheet`, the oldest first. */
export const onSheet = (proposals: readonly Proposal[], sheet: string): Proposal[] =>
  proposals.filter((p) => p.sheets.some((s) => s.toUpperCase() === sheet.toUpperCase()));

/** How many proposals wait on each sheet, by its name in capitals, for its tab. */
export function tabCounts(proposals: readonly Proposal[]): Map<string, number> {
  const counts = new Map<string, number>();
  for (const p of proposals) for (const s of p.sheets) counts.set(s.toUpperCase(), (counts.get(s.toUpperCase()) ?? 0) + 1);
  return counts;
}

/**
 * The proposals the failed attempts among `entries` name, each once, in
 * the order they came: keeps the set refused, through any interface
 * (#215). Such an attempt touches no sheet, so nothing else asks for its
 * proposal's drawing again.
 */
export function refusedProposals(entries: readonly Entry[]): number[] {
  const out: number[] = [];
  for (const e of entries) if (e.kind === 'failed_attempt' && e.proposal !== undefined && !out.includes(e.proposal)) out.push(e.proposal);
  return out;
}

/**
 * The key a proposal's drawing on a sheet is kept by,
 * `proposal|revision|SHEET|LAYOUT|generation`. Its revision moves on each
 * time it is asked for again, as after a keep refused (#215), so a reply
 * asked for before then is not taken for the one asked for since.
 */
export const ghostKey = (proposal: number, revision: number, sheet: string, layout: string, generation: string): string =>
  `${proposal}|${revision}|${sheet.toUpperCase()}|${layout.toUpperCase()}|${generation}`;

/** Whether the drawing kept by `key` is of one of `proposals`, on any sheet or layout, of any revision or generation. */
export const ghostOf = (key: string, proposals: readonly number[]): boolean => proposals.some((n) => key.startsWith(`${n}|`));

/** Whether a reply asked for by `key` is still wanted: of its proposal's revision now, `revisions` holding those moved on, and of the set's generation now. */
export const ghostCurrent = (key: string, proposal: number, revisions: ReadonlyMap<number, number>, generation: string): boolean =>
  key.startsWith(`${proposal}|${revisions.get(proposal) ?? 0}|`) && key.endsWith(`|${generation}`);

/** The entries that landed since a proposal was made, in words: `change sets 5 and 6`, `change set 5 and undo 7`. */
export function sinceWords(changed: readonly number[], journal: JournalReport | null): string {
  const kind = (n: number) => journal?.entries.find((e) => e.entry === n)?.kind;
  const sets = changed.filter((n) => kind(n) !== 'undo').map(String);
  const undos = changed.filter((n) => kind(n) === 'undo').map(String);
  return listed(
    [sets.length ? `change set${sets.length > 1 ? 's' : ''} ${listed(sets)}` : '', undos.length ? `undo${undos.length > 1 ? 's' : ''} ${listed(undos)}` : ''].filter(
      Boolean,
    ),
  );
}

/** How a proposal stands now, from the core's preview of it: it would land, land but fail a check, or the set would refuse it. */
export type Standing = 'ok' | 'warn' | 'bad';

export function standing(report: PreviewReport): Standing {
  if (report.change.failed > 0) return 'bad';
  const v = previewVerdicts(report);
  return [...v.values()].some((s) => s.state === 'check') ? 'warn' : 'ok';
}

/** One line of a proposal's card: its tone, its mark and its words. */
export interface CardLine {
  tone: 'stale' | Standing;
  icon: string;
  text: string;
}

/**
 * What a proposal's card says: that the set changed since it was made,
 * when it did; and what keeping it would do now, in the core's words for a
 * refusal: refused, landing but failing a check, or landing.
 */
export function cardLines(p: Proposal, report: PreviewReport | null, journal: JournalReport | null): CardLine[] {
  const lines: CardLine[] = [];
  if (p.changed_since.length) {
    lines.push({ tone: 'stale', icon: '↻', text: `Set changed since: ${sinceWords(p.changed_since, journal)} landed after it.` });
  }
  if (!report) return lines;
  const n = proposalSheets(p, report).length;
  const refused = report.change.sheets.filter((s) => !s.ok && s.error?.code !== 'shared_edit_failed');
  if (report.change.failed > 0) {
    const first = refused[0] ?? report.change.sheets.find((s) => !s.ok);
    const why = plain(first?.error?.message ?? 'a sheet would not take it');
    lines.push({ tone: 'bad', icon: '✕', text: `Refused now${n > 1 && first ? ` on ${first.sheet}` : ''}: ${why}. Keep can’t land it.` });
    return lines;
  }
  const v = previewVerdicts(report);
  const fails = report.change.sheets.filter((s) => v.get(s.sheet.toUpperCase())?.state === 'check').map((s) => s.sheet);
  if (report.sheet_only && n > 1) {
    const hereSheet = report.change.sheets[0]?.sheet ?? '';
    const open = `Open to check all ${n}.`;
    if (fails.length) {
      lines.push({ tone: 'warn', icon: '!', text: `${hereSheet} would take it, but fail a check. ${open}` });
    } else {
      lines.push({ tone: 'ok', icon: '✓', text: `${hereSheet} would take it. ${open}` });
    }
  } else if (fails.length) {
    lines.push({ tone: 'warn', icon: '!', text: n > 1 ? `All ${n} would take it, but ${listed(fails)} would fail a check.` : 'It would land, but fail a check.' });
  } else {
    lines.push({ tone: 'ok', icon: '✓', text: n > 1 ? `All ${n} would take it.` : 'It would land.' });
  }
  return lines;
}

/** A phone's card, which is short: one word for how it stands. */
export const standingWords: Record<Standing, string> = { ok: 'Would land', warn: 'Fails a check', bad: 'Refused now' };

/** How long ago `at` was, as a card says it: `just now`, `4 min ago`, `2 h ago`, `3 days ago`. */
export function ago(at: string, now: number): string {
  const then = new Date(at).getTime();
  if (Number.isNaN(then)) return '';
  const s = Math.max(0, Math.round((now - then) / 1000));
  if (s < 60) return 'just now';
  const m = Math.round(s / 60);
  if (m < 60) return `${m} min ago`;
  const h = Math.round(m / 60);
  if (h < 24) return `${h} h ago`;
  return plural(Math.round(h / 24), 'day') + ' ago';
}

/** Who made it and when, and that nothing lands until it is kept, for the band of a proposal opened. */
export function proposedWords(p: Proposal, clock: string, now: number): string {
  return `Proposed by ${whoWords(p.by)} at ${clock}, ${ago(p.at, now)}. Nothing lands until you keep it.`;
}

/** What the band says of a proposal made before the set changed; null when it did not. */
export function staleWords(p: Proposal, journal: JournalReport | null): string | null {
  if (!p.changed_since.length) return null;
  return `The set has changed since it was proposed: ${sinceWords(p.changed_since, journal)} landed after it. Kept now, it applies to the set as it stands, and is drawn here as it would land now.`;
}

/** The phone's line in the bottom sheet's peek: how many wait here and in all. */
export function peekWords(here: number, all: number): string {
  return here ? `${plural(here, 'proposal')} on this sheet, ${all} in all` : `${plural(all, 'proposal')} waiting, marked on their tabs`;
}

/** A card to place: its size, and the box round what its proposal marks, `[left, top, right, bottom]` in CSS pixels on the drawing. */
export interface CardToPlace {
  w: number;
  h: number;
  box: [number, number, number, number];
}

/** Where a card goes, its top left, and its leader, from its edge to the change it marks, `[x1, y1, x2, y2]`. */
export interface Placed {
  x: number;
  y: number;
  leader: [number, number, number, number];
}

/**
 * Where each card goes, as the prototype puts them: beside the change it
 * marks, to its right, or to its left where there is no room, or below it;
 * kept inside the drawing, `width` by `height`, and moved down clear of a
 * card placed before it, the highest change's first. Where moving down
 * would take it out of the drawing and clamping it back would put it on a
 * card placed before it (#212), it goes to the nearest place clear of them
 * all: above or beside them, or above, below or on the other side of the
 * change, not over its own change where it can help it; in a drawing too
 * small for them all, where it covers the least of them. A leader joins
 * each card to its change, as a markup's leader does.
 */
export function placeCards(cards: readonly CardToPlace[], width: number, height: number): Placed[] {
  const out: Placed[] = cards.map(() => ({ x: 0, y: 0, leader: [0, 0, 0, 0] }));
  const placed: { x: number; y: number; w: number; h: number }[] = [];
  const order = cards.map((c, i) => ({ c, i })).sort((a, b) => a.c.box[1] - b.c.box[1]);
  const clamp = (v: number, lo: number, hi: number) => Math.max(lo, Math.min(hi, v));
  const inside = (y: number, h: number) => Math.max(6, Math.min(height - h, y));
  // How much of the cards placed so far, each with 6px round it, a card at
  // (x, y) would cover: 0 when it is clear of them all.
  const covers = (x: number, y: number, w: number, h: number) =>
    placed.reduce(
      (sum, q) => sum + Math.max(0, Math.min(x + w, q.x + q.w + 6) - Math.max(x, q.x - 6)) * Math.max(0, Math.min(y + h, q.y + q.h + 6) - Math.max(y, q.y - 6)),
      0,
    );
  for (const { c, i } of order) {
    const [l, t, r, b] = c.box;
    let x = r + 14;
    let y = (t + b) / 2 - c.h / 2;
    if (x + c.w > width - 6) x = l - c.w - 14;
    if (x < 6) {
      x = Math.max(6, Math.min(width - c.w - 6, l));
      y = b + 10;
    }
    y = inside(y, c.h);
    const [x0, y0] = [x, y];
    for (let k = 0; k < 4; k++) {
      for (const q of placed) {
        if (x < q.x + q.w + 6 && x + c.w + 6 > q.x && y < q.y + q.h + 6 && y + c.h + 6 > q.y) y = q.y + q.h + 8;
      }
    }
    y = inside(y, c.h);
    if (covers(x, y, c.w, c.h) > 0) {
      // Every place beside, above or below the change or a card placed so
      // far, inside the drawing; the one covering least, then not over its
      // own change, then nearest where it wanted to go, the first listed on
      // a tie.
      const xs = [x0, r + 14, l - c.w - 14, ...placed.flatMap((q) => [q.x + q.w + 8, q.x - c.w - 8]), 6, width - c.w - 6];
      const ys = [y0, b + 10, t - c.h - 10, ...placed.flatMap((q) => [q.y + q.h + 8, q.y - c.h - 8]), 6, height - c.h];
      let best = { area: Infinity, own: Infinity, far: Infinity };
      for (const cx of xs.map((v) => clamp(v, 6, Math.max(6, width - c.w - 6)))) {
        for (const cy of ys.map((v) => clamp(v, 6, Math.max(6, height - c.h)))) {
          const area = covers(cx, cy, c.w, c.h);
          const own = cx < r && cx + c.w > l && cy < b && cy + c.h > t ? 1 : 0;
          const far = (cx - x0) ** 2 + (cy - y0) ** 2;
          if (area < best.area || (area === best.area && (own < best.own || (own === best.own && far < best.far)))) {
            best = { area, own, far };
            [x, y] = [cx, cy];
          }
        }
      }
    }
    placed.push({ x, y, w: c.w, h: c.h });
    // From the card's nearest edge to the change's: from its side when it is
    // clear of the change across, else straight from its top or bottom.
    const toY = Math.min(Math.max(y + c.h / 2, t), b);
    let leader: Placed['leader'];
    if (x > r || x + c.w < l) {
      const right = x > r;
      leader = [right ? x : x + c.w, y + Math.min(c.h / 2, 18), right ? Math.min(r + 4, x) : Math.max(l - 4, x + c.w), toY];
    } else {
      const toX = Math.min(Math.max((l + r) / 2, x), x + c.w);
      leader = [toX, y + c.h / 2 > toY ? y : y + c.h, toX, toY];
    }
    out[i] = { x: Math.round(x), y: Math.round(y), leader };
  }
  return out;
}
