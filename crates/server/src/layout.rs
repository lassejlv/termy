//! How a tab's panes share its area: a tree of splits, each dividing its rectangle between two
//! children along an axis at a ratio, with a divider between them. Pure geometry: where every
//! pane and divider sits, the pane next to another on a side, moving and evening out dividers,
//! and adding and removing panes.

use termy_engine::config::Side;

pub type PaneId = u32;

/// Points between two panes: the divider line.
pub const DIVIDER: f32 = 1.0;
/// The least a pane keeps along a split, in points, when a divider moves.
pub const MIN_PANE: f32 = 48.0;

/// Which way a split lays its children out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    /// Side by side, a divider running down between them.
    Row,
    /// One above the other, a divider running across.
    Column,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Pane(PaneId),
    Split {
        axis: Axis,
        /// The first child's share of the split, 0–1.
        ratio: f32,
        children: Box<[Node; 2]>,
    },
}

/// `[x, y, w, h]` in points.
pub type Rect = [f32; 4];

/// A divider as laid out: the split it belongs to (its place in a depth-first walk), its
/// axis, where it is drawn, and the stretch of its split it moves along.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Divider {
    pub split: usize,
    pub axis: Axis,
    pub rect: Rect,
    /// Start and length of the split along its axis, dividers included.
    pub span: (f32, f32),
}

impl Node {
    /// The panes in order, depth first.
    pub fn panes(&self, out: &mut Vec<PaneId>) {
        match self {
            Node::Pane(id) => out.push(*id),
            Node::Split { children, .. } => children.iter().for_each(|c| c.panes(out)),
        }
    }

    /// Lays the tree out in `area`: every pane's rectangle and every divider.
    pub fn lay_out(
        &self,
        area: Rect,
        panes: &mut Vec<(PaneId, Rect)>,
        dividers: &mut Vec<Divider>,
    ) {
        let mut split = 0;
        self.lay_out_from(area, &mut split, panes, dividers);
    }

    fn lay_out_from(
        &self,
        [x, y, w, h]: Rect,
        split: &mut usize,
        panes: &mut Vec<(PaneId, Rect)>,
        dividers: &mut Vec<Divider>,
    ) {
        match self {
            Node::Pane(id) => panes.push((*id, [x, y, w, h])),
            Node::Split {
                axis,
                ratio,
                children,
            } => {
                let index = *split;
                *split += 1;
                let (len, start) = match axis {
                    Axis::Row => (w, x),
                    Axis::Column => (h, y),
                };
                let room = (len - DIVIDER).max(0.0);
                let min = (room / 2.).min(1.);
                let first = (room * ratio).round().clamp(min, room - min);
                let second = room - first;
                let (a, line, b) = match axis {
                    Axis::Row => (
                        [x, y, first, h],
                        [x + first, y, DIVIDER, h],
                        [x + first + DIVIDER, y, second, h],
                    ),
                    Axis::Column => (
                        [x, y, w, first],
                        [x, y + first, w, DIVIDER],
                        [x, y + first + DIVIDER, w, second],
                    ),
                };
                dividers.push(Divider {
                    split: index,
                    axis: *axis,
                    rect: line,
                    span: (start, len),
                });
                children[0].lay_out_from(a, split, panes, dividers);
                children[1].lay_out_from(b, split, panes, dividers);
            }
        }
    }

    /// Puts `new` beside `at` along `axis` (after it), halving `at`'s place. Whether `at`
    /// was found.
    pub fn split(&mut self, at: PaneId, new: PaneId, axis: Axis) -> bool {
        self.divide(at, new, axis, 0.5, false)
    }

    pub(crate) fn divide(
        &mut self,
        at: PaneId,
        new: PaneId,
        axis: Axis,
        share: f32,
        before: bool,
    ) -> bool {
        match self {
            Node::Pane(id) if *id == at => {
                let (a, b) = if before { (new, at) } else { (at, new) };
                *self = Node::Split {
                    axis,
                    ratio: if before { share } else { 1.0 - share },
                    children: Box::new([Node::Pane(a), Node::Pane(b)]),
                };
                true
            }
            Node::Pane(_) => false,
            Node::Split { children, .. } => children
                .iter_mut()
                .any(|c| c.divide(at, new, axis, share, before)),
        }
    }

