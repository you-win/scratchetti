//! Scenes extensions paint in their panels, a frame at a time: each a wingine [`Canvas`], drawn
//! through a [`Gfx`] lent to the extension's function, and rendered by the engine into a texture
//! egui shows ([`GuiCanvas`]).
//!
//! A scene is laid out and drawn while the extension's function runs, but rendering it needs the
//! engine's context, which scratchetti has only once the call returns: so the scene keeps a place
//! among what egui paints, and [`Scenes::render`] puts the rendered image there at the end of the
//! pass, under whatever was laid out over it since.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
};

use wingine::{
    Context,
    graphics::{Blend, Canvas, Color, Font},
    gui::{
        GuiCanvas,
        egui::{self, layers::ShapeIdx},
    },
    lua::mlua::{self, AnyUserData, Function, Lua, Table, UserData, UserDataMethods},
    math::Rect,
};

use super::api::{ExtId, check_keys};

/// The size a scene takes where the room left has no end, as in a scroll area, unless it says.
const FALLBACK_SIZE: [f32; 2] = [320.0, 180.0];

/// A scene, by the extension drawing it, its label, and which of the scenes of that label the
/// extension has drawn this pass it is.
type SceneKey = (ExtId, String, u32);

/// The scenes extensions draw, kept from frame to frame so their textures are made once.
pub struct Scenes {
    /// The font `gfx:text` draws in: the engine's built-in one.
    font: Font,
    slots: RefCell<HashMap<SceneKey, Slot>>,
    /// The scenes drawn this pass, waiting to be rendered.
    pending: RefCell<Vec<Pending>>,
    /// How many scenes of each label each extension has drawn this pass.
    counts: RefCell<HashMap<(ExtId, String), u32>>,
    /// How many scenes were rendered last pass.
    rendered: Cell<usize>,
}

struct Slot {
    canvas: GuiCanvas,
    /// The time, by egui's clock, it was first drawn, and last drawn.
    started: f64,
    last: f64,
    /// Whether it was drawn this pass.
    used: bool,
}

/// A scene drawn this pass, and where it shows.
struct Pending {
    key: SceneKey,
    painter: egui::Painter,
    /// The place kept for it among what `painter` paints.
    shape: ShapeIdx,
    rect: egui::Rect,
}

/// What `app.scene` is told.
#[derive(Debug, PartialEq)]
struct Options {
    /// What tests and screen readers find it by, and what tells it apart from the extension's
    /// other scenes.
    label: String,
    /// The room it takes, in points, or all that's left.
    width: Option<f32>,
    height: Option<f32>,
    /// Its own size in pixels, scaled to fit the room, or a pixel to a point.
    resolution: Option<[u32; 2]>,
    /// Whether it asks for the next frame as it's drawn, as it does unless it's still.
    animate: bool,
}

