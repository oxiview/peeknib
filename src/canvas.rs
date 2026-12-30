//! Logical-point drawing over oxiview's native scene and Unicode text system.
use oxiview::{
    Affine, Color, CornerRadii, Point, Rect,
    text::{
        GlyphDraw, RichText, TextLayout, TextOverflow, TextSpan, TextSpanStyle, TextStyle,
        TextSystem,
    },
    window::*,
};
use peeknib_format::{Kind, Row, Span, Tone};

pub type Result<T = ()> = std::result::Result<T, Error>;
pub fn error(e: impl std::fmt::Display) -> Error {
    Error::Application(e.to_string())
}
pub fn rgb(hex: u32) -> Color {
    Color::from_rgba8((hex >> 16) as u8, (hex >> 8) as u8, hex as u8, 255)
}
#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: Color,
    pub panel: Color,
    pub ink: Color,
    pub dim: Color,
    pub line: Color,
    pub accent: Color,
    pub tint: Color,
    pub warm: Color,
    pub red: Color,
    pub minus: Color,
    pub blue: Color,
    pub violet: Color,
    pub mark: Color,
}
impl Palette {
    pub fn import(source: &str) -> Result<[Self; 2]> {
        let mut palettes = [Self::new(false), Self::new(true)];
        let document = toml_edit::Document::parse(source).map_err(error)?;
        for (section, table) in document.iter() {
            let p = match section {
                "light" => &mut palettes[0],
                "dark" => &mut palettes[1],
                _ => return Err(error("Use [light] and [dark] in the palette file")),
            };
            for (name, item) in table
                .as_table()
                .ok_or_else(|| error("Expected palette table"))?
                .iter()
            {
                let hex = item
                    .as_str()
                    .and_then(|v| v.strip_prefix('#'))
                    .filter(|s| s.len() == 6 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                    .ok_or_else(|| error(format!("{section}.{name} must be a #RRGGBB string")))?;
                let slot = match name {
                    "bg" => &mut p.bg,
                    "panel" => &mut p.panel,
                    "ink" => &mut p.ink,
                    "dim" => &mut p.dim,
                    "line" => &mut p.line,
                    "accent" => &mut p.accent,
                    "tint" => &mut p.tint,
                    "warm" => &mut p.warm,
                    "red" => &mut p.red,
                    "minus" => &mut p.minus,
                    "blue" => &mut p.blue,
                    "violet" => &mut p.violet,
                    "mark" => &mut p.mark,
                    _ => return Err(error(format!("Unknown color {section}.{name}"))),
                };
                *slot = rgb(u32::from_str_radix(hex, 16).map_err(error)?);
            }
        }
        Ok(palettes)
    }
    pub fn new(dark: bool) -> Self {
        let c = |a, b| rgb(if dark { b } else { a });
        let optical = crate::appearance::optics(dark);
        Self {
            bg: optical.base,
            panel: optical.well,
            ink: optical.text_primary,
            dim: c(0x586781, 0xa9b5ca),
            line: c(0xd7dfec, 0x303745),
            accent: c(0x305ada, 0x96caff),
            tint: c(0xe4edff, 0x1e3150),
            warm: c(0xb25225, 0xf2aa72),
            red: c(0xb43b45, 0xff9598),
            minus: c(0xffebea, 0x4f292d),
            blue: c(0x255d9b, 0x8ebff6),
            violet: c(0x81559a, 0xd3a2ef),
            mark: c(0xffda71, 0x79611c),
        }
    }
}
pub struct Canvas<'a> {
    pub paint: PaintedScene,
    parent: SceneNodeId,
    transform: Affine,
    pub text: &'a mut TextSystem,
    pub p: Palette,
}
pub fn rect(x: f64, y: f64, w: f64, h: f64) -> Rect {
    Rect::new(x, y, x + w.max(0.), y + h.max(0.))
}
pub fn font(size: f64, color: Color, weight: u16) -> TextStyle {
    TextStyle {
        font_size: size,
        color,
        weight,
        line_height: 1.3,
        ..Default::default()
    }
}
impl<'a> Canvas<'a> {
    pub fn new(
        text: &'a mut TextSystem,
        scale: f64,
        p: Palette,
        overlay: Option<PaintedScene>,
    ) -> Result<Self> {
        let transform = Affine::new([scale, 0., 0., scale, 0., 0.]);
        let mut paint = if let Some(mut painted) = overlay {
            let root = painted
                .scene
                .insert(None, 0, NodeKind::Transform(Affine::IDENTITY))
                .map_err(error)?;
            painted
                .scene
                .reparent(painted.root, Some(root), 0)
                .map_err(error)?;
            painted.root = root;
            painted
        } else {
            let mut scene = Scene::new();
            let root = scene
                .insert(None, 0, NodeKind::Transform(Affine::IDENTITY))
                .map_err(error)?;
            PaintedScene {
                scene,
                root,
                native_views: Default::default(),
                underlay: None,
            }
        };
        let parent = paint
            .scene
            .insert(Some(paint.root), 0, NodeKind::Transform(transform))
            .map_err(error)?;
        Ok(Self {
            paint,
            parent,
            transform,
            text,
            p,
        })
    }
    /// Keep the scroll model continuous but place text on device pixels.
    /// Reusing the same glyph phase avoids re-rasterizing every visible row.
    pub fn snap(&self, distance: f64) -> f64 {
        let scale = self.transform.coefficients()[0];
        (distance * scale).round() / scale
    }