    /// Gives the branch containing `id` a share of its nearest matching split.
    pub(crate) fn set_share(
        &mut self,
        id: PaneId,
        along: Option<Axis>,
        share: f32,
    ) -> Option<bool> {
        match self {
            Self::Pane(pane) => (*pane == id).then_some(false),
            Self::Split {
                axis,
                ratio,
                children,
            } => {
                for (i, child) in children.iter_mut().enumerate() {
                    if let Some(done) = child.set_share(id, along, share) {
                        if done || along.is_some_and(|a| a != *axis) {
                            return Some(done);
                        }
                        *ratio = if i == 0 { share } else { 1.0 - share };
                        return Some(true);
                    }
                }
                None
            }
        }
    }

    /// Takes pane `id` out; its sibling takes the split's whole place. Whether it was found
    /// (the last pane can't be removed: the caller closes the tab instead).
    pub fn remove(&mut self, id: PaneId) -> bool {
        let Node::Split { children, .. } = self else {
            return false;
        };
        if let Some(i) = children.iter().position(|c| *c == Node::Pane(id)) {
            let keep = std::mem::replace(&mut children[1 - i], Node::Pane(0));
            *self = keep;
            return true;
        }
        children.iter_mut().any(|c| c.remove(id))
    }

    /// The ratio of split `index` (depth first), to move it.
    pub fn ratio_mut(&mut self, index: usize) -> Option<&mut f32> {
        let mut at = 0;
        self.ratio_from(index, &mut at)
    }

    fn ratio_from(&mut self, index: usize, at: &mut usize) -> Option<&mut f32> {
        let Node::Split {
            ratio, children, ..
        } = self
        else {
            return None;
        };
        if *at == index {
            return Some(ratio);
        }
        *at += 1;
        let [a, b] = &mut **children;
        match a.ratio_from(index, at) {
            Some(r) => Some(r),
            None => b.ratio_from(index, at),
        }
    }

    /// Moves the divider of pane `id`'s nearest split on `side`'s axis by `by` points
    /// towards `side`, keeping both sides at least `MIN_PANE`. `area` is the tree's area.
    /// Whether anything moved.
    pub fn resize(&mut self, id: PaneId, side: Side, by: f32, area: Rect) -> bool {
        let axis = match side {
            Side::Left | Side::Right => Axis::Row,
            Side::Up | Side::Down => Axis::Column,
        };
        let sign = match side {
            Side::Left | Side::Up => -1.0,
            Side::Right | Side::Down => 1.0,
        };
        let (mut panes, mut dividers) = (Vec::new(), Vec::new());
        self.lay_out(area, &mut panes, &mut dividers);
        let Some(index) = self.nearest_split(id, axis) else {
            return false;
        };
        let Some(d) = dividers.iter().find(|d| d.split == index).copied() else {
            return false;
        };
        let Some(ratio) = self.ratio_mut(index) else {
            return false;
        };
        let before = *ratio;
        *ratio = clamp_ratio(before + sign * by / (d.span.1 - DIVIDER).max(1.0), d.span.1);
        *ratio != before
    }

    /// The deepest split on `axis` that holds pane `id`, by depth-first index.
    fn nearest_split(&self, id: PaneId, axis: Axis) -> Option<usize> {
        let mut at = 0;
        let mut found = None;
        self.nearest_from(id, axis, &mut at, &mut found);
        found
    }

    fn nearest_from(
        &self,
        id: PaneId,
        axis: Axis,
        at: &mut usize,
        found: &mut Option<usize>,
    ) -> bool {
        let Node::Split {
            axis: own,
            children,
            ..
        } = self
        else {
            return matches!(self, Node::Pane(p) if *p == id);
        };
        let index = *at;
        *at += 1;
        // Every child, so the split indices after this one count on.
        let mut inside = false;
        for child in children.iter() {
            inside |= child.nearest_from(id, axis, at, found);
        }
        if inside && *own == axis && found.is_none() {
            *found = Some(index);
        }
        inside
    }

    /// Every split's ratio, depth first.
    pub fn ratios(&self, out: &mut Vec<f32>) {
        if let Node::Split {
            ratio, children, ..
        } = self
        {
            out.push(*ratio);
            children.iter().for_each(|c| c.ratios(out));
        }
    }

