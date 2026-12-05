//! Platform bridge for touch/mobile browsers (`wasm32`) and native preview.
//!
//! Provides safe-area insets (`env(safe-area-inset-*)`), web haptics
//! (`navigator.vibrate`), clipboard/share helpers, `localStorage` persistence
//! for custom `MobileLayoutConfig`s, and automatic mobile-browser detection.

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::Mutex;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum HapticKind {
    Tick = 0,
    Click = 1,
    Heavy = 2,
    Double = 3,
}

static HAPTICS_ENABLED: AtomicBool = AtomicBool::new(true);
static ORIENTATION_MODE: AtomicU8 = AtomicU8::new(0);
static LAST_CLIPBOARD: Mutex<String> = Mutex::new(String::new());

/// Returns `[left, top, right, bottom]` safe-area insets in logical egui points
/// for the Mobile Editor HUD (with the non-notch landscape edge trimmed so
/// docked drawers sit flush).
pub fn safe_insets_dp(_ppp: f32) -> [f32; 4] {
    #[cfg(target_arch = "wasm32")]
    {
        if let Some(insets) = read_js_insets("__rswSafeInsets") {
            return insets;
        }
    }
    [0.0; 4]
}

/// Returns `[left, top, right, bottom]` safe-area insets for Roblox Play mode
/// (symmetrical horizontal notch insets and `bottom = 0` on iOS landscape,
/// matching Roblox's native iOS client and Studio's Device Simulator).
pub fn play_safe_insets_dp(ppp: f32) -> [f32; 4] {
    #[cfg(target_arch = "wasm32")]
    {
        if let Some(insets) = read_js_insets("__rswPlaySafeInsets") {
            return insets;
        }
    }
    safe_insets_dp(ppp)
}

#[cfg(target_arch = "wasm32")]
fn read_js_insets(fn_name: &str) -> Option<[f32; 4]> {
    let win = web_sys::window()?;
    let fn_val = js_sys::Reflect::get(&win, &fn_name.into()).ok()?;
    let func = wasm_bindgen::JsCast::dyn_into::<js_sys::Function>(fn_val).ok()?;
    let arr_val = func.call0(&wasm_bindgen::JsValue::NULL).ok()?;
    let arr = js_sys::Array::from(&arr_val);
    if arr.length() < 4 {
        return None;
    }
    let l = arr.get(0).as_f64().unwrap_or(0.0).max(0.0) as f32;
    let t = arr.get(1).as_f64().unwrap_or(0.0).max(0.0) as f32;
    let r = arr.get(2).as_f64().unwrap_or(0.0).max(0.0) as f32;
    let b = arr.get(3).as_f64().unwrap_or(0.0).max(0.0) as f32;
    Some([l, t, r, b])
}

pub fn ime_height_dp(_ppp: f32) -> f32 {
    #[cfg(target_arch = "wasm32")]
    {
        if let Some(win) = web_sys::window() {
            if let Ok(fn_val) = js_sys::Reflect::get(&win, &"__rswImeHeight".into()) {
                if let Ok(func) = wasm_bindgen::JsCast::dyn_into::<js_sys::Function>(fn_val) {
                    if let Ok(v) = func.call0(&wasm_bindgen::JsValue::NULL) {
                        return v.as_f64().unwrap_or(0.0).max(0.0) as f32;
                    }
                }
            }
        }
    }
    0.0
}

pub fn is_ime_visible() -> bool {
    ime_height_dp(1.0) > 40.0
}

/// Returns `true` once when the browser's hidden text input lost focus
/// externally (e.g. user tapped iOS Safari's keyboard Done `✓` button).
pub fn take_input_blurred() -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        if let Some(win) = web_sys::window() {
            if let Ok(fn_val) = js_sys::Reflect::get(&win, &"__rswTakeInputBlurred".into()) {
                if let Ok(func) = wasm_bindgen::JsCast::dyn_into::<js_sys::Function>(fn_val) {
                    if let Ok(v) = func.call0(&wasm_bindgen::JsValue::NULL) {
                        return v.as_bool().unwrap_or(false);
                    }
                }
            }
        }
    }
    false
}