impl Options {
    const NAMES: [&'static str; 5] = ["label", "width", "height", "resolution", "animate"];

    fn read(options: Option<&Table>) -> mlua::Result<Self> {
        let mut read = Self {
            label: "Scene".into(),
            width: None,
            height: None,
            resolution: None,
            animate: true,
        };
        let Some(options) = options else {
            return Ok(read);
        };
        check_keys(options, "a scene", &Self::NAMES)?;
        if let Some(label) = options.get::<Option<String>>("label")? {
            read.label = label;
        }
        for (name, size) in [("width", &mut read.width), ("height", &mut read.height)] {
            *size = options.get::<Option<f32>>(name)?;
            if size.is_some_and(|size| !(size.is_finite() && size >= 1.0)) {
                return Err(mlua::Error::runtime(format!(
                    "a scene's {name} is a number of points, at least 1"
                )));
            }
        }
        if let Some(resolution) = options.get::<Option<Table>>("resolution")? {
            check_keys(&resolution, "a scene's resolution", &["width", "height"])?;
            let side = |name| -> mlua::Result<u32> {
                let pixels: Option<f64> = resolution.get(name)?;
                match pixels {
                    Some(pixels) if pixels.fract() == 0.0 && (1.0..=8192.0).contains(&pixels) => {
                        Ok(pixels as u32)
                    }
                    _ => Err(mlua::Error::runtime(format!(
                        "a scene's resolution has a {name}, a whole number of pixels from 1 to \
                         8192"
                    ))),
                }
            };
            read.resolution = Some([side("width")?, side("height")?]);
        }
        if let Some(animate) = options.get::<Option<bool>>("animate")? {
            read.animate = animate;
        }
        Ok(read)
    }
}

/// Where a scene is laid out, and what the pointer did to it.
struct Laid {
    /// The room it took.
    rect: egui::Rect,
    painter: egui::Painter,
    shape: ShapeIdx,
    /// egui's clock.
    time: f64,
    hovered: bool,
    pointer: Option<egui::Pos2>,
    down: bool,
    clicked: bool,
    dragged: egui::Vec2,
    scrolled: egui::Vec2,
}

impl Scenes {
    pub fn new(font: Font) -> Self {
        Self {
            font,
            slots: RefCell::default(),
            pending: RefCell::default(),
            counts: RefCell::default(),
            rendered: Cell::new(0),
        }
    }

    /// Starts a pass of the interface: scenes are told apart afresh, and none is drawn yet.
    pub fn begin_pass(&self) {
        self.counts.borrow_mut().clear();
        self.pending.borrow_mut().clear();
    }

    /// Lays out a scene of `owner`'s in `ui`, as `options` say, and draws it with `draw`, which
    /// is given a [`Gfx`] and the frame's table: its size, its time, and what the pointer did.
    /// Returns that table, and whether the scene asks for the next frame.
    pub fn scene(
        &self,
        lua: &Lua,
        owner: ExtId,
        ui: &AnyUserData,
        options: Option<&Table>,
        draw: &Function,
    ) -> mlua::Result<(Table, bool)> {
        let options = Options::read(options)?;
        let laid = ui.borrow_mut_scoped::<egui::Ui, _>(|ui| lay_out(ui, &options))?;
        let rect = laid.rect;
        // The canvas's size, and where it's shown in the room.
        let (size, shown) = match options.resolution {
            Some([width, height]) => {
                let scale = (rect.width() / width as f32).min(rect.height() / height as f32);
                let shown = egui::Rect::from_center_size(
                    rect.center(),
                    egui::vec2(width as f32, height as f32) * scale,
                );
                ([width, height], shown)
            }
            None => (
                [rect.width(), rect.height()].map(|side| side.round().max(1.0) as u32),
                rect,
            ),
        };
        let scale = size[0] as f32 / shown.width().max(1.0);
        let to_canvas = |pos: egui::Pos2| (pos - shown.min) * scale;

        let key = {
            let mut counts = self.counts.borrow_mut();
            let count = counts.entry((owner, options.label.clone())).or_insert(0);
            *count += 1;
            (owner, options.label.clone(), *count - 1)
        };
        let mut slot = self.slots.borrow_mut().remove(&key).unwrap_or(Slot {
            canvas: GuiCanvas::new(),
            started: laid.time,
            last: laid.time,
            used: false,
        });
        let frame = lua.create_table()?;
        frame.raw_set("width", size[0])?;
        frame.raw_set("height", size[1])?;
        frame.raw_set("time", laid.time - slot.started)?;
        frame.raw_set("dt", laid.time - slot.last)?;
        frame.raw_set("hovered", laid.hovered)?;
        if let Some(pointer) = laid.pointer {
            let at = to_canvas(pointer);
            frame.raw_set("x", at.x)?;
            frame.raw_set("y", at.y)?;
        }
        frame.raw_set("down", laid.down)?;
        frame.raw_set("clicked", laid.clicked)?;
        frame.raw_set("dragged_x", laid.dragged.x * scale)?;
        frame.raw_set("dragged_y", laid.dragged.y * scale)?;
        frame.raw_set("scrolled_x", laid.scrolled.x)?;
        frame.raw_set("scrolled_y", laid.scrolled.y)?;
        slot.last = laid.time;
        slot.used = true;

        let canvas = slot.canvas.begin(size[0], size[1]);
        let drawn = lua.scope(|scope| {
            let gfx = scope.create_userdata(Gfx {
                canvas,
                font: &self.font,
            })?;
            draw.call::<()>((gfx, frame.clone()))
        });
        self.slots.borrow_mut().insert(key.clone(), slot);
        drawn?;
        self.pending.borrow_mut().push(Pending {
            key,
            painter: laid.painter,
            shape: laid.shape,
            rect: shown,
        });
        Ok((frame, options.animate))
    }

