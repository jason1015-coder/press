//! pressUI: the built-in declarative UI backend for the press language.
//!
//! A press program declares a zero-argument view function and passes its name
//! to `run("view")@pressUI`. The eframe/wgpu event loop calls that function on
//! every frame. Calls record widgets and return their previous frame's values,
//! which keeps press code declarative while preserving immediate-mode input.

mod glass;

use std::collections::HashMap;
use std::ffi::{c_char, CStr, CString};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};

use egui::{Color32, Id, RichText};

const NAN_MASK: u64 = 0x7ff8_0000_0000_0000;
const TAG_MASK: u64 = 0x000f_0000_0000_0000;
const PAYLOAD_MASK: u64 = 0x0000_ffff_ffff_ffff;
const TAG_NULL: u64 = 1;
const TAG_BOOL_FALSE: u64 = 2;
const TAG_BOOL_TRUE: u64 = 3;
const TAG_STR: u64 = 4;
const TAG_ERROR: u64 = 0;
const STATUS_OK: u32 = 0;
const STATUS_ERR: u32 = 1;

/// sRGB channels are 0..255; alpha is linear and in 0..1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Rgba {
    pub fn new(r: f64, g: f64, b: f64, a: f64) -> Result<Self, String> {
        let channels = [r, g, b, a];
        if channels.iter().any(|v| !v.is_finite()) {
            return Err("RGBA channels must be finite numbers".to_string());
        }
        if [r, g, b].iter().any(|v| !(0.0..=255.0).contains(v)) {
            return Err("RGB channels must be in 0..255".to_string());
        }
        if !(0.0..=1.0).contains(&a) {
            return Err("alpha must be in 0..1 (0 is transparent, 1 is opaque)".to_string());
        }
        Ok(Self {
            r: r as f32 / 255.0,
            g: g as f32 / 255.0,
            b: b as f32 / 255.0,
            a: a as f32,
        })
    }

    fn color32(self) -> Color32 {
        Color32::from_rgba_unmultiplied(
            (self.r * 255.0).round() as u8,
            (self.g * 255.0).round() as u8,
            (self.b * 255.0).round() as u8,
            (self.a * 255.0).round() as u8,
        )
    }

    /// Convert sRGB to linear RGB for shader-light calculations.
    fn srgba(self) -> [f32; 4] {
        fn linear(v: f32) -> f32 {
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        }
        [linear(self.r), linear(self.g), linear(self.b), self.a]
    }

    fn text_color(self) -> Color32 {
        let linear = self.srgba();
        let luminance = linear[0] * 0.2126 + linear[1] * 0.7152 + linear[2] * 0.0722;
        if self.a > 0.65 && luminance > 0.38 {
            Color32::from_rgb(8, 12, 20)
        } else {
            Color32::from_rgb(240, 245, 255)
        }
    }

    /// A slightly brighter interaction color, preserving the caller's alpha.
    fn energized(self) -> Self {
        Self {
            r: (self.r * 1.12 + 0.04).min(1.0),
            g: (self.g * 1.12 + 0.04).min(1.0),
            b: (self.b * 1.12 + 0.04).min(1.0),
            a: self.a,
        }
    }
}

#[derive(Debug, Clone)]
enum Element {
    Panel {
        id: String,
        rect: Rect,
        color: Rgba,
    },
    Label {
        text: String,
        rect: Rect,
        color: Rgba,
        numeric: bool,
    },
    Heading {
        text: String,
        rect: Rect,
        color: Rgba,
    },
    Button {
        id: String,
        text: String,
        rect: Rect,
        color: Rgba,
    },
    TextInput {
        id: String,
        text: String,
        rect: Rect,
        color: Rgba,
    },
    Slider {
        id: String,
        value: f64,
        min: f64,
        max: f64,
        rect: Rect,
        color: Rgba,
    },
    Checkbox {
        id: String,
        text: String,
        checked: bool,
        rect: Rect,
        color: Rgba,
    },
    Progress {
        value: f64,
        rect: Rect,
        color: Rgba,
    },
    Separator {
        rect: Rect,
        color: Rgba,
    },
}