pub fn sync_keyboard(_wants_keyboard: bool) -> bool {
    false
}

pub fn keep_keyboard_alive() {}
pub fn show_keyboard_now() {}
pub fn hide_keyboard_now() {
    #[cfg(target_arch = "wasm32")]
    {
        if let Some(win) = web_sys::window() {
            if let Some(doc) = win.document() {
                if let Some(el) = doc.active_element() {
                    let tag = el.tag_name();
                    let is_text_input = tag.eq_ignore_ascii_case("INPUT")
                        || tag.eq_ignore_ascii_case("TEXTAREA")
                        || wasm_bindgen::JsCast::dyn_ref::<web_sys::HtmlElement>(&el)
                            .is_some_and(|h| h.is_content_editable());
                    if is_text_input {
                        if let Ok(html) = wasm_bindgen::JsCast::dyn_into::<web_sys::HtmlElement>(el) {
                            let _ = html.blur();
                        }
                    }
                }
            }
        }
    }
}
pub fn push_ime_text(_text: String) {}

pub fn set_orientation(mode: u8) {
    ORIENTATION_MODE.store(mode.min(2), Ordering::Relaxed);
}

pub fn orientation_mode() -> u8 {
    ORIENTATION_MODE.load(Ordering::Relaxed)
}

pub fn orientation_label(mode: u8) -> &'static str {
    match mode {
        1 => "Landscape",
        2 => "Portrait",
        _ => "Auto",
    }
}

pub fn set_haptics_enabled(enabled: bool) {
    HAPTICS_ENABLED.store(enabled, Ordering::Relaxed);
}

pub fn haptics_enabled() -> bool {
    HAPTICS_ENABLED.load(Ordering::Relaxed)
}

