//! Keeps the names drawn on the map (regions, routes, nodes) from
//! overlapping each other or the node icons.

use egui::{Align2, Pos2, Rect, Vec2};

/// A name that wants to be drawn at `anchor` (`align` says which point of the
/// text box sits there).
#[derive(Clone, Copy, Debug)]
pub struct Request {
    pub anchor: Pos2,
    pub size: Vec2,
    pub align: Align2,
}

/// Space kept free around every placed name.
const PAD: f32 = 2.0;
/// How many steps away from the wanted spot to look.
const RINGS: usize = 7;

/// Places the names in the order given (earlier ones win the good spots).
/// Each result is the text box, or `None` when no free spot was found
/// within `bounds`: that name is left out rather than drawn over another.
pub fn place(requests: &[Request], obstacles: &[Rect], bounds: Rect) -> Vec<Option<Rect>> {
    let mut placed: Vec<Rect> = Vec::new();
    let mut out = Vec::with_capacity(requests.len());
    for r in requests {
        let free = |rect: Rect| {
            !obstacles.iter().any(|o| o.intersects(rect))
                && !placed.iter().any(|p| p.expand(PAD).intersects(rect.expand(PAD)))
        };
        let wanted = r.align.anchor_size(r.anchor, r.size);
        let mut found = (bounds.contains(wanted.center()) && free(wanted)).then_some(wanted);
        if found.is_none() && bounds.contains(wanted.center()) {
            // Look around: up, down, sideways and diagonally, ever further out.
            let (sx, sy) = (r.size.x * 0.5 + PAD, r.size.y + PAD);
            'search: for k in 1..=RINGS {
                let k = k as f32;
                for (dx, dy) in [
                    (0.0, -1.0),
                    (0.0, 1.0),
                    (1.0, 0.0),
                    (-1.0, 0.0),
                    (1.0, -1.0),
                    (-1.0, -1.0),
                    (1.0, 1.0),
                    (-1.0, 1.0),
                ] {
                    let rect = wanted.translate(Vec2::new(dx * k * sx, dy * k * sy));
                    if bounds.contains_rect(rect) && free(rect) {
                        found = Some(rect);
                        break 'search;
                    }
                }
            }
        }
        if let Some(rect) = found {
            placed.push(rect);
        }
        out.push(found);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, vec2};

    fn req(x: f32, y: f32) -> Request {
        Request { anchor: pos2(x, y), size: vec2(60.0, 14.0), align: Align2::CENTER_CENTER }
    }
    const BOUNDS: Rect = Rect { min: pos2(0.0, 0.0), max: pos2(400.0, 300.0) };

    fn no_overlaps(rects: &[Option<Rect>]) -> bool {
        let r: Vec<Rect> = rects.iter().flatten().copied().collect();
        (0..r.len()).all(|i| (i + 1..r.len()).all(|j| !r[i].intersects(r[j])))
    }

    #[test]
    fn a_free_name_stays_where_it_was_asked() {
        let out = place(&[req(200.0, 100.0)], &[], BOUNDS);
        assert_eq!(out[0].unwrap().center(), pos2(200.0, 100.0));
    }

    #[test]
    fn names_on_the_same_spot_are_pushed_apart_and_never_overlap() {
        let reqs: Vec<Request> = (0..12).map(|_| req(200.0, 150.0)).collect();
        let out = place(&reqs, &[], BOUNDS);
        assert!(no_overlaps(&out));
        assert_eq!(out[0].unwrap().center(), pos2(200.0, 150.0), "the first keeps its place");
        assert!(out.iter().filter(|r| r.is_some()).count() >= 8, "most still fit");
        assert!(out.iter().flatten().all(|r| BOUNDS.contains_rect(*r) || r.center() == pos2(200.0, 150.0)));
    }

    #[test]
    fn names_avoid_obstacles_and_are_dropped_when_nothing_is_free() {
        let icon = Rect::from_center_size(pos2(200.0, 150.0), vec2(40.0, 40.0));
        let out = place(&[req(200.0, 150.0)], &[icon], BOUNDS);
        let r = out[0].unwrap();
        assert!(!r.intersects(icon));
        // A box so small that a second name cannot fit anywhere.
        let tiny = Rect::from_min_size(pos2(0.0, 0.0), vec2(70.0, 16.0));
        let out = place(&[req(35.0, 8.0), req(35.0, 8.0)], &[], tiny);
        assert!(out[0].is_some() && out[1].is_none());
    }

    #[test]
    fn earlier_requests_win_and_top_aligned_names_work() {
        let top = Request { anchor: pos2(100.0, 100.0), size: vec2(60.0, 14.0), align: Align2::CENTER_TOP };
        let out = place(&[top, req(100.0, 107.0)], &[], BOUNDS);
        let a = out[0].unwrap();
        assert_eq!((a.center().x, a.min.y), (100.0, 100.0));
        assert!(!a.intersects(out[1].unwrap()));
    }

    #[test]
    fn a_name_outside_the_bounds_is_not_drawn() {
        assert!(place(&[req(-50.0, 10.0)], &[], BOUNDS)[0].is_none());
    }
}
