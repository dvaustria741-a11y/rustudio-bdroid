//! The Android app. `NativeActivity` loads `librustudio_android.so`
//! (crates/rustudio-android), whose `android_main` calls [`run`] with the
//! `AndroidApp` handle; `run` sets up folders, environment and logging and
//! then enters the same [`crate::run`] the desktop binary uses, which hands
//! the handle to eframe (`NativeOptions::android_app`, src/lib.rs).
//!
//! Not here yet: a file picker, the soft keyboard bridge, haptics, sensors
//! and the Turnip GPU driver swap (see docs/ANDROID.md).

mod assets;
pub mod jni;

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// android-activity's handle (the type eframe and winit use, through winit's
/// re-export so the versions cannot drift).
pub use winit::platform::android::activity::AndroidApp;

pub use rustudio_core::android_dirs::{cache_dir, config_dir, data_dir, files_dir, pictures_dir, resource_dir, state_dir};

static APP: OnceLock<AndroidApp> = OnceLock::new();

/// The running activity's handle, once [`run`] has it.
pub fn app() -> Option<&'static AndroidApp> {
    APP.get()
}

/// Sets what the desktop code and the `dirs` crate read; HOME is not set in
/// an Android process.
fn export_env() {
    let files = files_dir();
    let cache = cache_dir();
    let set = |k: &str, v: &Path| {
        // SAFETY: called once at the start of `run`, before any other thread
        // of ours exists.
        #[allow(unused_unsafe)]
        unsafe {
            std::env::set_var(k, v)
        };
    };
    set("HOME", &files);
    set("XDG_CONFIG_HOME", &config_dir());
    set("XDG_STATE_HOME", &state_dir());
    set("XDG_CACHE_HOME", &cache);
    set("XDG_DATA_HOME", &data_dir());
    set("TMPDIR", &cache.join("tmp"));
    let _ = std::fs::create_dir_all(cache.join("tmp"));
    // No update check, no startup dialog on a phone.
    #[allow(unused_unsafe)]
    unsafe {
        std::env::set_var("RUSTUDIO_NO_UPDATE_CHECK", "1");
        std::env::set_var("RUSTUDIO_NO_DIALOG", "1");
    }
}

/// `android_main`: the editor in this activity, until it is destroyed.
pub fn run(app: AndroidApp) {
    android_logger::init_once(android_logger::Config::default().with_tag("rustudio").with_max_level(log::LevelFilter::Info));
    log::info!("rustudio {} starting (Android API {})", env!("CARGO_PKG_VERSION"), AndroidApp::sdk_version());
    if APP.set(app.clone()).is_err() {
        log::error!("android_main ran twice in one process");
        return;
    }
    let files = app.internal_data_path().unwrap_or_else(|| PathBuf::from("/data/local/tmp/rustudio"));
    rustudio_core::android_dirs::init(files, app.external_data_path());
    export_env();
    if let Err(e) = assets::unpack(&app) {
        log::error!("assets: {e}");
    }
    // Android shows the bars again after a keyboard, a dialog or coming back
    // from another app, so the request is repeated.
    std::thread::spawn(|| loop {
        self::jni::apply_immersive();
        std::thread::sleep(std::time::Duration::from_millis(1500));
    });
    if let Err(e) = crate::run() {
        log::error!("rustudio: the editor's loop ended with an error: {e}");
        std::process::exit(2);
    }
}
