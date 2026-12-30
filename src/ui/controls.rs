//! Native Luminous controls are shaped once per visual state at Retina density.
//! PeekNib's scene owns their hit regions and uses the same actions as the keyboard.
use crate::{
    appearance::{ViewMode, optics},
    canvas::*,
};
use oxiview::{
    Color, CornerRadii, IconName, PixelSize, Rect, RgbaImage, Size, UiTree, View,
    headless::render_headless_scene,
    luminous::{
        self, CometTrailOptions, DockItem, DualSpeedSegmented, LuminousSegmentOption, OpticalDock,
        StatusCapsule, with_alpha,
    },
    signal,
    style::{Length, Position},
    window::{Brush, Primitive},
};

#[derive(Default)]
pub struct Controls {
    dark: bool,
    dock: Option<RgbaImage>,
    modes: [Option<RgbaImage>; 3],
    saved: Option<RgbaImage>,
}

fn tile(view: View) -> Result<RgbaImage> {
    let mut tree = UiTree::new()?;
    let id = tree.mount(tree.root(), view)?;
    let mut style = tree.style(id)?.clone();
    style.layout.position = Position::Absolute;
    style.layout.inset.left = Length::Points(2.);
    style.layout.inset.top = Length::Points(2.);
    tree.set_style(id, style)?;
    tree.layout(Size::new(600., 128.))?;
    let b = tree.bounds(id)?.size();
    let size = Size::new(b.width().ceil() + 4., b.height().ceil() + 4.);
    let frame = tree.paint(size, 2.)?;
    render_headless_scene(
        &frame,
        PixelSize {
            width: (size.width() * 2.) as u32,
            height: (size.height() * 2.) as u32,
        },
    )
    .map_err(error)
}

impl Controls {
    pub fn prepare(&mut self, dark: bool) {
        if self.dark != dark {
            *self = Self {
                dark,
                ..Default::default()
            }
        }
    }
    pub fn dock(&mut self) -> Result<RgbaImage> {
        if let Some(img) = &self.dock {
            return Ok(img.clone());
        }
        let items = [
            ("open", "打开文件", IconName::Folder),
            ("search", "查找", IconName::Search),
            ("outline", "目录", IconName::Eye),
            ("external", "外部编辑器", IconName::ExternalLink),
            ("settings", "更多命令", IconName::Sliders),
        ]
        .into_iter()
        .map(|(name, label, icon)| DockItem::new(name, "", label, || {}).icon(icon))
        .collect();
        let img = tile(OpticalDock::new(optics(self.dark), items).view())?;
        self.dock = Some(img.clone());
        Ok(img)
    }
    pub fn modes(&mut self, mode: ViewMode) -> Result<RgbaImage> {
        let index = mode.index();
        if let Some(img) = &self.modes[index] {
            return Ok(img.clone());
        }
        let options = ["阅读", "写作", "对照"]
            .map(|name| LuminousSegmentOption::new(name, name))
            .to_vec();
        let toggle = DualSpeedSegmented::new(
            optics(self.dark),
            "视图",
            signal(index).map_err(error)?,
            options,
        )
        .map_err(error)?;
        let img = tile(toggle.view())?;
        self.modes[index] = Some(img.clone());
        Ok(img)
    }
    pub fn saved(&mut self) -> Result<RgbaImage> {
        if let Some(img) = &self.saved {
            return Ok(img.clone());
        }
        let img = tile(
            StatusCapsule::new(optics(self.dark), "已保存")
                .pulsing(false)
                .view(),
        )?;
        self.saved = Some(img.clone());
        Ok(img)
    }
}
impl Canvas<'_> {
    pub fn outline(&mut self, r: Rect, radius: f64, color: Color) -> Result {
        self.draw(Primitive::Stroke(
            r,
            CornerRadii::uniform(radius),
            1.,
            Brush::Solid(color),
        ))
    }
    pub fn lift(&mut self, r: Rect, radius: f64) -> Result {
        let [x, y, a, b] = r.edges();
        for k in [12., 8., 5., 3., 1.] {
            self.fill(
                Rect::new(x - k, y + k * 0.12, a + k, b + k * 1.6),
                radius + k,
                with_alpha(rgb(0x132747), 0.021),
            )?;
        }
        Ok(())
    }
    pub fn comet(&mut self, r: Rect, radius: f64, dark: bool) -> Result {
        if r.size().width() < radius * 2. || r.size().height() < radius * 2. {
            return Ok(());
        }
        let options = CometTrailOptions {
            radius,
            preset: luminous::CometPreset::Subtle,
            ..Default::default()
        };
        for primitive in
            luminous::comet_primitives(r, 0.32, &options, &optics(dark)).map_err(error)?
        {
            self.draw(primitive)?;
        }
        Ok(())
    }
}

