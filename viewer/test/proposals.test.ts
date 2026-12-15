import assert from 'node:assert/strict';
import { test } from 'node:test';

import { readEvents } from '../src/api.ts';
import { drawnFor, keepButton, onPreviewDrawing, previewStep, previewSummary, previewTitle, previewVerdicts, promptFor, refusalAfterPreview, refusalFor, type PreviewReport } from '../src/frame.ts';
import { entryByline, entryState, entryTitle, proposalEnded, sheetsTouched, whoWords, type Entry, type JournalReport } from '../src/journal.ts';
import {
  ago,
  cardLines,
  currentProposals,
  ghostCurrent,
  ghostKey,
  ghostOf,
  keepTip,
  onSheet,
  peekWords,
  placeCards,
  proposalSheets,
  proposalTitle,
  proposedWords,
  refusedProposals,
  sinceWords,
  staleWords,
  standing,
  tabCounts,
  type CardToPlace,
  type Placed,
  type Proposal,
} from '../src/proposals.ts';

const SHEETS = ['DP-LD-101', 'DP-LD-102', 'DP-LD-201'];

const proposal = (over: Partial<Proposal> = {}): Proposal => ({
  proposal: 2,
  by: 'Assistant',
  at: '2026-11-19T20:00:00Z',
  base_entry: 4,
  changed_since: [],
  change_set: { operations: [{ op: 'move', target: { id: 'DP-LD-101/service' }, by: [0.1, 0, 0] }] },
  sheets: SHEETS,
  ...over,
});

const journal = (entries: Partial<Entry>[]): JournalReport => ({
  set: 'demo-plant',
  message: '',
  entries: entries.map((e, i) => ({ entry: i + 1, kind: 'change_set', at: '2026-11-19T20:00:00Z', ...e }) as Entry),
  can_undo: [],
});

const report = (sheets: { sheet: string; ok: boolean; code?: string; message?: string }[], findings: { sheet: string; rule: string; message: string }[] = []): PreviewReport => ({
  change: {
    landed: sheets.filter((s) => s.ok).length,
    failed: sheets.filter((s) => !s.ok).length,
    sheets: sheets.map((s) => ({ sheet: s.sheet, ok: s.ok, error: s.ok ? undefined : { code: s.code ?? 'locked', message: s.message ?? '' } })),
  },
  checks: { result: { findings } },
  objects: [],
});

test('a proposal is named by what it does, and each sheet it reaches counts it on its tab', () => {
  assert.equal(proposalTitle(proposal()), 'Move service');
  const other = proposal({ proposal: 3, sheets: ['DP-LD-102'], change_set: { operations: [{ op: 'set_attribute', tag: 'CHECKED', value: 'JK', target: { id: 'DP-LD-102/title-block' } }] } });
  assert.equal(proposalTitle(other), 'Set CHECKED = JK on title-block');
  const counts = tabCounts([proposal(), other]);
  assert.equal(counts.get('DP-LD-101'), 1);
  assert.equal(counts.get('DP-LD-102'), 2);
  assert.equal(counts.get('DP-LD-301'), undefined);
  assert.deepEqual(
    onSheet([proposal(), other], 'dp-ld-102').map((p) => p.proposal),
    [2, 3],
  );
  assert.equal(peekWords(2, 3), '2 proposals on this sheet, 3 in all');
  assert.equal(peekWords(0, 1), '1 proposal waiting, marked on their tabs');
});

const firstSheet = 'DP-LD-101';
const row = [firstSheet];
const shared = [...row, 'DP-LD-102', 'DP-LD-104', 'DP-LD-201', 'DP-LD-202', 'DP-LD-301', 'DP-LD-302'];

