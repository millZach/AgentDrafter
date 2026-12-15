//! The object snaps a display list gives with `snaps`, so the viewer can
//! find the snap nearest the cursor with no round trip: each object's own
//! (endpoint, midpoint, centre, quadrant, insertion and node), and each
//! intersection between two objects, worked out by the same snap code as
//! `query snap` (`geometry/snap.rs`), so a snap here and the same object,
//! snap and `which` asked of `query snap` give the same point.
//!
//! Only geometry drawn on the page itself has snaps here: every object of
//! a sheet with no layout, and the paper space of the layout drawn, and of
//! an insert only what its block draws. Model space seen through a
//! viewport, and an object on a layer that is off or frozen, an object of a
//! block among them, draw nothing of their own on the page, and have none.
//!
//! An intersection is listed once, under the earlier of its two objects,
//! `with` the later, named as `query snap --with` names it: its place in
//! the order the two cross along the first, when they cross more than once,
//! counted over all the first's geometry, as `query snap` counts it.
//! A slab search looks for pairs of drawn parts that may meet, along
//! the actual segments even where a linetype dots them.

use std::collections::{BTreeSet, HashMap};

use serde::{Deserialize, Serialize};

use crate::draw::{DisplayList, Item, Shape};
use crate::geometry::curve::Curve;
use crate::geometry::snap::{intersections_drawn, own_points};
use crate::geometry::{Part, Reader, SnapKind};
use crate::model::{Object, Point3, Sheet};
use crate::text::placement::SheetFonts;

/// One point an object snap finds on the sheet drawn.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DisplaySnap {
    /// The object's place in the sheet's objects, as each item of the
    /// display list names it.
    pub object: usize,
    /// The snap.
    pub snap: SnapKind,
    /// Which of the object's points of that kind it is, as `query snap`
    /// names it; none when the object has only one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub which: Option<String>,
    /// For an intersection, the other object's place in the sheet's objects.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub with: Option<usize>,
    /// Where it is, in drawing units.
    pub at: Point3,
}

/// The snaps of `sheet`'s objects that `list` draws on the page itself,
/// with fonts `fonts`.
pub(crate) fn snaps_of(sheet: &Sheet, fonts: &SheetFonts, list: &DisplayList) -> Vec<DisplaySnap> {
    let reader = Reader { sheet, fonts };
    // The objects the page draws itself, in their order, each with the
    // places in its block of what it draws: `[3, 1]` for the object 1 of
    // the block nested at 3, none for an object of the sheet's own.
    let mut drawn: BTreeSet<usize> = BTreeSet::new();
    let mut chains: HashMap<usize, BTreeSet<Vec<usize>>> = HashMap::new();
    for item in list.items.iter().filter(|item| item.viewport.is_none()) {
        drawn.insert(item.object);
        if let Some(part) = item.part {
            let mut chain = vec![part];
            chain.extend(&item.nested);
            chains.entry(item.object).or_default().insert(chain);
        }
    }
    // Whether the geometry at `place` in object `object` is drawn: an
    // object's own always, as the object is; a block's when it draws.
    let shown = |object: usize, place: Option<&str>| {
        let chain = place.map(chain_of).unwrap_or_default();
        chain.is_empty()
            || chains
                .get(&object)
                .is_some_and(|drawn| drawn.contains(&chain))
    };
    let mut snaps = Vec::new();
    for &i in &drawn {
        let Some(object) = sheet.objects.get(i) else {
            continue;
        };
        for (_, point) in own_points(&reader, object, None) {
            if !shown(i, point.which.as_deref()) {
                continue;
            }
            snaps.push(DisplaySnap {
                object: i,
                snap: point.snap,
                which: point.which,
                with: None,
                at: point.at,
            });
        }
    }
    // Index only drawn parts. Keep all parts for the crossing itself,
    // including the hidden ones that count towards its number.
    let mut shapes = Vec::new();
    let mut bands = Vec::new();
    let mut starts = vec![0];
    for &i in &drawn {
        let Some(object) = sheet.objects.get(i) else {
            continue;
        };
        let parts = reader.parts(object);
        let visible = parts.iter().filter(|part| shown(i, Some(&part.path)));
        if let Some(bounds) = index_parts(shapes.len(), visible, &mut bands) {
            starts.push(bands.len());
            shapes.push((i, parts, bounds));
        }
    }
    let mut crossings = Vec::new();
    candidates(&bands, &starts, |k, l| {
        let (i, parts, a) = &shapes[k];
        let (j, others, b) = &shapes[l];
        if !overlap(a, b) {
            return;
        }
        let found = drawn_crossings(*i, parts, *j, others, &shown);
        if !found.is_empty() {
            crossings.push((k, l, found));
        }
    });
    crossings.sort_unstable_by_key(|(k, l, _)| (*k, *l));
    snaps.extend(crossings.into_iter().flat_map(|(_, _, found)| found));
    snaps
}

