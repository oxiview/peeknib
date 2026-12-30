//! Modifier hints use the current frame's hit boxes. Hidden controls never get
//! badges, and switching between a dock and a menu requires no parallel layout.
use super::{App, Canvas, Rect, Result, font, rect, with_alpha};
use crate::{bindings, preview::Action};
use oxiview::Size;

const HEIGHT: f64 = 20.;
const GAP: f64 = 4.;

fn overlaps(r: Rect, other: Rect) -> bool {
    let [l, t, r, b] = r.edges();
    let [x, y, u, v] = other.edges();
    l < u + GAP && x < r + GAP && t < v + 2. && y < b + 2.
}

fn place(
    size: Size,
    hit: Rect,
    width: f64,
    menu: bool,
    sidebar: bool,
    placed: &[Rect],
) -> Option<Rect> {
    let [l, t, r, b] = hit.edges();
    let right = size.width() - width - GAP;
    let bottom = size.height() - HEIGHT - GAP;
    if right < GAP || bottom < GAP || l >= size.width() || t >= size.height() || r <= 0. || b <= 0.
    {
        return None;
    }
    let center = ((l + r - width) * 0.5).round();
    let mid = ((t + b - HEIGHT) * 0.5).round();
    let inline = if menu {
        // Keep the menu's existing full shortcut at the far right.
        Some((r - width - 100., mid))
    } else if sidebar {
        Some((r - width - 6., mid))
    } else {
        None
    };
    let above = t - HEIGHT - GAP;
    let below = b + GAP;
    let (near, far) = if mid < size.height() * 0.5 {
        (below, above)
    } else {
        (above, below)
    };
    inline
        .into_iter()
        .chain([
            (center, near),
            (center, far),
            (r + GAP, mid),
            (l - width - GAP, mid),
            (center, near + (HEIGHT + GAP).copysign(near - mid)),
            (center, mid),
        ])
        .filter(|&(_, y)| y >= GAP && y <= bottom)
        .map(|(x, y)| rect(x.clamp(GAP, right), y, width, HEIGHT))
        .find(|&area| !placed.iter().any(|&other| overlaps(area, other)))
}

impl App {
    pub(super) fn hints(&self, c: &mut Canvas) -> Result {
        let m = self.keys.modifiers;
        if !(m.control || m.meta || m.alt) {
            return Ok(());
        }
        let p = c.p;
        let mut placed = Vec::new();
        let mut style = font(12., p.bg, 640);
        style.family = Some(r#"system-ui, "Apple Symbols", Menlo, monospace"#.into());
        // Prefer topmost controls when screen space is tight.
        for &(hit, action) in self.view.hits.0.iter().rev() {
            let action = match action {
                Action::Nav(i) => Action::Nav(i.saturating_sub(self.view.nav_top)),
                other => other,
            };
            let Some(label) = bindings::hint(action, m) else {
                continue;
            };
            let label = if label == "↵" { "Enter" } else { label };
            let measured = c
                .text
                .layout(label, &style, None)
                .map_err(crate::canvas::error)?;
            let width = (measured.size().width().ceil() + 13.).max(23.);
            let Some(area) = place(
                self.size,
                hit,
                width,
                self.menu,
                matches!(action, Action::Nav(_)),
                &placed,
            ) else {
                continue;
            };
            placed.push(area);
            let [x, y, _, _] = area.edges();
            c.fill(rect(x, y + 2., width, HEIGHT), 6., with_alpha(p.ink, 0.19))?;
            c.fill(area, 6., p.ink)?;
            c.outline(area, 6., with_alpha(p.bg, 0.48))?;
            c.put(
                &measured,
                x + (width - measured.size().width()) * 0.5,
                y + (HEIGHT - measured.size().height()) * 0.5,
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn badges_reflow_around_tight_docks_without_clipping() {
        let size = Size::new(323., 196.);
        for y in [3., 82., 160.] {
            let mut placed = Vec::new();
            for i in 0..7 {
                let area = place(
                    size,
                    rect(4. + i as f64 * 42., y, 40., 27.),
                    if i % 2 == 0 { 46. } else { 30. },
                    false,
                    false,
                    &placed,
                )
                .unwrap();
                let [l, t, r, b] = area.edges();
                assert!(l >= 0. && t >= 0. && r <= size.width() && b <= size.height());
                assert!(placed.iter().all(|&other| !overlaps(area, other)));
                placed.push(area);
            }
        }
    }
    #[test]
    fn menu_and_sidebar_hints_follow_their_rows() {
        let size = Size::new(940., 710.);
        let mut placed = Vec::new();
        for i in 0..9 {
            let y = 120. + i as f64 * 30.;
            for (menu, x, w) in [(true, 290., 520.), (false, 21., 197.)] {
                let r = place(size, rect(x, y, w, 28.), 26., menu, !menu, &placed).unwrap();
                let [left, top, right, bottom] = r.edges();
                assert!(left >= x && right <= x + w && top >= y && bottom <= y + 28.);
                placed.push(r);
            }
        }
    }
}
