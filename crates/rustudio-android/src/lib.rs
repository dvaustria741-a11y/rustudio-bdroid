//! The Android app around the rustudio library. `NativeActivity` loads this
//! library; android-activity's glue (linked in through eframe's winit) runs
//! [`android_main`] on its own thread with the `AndroidApp` handle.
//! On every other target this crate is empty.

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(app: rustudio::android::AndroidApp) {
    rustudio::android::run(app);
}