test('#208: a current card preview on one sheet updates all seven tabs, but an old reply cannot bring them back', () => {
  const p = proposal({ sheets: row });
  const card = { ...report([{ sheet: firstSheet, ok: true }]), sheet_only: true, reached: shared };
  const replies = new Map([[ghostKey(p.proposal, 0, firstSheet, 'Model', '0:1'), { report: card }]]);
  const expanded = currentProposals([p], replies, new Map(), '0:1');
  assert.ok(expanded[0]);
  assert.deepEqual([...tabCounts(expanded).keys()], shared);
  assert.deepEqual(onSheet(expanded, 'dp-ld-102'), expanded);
  assert.equal(keepTip(expanded[0], false), 'Keep it: it lands on 7 sheets');
  assert.equal(cardLines(p, card, null)[0]?.text, 'DP-LD-101 would take it. Open to check all 7.');
  assert.deepEqual(p.sheets, row);

  const afterUndo = currentProposals([p], replies, new Map(), '0:2');
  assert.deepEqual([...tabCounts(afterUndo).keys()], row);
  assert.deepEqual(onSheet(afterUndo, 'DP-LD-102'), []);
  assert.deepEqual(currentProposals([p], replies, new Map([[p.proposal, 1]]), '0:1'), [p]);
  assert.deepEqual(proposalSheets(expanded[0], { ...card, reached: row }), row);
  assert.deepEqual(proposalSheets(expanded[0], { ...card, reached: [] }), shared);
});

test('#208: an open band follows the full preview as reach grows and shrinks, falling back to the listing on refusal', () => {
  const edit = { title: '', detail: '', path: '', edit: 'Move note', sheets: row };
  const sheets = proposalSheets(edit, report(shared.map((sheet) => ({ sheet, ok: true }))));
  assert.equal(previewTitle({ ...edit, sheets }, 2).reach, 'on 7 sheets');
  assert.equal(previewStep(sheets, firstSheet, 1), 'DP-LD-102');
  const shrunk = proposalSheets({ sheets }, report([{ sheet: firstSheet, ok: true }]));
  assert.equal(previewTitle({ ...edit, sheets: shrunk }, 2).reach, 'on DP-LD-101');
  assert.equal(previewStep(shrunk, firstSheet, 1), firstSheet);
  assert.deepEqual(proposalSheets(edit, null), row);
  assert.deepEqual(proposalSheets(edit, report([])), row);
});

test('a card says whether the set changed since, and what keeping it would do now, in the core’s words', () => {
  const j = journal([{}, {}, {}, {}, {}, { kind: 'undo', undid: [5] }]);
  const stale = proposal({ changed_since: [5, 6] });
  assert.equal(sinceWords([5, 6], j), 'change set 5 and undo 6');
  assert.equal(sinceWords([5], j), 'change set 5');

  const lands = report(SHEETS.map((sheet) => ({ sheet, ok: true })));
  assert.equal(standing(lands), 'ok');
  assert.deepEqual(cardLines(stale, lands, j), [
    { tone: 'stale', icon: '↻', text: 'Set changed since: change set 5 and undo 6 landed after it.' },
    { tone: 'ok', icon: '✓', text: 'All 3 would take it.' },
  ]);

  const fails = report(
    SHEETS.map((sheet) => ({ sheet, ok: true })),
    [{ sheet: 'DP-LD-201', rule: 'text_on_line', message: 'a line runs through `service`' }],
  );
  assert.equal(standing(fails), 'warn');
  assert.deepEqual(cardLines(proposal(), fails, j), [{ tone: 'warn', icon: '!', text: 'All 3 would take it, but DP-LD-201 would fail a check.' }]);

  // Refused: the sheet that refuses it, in the core's words, never one
  // only held back by it.
  const refused = report([
    { sheet: 'DP-LD-101', ok: false, code: 'shared_edit_failed', message: 'held back' },
    { sheet: 'DP-LD-102', ok: false, code: 'locked', message: 'layer `enclosure` is locked' },
    { sheet: 'DP-LD-201', ok: false, code: 'shared_edit_failed', message: 'held back' },
  ]);
  assert.equal(standing(refused), 'bad');
  assert.deepEqual(cardLines(proposal(), refused, j), [
    { tone: 'bad', icon: '✕', text: 'Refused now on DP-LD-102: layer enclosure is locked. Keep can’t land it.' },
  ]);
  assert.deepEqual(keepButton(refused), { label: 'Nothing can land', disabled: true });
  assert.deepEqual(keepButton(lands), { label: 'Keep', disabled: false });
  // On its way: only whether the set changed.
  assert.deepEqual(cardLines(proposal(), null, j), []);
});

