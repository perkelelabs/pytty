//! The renderer of pytty for the watch app: the same text and drawing code as the native apps, on
//! Vulkan or OpenGL ES. It is what `apps/web/client` is for the web page, with JNI in the place of
//! WebAssembly. The app (`apps/wear/app`, `Native.kt`) does everything else.
//!
//! The app makes, uses and frees each handle on its one thread for drawing.
#![cfg(target_os = "android")]

use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::NonNull;

use jni::JNIEnv;
use jni::objects::{JByteArray, JClass, JObject, JString};
use jni::sys::{jboolean, jfloat, jint, jlong, jstring};
use pytty_frame::{Frame, ImageData, wire};
use pytty_render::{AndroidWindow, Padding, Renderer, SurfaceTarget};
use pytty_text::FontConfig;

#[link(name = "android")]
unsafe extern "C" {
    fn ANativeWindow_fromSurface(
        env: *mut jni::sys::JNIEnv,
        surface: jni::sys::jobject,
    ) -> *mut c_void;
    fn ANativeWindow_release(window: *mut c_void);
}

type Result<T> = std::result::Result<T, String>;

fn text(error: impl std::fmt::Display) -> String {
    error.to_string()
}

/// Runs `body`. An error and a panic become an exception in the app: a panic must not leave Rust.
fn guard<'local, T: Default>(
    env: &mut JNIEnv<'local>,
    body: impl FnOnce(&mut JNIEnv<'local>) -> Result<T>,
) -> T {
    let result = catch_unwind(AssertUnwindSafe(|| body(env)));
    let error = match result {
        Ok(Ok(value)) => return value,
        Ok(Err(error)) => error,
        Err(_) => "the renderer panicked".to_owned(),
    };
    log::error!("{error}");
    if !env.exception_check().unwrap_or(true) {
        let _ = env.throw_new("java/lang/IllegalStateException", error);
    }
    T::default()
}

fn string(env: &mut JNIEnv, value: &JString) -> Result<String> {
    env.get_string(value).map(Into::into).map_err(text)
}

/// The lines of a text: a list of names is simpler to pass so than as an array.
fn lines(env: &mut JNIEnv, value: &JString) -> Result<Vec<String>> {
    let all = string(env, value)?;
    let names = all.lines().filter(|line| !line.is_empty());
    Ok(names.map(str::to_owned).collect())
}

fn into_handle<T>(value: T) -> jlong {
    Box::into_raw(Box::new(value)) as jlong
}

/// # Safety
/// `handle` must be 0 or come from [`into_handle`] with the same type, not be freed, and have no
/// other reference to it.
unsafe fn from_handle<'a, T>(handle: jlong) -> Result<&'a mut T> {
    // SAFETY: the caller guarantees it.
    unsafe { (handle as *mut T).as_mut() }.ok_or_else(|| "a handle that is freed".to_owned())
}

/// # Safety
/// As [`from_handle`]; the handle is not valid any more.
unsafe fn free<T>(handle: jlong) {
    if handle != 0 {
        // SAFETY: the caller guarantees it.
        drop(unsafe { Box::from_raw(handle as *mut T) });
    }
}

/// The contents of one pane.
#[derive(Default)]
struct Pane {
    frame: Frame,
    /// Images that came and went since a screen drew the pane last.
    images: Vec<ImageData>,
}

struct Window(NonNull<c_void>);

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: it came from `ANativeWindow_fromSurface`, which acquired it.
        unsafe { ANativeWindow_release(self.0.as_ptr()) };
    }
}

struct Screen {
    renderer: Renderer,
    /// The pane that the screen shows; 0 when everything has to be drawn.
    drawn: jlong,
    // After the renderer: fields drop in this order, and the renderer uses the window.
    _window: Window,
}

#[unsafe(no_mangle)]
extern "system" fn Java_dev_pytty_wear_Native_start(_env: JNIEnv, _class: JClass) {
    android_logger::init_once(
        android_logger::Config::default()
            .with_tag("pytty")
            .with_max_level(log::LevelFilter::Debug)
            .with_filter(
                android_logger::FilterBuilder::new()
                    .parse("warn,pytty=debug,pytty_render=debug,pytty_text=debug")
                    .build(),
            ),
    );
    std::panic::set_hook(Box::new(|info| log::error!("{info}")));
}

