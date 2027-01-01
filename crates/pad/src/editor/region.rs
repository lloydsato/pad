//! The outline around selected text.

use gpui::{Bounds, Path, PathBuilder, Pixels, Point, point, px};

/// Turns rectangles stacked on top of each other into shapes with round
/// corners, inside and out.
pub fn outline(rows: &[Bounds<Pixels>], radius: Pixels) -> Vec<Path> {
    let mut shapes = Vec::new();
    let mut start = 0;
    for end in 1..=rows.len() {
        let breaks = end == rows.len() || {
            let (above, below) = (&rows[end - 1], &rows[end]);
            below.top() > above.bottom() + px(0.5)
                || below.left() >= above.right()
                || below.right() <= above.left()
        };
        if breaks {
            shapes.extend(shape(&rows[start..end], radius));
            start = end;
        }
    }
    shapes
}

fn shape(rows: &[Bounds<Pixels>], radius: Pixels) -> Option<Path> {
    // Down the right side, then up the left one.
    let mut corners: Vec<Point<Pixels>> = Vec::with_capacity(rows.len() * 4);
    for row in rows {
        corners.push(point(row.right(), row.top()));
        corners.push(point(row.right(), row.bottom()));
    }
    for row in rows.iter().rev() {
        corners.push(point(row.left(), row.bottom()));
        corners.push(point(row.left(), row.top()));
    }
    // Rows meet exactly, whatever rounding did to their edges.
    for pair in corners.chunks_exact_mut(2).collect::<Vec<_>>().windows(2) {
        debug_assert_eq!(pair[0][1].x, pair[0][0].x);
    }
    straighten(&mut corners);
    if corners.len() < 4 {
        return None;
    }

    let mut path = PathBuilder::fill();
    let count = corners.len();
    for index in 0..count {
        let corner = corners[index];
        let before = corners[(index + count - 1) % count];
        let after = corners[(index + 1) % count];
        let (from, to) = (
            towards(corner, before, radius),
            towards(corner, after, radius),
        );
        if index == 0 {
            path.move_to(from);
        } else {
            path.line_to(from);
        }
        path.curve_to(to, corner);
    }
    path.close();
    path.build().ok()
}

/// Drops corners that are none, because both sides go in the same direction.
fn straighten(corners: &mut Vec<Point<Pixels>>) {
    let near = |a: Pixels, b: Pixels| (a - b).abs() < px(0.01);
    loop {
        let count = corners.len();
        let needless = (0..count).find(|&index| {
            let before = corners[(index + count - 1) % count];
            let corner = corners[index];
            let after = corners[(index + 1) % count];
            (near(before.x, corner.x) && near(corner.x, after.x))
                || (near(before.y, corner.y) && near(corner.y, after.y))
        });
        match needless {
            Some(index) if count > 4 => {
                corners.remove(index);
            }
            _ => return,
        }
    }
}

/// A point on the way from one corner to the next, at most halfway.
fn towards(from: Point<Pixels>, to: Point<Pixels>, distance: Pixels) -> Point<Pixels> {
    let (x, y) = (to.x - from.x, to.y - from.y);
    let length = x.abs().max(y.abs());
    if length <= px(0.0) {
        return from;
    }
    let share = (distance / length).min(0.5);
    point(from.x + x * share, from.y + y * share)
}

#[cfg(test)]
mod tests {
    use gpui::{bounds, size};

    use super::*;

    fn row(index: i32, left: f32, right: f32) -> Bounds<Pixels> {
        bounds(
            point(px(left), px(index as f32 * 20.0)),
            size(px(right - left), px(20.0)),
        )
    }

    #[test]
    fn rows_that_touch_become_one_shape() {
        let rows = [row(0, 50.0, 90.0), row(1, 0.0, 120.0), row(2, 0.0, 30.0)];
        assert_eq!(outline(&rows, px(4.0)).len(), 1);
        // The end of one line and the start of the next have nothing in common.
        let apart = [row(0, 80.0, 90.0), row(1, 0.0, 30.0)];
        assert_eq!(outline(&apart, px(4.0)).len(), 2);
        let gap = [row(0, 0.0, 90.0), row(2, 0.0, 30.0)];
        assert_eq!(outline(&gap, px(4.0)).len(), 2);
        assert!(outline(&[], px(4.0)).is_empty());
    }

    #[test]
    fn straight_sides_have_no_corners() {
        let mut corners = vec![
            point(px(10.0), px(0.0)),
            point(px(10.0), px(20.0)),
            point(px(10.0), px(20.0)),
            point(px(10.0), px(40.0)),
            point(px(0.0), px(40.0)),
            point(px(0.0), px(0.0)),
        ];
        straighten(&mut corners);
        assert_eq!(corners.len(), 4);
    }
}