test('a waiting card gives the verdict here and offers to check the rest only for a multi-sheet proposal', () => {
  const sheet = 'DP-LD-101';
  const ok = report([{ sheet, ok: true }]);
  const warn = report([{ sheet, ok: true }], [{ sheet, rule: 'text_on_line', message: 'a line runs through service' }]);
  const bad = report([{ sheet, ok: false, message: 'layer `enclosure` is locked' }]);
  for (const [verdict, tone, icon, single, multi] of [
    [ok, 'ok', '✓', 'It would land.', 'DP-LD-101 would take it. Open to check all 3.'],
    [warn, 'warn', '!', 'It would land, but fail a check.', 'DP-LD-101 would take it, but fail a check. Open to check all 3.'],
    [bad, 'bad', '✕', 'Refused now: layer enclosure is locked. Keep can’t land it.', 'Refused now on DP-LD-101: layer enclosure is locked. Keep can’t land it.'],
  ] as const) {
    for (const reached of [[sheet], SHEETS, undefined]) {
      const here = { ...verdict, sheet_only: true, reached };
      assert.equal(standing(here), tone);
      assert.deepEqual(cardLines(proposal(), here, null), [{ tone, icon, text: reached?.length === 1 ? single : multi }]);
    }
  }
});

test('the band of a proposal opened says who made it, when, and what landed since', () => {
  const now = Date.parse('2026-11-19T20:34:00Z');
  assert.equal(ago('2026-11-19T20:00:00Z', now), '34 min ago');
  assert.equal(ago('2026-11-19T20:33:50Z', now), 'just now');
  assert.equal(ago('2026-11-19T17:30:00Z', now), '3 h ago');
  assert.equal(proposedWords(proposal({ by: 'agent (MCP)' }), '08:00 PM', now), 'Proposed by agent (MCP) at 08:00 PM, 34 min ago. Nothing lands until you keep it.');
  assert.equal(staleWords(proposal(), null), null);
  assert.match(staleWords(proposal({ changed_since: [5] }), journal([{}, {}, {}, {}, {}])) ?? '', /^The set has changed since it was proposed: change set 5 landed after it\. Kept now, it applies to the set as it stands/);
  assert.deepEqual(previewTitle({ title: '', detail: '', path: '', sheets: SHEETS, edit: 'Move service' }, 2), { chip: 'Proposal 2', title: 'Move service', reach: 'on 3 sheets' });
  assert.deepEqual(previewTitle({ title: '', detail: '', path: '', sheets: ['DP-LD-104'], edit: 'Add circle' }, 4).reach, 'on DP-LD-104');
  const p = promptFor({ at: null, cannot: false, reaching: false, selected: null, previewing: true, proposal: true });
  assert.equal(p.command, 'PROPOSAL');
  assert.match(JSON.stringify(p.parts), /Esc closes it, and it keeps waiting/);
});

test('the journal reads a kept proposal as one entry, and a discard as a line with no undo (J1)', () => {
  const kept: Entry = {
    entry: 7,
    kind: 'change_set',
    at: '2026-11-19T20:44:00Z',
    change_set: { operations: [{ op: 'move', target: { id: 'DP-LD-101/service' } }] },
    landed_on: SHEETS,
    proposal: 2,
    proposed_by: 'Assistant',
    kept_by: 'drafter',
  };
  const discard: Entry = { entry: 8, kind: 'discard', at: '2026-11-19T20:45:00Z', proposal: 3, proposed_by: 'agent (HTTP API)', discarded_by: 'drafter' };
  assert.equal(whoWords('drafter'), 'you');
  assert.equal(`${entryTitle(kept)} · ${entryByline(kept)}`, 'Move service · proposed by Assistant · kept by you');
  assert.equal(`${entryTitle(discard)} · ${entryByline(discard)}`, 'Discarded proposal 3 · by you · proposed by agent (HTTP API)');
  const j = journal([]);
  j.entries = [kept, discard];
  assert.deepEqual(entryState(discard, j, new Set()), { cls: 'discard', label: 'Discarded' });
  assert.deepEqual(sheetsTouched(discard, j), [], 'a discard changes no sheet');
  assert.equal(entryByline({ ...kept, proposal: undefined }), '', 'a change set sent as one has no byline');
});