/// Where object `i`'s parts cross object `j`'s on the page: named as
/// `query snap` names them, counted over all of both, and kept where a
/// part the page draws of each crosses there. A crossing merged with one
/// of geometry not drawn, at the same point, is kept by the drawn one.
fn drawn_crossings(
    i: usize,
    parts: &[Part],
    j: usize,
    others: &[Part],
    shown: &dyn Fn(usize, Option<&str>) -> bool,
) -> Vec<DisplaySnap> {
    intersections_drawn(parts, others, false, |p, o| {
        shown(i, Some(&p.path)) && shown(j, Some(&o.path))
    })
    .into_iter()
    .map(|point| DisplaySnap {
        object: i,
        snap: SnapKind::Intersection,
        which: point.which,
        with: Some(j),
        at: point.at,
    })
    .collect()
}

/// The places among `list`'s items of the fills on the page itself that a
/// line or a curve draws, a polyline with width, a solid or a donut, whose
/// edges the nearest snap finds a point on as it does along a stroke: not
/// text's, a hatch's, which AutoCAD snaps to none of while `OSNAPHATCH` is
/// 0, or an arrowhead's.
pub(crate) fn edge_fills(sheet: &Sheet, list: &DisplayList) -> Vec<usize> {
    list.items
        .iter()
        .enumerate()
        .filter(|(_, item)| {
            item.viewport.is_none() && matches!(item.shape, Shape::Fill { .. } | Shape::Mask { .. })
        })
        .filter(|(_, item)| {
            matches!(
                drawer(sheet, item),
                Some(
                    Object::Polyline(_)
                        | Object::Solid(_)
                        | Object::Donut(_)
                        | Object::RevisionCloud(_)
                        | Object::Wipeout(_)
                )
            )
        })
        .map(|(k, _)| k)
        .collect()
}

/// The object that draws `item`: the sheet's own, or the one in its
/// insert's block, or in a block nested in it, that it names.
fn drawer<'a>(sheet: &'a Sheet, item: &Item) -> Option<&'a Object> {
    let mut object = sheet.objects.get(item.object)?;
    for k in item.part.into_iter().chain(item.nested.iter().copied()) {
        let Object::Insert(insert) = object else {
            return None;
        };
        let block = sheet.blocks.iter().find(|b| b.name == insert.block)?;
        object = block.objects.get(k)?;
    }
    Some(object)
}

/// The places in its blocks a snap's or a part's path passes through:
/// `objects[3].objects[1].to` is `[3, 1]`; empty for an object's own.
fn chain_of(path: &str) -> Vec<usize> {
    path.split('.')
        .map_while(|step| {
            step.strip_prefix("objects[")?
                .strip_suffix(']')?
                .parse()
                .ok()
        })
        .collect()
}

/// A box on the paper: its least and its greatest corner.
type Box2 = ([f64; 2], [f64; 2]);