#[derive(Debug, Clone, Copy)]
struct Rect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl Rect {
    fn new(x: f64, y: f64, w: f64, h: f64) -> Result<Self, String> {
        if [x, y, w, h].iter().any(|v| !v.is_finite()) || w <= 0.0 || h <= 0.0 {
            return Err("widget rectangle needs finite x/y and positive width/height".to_string());
        }
        Ok(Self {
            x: x as f32,
            y: y as f32,
            w: w as f32,
            h: h as f32,
        })
    }

    fn egui(self) -> egui::Rect {
        egui::Rect::from_min_size(egui::pos2(self.x, self.y), egui::vec2(self.w, self.h))
    }
}

#[derive(Debug)]
struct Runtime {
    title: String,
    width: f32,
    height: f32,
    background: Rgba,
    theme: Rgba,
    elements: Vec<Element>,
    clicks: HashMap<String, bool>,
    numbers: HashMap<String, f64>,
    booleans: HashMap<String, bool>,
    texts: HashMap<String, TextState>,
    close_requested: bool,
}

impl Default for Runtime {
    fn default() -> Self {
        Self {
            title: "pressUI".to_string(),
            width: 960.0,
            height: 640.0,
            background: Rgba::new(12.0, 18.0, 32.0, 0.97).expect("default background"),
            theme: Rgba::new(58.0, 92.0, 140.0, 0.66).expect("default theme"),
            elements: Vec::new(),
            clicks: HashMap::new(),
            numbers: HashMap::new(),
            booleans: HashMap::new(),
            texts: HashMap::new(),
            close_requested: false,
        }
    }
}

fn runtime() -> &'static Mutex<Runtime> {
    static RUNTIME: OnceLock<Mutex<Runtime>> = OnceLock::new();
    RUNTIME.get_or_init(|| Mutex::new(Runtime::default()))
}

fn state() -> Result<MutexGuard<'static, Runtime>, String> {
    runtime()
        .lock()
        .map_err(|_| "pressUI state lock was poisoned".to_string())
}

fn number(v: f64) -> u64 {
    if v.is_nan() {
        NAN_MASK
    } else {
        v.to_bits()
    }
}

fn tagged(tag: u64, payload: u64) -> u64 {
    NAN_MASK | (((tag + 8) & 0xf) << 48) | (payload & PAYLOAD_MASK)
}

fn null() -> u64 {
    tagged(TAG_NULL, 0)
}

fn boolean(value: bool) -> u64 {
    tagged(if value { TAG_BOOL_TRUE } else { TAG_BOOL_FALSE }, 0)
}

fn tag(v: u64) -> u64 {
    (((v & TAG_MASK) >> 48).wrapping_sub(8)) & 0xf
}

fn is_number(v: u64) -> bool {
    v & NAN_MASK != NAN_MASK
}

struct Args<'a> {
    values: &'a [u64],
    at: usize,
}

impl<'a> Args<'a> {
    fn new(values: &'a [u64]) -> Self {
        Self { values, at: 0 }
    }

    fn done(&self) -> Result<(), String> {
        if self.at == self.values.len() {
            Ok(())
        } else {
            Err(format!(
                "expected {} argument(s), got {}",
                self.at,
                self.values.len()
            ))
        }
    }

    fn number(&mut self) -> Result<f64, String> {
        let value = *self.values.get(self.at).ok_or("missing numeric argument")?;
        self.at += 1;
        if is_number(value) {
            let number = f64::from_bits(value);
            if number.is_finite() {
                return Ok(number);
            }
        }
        Err(format!("argument {} must be a finite number", self.at))
    }

    fn string(&mut self) -> Result<String, String> {
        let value = *self.values.get(self.at).ok_or("missing string argument")?;
        self.at += 1;
        if tag(value) != TAG_STR {
            return Err(format!("argument {} must be a string", self.at));
        }
        let pointer = (value & PAYLOAD_MASK) as *const c_char;
        if pointer.is_null() {
            return Err(format!("argument {} is a null string pointer", self.at));
        }
        let text = unsafe { CStr::from_ptr(pointer) }
            .to_str()
            .map_err(|_| "pressUI strings must be valid UTF-8")?
            .to_owned();
        Ok(text)
    }