// A single orbit acknowledges a pointer switch. Keyboard actions snap directly
// to the requested state. Never keep an idle window drawing a decorative loop.
#[derive(Default)]
pub struct Pulse {
    pub reduced: bool,
    clock: luminous::CometClock,
    pub skin: bool,
}
impl Pulse {
    fn options() -> CometTrailOptions {
        CometTrailOptions {
            mode: luminous::CometMode::OneShot,
            period_ms: 680,
            radius: 8.,
            ..Default::default()
        }
    }
    pub fn update(
        &mut self,
        event: &oxiview::desktop::WindowEvent,
        skin_changed: bool,
        mode_changed: bool,
        scheduler: &mut oxiview::window::Scheduler,
    ) {
        use oxiview::desktop::WindowEvent;
        if self.reduced {
            self.clock.pause();
            return;
        }
        if skin_changed || mode_changed {
            if let WindowEvent::PointerButton {
                pressed: true,
                timestamp,
                ..
            } = event
            {
                self.skin = skin_changed;
                self.clock.restart(*timestamp);
            } else {
                self.clock.pause()
            }
        }
        if self.clock.current().active
            && let WindowEvent::Frame {
                predicted_presentation_timestamp,
                refresh_interval,
                ..
            } = event
        {
            let at = *predicted_presentation_timestamp;
            let frame = self.clock.sample(at, &Self::options(), true);
            scheduler.invalidate();
            if frame.active {
                scheduler.request_at(at.saturating_add(*refresh_interval))
            }
        }
    }
    pub fn paint(&self, c: &mut Canvas, r: Rect, dark: bool) -> Result {
        let frame = self.clock.current();
        if frame.active {
            for primitive in
                luminous::CometBorderTrail::primitives(r, frame, &Self::options(), &optics(dark))
                    .map_err(error)?
            {
                c.draw(primitive)?;
            }
        }
        Ok(())
    }
}

#[test]
fn pointer_pulse_settles_and_honors_reduce_motion() {
    use oxiview::{
        Point,
        desktop::{PointerButton, WindowEvent},
        window::Scheduler,
    };
    use std::time::Duration;
    let mut pulse = Pulse::default();
    let mut scheduler = Scheduler::default();
    let press = WindowEvent::PointerButton {
        position: Point::new(40., 20.),
        button: PointerButton::Primary,
        pressed: true,
        timestamp: Duration::ZERO,
    };
    pulse.update(&press, true, false, &mut scheduler);
    let frame = |ms| WindowEvent::Frame {
        predicted_presentation_timestamp: Duration::from_millis(ms),
        refresh_interval: Duration::from_millis(16),
    };
    pulse.update(&frame(140), false, false, &mut scheduler);
    assert!(pulse.clock.current().active && pulse.clock.current().intensity > 0.);
    pulse.update(&frame(700), false, false, &mut scheduler);
    assert!(!pulse.clock.current().active);
    pulse.reduced = true;
    pulse.update(&press, false, true, &mut scheduler);
    assert!(!pulse.clock.current().active);
}
