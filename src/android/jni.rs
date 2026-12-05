//! The Java side of the few device services the editor needs, through JNI
//! (the `jni` crate on the JavaVM android-activity registered): the system
//! clipboard, opening a link in the browser and hiding the system bars. Calls run on whichever
//! thread asks (attached if it wasn't); a Java exception comes back as an
//! `Err`, never as a crash.

use jni::objects::{JObject, JValue};
use jni::{jni_sig, jni_str, Env, JavaVM};

pub type Result<T> = std::result::Result<T, String>;

fn vm() -> Result<JavaVM> {
    // android-activity registers the VM with its own copy of the jni crate,
    // so register it here from the pointer AndroidApp carries.
    if let Ok(vm) = JavaVM::singleton() {
        return Ok(vm);
    }
    let app = super::app().ok_or("no AndroidApp yet")?;
    let ptr = app.vm_as_ptr();
    if ptr.is_null() {
        return Err("no JavaVM".into());
    }
    // SAFETY: the JavaVM NativeActivity was created in; it outlives the
    // process, and JavaVM::from_raw only stores the pointer.
    Ok(unsafe { JavaVM::from_raw(ptr.cast()) })
}

/// Runs `f` with this thread attached to the JVM; a pending Java exception
/// is caught and cleared, and becomes the error.
pub fn with_env<T>(f: impl FnOnce(&mut Env) -> jni::errors::Result<T>) -> Result<T> {
    vm()?
        .attach_current_thread(|env| {
            let r = f(env);
            if env.exception_check() {
                if let Err(e) = env.exception_catch() {
                    return Err(e);
                }
            }
            r
        })
        .map_err(|e: jni::errors::Error| match e {
            jni::errors::Error::CaughtJavaException { name, msg, .. } => format!("{name}: {msg}"),
            e => e.to_string(),
        })
}

/// Runs `f` with the Activity android-activity keeps alive for `AndroidApp`.
pub fn with_activity<T>(f: impl FnOnce(&mut Env, &JObject) -> jni::errors::Result<T>) -> Result<T> {
    let app = super::app().ok_or("no AndroidApp yet")?;
    let raw: jni::sys::jobject = app.activity_as_ptr().cast();
    if raw.is_null() {
        return Err("the Activity is gone".into());
    }
    with_env(|env| {
        // SAFETY: a valid global reference held by AndroidApp; Cast never
        // deletes it.
        let activity = unsafe { env.as_cast_raw::<JObject>(&raw)? };
        f(env, &activity)
    })
}

fn system_service<'l>(env: &mut Env<'l>, context: &JObject, name: &str) -> jni::errors::Result<JObject<'l>> {
    let name = env.new_string(name)?;
    env.call_method(context, jni_str!("getSystemService"), jni_sig!("(Ljava/lang/String;)Ljava/lang/Object;"), &[JValue::Object(&name)])?
        .l()
}

/// `startActivity(new Intent(ACTION_VIEW, Uri.parse(url)))` in a task of its
/// own: the default browser.
pub fn open_url(url: &str) -> Result<()> {
    with_activity(|env, activity| {
        let jurl = env.new_string(url)?;
        let uri = env
            .call_static_method(jni_str!("android/net/Uri"), jni_str!("parse"), jni_sig!("(Ljava/lang/String;)Landroid/net/Uri;"), &[JValue::Object(&jurl)])?
            .l()?;
        let action = env.new_string("android.intent.action.VIEW")?;
        let intent = env.new_object(
            jni_str!("android/content/Intent"),
            jni_sig!("(Ljava/lang/String;Landroid/net/Uri;)V"),
            &[JValue::Object(&action), JValue::Object(&uri)],
        )?;
        // FLAG_ACTIVITY_NEW_TASK
        env.call_method(&intent, jni_str!("addFlags"), jni_sig!("(I)Landroid/content/Intent;"), &[JValue::Int(0x1000_0000)])?;
        env.call_method(activity, jni_str!("startActivity"), jni_sig!("(Landroid/content/Intent;)V"), &[JValue::Object(&intent)])?;
        Ok(())
    })
}