    fn boolean(&mut self) -> Result<bool, String> {
        let value = *self.values.get(self.at).ok_or("missing boolean argument")?;
        self.at += 1;
        match tag(value) {
            TAG_BOOL_TRUE => Ok(true),
            TAG_BOOL_FALSE | TAG_NULL => Ok(false),
            _ if is_number(value) => Ok(f64::from_bits(value) != 0.0),
            _ => Err(format!("argument {} must be a boolean", self.at)),
        }
    }

    fn rect(&mut self) -> Result<Rect, String> {
        Rect::new(
            self.number()?,
            self.number()?,
            self.number()?,
            self.number()?,
        )
    }

    fn color(&mut self) -> Result<Rgba, String> {
        Rgba::new(
            self.number()?,
            self.number()?,
            self.number()?,
            self.number()?,
        )
    }

    fn color_or_theme(&mut self) -> Result<Rgba, String> {
        if self.at == self.values.len() {
            Ok(state()?.theme)
        } else {
            self.color()
        }
    }
}

fn ffi(
    args: *const u64,
    argc: u32,
    out: *mut u64,
    f: impl FnOnce(&mut Args<'_>) -> Result<u64, String>,
) -> u32 {
    let result = catch_unwind(AssertUnwindSafe(|| {
        if out.is_null() {
            return Err("pressUI received a null output pointer".to_string());
        }
        let values = if argc == 0 {
            &[][..]
        } else {
            if args.is_null() {
                return Err("pressUI received a null argument pointer".to_string());
            }
            unsafe { std::slice::from_raw_parts(args, argc as usize) }
        };
        let mut args = Args::new(values);
        let value = f(&mut args)?;
        args.done()?;
        Ok(value)
    }));
    let (value, status) = match result {
        Ok(Ok(value)) => (value, STATUS_OK),
        Ok(Err(message)) => (error_value(message), STATUS_ERR),
        Err(_) => (
            error_value("pressUI caught an internal panic".to_string()),
            STATUS_ERR,
        ),
    };
    if !out.is_null() {
        unsafe { *out = value };
    }
    status
}

fn error_value(message: String) -> u64 {
    let message = CString::new(message.replace('\0', " ")).expect("NULs were replaced");
    tagged(TAG_ERROR, CString::into_raw(message) as u64)
}

macro_rules! press_fn {
    ($name:ident, $body:expr) => {
        extern "C" fn $name(args: *const u64, argc: u32, out: *mut u64) -> u32 {
            ffi(args, argc, out, $body)
        }
    };
}

press_fn!(ui_window, |args: &mut Args<'_>| {
    let title = args.string()?;
    let width = args.number()?;
    let height = args.number()?;
    if width <= 0.0 || height <= 0.0 || !width.is_finite() || !height.is_finite() {
        return Err("window width and height must be positive".to_string());
    }
    let mut state = state()?;
    state.title = title;
    state.width = width as f32;
    state.height = height as f32;
    Ok(null())
});

press_fn!(ui_background, |args: &mut Args<'_>| {
    let color = args.color()?;
    state()?.background = color;
    Ok(null())
});

press_fn!(ui_theme, |args: &mut Args<'_>| {
    let color = args.color()?;
    state()?.theme = color;
    Ok(null())
});

press_fn!(ui_panel, |args: &mut Args<'_>| {
    let id = args.string()?;
    let rect = args.rect()?;
    let color = args.color_or_theme()?;
    state()?.elements.push(Element::Panel { id, rect, color });
    Ok(null())
});

press_fn!(ui_label, |args: &mut Args<'_>| {
    let text = args.string()?;
    let rect = args.rect()?;
    let color = args.color_or_theme()?;
    state()?.elements.push(Element::Label {
        text,
        rect,
        color,
        numeric: false,
    });
    Ok(null())
});

press_fn!(ui_heading, |args: &mut Args<'_>| {
    let text = args.string()?;
    let rect = args.rect()?;
    let color = args.color_or_theme()?;
    state()?
        .elements
        .push(Element::Heading { text, rect, color });
    Ok(null())
});

press_fn!(ui_number, |args: &mut Args<'_>| {
    let value = args.number()?;
    let rect = args.rect()?;
    let color = args.color_or_theme()?;
    state()?.elements.push(Element::Label {
        text: format_number(value),
        rect,
        color,
        numeric: true,
    });
    Ok(number(value))
});