    /// Gives every split the ratio at its depth-first place in `ratios`. Whether `ratios`
    /// holds exactly one ratio strictly between 0 and 1 per split; nothing changes otherwise.
    pub fn set_ratios(&mut self, ratios: &[f32]) -> bool {
        let mut own = Vec::new();
        self.ratios(&mut own);
        if own.len() != ratios.len() || !ratios.iter().all(|r| *r > 0.0 && *r < 1.0) {
            return false;
        }
        for (index, &value) in ratios.iter().enumerate() {
            if let Some(ratio) = self.ratio_mut(index) {
                *ratio = value;
            }
        }
        true
    }

    /// Gives every pane along a run of same-axis splits an equal share.
    pub fn equalize(&mut self) {
        if let Node::Split {
            axis,
            ratio,
            children,
        } = self
        {
            let (na, nb) = (children[0].run(*axis), children[1].run(*axis));
            *ratio = na as f32 / (na + nb) as f32;
            children.iter_mut().for_each(Node::equalize);
        }
    }

    /// Panes this node adds along `axis`: a split on the same axis adds both its children's.
    fn run(&self, axis: Axis) -> usize {
        match self {
            Node::Split {
                axis: own,
                children,
                ..
            } if *own == axis => children.iter().map(|c| c.run(axis)).sum(),
            _ => 1,
        }
    }
}

/// A divider's ratio kept so both sides of a split `len` points long have `MIN_PANE`.
pub fn clamp_ratio(ratio: f32, len: f32) -> f32 {
    let room = (len - DIVIDER).max(1.0);
    let min = (MIN_PANE / room).min(0.5);
    ratio.clamp(min, 1.0 - min)
}

/// The pane next to `from` on `side`: of the panes whose edge touches `from`'s on that side,
/// the one sharing the longest stretch with it (then the one nearest the top left).
pub fn neighbor(panes: &[(PaneId, Rect)], from: PaneId, side: Side) -> Option<PaneId> {
    let &(_, [x, y, w, h]) = panes.iter().find(|(id, _)| *id == from)?;
    let touch = DIVIDER + 1.0;
    panes
        .iter()
        .filter(|(id, _)| *id != from)
        .filter_map(|&(id, [ox, oy, ow, oh])| {
            let (adjacent, shared) = match side {
                Side::Left => ((ox + ow - x).abs() <= touch, overlap(y, h, oy, oh)),
                Side::Right => ((x + w - ox).abs() <= touch, overlap(y, h, oy, oh)),
                Side::Up => ((oy + oh - y).abs() <= touch, overlap(x, w, ox, ow)),
                Side::Down => ((y + h - oy).abs() <= touch, overlap(x, w, ox, ow)),
            };
            (adjacent && shared > 0.0).then_some((id, shared, ox + oy))
        })
        .max_by(|a, b| a.1.total_cmp(&b.1).then(b.2.total_cmp(&a.2)))
        .map(|(id, ..)| id)
}