fn write_clipboard(text: &str) -> Result<()> {
    with_activity(|env, activity| {
        let cm = system_service(env, activity, "clipboard")?;
        if cm.is_null() {
            return Err(jni::errors::Error::NullPtr("ClipboardManager"));
        }
        let label = env.new_string("rustudio")?;
        let jtext = env.new_string(text)?;
        let clip = env
            .call_static_method(
                jni_str!("android/content/ClipData"),
                jni_str!("newPlainText"),
                jni_sig!("(Ljava/lang/CharSequence;Ljava/lang/CharSequence;)Landroid/content/ClipData;"),
                &[JValue::Object(&label), JValue::Object(&jtext)],
            )?
            .l()?;
        env.call_method(&cm, jni_str!("setPrimaryClip"), jni_sig!("(Landroid/content/ClipData;)V"), &[JValue::Object(&clip)])?;
        Ok(())
    })
}

/// Puts `text` on the system clipboard. Tried here first; if the framework
/// wants a Looper thread, the Java main thread does it.
pub fn clipboard_set(text: &str) {
    match write_clipboard(text) {
        Ok(()) => return,
        Err(e) => log::warn!("clipboard: put failed here ({e}); asking the main thread"),
    }
    let Some(app) = super::app() else { return };
    let text = text.to_string();
    app.run_on_java_main_thread(Box::new(move || {
        if let Err(e) = write_clipboard(&text) {
            log::warn!("clipboard: put failed: {e}");
        }
    }));
}

/// The system clipboard's text now. `None`: no text, a failed read, or
/// (Android 10+) this window lacks the input focus.
pub fn clipboard_get() -> Option<String> {
    let r = with_activity(|env, activity| {
        let cm = system_service(env, activity, "clipboard")?;
        if cm.is_null() {
            return Ok(None);
        }
        let clip = env.call_method(&cm, jni_str!("getPrimaryClip"), jni_sig!("()Landroid/content/ClipData;"), &[])?.l()?;
        if clip.is_null() {
            return Ok(None);
        }
        let n = env.call_method(&clip, jni_str!("getItemCount"), jni_sig!("()I"), &[])?.i()?;
        if n <= 0 {
            return Ok(None);
        }
        let item = env
            .call_method(&clip, jni_str!("getItemAt"), jni_sig!("(I)Landroid/content/ClipData$Item;"), &[JValue::Int(0)])?
            .l()?;
        let cs = env
            .call_method(&item, jni_str!("coerceToText"), jni_sig!("(Landroid/content/Context;)Ljava/lang/CharSequence;"), &[JValue::Object(activity)])?
            .l()?;
        if cs.is_null() {
            return Ok(None);
        }
        let s = env.call_method(&cs, jni_str!("toString"), jni_sig!("()Ljava/lang/String;"), &[])?.l()?;
        let s = env.as_cast::<jni::objects::JString>(&s)?;
        let s = (*s).to_string();
        Ok((!s.is_empty()).then_some(s))
    });
    match r {
        Ok(v) => v,
        Err(e) => {
            log::warn!("clipboard: read failed: {e}");
            None
        }
    }
}

// View.SYSTEM_UI_FLAG_*: LAYOUT_STABLE | LAYOUT_HIDE_NAVIGATION |
// LAYOUT_FULLSCREEN | HIDE_NAVIGATION | FULLSCREEN | IMMERSIVE_STICKY.
const IMMERSIVE_FLAGS: i32 = 0x0100 | 0x0200 | 0x0400 | 0x0002 | 0x0004 | 0x1000;

/// Hides the status and navigation bars (sticky immersive): a swipe from the
/// screen edge shows them for a moment and they hide again. Must run on the
/// Java main thread; see [`apply_immersive`].
fn set_immersive() -> Result<()> {
    with_activity(|env, activity| {
        let window = env.call_method(activity, jni_str!("getWindow"), jni_sig!("()Landroid/view/Window;"), &[])?.l()?;
        let decor = env.call_method(&window, jni_str!("getDecorView"), jni_sig!("()Landroid/view/View;"), &[])?.l()?;
        let now = env.call_method(&decor, jni_str!("getSystemUiVisibility"), jni_sig!("()I"), &[])?.i()?;
        if now & IMMERSIVE_FLAGS != IMMERSIVE_FLAGS {
            env.call_method(&decor, jni_str!("setSystemUiVisibility"), jni_sig!("(I)V"), &[JValue::Int(IMMERSIVE_FLAGS)])?;
        }
        Ok(())
    })
}

/// Asks the Java main thread to hide the system bars. Safe to call often.
pub fn apply_immersive() {
    let Some(app) = super::app() else { return };
    app.run_on_java_main_thread(Box::new(|| {
        if let Err(e) = set_immersive() {
            log::warn!("immersive: {e}");
        }
    }));
}