press_fn!(ui_button, |args: &mut Args<'_>| {
    let id = args.string()?;
    let text = args.string()?;
    let rect = args.rect()?;
    let color = args.color_or_theme()?;
    let mut state = state()?;
    let clicked = state.clicks.get(&id).copied().unwrap_or(false);
    state.elements.push(Element::Button {
        id,
        text,
        rect,
        color,
    });
    Ok(boolean(clicked))
});

press_fn!(ui_text_input, |args: &mut Args<'_>| {
    let id = args.string()?;
    let initial = args.string()?;
    let rect = args.rect()?;
    let color = args.color_or_theme()?;
    let mut state = state()?;
    let (pointer, text_value) = {
        let text = state
            .texts
            .entry(id.clone())
            .or_insert_with(|| TextState::new(initial));
        (text.pointer(), text.value.clone())
    };
    state.elements.push(Element::TextInput {
        id,
        text: text_value,
        rect,
        color,
    });
    Ok(tagged(TAG_STR, pointer as u64))
});

press_fn!(ui_slider, |args: &mut Args<'_>| {
    let id = args.string()?;
    let initial = args.number()?;
    let min = args.number()?;
    let max = args.number()?;
    if min >= max {
        return Err("slider min must be less than max".to_string());
    }
    let rect = args.rect()?;
    let color = args.color_or_theme()?;
    let mut state = state()?;
    let value = state
        .numbers
        .get(&id)
        .copied()
        .unwrap_or(initial)
        .clamp(min, max);
    state.elements.push(Element::Slider {
        id,
        value,
        min,
        max,
        rect,
        color,
    });
    Ok(number(value))
});

press_fn!(ui_checkbox, |args: &mut Args<'_>| {
    let id = args.string()?;
    let text = args.string()?;
    let initial = args.boolean()?;
    let rect = args.rect()?;
    let color = args.color_or_theme()?;
    let mut state = state()?;
    let checked = state.booleans.get(&id).copied().unwrap_or(initial);
    state.elements.push(Element::Checkbox {
        id,
        text,
        checked,
        rect,
        color,
    });
    Ok(boolean(checked))
});

press_fn!(ui_progress, |args: &mut Args<'_>| {
    let value = args.number()?;
    if !(0.0..=1.0).contains(&value) {
        return Err("progress value must be in 0..1".to_string());
    }
    let rect = args.rect()?;
    let color = args.color_or_theme()?;
    state()?
        .elements
        .push(Element::Progress { value, rect, color });
    Ok(number(value))
});

press_fn!(ui_separator, |args: &mut Args<'_>| {
    let rect = args.rect()?;
    let color = args.color_or_theme()?;
    state()?.elements.push(Element::Separator { rect, color });
    Ok(null())
});

press_fn!(ui_store, |args: &mut Args<'_>| {
    let key = args.string()?;
    let value = args.number()?;
    state()?.numbers.insert(key, value);
    Ok(number(value))
});

press_fn!(ui_load, |args: &mut Args<'_>| {
    let key = args.string()?;
    let default = args.number()?;
    let value = state()?.numbers.get(&key).copied().unwrap_or(default);
    Ok(number(value))
});

press_fn!(ui_quit, |_args: &mut Args<'_>| {
    state()?.close_requested = true;
    Ok(null())
});

fn format_number(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() <= 9_007_199_254_740_992.0 {
        format!("{value:.0}")
    } else {
        format!("{value:.3}")
    }
}

/// Editable text is owned by the runtime. Old allocations are retained because
/// a press value may still refer to the string returned during the prior frame.
#[derive(Debug)]
struct TextState {
    value: String,
    history: Vec<CString>,
}

impl TextState {
    fn new(value: String) -> Self {
        let mut history = Vec::new();
        history.push(text_cstring(&value));
        Self { value, history }
    }

    fn update(&mut self, value: String) {
        if value != self.value {
            self.value = value.clone();
            self.history.push(text_cstring(&value));
        }
    }

    fn pointer(&self) -> *const c_char {
        self.history
            .last()
            .map(|value| value.as_ptr())
            .unwrap_or(std::ptr::null())
    }
}

fn text_cstring(value: &str) -> CString {
    CString::new(value.replace('\0', " ")).expect("NULs were replaced")
}

type ViewCallback = unsafe extern "C" fn() -> u64;
static RUN_STARTED: AtomicBool = AtomicBool::new(false);