    pub fn foreground(&mut self) -> Result {
        let parent = Some(self.paint.root);
        let index = self.paint.scene.children(parent).map_err(error)?.len();
        self.parent = self
            .paint
            .scene
            .insert(parent, index, NodeKind::Transform(self.transform))
            .map_err(error)?;
        Ok(())
    }
    fn push(&mut self, node: NodeKind) -> Result<SceneNodeId> {
        let scene = &mut self.paint.scene;
        let parent = Some(self.parent);
        scene
            .insert(parent, scene.children(parent).map_err(error)?.len(), node)
            .map_err(error)
    }
    pub fn draw(&mut self, item: Primitive) -> Result {
        self.push(NodeKind::Draw(item))?;
        Ok(())
    }
    pub fn fill(&mut self, r: Rect, radius: f64, c: Color) -> Result {
        self.draw(Primitive::Fill(
            r,
            CornerRadii::uniform(radius),
            Brush::Solid(c),
        ))
    }
    pub fn clip(&mut self, r: Rect, draw: impl FnOnce(&mut Self) -> Result) -> Result {
        let parent = self.parent;
        self.parent = self.push(NodeKind::Clip(Clip::Rect(r)))?;
        let result = draw(self);
        self.parent = parent;
        result
    }
    pub fn logo(&mut self, x: f64, y: f64, s: f64) -> Result {
        let point = |u, v| Point::new(x + u * s, y + v * s);
        use PathCommand::*;
        let path = BezierPath::new(vec![
            MoveTo(point(0.05, 0.06)),
            LineTo(point(0.79, 0.23)),
            LineTo(point(0.95, 0.65)),
            LineTo(point(0.61, 0.98)),
            LineTo(point(0.2, 0.8)),
            Close,
        ])
        .map_err(error)?;
        self.draw(Primitive::FillPath(
            path,
            FillRule::NonZero,
            Brush::Solid(self.p.accent),
        ))?;
        let slit = BezierPath::new(vec![
            MoveTo(point(0.05, 0.06)),
            LineTo(point(0.52, 0.46)),
            LineTo(point(0.45, 0.53)),
            Close,
        ])
        .map_err(error)?;
        self.draw(Primitive::FillPath(
            slit,
            FillRule::NonZero,
            Brush::Solid(self.p.bg),
        ))?;
        self.fill(
            rect(x + s * 0.38, y + s * 0.39, s * 0.22, s * 0.22),
            s * 0.11,
            self.p.bg,
        )
    }
    pub fn label(&mut self, s: &str, r: Rect, mut style: TextStyle) -> Result {
        if s.is_empty() || r.size().width() < 3. {
            return Ok(());
        }
        style.overflow = TextOverflow::Ellipsis;
        style.max_lines = Some(1);
        let layout = self
            .text
            .layout(s, &style, Some(r.size().width()))
            .map_err(error)?;
        let y = r.origin().y() + (r.size().height() - layout.size().height()) * 0.5;
        self.put(&layout, r.origin().x(), y)
    }
    pub fn put(&mut self, layout: &TextLayout, x: f64, y: f64) -> Result {
        self.put_marked(layout, x, y, "")
    }