pub fn haptic(kind: HapticKind) {
    if !HAPTICS_ENABLED.load(Ordering::Relaxed) {
        return;
    }
    #[cfg(target_arch = "wasm32")]
    {
        if let Some(win) = web_sys::window() {
            if let Ok(fn_val) = js_sys::Reflect::get(&win, &"__rswHaptic".into()) {
                if let Ok(func) = wasm_bindgen::JsCast::dyn_into::<js_sys::Function>(fn_val) {
                    let _ = func.call1(&wasm_bindgen::JsValue::NULL, &wasm_bindgen::JsValue::from(kind as u32));
                }
            }
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = kind;
}

pub fn clipboard_set(text: &str) {
    if let Ok(mut g) = LAST_CLIPBOARD.lock() {
        *g = text.to_string();
    }
    #[cfg(target_os = "android")]
    crate::android::jni::clipboard_set(text);
    #[cfg(target_arch = "wasm32")]
    {
        if let Some(win) = web_sys::window() {
            if let Ok(fn_val) = js_sys::Reflect::get(&win, &"__rswCopyText".into()) {
                if let Ok(func) = wasm_bindgen::JsCast::dyn_into::<js_sys::Function>(fn_val) {
                    let _ = func.call1(&wasm_bindgen::JsValue::NULL, &wasm_bindgen::JsValue::from_str(text));
                }
            }
        }
    }
}

pub fn clipboard_get() -> Option<String> {
    #[cfg(target_os = "android")]
    if let Some(s) = crate::android::jni::clipboard_get() {
        return Some(s);
    }
    #[cfg(target_arch = "wasm32")]
    {
        if let Some(win) = web_sys::window() {
            if let Ok(fn_val) = js_sys::Reflect::get(&win, &"__rswPromptPaste".into()) {
                if let Ok(func) = wasm_bindgen::JsCast::dyn_into::<js_sys::Function>(fn_val) {
                    if let Ok(v) = func.call0(&wasm_bindgen::JsValue::NULL) {
                        if let Some(s) = v.as_string() {
                            if !s.trim().is_empty() {
                                return Some(s);
                            }
                        }
                    }
                }
            }
        }
    }
    LAST_CLIPBOARD.lock().ok().filter(|s| !s.is_empty()).map(|s| s.clone())
}

pub fn share_text(title: &str, text: &str) -> bool {
    clipboard_set(text);
    #[cfg(target_arch = "wasm32")]
    {
        if let Some(win) = web_sys::window() {
            if let Ok(fn_val) = js_sys::Reflect::get(&win, &"__rswShareText".into()) {
                if let Ok(func) = wasm_bindgen::JsCast::dyn_into::<js_sys::Function>(fn_val) {
                    if let Ok(v) = func.call2(
                        &wasm_bindgen::JsValue::NULL,
                        &wasm_bindgen::JsValue::from_str(title),
                        &wasm_bindgen::JsValue::from_str(text),
                    ) {
                        return v.as_bool().unwrap_or(false);
                    }
                }
            }
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = (title, text);
    false
}

pub fn open_url(url: &str) {
    #[cfg(target_arch = "wasm32")]
    {
        if let Some(win) = web_sys::window() {
            let _ = win.open_with_url_and_target(url, "_blank");
        }
    }
    #[cfg(target_os = "android")]
    if let Err(e) = crate::android::jni::open_url(url) {
        log::warn!("open url failed: {e}");
    }
    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    {
        let _ = url;
    }
}

/// Persists the customizable Mobile UI layout in `localStorage` on web, or disk on native.
pub fn save_mobile_layout(layout: &rustudio_core::mobile_layout::MobileLayoutConfig) {
    #[cfg(target_arch = "wasm32")]
    {
        if let Ok(json) = layout.to_json_pretty() {
            if let Some(storage) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
                let _ = storage.set_item("rustudio_mobile_layout_v1", &json);
            }
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        layout.save_to_disk();
    }
}

/// Loads the saved customizable Mobile UI layout from `localStorage` on web, or disk on native.
pub fn load_mobile_layout() -> rustudio_core::mobile_layout::MobileLayoutConfig {
    #[cfg(target_arch = "wasm32")]
    {
        if let Some(storage) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
            if let Ok(Some(raw)) = storage.get_item("rustudio_mobile_layout_v1") {
                let saved_version = serde_json::from_str::<serde_json::Value>(&raw)
                    .ok()
                    .and_then(|v| v.get("version")?.as_u64())
                    .unwrap_or(1) as u32;
                if let Ok(mut prev) = rustudio_core::mobile_layout::MobileLayoutConfig::decode_import(&raw) {
                    if prev.layout.migrate_saved(saved_version) {
                        save_mobile_layout(&prev.layout);
                    }
                    return prev.layout;
                }
            }
        }
        return rustudio_core::mobile_layout::MobileLayoutConfig::default_ergonomic();
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        rustudio_core::mobile_layout::MobileLayoutConfig::load_or_default()
    }
}

/// Detects whether the current browser is a touch phone/tablet (e.g. iPhone/iPad
/// Safari) or explicitly requested `?mobile=1` in the URL query string.
pub fn detect_mobile_browser() -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        if let Some(win) = web_sys::window() {
            if let Ok(search) = win.location().search() {
                for p in search.trim_start_matches('?').split('&') {
                    if p == "mobile=1" || p == "mobile=true" {
                        return true;
                    }
                    if p == "mobile=0" || p == "mobile=false" {
                        return false;
                    }
                }
            }
            if let Ok(fn_val) = js_sys::Reflect::get(&win, &"__rswIsMobile".into()) {
                if let Ok(func) = wasm_bindgen::JsCast::dyn_into::<js_sys::Function>(fn_val) {
                    if let Ok(v) = func.call0(&wasm_bindgen::JsValue::NULL) {
                        return v.as_bool().unwrap_or(false);
                    }
                }
            }
        }
    }
    false
}

/// What the on-screen Copy / Paste / Select all buttons ask the focused text
/// field to do on the next frame (Android has no Ctrl+C / Ctrl+V).
#[cfg(target_os = "android")]
#[derive(Clone, Debug, PartialEq, Eq)]
enum TextAction {
    Paste(String),
    Copy,
    SelectAll,
}

#[cfg(target_os = "android")]
static TEXT_ACTION: Mutex<Option<TextAction>> = Mutex::new(None);
/// The last text field that had keyboard focus, and when.
#[cfg(target_os = "android")]
static LAST_TEXT_FOCUS: Mutex<Option<(egui::Id, std::time::Instant)>> = Mutex::new(None);
/// How long the buttons stay after the field loses focus (tapping a button
/// takes focus away from the field first).
#[cfg(target_os = "android")]
const TEXT_BUTTONS_GRACE: std::time::Duration = std::time::Duration::from_secs(4);

/// Every `ctx.copy_text(..)` in the editor ends up here, so each Copy button
/// reaches the system clipboard without its own bridge call. Call once per
/// frame, after the UI was built.
pub fn forward_copies(ctx: &egui::Context) {
    #[cfg(target_os = "android")]
    {
        let copied: Vec<String> = ctx.output(|o| {
            o.commands
                .iter()
                .filter_map(|c| match c {
                    egui::OutputCommand::CopyText(t) => Some(t.clone()),
                    _ => None,
                })
                .collect()
        });
        if let Some(last) = copied.last() {
            clipboard_set(last);
        }
    }
    #[cfg(not(target_os = "android"))]
    let _ = ctx;
}

/// Before the frame: runs a queued Copy / Paste / Select all on the text
/// field the person was in.
pub fn apply_text_action(ctx: &egui::Context, raw: &mut egui::RawInput) {
    #[cfg(target_os = "android")]
    {
        let Some(action) = TEXT_ACTION.lock().ok().and_then(|mut g| g.take()) else { return };
        let target = LAST_TEXT_FOCUS.lock().ok().and_then(|g| *g).map(|(id, _)| id);
        let Some(id) = target else { return };
        ctx.memory_mut(|m| m.request_focus(id));
        match action {
            TextAction::Paste(text) => raw.events.push(egui::Event::Paste(text)),
            TextAction::Copy => raw.events.push(egui::Event::Copy),
            TextAction::SelectAll => raw.events.push(egui::Event::Key {
                key: egui::Key::A,
                physical_key: Some(egui::Key::A),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND,
            }),
        }
    }
    #[cfg(not(target_os = "android"))]
    let _ = (ctx, raw);
}

/// A small Select all / Copy / Paste strip at the top of the screen while a
/// text field is being edited. Call once per frame, after the UI was built.
pub fn text_edit_buttons(ctx: &egui::Context) {
    #[cfg(target_os = "android")]
    {
        let now = std::time::Instant::now();
        if ctx.egui_wants_keyboard_input() {
            if let (Some(id), Ok(mut g)) = (ctx.memory(|m| m.focused()), LAST_TEXT_FOCUS.lock()) {
                *g = Some((id, now));
            }
        }
        let show = LAST_TEXT_FOCUS.lock().ok().and_then(|g| *g).is_some_and(|(_, t)| now.duration_since(t) < TEXT_BUTTONS_GRACE);
        if !show {
            return;
        }
        let mut action = None;
        egui::Area::new(egui::Id::new("android_text_buttons"))
            .order(egui::Order::Tooltip)
            .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 6.0))
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        if ui.button("Select all").clicked() {
                            action = Some(TextAction::SelectAll);
                        }
                        if ui.button("Copy").clicked() {
                            action = Some(TextAction::Copy);
                        }
                        if ui.button("Paste").clicked() {
                            match clipboard_get() {
                                Some(text) => action = Some(TextAction::Paste(text)),
                                None => log::warn!("paste: the clipboard has no text (or this window lacks focus)"),
                            }
                        }
                    });
                });
            });
        if let Some(a) = action {
            if let Ok(mut g) = TEXT_ACTION.lock() {
                *g = Some(a);
            }
            // Keep the buttons up for another round of taps.
            if let Ok(mut g) = LAST_TEXT_FOCUS.lock() {
                if let Some((id, _)) = *g {
                    *g = Some((id, now));
                }
            }
            ctx.request_repaint();
        }
    }
    #[cfg(not(target_os = "android"))]
    let _ = ctx;
}