#[cfg(unix)]
fn view_callback(name: &str) -> Result<ViewCallback, String> {
    use std::ffi::c_void;
    unsafe extern "C" {
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    }
    let name = CString::new(name).map_err(|_| "view name contains NUL".to_string())?;
    let pointer = unsafe { dlsym(std::ptr::null_mut(), name.as_ptr()) };
    if pointer.is_null() {
        return Err(
            "view function was not exported; it must be a zero-argument def and run() must be linked by rho"
                .to_string(),
        );
    }
    Ok(unsafe { std::mem::transmute::<*mut c_void, ViewCallback>(pointer) })
}

#[cfg(not(unix))]
fn view_callback(_name: &str) -> Result<ViewCallback, String> {
    Err("named pressUI views currently require a Unix target".to_string())
}

press_fn!(ui_run, |args: &mut Args<'_>| {
    if RUN_STARTED.swap(true, Ordering::SeqCst) {
        return Err("pressUI run() may only be called once".to_string());
    }
    let callback = if args.at == args.values.len() {
        None
    } else {
        let name = args.string()?;
        Some(view_callback(&name)?)
    };
    let (title, width, height) = {
        let state = state()?;
        (state.title.clone(), state.width, state.height)
    };
    // A headless run executes the view once and exits. CI and containers use
    // it to prove the whole pipeline (compile, link, view call) without a
    // display server.
    if std::env::var_os("PRESS_UI_HEADLESS").is_some() {
        if let Some(callback) = callback {
            let result = unsafe { callback() };
            if !is_number(result) && tag(result) == TAG_ERROR {
                let pointer = (result & PAYLOAD_MASK) as *const c_char;
                if !pointer.is_null() {
                    return Err(unsafe { CStr::from_ptr(pointer) }
                        .to_string_lossy()
                        .into_owned());
                }
                return Err("pressUI view failed in headless mode".to_string());
            }
        }
        return Ok(null());
    }
    run_app(&title, width, height, callback)?;
    Ok(null())
});

struct PressUiApp {
    callback: Option<ViewCallback>,
}

impl PressUiApp {
    fn new(cc: &eframe::CreationContext<'_>, callback: Option<ViewCallback>) -> Self {
        if let Some(render_state) = cc.wgpu_render_state.as_ref() {
            glass::Resources::install(render_state);
        }
        let mut style = (*cc.egui_ctx.style()).clone();
        style.visuals.dark_mode = true;
        style.visuals.window_fill = Color32::TRANSPARENT;
        style.visuals.panel_fill = Color32::TRANSPARENT;
        style.visuals.extreme_bg_color = Color32::TRANSPARENT;
        style.visuals.hyperlink_color = Color32::from_rgb(130, 205, 255);
        style.visuals.widgets.noninteractive.bg_fill = Color32::from_black_alpha(18);
        style.visuals.widgets.noninteractive.weak_bg_fill = Color32::from_black_alpha(12);
        style.visuals.widgets.noninteractive.bg_stroke =
            egui::Stroke::new(1.0_f32, Color32::from_white_alpha(32));
        style.visuals.widgets.inactive.bg_fill = Color32::from_white_alpha(10);
        style.visuals.widgets.inactive.weak_bg_fill = Color32::from_white_alpha(7);
        style.visuals.widgets.hovered.bg_fill = Color32::from_white_alpha(24);
        style.visuals.widgets.hovered.weak_bg_fill = Color32::from_white_alpha(16);
        style.visuals.widgets.active.bg_fill = Color32::from_white_alpha(34);
        style.visuals.widgets.active.weak_bg_fill = Color32::from_white_alpha(22);
        style.visuals.selection.bg_fill = Color32::from_rgb(70, 150, 220).gamma_multiply(0.55);
        style.spacing.item_spacing = egui::vec2(10.0, 10.0);
        cc.egui_ctx.set_style(style);
        Self { callback }
    }
}