test('#215: a keep refused through any interface names its proposal, each once, to draw again', () => {
  const at = '2026-11-19T20:50:00Z';
  const attempt = (entry: number, proposal?: number): Entry => ({
    entry,
    kind: 'failed_attempt',
    at,
    error: { code: 'write_failed', message: 'DP-LD-202.dwg cannot be written' },
    proposal,
    kept_by: proposal === undefined ? undefined : 'agent (HTTP API)',
  });
  assert.deepEqual(refusedProposals([]), [], 'nothing new');
  // A change set refused that was no proposal's names none.
  assert.deepEqual(refusedProposals([attempt(9)]), []);
  // A keep refused touches no sheet, so only its proposal says what to draw again.
  const j = journal([]);
  j.entries = [attempt(9, 2)];
  assert.deepEqual(sheetsTouched(attempt(9, 2), j), []);
  assert.deepEqual(refusedProposals([attempt(9, 2)]), [2]);
  // Several in one event: each proposal once, in the order they came.
  assert.deepEqual(refusedProposals([attempt(9, 3), attempt(10), attempt(11, 2), attempt(12, 3)]), [3, 2]);
  // A proposal kept, discarded, or an undo, is no refusal.
  const others: Entry[] = [
    { entry: 13, kind: 'change_set', at, landed_on: SHEETS, proposal: 4, proposed_by: 'Assistant', kept_by: 'drafter' },
    { entry: 14, kind: 'discard', at, proposal: 5, proposed_by: 'Assistant', discarded_by: 'drafter' },
    { entry: 15, kind: 'undo', at, undid: [13] },
  ];
  assert.deepEqual(refusedProposals(others), []);
  assert.deepEqual(refusedProposals([...others, attempt(16, 6)]), [6]);
});

test('#215: a proposal asked for again takes no reply asked for before, and leaves the others alone', () => {
  const key = ghostKey(2, 0, 'dp-ld-101', 'Model', '0:3');
  assert.equal(key, '2|0|DP-LD-101|MODEL|0:3');
  // Of proposal 2 on any sheet, layout, revision or generation; never of 12.
  assert.ok(ghostOf(key, [2]));
  assert.ok(ghostOf(ghostKey(2, 4, 'DP-LD-202', '', '1:9'), [3, 2]));
  assert.ok(!ghostOf(key, [12]));
  assert.ok(!ghostOf(ghostKey(12, 0, 'DP-LD-101', '', '0:3'), [2]));
  assert.ok(!ghostOf(key, []));

  // Asked for at revision 0, on the set as it is now: current.
  const revisions = new Map<number, number>();
  assert.ok(ghostCurrent(key, 2, revisions, '0:3'));
  // The set changed since: old.
  assert.ok(!ghostCurrent(key, 2, revisions, '0:4'));
  // Refused, and asked for again: the reply asked for before comes too
  // late, and is not taken for the one asked for since.
  revisions.set(2, 1);
  assert.ok(!ghostCurrent(key, 2, revisions, '0:3'));
  assert.ok(ghostCurrent(ghostKey(2, 1, 'DP-LD-101', 'Model', '0:3'), 2, revisions, '0:3'));
  // Another proposal's, asked for before, still stands.
  assert.ok(ghostCurrent(ghostKey(3, 0, 'DP-LD-101', 'Model', '0:3'), 3, revisions, '0:3'));
});

test('the event stream’s proposals come as their own event', () => {
  const { events } = readEvents('event: journal\ndata: {"ok":true}\n\nevent: proposals\ndata: {"ok":true,"result":{"proposals":[]}}\n\n');
  assert.deepEqual(
    events.map((e) => e.event),
    ['journal', 'proposals'],
  );
});

test('each card goes beside its change, clear of the others, and a leader joins them', () => {
  // Two changes near each other at the left: the cards go to their right,
  // the second moved down clear of the first.
  const placed = placeCards(
    [
      { w: 200, h: 80, box: [100, 100, 140, 120] },
      { w: 200, h: 80, box: [100, 130, 140, 150] },
    ],
    1000,
    700,
  );
  assert.equal(placed[0]?.x, 154);
  assert.equal(placed[1]?.x, 154);
  assert.ok((placed[1]?.y ?? 0) >= (placed[0]?.y ?? 0) + 80 + 6, 'clear of the first');
  // The leader runs from the card's left edge to the change's right.
  assert.deepEqual(placed[0]?.leader.slice(0, 1), [154]);
  assert.equal(placed[0]?.leader[2], 144);
  // No room at the right: the card goes to the left of its change.
  const left = placeCards([{ w: 200, h: 80, box: [800, 300, 900, 320] }], 1000, 700);
  assert.equal(left[0]?.x, 800 - 200 - 14);
  // Kept inside the drawing.
  const low = placeCards([{ w: 200, h: 80, box: [100, 690, 140, 699] }], 1000, 700);
  assert.ok((low[0]?.y ?? 0) + 80 <= 700);
});