    /// Renders the scenes drawn this pass into their places, and forgets those that weren't.
    pub fn render(&self, ctx: &mut Context) {
        let pending = std::mem::take(&mut *self.pending.borrow_mut());
        let mut slots = self.slots.borrow_mut();
        self.rendered.set(pending.len());
        for scene in pending {
            let Some(slot) = slots.get_mut(&scene.key) else {
                continue;
            };
            let texture = slot.canvas.render(ctx);
            let whole = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
            let image = egui::Shape::image(texture.id, scene.rect, whole, egui::Color32::WHITE);
            scene.painter.set(scene.shape, image);
        }
        slots.retain(|_, slot| std::mem::take(&mut slot.used));
    }

    /// Forgets `owner`'s scenes, as it stops.
    pub fn forget(&self, owner: ExtId) {
        self.slots.borrow_mut().retain(|key, _| key.0 != owner);
        self.pending
            .borrow_mut()
            .retain(|scene| scene.key.0 != owner);
    }

    /// How many scenes were rendered in the last pass.
    pub fn rendered(&self) -> usize {
        self.rendered.get()
    }
}

/// Takes the room `options` ask for in `ui`, sensing the pointer there, and keeps a place among
/// what's painted for the scene.
fn lay_out(ui: &mut egui::Ui, options: &Options) -> Laid {
    let available = ui.available_size();
    let fallback = options.resolution.map_or(FALLBACK_SIZE, |[width, height]| {
        [width as f32, height as f32]
    });
    let room = |given: Option<f32>, available: f32, fallback: f32| {
        given.unwrap_or(if available.is_finite() && available >= 1.0 {
            available
        } else {
            fallback
        })
    };
    let size = egui::vec2(
        room(options.width, available.x, fallback[0]),
        room(options.height, available.y, fallback[1]),
    );
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
    let label = options.label.clone();
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Canvas, true, &label));
    let painter = ui.painter_at(rect);
    let shape = painter.add(egui::Shape::Noop);
    let pointer = response.hover_pos().or_else(|| {
        response
            .dragged()
            .then(|| response.interact_pointer_pos())
            .flatten()
    });
    let scrolled = if response.hovered() {
        ui.input(|input| input.smooth_scroll_delta)
    } else {
        egui::Vec2::ZERO
    };
    Laid {
        rect,
        painter,
        shape,
        time: ui.input(|input| input.time),
        hovered: response.hovered(),
        pointer,
        down: response.is_pointer_button_down_on(),
        clicked: response.clicked(),
        dragged: response.drag_delta(),
        scrolled,
    }
}

/// What a scene is drawn with: its canvas, lent for the call to the extension's function.
/// Positions are in the canvas's pixels, from its top-left corner.
pub struct Gfx<'a> {
    canvas: &'a mut Canvas,
    font: &'a Font,
}

impl Gfx<'_> {
    fn font(&self, scale: Option<f32>) -> mlua::Result<Font> {
        match scale {
            None => Ok(self.font.clone()),
            Some(scale) if scale.is_finite() && scale > 0.0 => Ok(self.font.scaled(scale)),
            Some(scale) => Err(mlua::Error::runtime(format!(
                "text's scale is a positive number, not {scale}"
            ))),
        }
    }
}