impl eframe::App for PressUiApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.callback.is_some() {
            state().expect("pressUI state").elements.clear();
        }
        if let Some(callback) = self.callback {
            let result = unsafe { callback() };
            if !is_number(result) && tag(result) == TAG_ERROR {
                let pointer = (result & PAYLOAD_MASK) as *const c_char;
                if !pointer.is_null() {
                    eprintln!(
                        "pressUI view error: {}",
                        unsafe { CStr::from_ptr(pointer) }.to_string_lossy()
                    );
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                return;
            }
        }

        let (background, elements, close_requested) = {
            let state = state().expect("pressUI state");
            (
                state.background,
                state.elements.clone(),
                state.close_requested,
            )
        };
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(background.color32()))
            .show(ctx, |ui| {
                ui.painter()
                    .rect_filled(ui.max_rect(), 0.0, background.color32());
            });

        let mut clicks = HashMap::new();
        let mut numbers = HashMap::new();
        let mut booleans = HashMap::new();
        let mut texts = HashMap::new();
        for (index, element) in elements.into_iter().enumerate() {
            draw_element(
                ctx,
                index,
                element,
                &mut clicks,
                &mut numbers,
                &mut booleans,
                &mut texts,
            );
        }
        {
            let mut state = state().expect("pressUI state");
            state.clicks = clicks;
            state.numbers.extend(numbers);
            state.booleans.extend(booleans);
            for (id, text) in texts {
                if let Some(value) = state.texts.get_mut(&id) {
                    value.update(text);
                }
            }
        }
        if close_requested {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        // View functions may depend on changing state and input. Keep the
        // declarative function running without busy-spinning the CPU.
        ctx.request_repaint_after(std::time::Duration::from_millis(16));
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        state()
            .map(|s| s.background.srgba())
            .unwrap_or([0.0, 0.0, 0.0, 0.0])
    }
}