/// Index the parts the page draws, retaining the original padded XY box
/// of the whole object. It still gates the display list: the broader
/// tolerance used in the search (which includes Z) must not add snaps.
fn index_parts<'a>(
    shape: usize,
    parts: impl Iterator<Item = &'a Part>,
    bands: &mut Vec<Band>,
) -> Option<Box2> {
    let mut out: Option<Box2> = None;
    for part in parts {
        let (low, high) = part.curve.extents();
        bands.push(Band::of(shape, &part.curve, low, high));
        let (min, max) = out.get_or_insert(([low[0], low[1]], [high[0], high[1]]));
        for axis in 0..2 {
            min[axis] = min[axis].min(low[axis]);
            max[axis] = max[axis].max(high[axis]);
        }
    }
    let (min, max) = out?;
    let size = [min[0], min[1], max[0], max[1]]
        .iter()
        .fold(1.0_f64, |most, v| most.max(v.abs()));
    let pad = 1e-9 * size;
    Some(([min[0] - pad, min[1] - pad], [max[0] + pad, max[1] + pad]))
}

fn overlap(a: &Box2, b: &Box2) -> bool {
    a.0[0] <= b.1[0] && b.0[0] <= a.1[0] && a.0[1] <= b.1[1] && b.0[1] <= a.1[1]
}

/// Over an interval in x a straight segment stays in a narrow band about
/// a straight line. A curve (or a segment seen end on) uses its whole box
/// as a horizontal band. Both can be searched in the same staircases.
#[derive(Clone, Copy)]
struct Band {
    shape: usize,
    x: [f64; 2],
    y: [f64; 2],
    margin: f64,
}

impl Band {
    fn of(shape: usize, curve: &Curve, low: [f64; 3], high: [f64; 3]) -> Self {
        // Include Z as scale_of does. Allow for meetings' perpendicular
        // tolerance, holds' 1e-9 of the segment past an end (at most twice
        // the scale in either coordinate), and rounding.
        let size = low.iter().chain(&high).fold(1.0_f64, |s, c| s.max(c.abs()));
        let pad = 4e-9 * (1.0 + size);
        let x = [low[0] - pad, high[0] + pad];
        match curve {
            Curve::Segment { a, b } if high[0] - low[0] > 2.0 * pad => {
                let y = if a[0] <= b[0] {
                    [a[1], b[1]]
                } else {
                    [b[1], a[1]]
                };
                // Stretch the centre line to the padded x span. Its ends
                // move by pad, and a nearby point can be another pad away
                // horizontally. Convert both to height using the *stretched*
                // slope. For a span narrower than the padding, including
                // vertical lines, the plain box is already tight enough.
                let fraction = 2.0 * pad / (x[1] - x[0]);
                Self {
                    shape,
                    x,
                    y,
                    margin: pad + (y[1] - y[0]).abs() * fraction,
                }
            }
            _ => {
                let half = (high[1] - low[1]) * 0.5;
                Self {
                    shape,
                    x,
                    y: [low[1] + half; 2],
                    margin: half + pad,
                }
            }
        }
    }

    fn heights(&self, x: [f64; 2]) -> [f64; 2] {
        if self.y[0] == self.y[1] {
            return self.y;
        }
        x.map(|at| {
            self.y[0] + (self.y[1] - self.y[0]) * ((at - self.x[0]) / (self.x[1] - self.x[0]))
        })
    }

    fn covers(&self, x: [f64; 2]) -> bool {
        self.x[0] <= x[0] && self.x[1] >= x[1]
    }

    fn clip(&self, x: [f64; 2]) -> Option<[f64; 2]> {
        let span = [self.x[0].max(x[0]), self.x[1].min(x[1])];
        (span[0] <= span[1]).then_some(span)
    }

    /// Linear differences have their extrema at the ends. All of one
    /// band is below the other iff it is below at both ends.
    fn below(&self, other: &Self, x: [f64; 2]) -> bool {
        let [a, b] = self.heights(x);
        let [c, d] = other.heights(x);
        let gap = self.margin + other.margin;
        a + gap < c && b + gap < d
    }
}

/// A balanced tree over the distinct ends of the bands. Store a band in
/// the highest slabs it spans, O(log n) places. Search down the same
/// paths: wherever two bands meet, at the first slab either spans, the
/// other is still searching. No list of box-overlapping pairs is built.
struct Slab {
    x: [f64; 2],
    stairs: Vec<Vec<usize>>,
    children: Option<Box<[Slab; 2]>>,
}