impl UserData for Gfx<'_> {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("size", |_, gfx, ()| {
            Ok((gfx.canvas.width(), gfx.canvas.height()))
        });
        methods.add_method_mut("clear", |_, gfx, color: Color| {
            gfx.canvas.clear(color);
            Ok(())
        });
        methods.add_method_mut(
            "fill_rect",
            |_, gfx, (x, y, width, height, color): (f32, f32, f32, f32, Color)| {
                gfx.canvas.fill_rect(Rect::new(x, y, width, height), color);
                Ok(())
            },
        );
        methods.add_method_mut(
            "outline_rect",
            |_, gfx, (x, y, width, height, color, thickness): (f32, f32, f32, f32, Color, Option<f32>)| {
                let rect = Rect::new(x, y, width, height);
                gfx.canvas.outline_rect(rect, thickness.unwrap_or(1.0), color);
                Ok(())
            },
        );
        methods.add_method_mut(
            "line",
            |_, gfx, (x1, y1, x2, y2, color, thickness): (f32, f32, f32, f32, Color, Option<f32>)| {
                gfx.canvas
                    .draw_line([x1, y1], [x2, y2], thickness.unwrap_or(1.0), color);
                Ok(())
            },
        );
        methods.add_method_mut(
            "fill_circle",
            |_, gfx, (x, y, radius, color): (f32, f32, f32, Color)| {
                gfx.canvas.fill_circle([x, y], radius, color);
                Ok(())
            },
        );
        methods.add_method_mut(
            "outline_circle",
            |_, gfx, (x, y, radius, color, thickness): (f32, f32, f32, Color, Option<f32>)| {
                gfx.canvas
                    .outline_circle([x, y], radius, thickness.unwrap_or(1.0), color);
                Ok(())
            },
        );
        methods.add_method_mut(
            "text",
            |_, gfx, (text, x, y, color, scale): (String, f32, f32, Option<Color>, Option<f32>)| {
                let font = gfx.font(scale)?;
                let color = color.unwrap_or(Color::WHITE);
                gfx.canvas.draw_text(&font, &text, [x, y], color);
                Ok(())
            },
        );
        methods.add_method("measure", |_, gfx, (text, scale): (String, Option<f32>)| {
            let [width, height] = gfx.font(scale)?.measure(&text);
            Ok((width, height))
        });
        methods.add_method_mut("set_blend", |_, gfx, name: String| {
            let blend = Blend::from_name(&name).ok_or_else(|| {
                let names: Vec<&str> = Blend::ALL.iter().map(|blend| blend.name()).collect();
                mlua::Error::runtime(format!(
                    "blend modes are {}, not \"{name}\"",
                    names.join(", ")
                ))
            })?;
            gfx.canvas.set_blend(blend);
            Ok(())
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scene_options_are_checked() {
        let lua = Lua::new();
        let read = |source: &str| {
            let table: Table = lua.load(source).eval().unwrap();
            Options::read(Some(&table))
        };
        let options = read(
            r#"{ label = "Balls", height = 120, resolution = { width = 320, height = 180 }, animate = false }"#,
        )
        .unwrap();
        assert_eq!(
            options,
            Options {
                label: "Balls".into(),
                width: None,
                height: Some(120.0),
                resolution: Some([320, 180]),
                animate: false,
            }
        );
        for (wrong, says) in [
            ("{ size = 3 }", "no option `size`"),
            ("{ width = 0 }", "at least 1"),
            ("{ resolution = { width = 320 } }", "has a height"),
            (
                "{ resolution = { width = 1.5, height = 2 } }",
                "has a width",
            ),
        ] {
            let err = read(wrong).unwrap_err().to_string();
            assert!(err.contains(says), "{wrong}: {err}");
        }
    }
}