/// Makes a font file known. Screens made before it keep their fonts until `setFont`.
#[unsafe(no_mangle)]
extern "system" fn Java_dev_pytty_wear_Native_addFont(
    mut env: JNIEnv,
    _class: JClass,
    name: JString,
    data: JByteArray,
) {
    guard(&mut env, |env| {
        let name = string(env, &name)?;
        pytty_text::add_font(&name, env.convert_byte_array(&data).map_err(text)?);
        Ok(())
    });
}

/// The texts that no font has since the last call, one in each line.
#[unsafe(no_mangle)]
extern "system" fn Java_dev_pytty_wear_Native_missingText(
    mut env: JNIEnv,
    _class: JClass,
) -> jstring {
    let made = guard(&mut env, |env| {
        let all = pytty_text::take_missing_text().join("\n");
        env.new_string(all).map(Some).map_err(text)
    });
    made.map_or(std::ptr::null_mut(), JString::into_raw)
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
extern "system" fn Java_dev_pytty_wear_Native_newFont(
    mut env: JNIEnv,
    _class: JClass,
    families: JString,
    size: jfloat,
    weight: jfloat,
    bold_weight: jfloat,
    features: JString,
    line_height: jfloat,
    cell_width: jfloat,
    builtin_sprites: jboolean,
) -> jlong {
    guard(&mut env, |env| {
        Ok(into_handle(FontConfig {
            families: lines(env, &families)?,
            size,
            weight,
            bold_weight,
            features: lines(env, &features)?,
            line_height,
            cell_width,
            builtin_sprites: builtin_sprites != 0,
            ..FontConfig::default()
        }))
    })
}

#[unsafe(no_mangle)]
extern "system" fn Java_dev_pytty_wear_Native_freeFont(_env: JNIEnv, _class: JClass, font: jlong) {
    // SAFETY: `Native.kt` frees a font once.
    unsafe { free::<FontConfig>(font) }
}

/// The width (high half) and height (low half) of a cell in device pixels.
#[unsafe(no_mangle)]
extern "system" fn Java_dev_pytty_wear_Native_cellSize(
    mut env: JNIEnv,
    _class: JClass,
    font: jlong,
    scale: jfloat,
) -> jlong {
    guard(&mut env, |_| {
        // SAFETY: a font of `newFont`, on the thread for drawing.
        let font = unsafe { from_handle::<FontConfig>(font) }?;
        let metrics = pytty_render::cell_metrics(font, scale).map_err(text)?;
        Ok(jlong::from(metrics.cell_width) << 32 | jlong::from(metrics.cell_height))
    })
}

#[unsafe(no_mangle)]
extern "system" fn Java_dev_pytty_wear_Native_newPane(_env: JNIEnv, _class: JClass) -> jlong {
    into_handle(Pane::default())
}

#[unsafe(no_mangle)]
extern "system" fn Java_dev_pytty_wear_Native_freePane(_env: JNIEnv, _class: JClass, pane: jlong) {
    // SAFETY: `Native.kt` frees a pane once.
    unsafe { free::<Pane>(pane) }
}

/// Brings the contents up to date with a message of the server, which starts with the number of
/// the pane. `false` when the message is broken.
#[unsafe(no_mangle)]
extern "system" fn Java_dev_pytty_wear_Native_updatePane(
    mut env: JNIEnv,
    _class: JClass,
    pane: jlong,
    message: JByteArray,
) -> jboolean {
    guard(&mut env, |env| {
        // SAFETY: a pane of `newPane`, on the thread for drawing.
        let pane = unsafe { from_handle::<Pane>(pane) }?;
        let message = env.convert_byte_array(&message).map_err(text)?;
        let contents = message.get(8..).unwrap_or_default();
        let ok = wire::decode(contents, &mut pane.frame).is_some();
        pane.images
            .retain(|image| !pane.frame.dropped_images.contains(&image.id));
        pane.images.append(&mut pane.frame.new_images);
        Ok(ok.into())
    })
}

#[unsafe(no_mangle)]
extern "system" fn Java_dev_pytty_wear_Native_newScreen(
    mut env: JNIEnv,
    _class: JClass,
    surface: JObject,
    width: jint,
    height: jint,
    font: jlong,
    scale: jfloat,
    padding: jfloat,
) -> jlong {
    guard(&mut env, |env| {
        // SAFETY: a font of `newFont`, on the thread for drawing.
        let font = unsafe { from_handle::<FontConfig>(font) }?;
        // SAFETY: both are valid for this call; the window is acquired for `Window`.
        let window = unsafe { ANativeWindow_fromSurface(env.get_raw(), surface.as_raw()) };
        let window = Window(NonNull::new(window).ok_or("the surface has no window")?);
        // SAFETY: `Screen` drops the renderer before the window.
        let target = SurfaceTarget::Android(unsafe { AndroidWindow::new(window.0) });
        let size = (width.max(1) as u32, height.max(1) as u32);
        let mut renderer = Renderer::new(target, size, scale, font.clone()).map_err(text)?;
        renderer.set_padding(Padding {
            left: padding,
            top: padding,
            right: padding,
            bottom: padding,
        });
        Ok(into_handle(Screen {
            renderer,
            drawn: 0,
            _window: window,
        }))
    })
}

#[unsafe(no_mangle)]
extern "system" fn Java_dev_pytty_wear_Native_freeScreen(
    _env: JNIEnv,
    _class: JClass,
    screen: jlong,
) {
    // SAFETY: `Native.kt` frees a screen once.
    unsafe { free::<Screen>(screen) }
}

#[unsafe(no_mangle)]
extern "system" fn Java_dev_pytty_wear_Native_resizeScreen(
    mut env: JNIEnv,
    _class: JClass,
    screen: jlong,
    width: jint,
    height: jint,
    scale: jfloat,
) {
    guard(&mut env, |_| {
        // SAFETY: a screen of `newScreen`, on the thread for drawing.
        let screen = unsafe { from_handle::<Screen>(screen) }?;
        screen.drawn = 0;
        let (width, height) = (width.max(1) as u32, height.max(1) as u32);
        screen.renderer.resize(width, height, scale).map_err(text)
    });
}

#[unsafe(no_mangle)]
extern "system" fn Java_dev_pytty_wear_Native_setFont(
    mut env: JNIEnv,
    _class: JClass,
    screen: jlong,
    font: jlong,
) {
    guard(&mut env, |_| {
        // SAFETY: handles of `newScreen` and `newFont`, on the thread for drawing.
        let (screen, font) = unsafe {
            (
                from_handle::<Screen>(screen)?,
                from_handle::<FontConfig>(font)?,
            )
        };
        screen.drawn = 0;
        screen.renderer.set_font(font.clone()).map_err(text)
    });
}

#[unsafe(no_mangle)]
extern "system" fn Java_dev_pytty_wear_Native_draw(
    mut env: JNIEnv,
    _class: JClass,
    screen: jlong,
    pane_handle: jlong,
) {
    guard(&mut env, |_| {
        // SAFETY: handles of `newScreen` and `newPane`, on the thread for drawing.
        let (screen, pane) = unsafe {
            (
                from_handle::<Screen>(screen)?,
                from_handle::<Pane>(pane_handle)?,
            )
        };
        if screen.drawn != pane_handle {
            pane.frame.full_redraw = true;
            for row in &mut pane.frame.rows {
                row.dirty = true;
            }
        }
        // All images of the pane each time: the renderer uploads only those that it does not have.
        pane.frame.new_images = pane.images.clone();
        let result = screen.renderer.render(&pane.frame).map_err(text);
        pane.frame.new_images = Vec::new();
        pane.frame.dropped_images.clear();
        pane.frame.full_redraw = false;
        for row in &mut pane.frame.rows {
            row.dirty = false;
        }
        screen.drawn = if result.is_ok() { pane_handle } else { 0 };
        result
    });
}