// Cards, each 200 by 80, at one change whose box is `box`.
const atOneChange = (n: number, box: CardToPlace['box']): CardToPlace[] => Array.from({ length: n }, () => ({ w: 200, h: 80, box }));

/** Each card inside the drawing, and clear of each other card by the 6px the placement keeps between them. */
function inAndClear(cards: readonly CardToPlace[], placed: readonly Placed[], width: number, height: number) {
  placed.forEach((p, i) => {
    const c = cards[i] as CardToPlace;
    assert.ok(p.x >= 0 && p.x + c.w <= width && p.y >= 0 && p.y + c.h <= height, `card ${i} at ${p.x},${p.y} inside the drawing`);
    placed.slice(0, i).forEach((q, j) => {
      const d = cards[j] as CardToPlace;
      const apart = p.x >= q.x + d.w + 6 || q.x >= p.x + c.w + 6 || p.y >= q.y + d.h + 6 || q.y >= p.y + c.h + 6;
      assert.ok(apart, `card ${i} at ${p.x},${p.y} clear of card ${j} at ${q.x},${q.y}`);
    });
  });
}

test('#212: a second card at the same change near the bottom goes above the first, not back onto it', () => {
  const cards = atOneChange(2, [400, 640, 440, 690]);
  const placed = placeCards(cards, 1000, 700);
  // The first where it always went: right of its change, against the bottom.
  assert.deepEqual([placed[0]?.x, placed[0]?.y], [454, 620]);
  // The second, moved down past the bottom, was clamped back onto it, over
  // its Keep and Discard; it goes above it.
  assert.deepEqual([placed[1]?.x, placed[1]?.y], [454, 620 - 80 - 8]);
  inAndClear(cards, placed, 1000, 700);
});

test('cards at one change in a bottom corner stack up from the bottom, inside the drawing and clear of each other', () => {
  // Bottom right: no room right of the change, so they go left of it.
  for (const n of [2, 3]) {
    const cards = atOneChange(n, [900, 650, 960, 690]);
    const placed = placeCards(cards, 1000, 700);
    inAndClear(cards, placed, 1000, 700);
    for (const p of placed) assert.ok(p.x + 200 < 900, 'left of the change');
    assert.deepEqual(
      placed.map((p) => p.y),
      [620, 532, 444].slice(0, n),
    );
  }
  // Bottom left, in a drawing too narrow for either side: the first below
  // the change; the next, with no room below the first, above the change,
  // not over it; the third above that.
  const cards = atOneChange(3, [20, 560, 60, 600]);
  const placed = placeCards(cards, 250, 700);
  inAndClear(cards, placed, 250, 700);
  assert.deepEqual(
    placed.map((p) => [p.x, p.y]),
    [
      [20, 610],
      [20, 560 - 80 - 10],
      [20, 470 - 80 - 8],
    ],
  );
});

test('a second card at one change goes below the first near the top, and beside it where there is no room above or below', () => {
  // Near the top: no room above, so down clear of the first, as ever.
  const top = atOneChange(2, [100, 0, 140, 20]);
  const high = placeCards(top, 1000, 700);
  assert.deepEqual(
    high.map((p) => [p.x, p.y]),
    [
      [154, 6],
      [154, 94],
    ],
  );
  inAndClear(top, high, 1000, 700);
  // A drawing too short for two cards one over the other: beside the first.
  const tight = atOneChange(2, [100, 30, 140, 50]);
  const beside = placeCards(tight, 1000, 100);
  assert.deepEqual(
    beside.map((p) => [p.x, p.y]),
    [
      [154, 6],
      [154 + 200 + 8, 6],
    ],
  );
  inAndClear(tight, beside, 1000, 100);
  // No room right of the first either: on the change's other side, not
  // just left of the first, over the change it marks.
  const other = atOneChange(2, [400, 30, 440, 50]);
  const left = placeCards(other, 800, 100);
  assert.deepEqual(
    left.map((p) => [p.x, p.y]),
    [
      [454, 6],
      [400 - 200 - 14, 6],
    ],
  );
  inAndClear(other, left, 800, 100);
});