    pub fn put_marked(&mut self, layout: &TextLayout, x: f64, y: f64, query: &str) -> Result {
        for b in layout.span_boxes() {
            let [l, t, r, d] = b.rect.edges();
            if let Some(c) = b.background {
                self.fill(Rect::new(l + x, t + y, r + x, d + y), 3., c)?;
            }
        }
        if !query.is_empty() {
            let lower = layout.source_text().to_ascii_lowercase();
            for (start, matched) in lower.match_indices(&query.to_ascii_lowercase()).take(256) {
                for area in layout.selection_rects(start..start + matched.len()) {
                    let [l, t, r, b] = area.edges();
                    self.fill(Rect::new(x + l, y + t, x + r, y + b), 2., self.p.mark)?;
                }
            }
        }
        for draw in self
            .text
            .glyph_draws(layout, Point::new(x, y), self.transform)
            .map_err(error)?
        {
            self.draw(match draw {
                GlyphDraw::Image(g) => Primitive::Image(g.rect, g.image),
                GlyphDraw::Vector(g) => Primitive::Glyph(g),
                GlyphDraw::Path(path, c) => {
                    Primitive::FillPath(path, FillRule::NonZero, Brush::Solid(c))
                }
            })?;
        }
        Ok(())
    }
    pub fn paragraph(&mut self, row: &Row, wrap: Option<f64>, zoom: f64) -> Result<TextLayout> {
        let p = self.p;
        let (size, weight, color) = match row.kind {
            Kind::Heading(n) => (
                match n {
                    1 => 33.,
                    2 => 24.,
                    3 => 20.,
                    _ => 17.,
                },
                680,
                p.ink,
            ),
            Kind::Code | Kind::Tree => (14., 400, p.ink),
            Kind::Quote => (16., 420, p.accent),
            Kind::Added => (14., 400, p.accent),
            Kind::Removed => (14., 400, p.red),
            Kind::Hunk => (14., 550, p.blue),
            _ => (16., 400, p.ink),
        };
        let mut base = font(size * zoom, color, weight);
        let mono = matches!(
            row.kind,
            Kind::Code | Kind::Tree | Kind::Added | Kind::Removed | Kind::Hunk
        );
        base.line_height = if mono { 1.5 } else { 1.56 };
        if mono {
            base.family = Some("monospace".into())
        }
        self.inline(&row.spans, &base, wrap)
    }

    pub fn inline(
        &mut self,
        content: &[Span],
        base: &TextStyle,
        wrap: Option<f64>,
    ) -> Result<TextLayout> {
        let p = self.p;
        let mut s = String::new();
        let mut spans = Vec::new();
        for span in content {
            let start = s.len();
            s.push_str(&span.text.replace('\t', "    "));
            if start == s.len() || span.tone == Tone::Normal {
                continue;
            }
            let mut style = TextSpanStyle::default();
            use Tone::*;
            style.color = match span.tone {
                Strong => {
                    style.weight = Some(720);
                    None
                }
                Emphasis => {
                    style.italic = true;
                    None
                }
                Link => Some(p.accent),
                Literal => {
                    style.background = Some(p.panel);
                    style.family =
                        Some(r#"Menlo, Consolas, "Apple Symbols", monospace, system-ui"#.into());
                    if base.family.as_deref() != Some("monospace") {
                        style.font_size = Some(base.font_size * 0.9);
                        style.horizontal_padding = base.font_size * 0.21;
                    }
                    Some(p.warm)
                }
                Muted | Comment => Some(p.dim),
                Keyword => Some(p.violet),
                Key => Some(p.blue),
                Number => Some(p.warm),
                String => Some(p.accent),
                Normal => None,
            };
            spans.push(TextSpan {
                range: start..s.len(),
                style,
            });
        }
        let rich = RichText::new(s.as_str(), spans).unwrap_or_else(|_| RichText::plain(s));
        self.text.layout_rich(&rich, base, wrap).map_err(error)
    }
}

#[test]
fn custom_palette_is_validated_and_inherits_missing_tokens() {
    let pair = Palette::import("[light]\naccent = '#334455'").unwrap();
    assert_eq!(pair[0].accent, rgb(0x334455));
    assert_eq!(pair[1].accent, Palette::new(true).accent);
    assert!(Palette::import("[dark]\naccent = '#fff'").is_err());
}