impl Slab {
    fn build(ends: &[f64], bands: &[Band], mut here: Vec<usize>) -> Self {
        let x = [ends[0], ends[ends.len() - 1]];
        let mut left = Vec::new();
        let mut right = Vec::new();
        let middle = ends.len() / 2;
        let split = ends[middle];
        here.retain(|&i| {
            let b = &bands[i];
            if b.covers(x) {
                return true;
            }
            if b.x[0] < split {
                left.push(i);
            }
            if b.x[1] > split {
                right.push(i);
            }
            false
        });
        let children = (!left.is_empty() || !right.is_empty()).then(|| {
            Box::new([
                Self::build(&ends[..=middle], bands, left),
                Self::build(&ends[middle..], bands, right),
            ])
        });
        // Each staircase has the same bottom-to-top order throughout
        // the slab. Parallel diagonals need just one, however much their
        // boxes overlap. Set aside out-of-order bands for the next.
        here.sort_unstable_by(|&i, &j| {
            let a = bands[i].heights(x);
            let b = bands[j].heights(x);
            a[0].total_cmp(&b[0]).then_with(|| a[1].total_cmp(&b[1]))
        });
        let mut stairs = Vec::new();
        while !here.is_empty() {
            let mut stair: Vec<usize> = Vec::new();
            here.retain(|&i| {
                if let Some(&last) = stair.last() {
                    if !bands[last].below(&bands[i], x) {
                        return true;
                    }
                }
                stair.push(i);
                false
            });
            stairs.push(stair);
        }
        Self {
            x,
            stairs,
            children,
        }
    }

    fn search(&self, bands: &[Band], q: &Band, found: &mut impl FnMut(usize)) {
        let Some(x) = q.clip(self.x) else { return };
        for stair in &self.stairs {
            let first = stair.partition_point(|&i| bands[i].below(q, x));
            for &i in &stair[first..] {
                if q.below(&bands[i], x) {
                    break;
                }
                found(bands[i].shape);
            }
        }
        if !q.covers(self.x) {
            if let Some(children) = &self.children {
                for child in children.iter() {
                    child.search(bands, q, found);
                }
            }
        }
    }

    /// Would a search from q have found t? Follow just their shared
    /// path(s), stopping as soon as either spans a slab, as search does.
    fn finds(&self, q: &Band, t: &Band) -> bool {
        let Some(x) = q.clip(self.x).and_then(|x| t.clip(x)) else {
            return false;
        };
        if t.covers(self.x) {
            return !q.below(t, x) && !t.below(q, x);
        }
        !q.covers(self.x)
            && self
                .children
                .as_ref()
                .is_some_and(|children| children.iter().any(|child| child.finds(q, t)))
    }
}