fn draw_element(
    ctx: &egui::Context,
    index: usize,
    element: Element,
    clicks: &mut HashMap<String, bool>,
    numbers: &mut HashMap<String, f64>,
    booleans: &mut HashMap<String, bool>,
    texts: &mut HashMap<String, String>,
) {
    let (id, rect, color, glass) = match &element {
        Element::Panel { id, rect, color } => (id.clone(), *rect, *color, true),
        Element::Button {
            id, rect, color, ..
        }
        | Element::TextInput {
            id, rect, color, ..
        }
        | Element::Slider {
            id, rect, color, ..
        }
        | Element::Checkbox {
            id, rect, color, ..
        } => (id.clone(), *rect, *color, true),
        Element::Label {
            text, rect, color, ..
        } => (text.clone(), *rect, *color, false),
        Element::Heading { text, rect, color } => (text.clone(), *rect, *color, false),
        Element::Progress { rect, color, .. } => (format!("progress-{index}"), *rect, *color, true),
        Element::Separator { rect, color } => (format!("separator-{index}"), *rect, *color, false),
    };
    egui::Area::new(Id::new(("pressUI", id.clone(), index)))
        .fixed_pos(rect.egui().min)
        .order(egui::Order::Middle)
        .show(ctx, |ui| {
            ui.push_id(&id, |ui| {
                let surface = egui::Rect::from_min_size(ui.min_rect().min, rect.egui().size());
                if glass {
                    glass::Crystal {
                        rect: surface,
                        color,
                        bevel: 9.0_f32.min(rect.h * 0.24),
                        radius: 11.0_f32.min(rect.h * 0.24),
                    }
                    .paint(ui.painter());
                }

                match element {
                    Element::Panel { .. } => {}
                    Element::Label {
                        text,
                        color,
                        numeric,
                        ..
                    } => {
                        let size = if numeric { 25.0 } else { 17.0 };
                        let galley = ui.fonts(|fonts| {
                            fonts.layout_delayed_color(
                                text,
                                egui::FontId::proportional(size),
                                surface.width(),
                            )
                        });
                        let position = egui::pos2(
                            surface.left() + 2.0,
                            surface.center().y - galley.size().y * 0.5,
                        );
                        ui.painter().galley(position, galley, color.text_color());
                    }
                    Element::Heading { text, color, .. } => {
                        let galley = ui.fonts(|fonts| {
                            fonts.layout_delayed_color(
                                text,
                                egui::FontId::proportional(29.0),
                                surface.width(),
                            )
                        });
                        let position =
                            egui::pos2(surface.left(), surface.center().y - galley.size().y * 0.5);
                        ui.painter().galley(position, galley, color.text_color());
                    }
                    Element::Button {
                        id, text, color, ..
                    } => {
                        let (response, painter) =
                            ui.allocate_painter(surface.size(), egui::Sense::click());
                        if response.hovered() {
                            painter.rect_filled(response.rect, 10.0, color.energized().color32());
                        }
                        let galley = ui.fonts(|fonts| {
                            fonts.layout_no_wrap(
                                text,
                                egui::FontId::proportional(17.0),
                                color.text_color(),
                            )
                        });
                        let position = egui::pos2(
                            response.rect.center().x - galley.size().x * 0.5,
                            response.rect.center().y - galley.size().y * 0.5,
                        );
                        painter.galley(position, galley, color.text_color());
                        clicks.insert(id, response.clicked());
                    }
                    Element::TextInput {
                        id,
                        mut text,
                        color,
                        ..
                    } => {
                        let response = ui.add_sized(
                            [surface.width() - 18.0, surface.height() - 14.0],
                            egui::TextEdit::singleline(&mut text)
                                .font(egui::TextStyle::Body)
                                .text_color(color.text_color())
                                .frame(false)
                                .desired_width((rect.w - 24.0).max(20.0)),
                        );
                        if response.changed() {
                            texts.insert(id, text);
                        }
                    }
                    Element::Slider {
                        id,
                        mut value,
                        min,
                        max,
                        ..
                    } => {
                        ui.spacing_mut().slider_width = (rect.w - 20.0).max(20.0);
                        let response = ui.add_sized(
                            [surface.width() - 16.0, surface.height() - 12.0],
                            egui::Slider::new(&mut value, min..=max)
                                .show_value(true)
                                .text_color(color.text_color()),
                        );
                        if response.changed() {
                            numbers.insert(id, value);
                        }
                    }
                    Element::Checkbox {
                        id,
                        text,
                        mut checked,
                        ..
                    } => {
                        let response = ui.add_sized(
                            [surface.width() - 16.0, surface.height() - 12.0],
                            egui::Checkbox::new(
                                &mut checked,
                                RichText::new(text).size(16.0).color(color.text_color()),
                            ),
                        );
                        if response.changed() {
                            booleans.insert(id, checked);
                        }
                    }
                    Element::Progress { value, .. } => {
                        let (response, painter) =
                            ui.allocate_painter(surface.shrink(7.0).size(), egui::Sense::hover());
                        let track = response.rect;
                        painter.rect_filled(track, 6.0, Color32::from_black_alpha(72));
                        let fill_width = (track.width() * value.clamp(0.0, 1.0) as f32).max(0.0);
                        if fill_width > 0.0 {
                            painter.rect_filled(
                                egui::Rect::from_min_max(
                                    track.left_top(),
                                    egui::pos2(track.left() + fill_width, track.bottom()),
                                ),
                                6.0,
                                color.energized().color32(),
                            );
                        }
                    }
                    Element::Separator { color, .. } => {
                        let (response, painter) =
                            ui.allocate_painter(surface.size(), egui::Sense::hover());
                        let y = response.rect.center().y;
                        painter.line_segment(
                            [
                                response.rect.left_top(),
                                egui::pos2(response.rect.right(), y),
                            ],
                            egui::Stroke::new(1.0_f32, color.color32()),
                        );
                    }
                }
            });
        });
}

fn run_app(
    title: &str,
    width: f32,
    height: f32,
    callback: Option<ViewCallback>,
) -> Result<(), String> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(title)
            .with_inner_size([width, height])
            .with_min_inner_size([320.0, 240.0])
            .with_transparent(true),
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };
    let title = title.to_owned();
    eframe::run_native(
        &title,
        options,
        Box::new(move |cc| Ok(Box::new(PressUiApp::new(cc, callback)))),
    )
    .map_err(|error| format!("pressUI event loop failed: {error}"))
}

#[repr(C)]
pub struct FnEntry {
    name: *const c_char,
    function: extern "C" fn(*const u64, u32, *mut u64) -> u32,
}

#[repr(C)]
pub struct Shim {
    language: *const c_char,
    count: u32,
    functions: *const FnEntry,
    init: Option<extern "C" fn() -> u32>,
    fini: Option<extern "C" fn()>,
}

// These immutable process-lifetime descriptors only contain constant pointers.
unsafe impl Sync for FnEntry {}
unsafe impl Sync for Shim {}

extern "C" fn init() -> u32 {
    STATUS_OK
}

