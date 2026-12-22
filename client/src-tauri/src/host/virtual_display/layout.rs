// Place only the requesting session's display, flush against an occupied edge.
// Anchoring to an actual monitor also works for L-shaped physical desktops.
pub(super) type Rect = (i32, i32, i32, i32);

pub(super) fn origin(side: u8, (w, h): (i32, i32), others: &[Rect]) -> Option<(i32, i32)> {
    if w <= 0 || h <= 0 {
        return None;
    }
    let &(x, y, a, b) =
        others
            .iter()
            .filter(|r| r.2 > 0 && r.3 > 0)
            .min_by_key(|&&(x, y, a, b)| match side {
                1 => x,
                2 => -(x + a),
                3 => y,
                _ => -(y + b),
            })?;
    match side {
        1 => Some((x - w, y)),
        2 => Some((x + a, y)),
        3 => Some((x, y - h)),
        4 => Some((x, y + b)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn independent_edges() {
        let monitors = [(-1280, 40, 1280, 720), (0, 0, 1920, 1080)];
        let pos = |side| origin(side, (800, 600), &monitors);
        assert_eq!(pos(1), Some((-2080, 40)));
        assert_eq!(pos(2), Some((1920, 0)));
        assert_eq!(pos(3), Some((0, -600)));
        assert_eq!(pos(4), Some((0, 1080)));
        assert_eq!(pos(0), None);
        assert_eq!(origin(1, (1, 1), &[]), None);
    }
}