test('each leader leaves its card from the edge nearest its change and ends at the change', () => {
  const runs: [CardToPlace[], number, number][] = [
    [atOneChange(2, [400, 640, 440, 690]), 1000, 700],
    [atOneChange(3, [900, 650, 960, 690]), 1000, 700],
    [atOneChange(3, [20, 560, 60, 600]), 250, 700],
    [atOneChange(2, [100, 0, 140, 20]), 1000, 700],
    [atOneChange(2, [100, 30, 140, 50]), 1000, 100],
    [atOneChange(2, [400, 30, 440, 50]), 800, 100],
  ];
  for (const [cards, width, height] of runs) {
    placeCards(cards, width, height).forEach((p, i) => {
      const { w, h, box } = cards[i] as CardToPlace;
      const [l, t, r, b] = box;
      const [x1, y1, x2, y2] = p.leader;
      // From a point on the card's edge, outward.
      const out =
        (x1 === p.x && x2 <= x1 && y1 >= p.y && y1 <= p.y + h) ||
        (x1 === p.x + w && x2 >= x1 && y1 >= p.y && y1 <= p.y + h) ||
        (y1 === p.y && y2 <= y1 && x1 >= p.x && x1 <= p.x + w) ||
        (y1 === p.y + h && y2 >= y1 && x1 >= p.x && x1 <= p.x + w);
      assert.ok(out, `card at ${p.x},${p.y}: its leader ${p.leader} leaves its edge outward`);
      // To its change, no more than 4px out from its box.
      assert.ok(x2 >= l - 4 && x2 <= r + 4 && y2 >= t && y2 <= b, `card at ${p.x},${p.y}: its leader ${p.leader} ends at ${box}`);
    });
  }
  // A card below its change joins it from its top, straight up; one above
  // it, from its bottom, straight down.
  const [below, above] = placeCards(atOneChange(2, [20, 560, 60, 600]), 250, 700);
  assert.deepEqual(below?.leader, [40, 610, 40, 600]);
  assert.deepEqual(above?.leader, [40, 470 + 80, 40, 560]);
});

test('a drawing too small for its cards still places each inside it, covering the others as little as it can', () => {
  // Not even one card fits: each at the top left, and the placing ends.
  const none = placeCards(atOneChange(3, [50, 20, 60, 30]), 150, 60);
  assert.deepEqual(
    none.map((p) => [p.x, p.y]),
    [
      [6, 6],
      [6, 6],
      [6, 6],
    ],
  );
  // Room for one and a bit: the second is not put squarely on the first.
  const some = placeCards(atOneChange(2, [100, 40, 120, 60]), 220, 180);
  for (const p of some) assert.ok(p.x >= 6 && p.x <= 220 - 200 - 6 && p.y >= 6 && p.y <= 180 - 80);
  assert.notDeepEqual([some[0]?.x, some[0]?.y], [some[1]?.x, some[1]?.y]);
});

test('a keep lands on every sheet or none: one refusing sheet means nothing can land', () => {
  const partly = report([
    { sheet: 'DP-LD-101', ok: true },
    { sheet: 'DP-LD-102', ok: false, code: 'locked', message: 'layer `notes` is locked' },
  ]);
  assert.deepEqual(keepButton(partly), { label: 'Nothing can land', disabled: true });
  assert.equal(standing(partly), 'bad');
});

test('a proposal opened says what it would do only from its own drawing, once it is loaded', () => {
  const a = { pvKey: 3, text: 'drawing of A' };
  assert.equal(drawnFor(3, a, 'drawing of A'), true);
  assert.equal(drawnFor(4, a, 'drawing of A'), false, 'B opened while A is still shown');
  assert.equal(drawnFor(4, { pvKey: 4, text: 'drawing of B' }, 'drawing of A'), false, 'B asked for, A still loaded');
  assert.equal(drawnFor(4, { pvKey: 4, text: 'drawing of B' }, 'drawing of B'), true);
  assert.equal(drawnFor(4, null, null), false);
});