const fn entry(
    name: &'static [u8],
    function: extern "C" fn(*const u64, u32, *mut u64) -> u32,
) -> FnEntry {
    FnEntry {
        name: name.as_ptr() as *const c_char,
        function,
    }
}

static FUNCTIONS: &[FnEntry] = &[
    entry(b"window\0", ui_window),
    entry(b"background\0", ui_background),
    entry(b"theme\0", ui_theme),
    entry(b"panel\0", ui_panel),
    entry(b"label\0", ui_label),
    entry(b"heading\0", ui_heading),
    entry(b"number\0", ui_number),
    entry(b"button\0", ui_button),
    entry(b"text_input\0", ui_text_input),
    entry(b"slider\0", ui_slider),
    entry(b"checkbox\0", ui_checkbox),
    entry(b"progress\0", ui_progress),
    entry(b"separator\0", ui_separator),
    entry(b"store\0", ui_store),
    entry(b"load\0", ui_load),
    entry(b"run\0", ui_run),
    entry(b"quit\0", ui_quit),
];

static SHIM: Shim = Shim {
    language: b"pressUI\0".as_ptr() as *const c_char,
    count: FUNCTIONS.len() as u32,
    functions: FUNCTIONS.as_ptr(),
    init: Some(init),
    fini: None,
};

/// The only symbol the generated press program resolves. It is linked from
/// libpressui.a by `rho build` when a source file calls `@pressUI`.
#[no_mangle]
pub extern "C" fn press_shim_pressui() -> *const Shim {
    &SHIM
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(values: &[&str]) -> Vec<CString> {
        values.iter().map(|s| CString::new(*s).unwrap()).collect()
    }

    fn string_value(value: &CString) -> u64 {
        tagged(TAG_STR, value.as_ptr() as u64)
    }

    #[test]
    fn rgba_accepts_full_srgb_and_transparency() {
        let color = Rgba::new(0.0, 127.5, 255.0, 0.0).unwrap();
        assert_eq!(color.srgba()[3], 0.0);
        assert_eq!(color.color32().a(), 0);
        assert!(Rgba::new(256.0, 0.0, 0.0, 1.0).is_err());
        assert!(Rgba::new(0.0, 0.0, 0.0, -0.1).is_err());
        assert!(Rgba::new(0.0, 0.0, 0.0, f64::NAN).is_err());
    }

    #[test]
    fn button_records_rgba_and_returns_click_state() {
        let owned = strings(&["test-button", "Press me"]);
        let args = [
            string_value(&owned[0]),
            string_value(&owned[1]),
            number(10.0),
            number(20.0),
            number(120.0),
            number(48.0),
            number(20.0),
            number(120.0),
            number(240.0),
            number(0.5),
        ];
        let mut output = 0;
        let status = ui_button(args.as_ptr(), args.len() as u32, &mut output);
        assert_eq!(status, STATUS_OK);
        assert_eq!(tag(output), TAG_BOOL_FALSE);
        state().unwrap().elements.clear();
    }

    #[test]
    fn invalid_rgba_is_an_error_value_not_a_panic() {
        let args = [number(999.0), number(0.0), number(0.0), number(1.0)];
        let mut output = 0;
        let status = ui_background(args.as_ptr(), args.len() as u32, &mut output);
        assert_eq!(status, STATUS_ERR);
        assert_eq!(tag(output), TAG_ERROR);
    }

    #[test]
    fn wgsl_parses_and_validates() {
        let module =
            naga::front::wgsl::parse_str(include_str!("crystal.wgsl")).expect("crystal WGSL parse");
        let mut validator = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        );
        validator
            .validate(&module)
            .expect("crystal WGSL validation");
    }

    #[test]
    fn shim_exports_every_declarative_function() {
        let names: Vec<String> = FUNCTIONS
            .iter()
            .map(|entry| {
                unsafe { CStr::from_ptr(entry.name) }
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        for expected in [
            "window",
            "background",
            "theme",
            "panel",
            "label",
            "heading",
            "number",
            "button",
            "text_input",
            "slider",
            "checkbox",
            "progress",
            "separator",
            "store",
            "load",
            "run",
            "quit",
        ] {
            assert!(
                names.iter().any(|name| name == expected),
                "missing {expected}"
            );
        }
    }
}