fn overlap(a: f32, alen: f32, b: f32, blen: f32) -> f32 {
    (a + alen).min(b + blen) - a.max(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = [0.0, 0.0, 801.0, 601.0];

    fn laid(node: &Node) -> (Vec<(PaneId, Rect)>, Vec<Divider>) {
        let (mut p, mut d) = (Vec::new(), Vec::new());
        node.lay_out(AREA, &mut p, &mut d);
        (p, d)
    }

    /// 1 | 2 over 3: pane 1 on the left, 2 above 3 on the right.
    fn three() -> Node {
        let mut n = Node::Pane(1);
        assert!(n.split(1, 2, Axis::Row));
        assert!(n.split(2, 3, Axis::Column));
        n
    }

    #[test]
    fn splits_halve_their_pane_and_leave_a_divider_between() {
        let (panes, dividers) = laid(&three());
        assert_eq!(
            panes,
            [
                (1, [0.0, 0.0, 400.0, 601.0]),
                (2, [401.0, 0.0, 400.0, 300.0]),
                (3, [401.0, 301.0, 400.0, 300.0]),
            ]
        );
        assert_eq!(dividers.len(), 2);
        assert_eq!(dividers[0].rect, [400.0, 0.0, 1.0, 601.0]);
        assert_eq!(dividers[1].rect, [401.0, 300.0, 400.0, 1.0]);
        assert_eq!(dividers[1].span, (0.0, 601.0));
    }

    #[test]
    fn panes_and_dividers_cover_the_area_without_gaps() {
        let (panes, dividers) = laid(&three());
        let area: f32 = panes.iter().map(|(_, r)| r[2] * r[3]).sum::<f32>()
            + dividers.iter().map(|d| d.rect[2] * d.rect[3]).sum::<f32>();
        assert_eq!(area, AREA[2] * AREA[3]);
    }

    #[test]
    fn the_neighbor_on_a_side_shares_an_edge_and_the_longest_stretch() {
        let (panes, _) = laid(&three());
        assert_eq!(neighbor(&panes, 1, Side::Right), Some(2));
        assert_eq!(neighbor(&panes, 3, Side::Left), Some(1));
        assert_eq!(neighbor(&panes, 2, Side::Down), Some(3));
        assert_eq!(neighbor(&panes, 3, Side::Up), Some(2));
        assert_eq!(neighbor(&panes, 1, Side::Left), None);
        assert_eq!(neighbor(&panes, 2, Side::Up), None);
    }

    #[test]
    fn removing_a_pane_gives_its_place_to_its_sibling() {
        let mut n = three();
        assert!(n.remove(2));
        let (panes, _) = laid(&n);
        assert_eq!(
            panes,
            [
                (1, [0.0, 0.0, 400.0, 601.0]),
                (3, [401.0, 0.0, 400.0, 601.0])
            ]
        );
        assert!(n.remove(1));
        assert_eq!(n, Node::Pane(3));
        assert!(!n.remove(3));
    }

    #[test]
    fn resizing_moves_the_nearest_divider_on_the_sides_axis_within_limits() {
        let mut n = three();
        assert!(n.resize(3, Side::Up, 100.0, AREA));
        let (panes, _) = laid(&n);
        assert_eq!(panes[1].1[3], 200.0);
        assert!(n.resize(3, Side::Left, 100.0, AREA));
        let (panes, _) = laid(&n);
        assert_eq!(panes[0].1[2], 300.0);
        for _ in 0..50 {
            n.resize(1, Side::Left, 100.0, AREA);
        }
        let (panes, _) = laid(&n);
        assert!(panes[0].1[2] >= MIN_PANE - 1.0, "{panes:?}");
        assert!(!Node::Pane(1).resize(1, Side::Left, 10.0, AREA));
    }

    #[test]
    fn equalizing_shares_a_run_of_same_axis_splits_evenly() {
        let mut n = Node::Pane(1);
        n.split(1, 2, Axis::Row);
        n.split(2, 3, Axis::Row);
        n.equalize();
        let (panes, _) = laid(&n);
        let widths: Vec<f32> = panes.iter().map(|(_, r)| r[2]).collect();
        assert!(
            widths.iter().all(|w| (w - 266.0).abs() <= 1.0),
            "{widths:?}"
        );
    }

    #[test]
    fn ratios_are_found_by_depth_first_index() {
        let mut n = three();
        *n.ratio_mut(1).expect("the second split") = 0.25;
        let (panes, _) = laid(&n);
        assert_eq!(panes[1].1[3], 150.0);
        assert!(n.ratio_mut(2).is_none());
    }

    #[test]
    fn ratios_round_trip_depth_first_and_reject_another_shape() {
        let mut n = three();
        assert!(n.set_ratios(&[0.3, 0.75]));
        let mut ratios = Vec::new();
        n.ratios(&mut ratios);
        assert_eq!(ratios, [0.3, 0.75]);
        let (panes, _) = laid(&n);
        assert_eq!(panes[0].1[2], 240.0);
        assert_eq!(panes[1].1[3], 450.0);
        let before = n.clone();
        assert!(!n.set_ratios(&[0.5]));
        assert!(!n.set_ratios(&[0.5, 1.0]));
        assert!(!n.set_ratios(&[f32::NAN, 0.5]));
        assert_eq!(n, before);
        assert!(Node::Pane(1).set_ratios(&[]));
    }
}