test('#213: a refusal belongs to one open preview and one generation of the set', () => {
  const refused = { key: 4, generation: '0:*:2', message: 'no such object' };
  assert.equal(refusalFor(4, refused, '0:*:2'), refused.message);
  assert.equal(refusalFor(5, refused, '0:*:2'), null, 'another proposal');
  assert.equal(refusalFor(4, refused, '0:*:3'), null, 'undo has landed, even before the new drawing comes');
  assert.equal(refusalFor(4, refused, '1:*:2'), null, 'the journal was replaced');
  assert.equal(refusalFor(4, null, '0:*:2'), null);
  assert.ok(onPreviewDrawing(true, { preview: false }, {}), 'the open band still pauses tools on the live sheet');
});

test('#213: a current preview clears its refusal and late replies cannot put it back or clear a newer one', () => {
  const old = { key: 4, generation: '0:*:2', message: 'no such object' };
  const now = '0:*:3';
  const drawn = { key: 4, generation: now };
  const current = { ...drawn, message: 'another refusal' };
  assert.deepEqual(refusalAfterPreview(null, current, now), current);
  assert.equal(refusalAfterPreview(old, drawn, now), null, 'the preview succeeded after undo');
  assert.equal(refusalAfterPreview(current, drawn, now), null, 'a retry succeeded in the same generation');
  assert.equal(refusalAfterPreview(null, old, now), null, 'a late refusal after success');
  assert.equal(refusalAfterPreview(current, old, now), current, 'a late refusal after a newer refusal');
  assert.equal(refusalAfterPreview(current, { key: 4, generation: old.generation }, now), current, 'a late success');
  assert.equal(refusalAfterPreview(current, { ...drawn, key: 5 }, now), current, 'a different preview succeeded');
});

test('a keep the set refused is labelled an attempt, and says it waits only while it does', () => {
  const attempt: Entry = {
    entry: 5,
    kind: 'failed_attempt',
    at: '2026-11-19T20:50:00Z',
    proposal: 2,
    proposed_by: 'Assistant',
    kept_by: 'drafter',
    change_set: { operations: [{ op: 'move', target: { id: 'DP-LD-101/service' } }] },
  };
  assert.equal(entryByline(attempt), 'proposed by Assistant · keep attempted by you · refused');
  assert.ok(!entryByline(attempt).includes('kept by'));
  const j = journal([]);
  j.entries = [attempt];
  assert.equal(proposalEnded(j, 2), false, 'still waiting');
  j.entries = [attempt, { entry: 6, kind: 'discard', at: '2026-11-19T20:51:00Z', proposal: 2, discarded_by: 'drafter' }];
  assert.equal(proposalEnded(j, 2), true, 'a later discard ended it');
  j.entries = [attempt, { entry: 6, kind: 'change_set', at: '2026-11-19T20:51:00Z', proposal: 2, rolled_back: { at: '' } }];
  assert.equal(proposalEnded(j, 2), false, 'a keep rolled back ended nothing');
});

test('a proposal refused on one sheet shows the others held back, in the band and on its card', () => {
  // As display-list gives a proposal with all_or_none: B refuses, A held back.
  const held = report([
    {
      sheet: 'DP-LD-101',
      ok: false,
      code: 'shared_edit_failed',
      message: 'left as it was: a proposal is kept on every sheet it reaches or on none, and `DP-LD-102` would refuse it',
    },
    { sheet: 'DP-LD-102', ok: false, code: 'locked', message: 'layer `notes` is locked' },
  ]);
  const a = previewVerdicts(held).get('DP-LD-101');
  assert.equal(a?.state, 'held');
  assert.equal(`${a?.word}. ${a?.why}`, 'Held back. left as it was: a proposal is kept on every sheet it reaches or on none, and DP-LD-102 would refuse it');
  assert.notEqual(a?.word, 'Would land');
  assert.equal(previewVerdicts(held).get('DP-LD-102')?.word, 'Refused');
  assert.equal(previewSummary(held).text, 'Nothing would change. DP-LD-102 would refuse it, so all 2 sheets are held back.');
  assert.deepEqual(keepButton(held), { label: 'Nothing can land', disabled: true });
  assert.deepEqual(cardLines(proposal({ sheets: ['DP-LD-101', 'DP-LD-102'] }), held, null), [
    { tone: 'bad', icon: '✕', text: 'Refused now on DP-LD-102: layer notes is locked. Keep can’t land it.' },
  ]);
});