/// Visit each candidate pair of objects once, earlier first. A single
/// row of marks handles repeated hits from multiple slabs or parts. For
/// hits on earlier objects, check the reverse search directly instead
/// of retaining all previous pairs, even on a dense sheet.
fn candidates(bands: &[Band], starts: &[usize], mut found: impl FnMut(usize, usize)) {
    if starts.len() < 3 {
        return;
    }
    let mut ends: Vec<_> = bands.iter().flat_map(|b| b.x).collect();
    ends.sort_unstable_by(f64::total_cmp);
    ends.dedup();
    let tree = Slab::build(&ends, bands, (0..bands.len()).collect());
    let mut seen = vec![usize::MAX; starts.len() - 1];
    let parts = |k: usize| &bands[starts[k]..starts[k + 1]];
    for q in bands {
        let k = q.shape;
        tree.search(bands, q, &mut |l| {
            if k == l || seen[l] == k {
                return;
            }
            seen[l] = k;
            if k < l {
                found(k, l);
            } else if !parts(l)
                .iter()
                .any(|a| parts(k).iter().any(|b| tree.finds(a, b)))
            {
                found(l, k);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs_of(boxes: &[Box2]) -> Vec<(usize, usize)> {
        let bands: Vec<_> = boxes
            .iter()
            .enumerate()
            .map(|(shape, (a, b))| Band {
                shape,
                x: [a[0], b[0]],
                y: [(a[1] + b[1]) * 0.5; 2],
                margin: (b[1] - a[1]) * 0.5,
            })
            .collect();
        let starts: Vec<_> = (0..=bands.len()).collect();
        let mut pairs = Vec::new();
        candidates(&bands, &starts, |a, b| pairs.push((a, b)));
        pairs.sort_unstable();
        pairs
    }

    fn square(x: f64, y: f64, side: f64) -> Box2 {
        ([x, y], [x + side, y + side])
    }

    #[test]
    fn the_slabs_find_every_overlapping_pair_once() {
        // Small boxes in a row, one overlapping the first, two long ones
        // across many slabs, and one touching another only at an edge.
        let mut boxes: Vec<Box2> = (0..200)
            .map(|i| square(i as f64 * 10.0, 0.0, 4.0))
            .collect();
        boxes.push(square(3.0, 3.0, 4.0));
        boxes.push(([-1.0, 1.0], [2001.0, 2.0]));
        boxes.push(([500.0, -500.0], [501.0, 500.0]));
        boxes.push(square(14.0, 4.0, 1.0));
        let found = pairs_of(&boxes);
        let mut every = Vec::new();
        for a in 0..boxes.len() {
            for b in a + 1..boxes.len() {
                if overlap(&boxes[a], &boxes[b]) {
                    every.push((a, b));
                }
            }
        }
        assert_eq!(found, every);
        assert!(found.contains(&(0, 200)));
        assert!(found.contains(&(201, 202)));
        assert!(found.contains(&(1, 203)));
    }

    #[test]
    fn long_thin_boxes_are_found_as_short_ones_are() {
        // Long lines one above another, a few upright ones across them, and
        // a box round them all.
        let mut boxes: Vec<Box2> = (0..300)
            .map(|i| ([0.0, i as f64], [1000.0, i as f64 + 0.5]))
            .collect();
        boxes.extend((0..5).map(|i| {
            (
                [i as f64 * 200.0 + 50.0, 10.0],
                [i as f64 * 200.0 + 50.0, 20.2],
            )
        }));
        boxes.push(([-5.0, -5.0], [1005.0, 305.0]));
        let found = pairs_of(&boxes);
        let mut every = Vec::new();
        for a in 0..boxes.len() {
            for b in a + 1..boxes.len() {
                if overlap(&boxes[a], &boxes[b]) {
                    every.push((a, b));
                }
            }
        }
        assert_eq!(found, every);
        assert!(found.contains(&(10, 300)) && found.contains(&(20, 304)));
    }

    fn line(a: [f64; 3], b: [f64; 3]) -> Curve {
        Curve::Segment { a, b }
    }

    /// Test the search separately from sheet parsing. Keep the candidates,
    /// including any which do not turn out to cross, to check uniqueness
    /// and the amount of work left for drawn_crossings.
    fn indexed(shapes: &[Vec<Part>]) -> Vec<(usize, usize)> {
        let mut bands = Vec::new();
        let mut starts = vec![0];
        for (k, parts) in shapes.iter().enumerate() {
            index_parts(k, parts.iter(), &mut bands).unwrap();
            starts.push(bands.len());
        }
        let mut pairs = Vec::new();
        candidates(&bands, &starts, |i, j| {
            assert!(i < j);
            pairs.push((i, j));
        });
        pairs.sort_unstable();
        assert!(pairs.windows(2).all(|p| p[0] != p[1]));
        pairs
    }

    fn part(curve: Curve) -> Part {
        Part {
            curve,
            path: String::new(),
            blocks: Vec::new(),
        }
    }

    #[test]
    fn the_search_gives_the_same_crossings_as_every_pair() {
        use crate::geometry::curve::BSpline;
        use std::f64::consts::{PI, TAU};

        let mut seed = 165_u32;
        let mut random = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            f64::from(seed % 101) - 50.0
        };
        for origin in [0.0, 1e9] {
            let p = |x, y| [origin + x, origin + y, 0.0];
            let gap = 0.5e-9 * (origin + 40.0);
            let mut shapes: Vec<_> = [
                line(p(-40.0, 0.0), p(-gap, 0.0)),
                line(p(0.0, -40.0), p(0.0, 40.0)),
                line(p(40.0, 0.0), p(-30.0, 0.0)),
                line(p(30.0, 30.0), p(-30.0, -30.0)),
                line(p(0.00001, 40.0), p(0.0, -40.0)),
                line([origin, origin, -1.0], [origin, origin, 1.0]),
                line(p(0.0, 0.0), p(0.0, 0.0)),
                line([origin, origin, 10.0], [origin + 20.0, origin, 10.0]),
                Curve::Arc {
                    center: p(0.0, 0.0),
                    radius: 20.0,
                    start: 0.0,
                    sweep: TAU,
                },
                Curve::Arc {
                    center: p(10.0, 0.0),
                    radius: 16.0,
                    start: 0.5,
                    sweep: PI,
                },
                Curve::Ellipse {
                    center: p(-5.0, 6.0),
                    major: [12.0, 16.0],
                    minor: [-8.0, 6.0],
                    start: 0.0,
                    sweep: TAU,
                },
                Curve::Spline(BSpline::new(
                    2,
                    vec![p(-20.0, -10.0), p(0.0, 35.0), p(10.0, -10.0)],
                    vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
                )),
            ]
            .into_iter()
            .map(|c| vec![part(c)])
            .collect();
            for n in 0..60 {
                let mut last = p(random(), random());
                let mut parts = Vec::new();
                for _ in 0..if n % 5 == 0 { 6 } else { 1 } {
                    let next = p(random(), random());
                    parts.push(part(line(last, next)));
                    last = next;
                }
                shapes.push(parts);
            }
            let cross = |(i, j): (usize, usize)| {
                drawn_crossings(i, &shapes[i], j, &shapes[j], &|_, _| true)
            };
            assert_eq!(cross((0, 1)).len(), 1, "endpoint within tolerance");
            let all = (0..shapes.len()).flat_map(|i| (i + 1..shapes.len()).map(move |j| (i, j)));
            let expected: Vec<_> = all.flat_map(cross).collect();
            let found: Vec<_> = indexed(&shapes).into_iter().flat_map(cross).collect();
            assert_eq!(found, expected);
        }
    }

    #[test]
    fn parallel_diagonals_only_test_the_lines_across_them() {
        const N: usize = 2048;
        for (run, rise) in [
            (4096.0, 4096.0),
            (4096.0, 4096.0 * 37_f64.to_radians().tan()),
            (4096000.0, -4096.0),
        ] {
            // Swap axes in the last case for nearly vertical lines.
            let p = |x, y| {
                if rise < 0.0 {
                    [y, x, 0.0]
                } else {
                    [x, y, 0.0]
                }
            };
            let mut shapes: Vec<_> = (0..N)
                .map(|i| {
                    let y = i as f64;
                    vec![part(line(p(0.0, y), p(run, y + rise)))]
                })
                .collect();
            assert!(indexed(&shapes).is_empty());
            for x in [run / 4.0, 3.0 * run / 4.0] {
                shapes.push(vec![part(line(p(x, -4100.0), p(x, 6200.0)))]);
            }
            let pairs = indexed(&shapes);
            assert_eq!(pairs.len(), 2 * N);
            for (i, j) in pairs {
                assert!(i < N && j >= N);
                assert_eq!(
                    drawn_crossings(i, &shapes[i], j, &shapes[j], &|_, _| true).len(),
                    1
                );
            }
        }
    }

    #[test]
    fn a_path_names_the_places_in_its_blocks() {
        assert_eq!(chain_of("objects[3].objects[1].to"), vec![3, 1]);
        assert_eq!(chain_of("objects[2]"), vec![2]);
        assert_eq!(chain_of("points[2]"), Vec::<usize>::new());
        assert_eq!(chain_of(""), Vec::<usize>::new());
    }
}
