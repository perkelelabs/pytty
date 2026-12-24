//! The renderer of pytty for a web page: the same text and drawing code as the native apps, on
//! WebGL 2. The page (`apps/web/page`) does everything else.
#![cfg(target_family = "wasm")]

use pytty_frame::{Frame, wire};
use pytty_render::{Padding, Renderer, SurfaceTarget};
use pytty_text::FontConfig;
use wasm_bindgen::prelude::*;

fn js(error: impl std::fmt::Display) -> JsError {
    JsError::new(&error.to_string())
}

#[wasm_bindgen(start)]
fn start() {
    console_error_panic_hook::set_once();
}

/// Makes a font file known. Screens made before it keep their fonts until `set_font`.
#[wasm_bindgen]
pub fn add_font(name: &str, data: Vec<u8>) {
    pytty_text::add_font(name, data);
}

/// The texts that no font has since the last call.
#[wasm_bindgen]
pub fn take_missing_text() -> Vec<String> {
    pytty_text::take_missing_text()
}

/// The font settings of the server.
#[wasm_bindgen]
#[derive(Clone)]
pub struct Font(FontConfig);

#[wasm_bindgen]
impl Font {
    #[wasm_bindgen(constructor)]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        families: Vec<String>,
        size: f32,
        weight: f32,
        bold_weight: f32,
        features: Vec<String>,
        line_height: f32,
        cell_width: f32,
        builtin_sprites: bool,
    ) -> Self {
        Self(FontConfig {
            families,
            size,
            weight,
            bold_weight,
            features,
            line_height,
            cell_width,
            builtin_sprites,
            ..FontConfig::default()
        })
    }

    /// The width and height of a cell in device pixels.
    pub fn cell_size(&self, scale: f32) -> Result<Vec<u32>, JsError> {
        let metrics = pytty_render::cell_metrics(&self.0, scale).map_err(js)?;
        Ok(vec![metrics.cell_width, metrics.cell_height])
    }
}

/// The contents of one pane.
#[wasm_bindgen]
#[derive(Default)]
pub struct Pane {
    frame: Frame,
    /// Images that came and went since a screen drew the pane last.
    images: Vec<pytty_frame::ImageData>,
    /// The cursor is in the dark half of its blink.
    cursor_off: bool,
}

#[wasm_bindgen]
impl Pane {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    /// Brings the contents up to date. `false` when the message is broken.
    pub fn update(&mut self, message: &[u8]) -> bool {
        let ok = wire::decode(message, &mut self.frame).is_some();
        self.images
            .retain(|image| !self.frame.dropped_images.contains(&image.id));
        self.images.append(&mut self.frame.new_images);
        ok
    }

    pub fn show_cursor(&mut self, on: bool) {
        self.cursor_off = !on;
    }

    /// The cell of the cursor (column, row), or nothing while it is hidden.
    pub fn cursor(&self) -> Vec<u16> {
        self.frame
            .cursor
            .map(|c| vec![c.col, c.row])
            .unwrap_or_default()
    }
}

/// A canvas that can draw any pane.
#[wasm_bindgen]
pub struct Screen {
    renderer: Renderer,
    drawn: bool,
}

#[wasm_bindgen]
impl Screen {
    #[wasm_bindgen(constructor)]
    pub fn new(
        canvas: web_sys::HtmlCanvasElement,
        font: &Font,
        scale: f32,
        padding: Vec<f32>,
    ) -> Result<Screen, JsError> {
        let size = (canvas.width(), canvas.height());
        let mut renderer =
            Renderer::new(SurfaceTarget::Canvas(canvas), size, scale, font.0.clone())
                .map_err(js)?;
        if let [left, top, right, bottom] = padding[..] {
            renderer.set_padding(Padding {
                left,
                top,
                right,
                bottom,
            });
        }
        Ok(Self {
            renderer,
            drawn: false,
        })
    }

    pub fn resize(&mut self, width: u32, height: u32, scale: f32) -> Result<(), JsError> {
        self.drawn = false;
        self.renderer.resize(width, height, scale).map_err(js)
    }

    pub fn set_font(&mut self, font: &Font) -> Result<(), JsError> {
        self.drawn = false;
        self.renderer.set_font(font.0.clone()).map_err(js)
    }

    /// Draw everything the next time: the canvas shows another pane.
    pub fn reset(&mut self) {
        self.drawn = false;
    }

    pub fn draw(&mut self, pane: &mut Pane) -> Result<(), JsError> {
        if !self.drawn {
            pane.frame.full_redraw = true;
            for row in &mut pane.frame.rows {
                row.dirty = true;
            }
        }
        // All images of the pane each time: the renderer uploads only those that it does not have.
        pane.frame.new_images = pane.images.clone();
        let cursor = pane.frame.cursor;
        if pane.cursor_off {
            pane.frame.cursor = None;
        }
        let result = self.renderer.render(&pane.frame).map_err(js);
        pane.frame.cursor = cursor;
        pane.frame.new_images = Vec::new();
        pane.frame.dropped_images.clear();
        pane.frame.full_redraw = false;
        for row in &mut pane.frame.rows {
            row.dirty = false;
        }
        self.drawn = result.is_ok();
        result
    }
}
