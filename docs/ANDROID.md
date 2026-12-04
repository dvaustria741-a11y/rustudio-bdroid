# Android

The APK is built by `.github/workflows/android.yml` with
[xbuild](https://github.com/rust-mobile/xbuild). Run it from the Actions tab
(profile and architecture are inputs) or by pushing to `android-support`.
The APK is the workflow's artifact.

Layout:

- `crates/rustudio-android`: the cdylib NativeActivity loads, plus
  `manifest.yaml` (the AndroidManifest).
- `src/android/`: sets the app folders, environment and logcat, unpacks
  `api-dump.json` from the APK, then calls the normal `run()`.
- `crates/rustudio-core/src/android_dirs.rs`: the app's folders for `paths.rs`.
- `crates/rfd-android`: stand-in for `rfd`, which has no Android backend.

Not done yet (taken from the TouseefX/rustudio-android fork when needed):
file picker (`src/android/storage.rs` there), soft keyboard bridge, haptics,
sensors, "Open with" intents, Turnip GPU driver swap.

Nothing here has been built or run on a device yet.
