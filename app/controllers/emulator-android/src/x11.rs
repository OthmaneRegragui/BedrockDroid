//! Linux/X11 window control for the Android Emulator.

use crate::error::EmulatorError;
use crate::gaming::GamingHotkey;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    AtomEnum, ChangeWindowAttributesAux, ClientMessageEvent, ConnectionExt, EventMask, GrabMode,
    ModMask, Window,
};
#[cfg(test)]
use x11rb::protocol::xtest;
use x11rb::rust_connection::RustConnection;

const WINDOW_WAIT: Duration = Duration::from_secs(20);
const POLL_INTERVAL: Duration = Duration::from_millis(300);

// Key event types for the test-only synthetic hotkey helper.
#[cfg(test)]
const KEY_PRESS: u8 = 2;
#[cfg(test)]
const KEY_RELEASE: u8 = 3;

// Keysyms for the gaming-mode shortcuts grabbed on the emulator window.
const KEYSYM_F11: u32 = 0xffbf;
const KEYSYM_ESCAPE: u32 = 0xff1b;
const HOTKEY_DEBOUNCE: Duration = Duration::from_millis(350);
/// Upper bound on how long the hotkey thread blocks on the X11 socket before
/// rechecking the `stop`/`escape` atomics. Keys wake it immediately.
#[cfg(target_os = "linux")]
const HOTKEY_CONTROL_TIMEOUT: rustix::event::Timespec = rustix::event::Timespec {
    tv_sec: 0,
    tv_nsec: 250_000_000,
};

/// The active pointer grab, along with the connection that owns it. The
/// grab is released when this connection is dropped, so it must be kept for
/// the whole gaming session.
static POINTER_CAPTURE: Mutex<Option<(u32, RustConnection)>> = Mutex::new(None);

/// Confine the pointer to the emulator window while gameplay is active.
///
/// `owner_events` is true so the emulator keeps receiving pointer input;
/// `confine_to` stops the cursor leaving the emulator window.
pub(crate) fn capture_pointer(pid: u32, capture: bool) -> Result<bool, EmulatorError> {
    if !capture {
        let mut guard = POINTER_CAPTURE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((_, conn)) = guard.take() {
            conn.ungrab_pointer(x11rb::CURRENT_TIME).map_err(|error| {
                EmulatorError::Window(format!("could not release the pointer: {error}"))
            })?;
            conn.flush().map_err(|error| {
                EmulatorError::Window(format!("could not release the pointer: {error}"))
            })?;
        }
        return Ok(false);
    }
    // Fast path: already captured for this PID.
    if POINTER_CAPTURE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .is_some_and(|(owner, _)| *owner == pid)
    {
        return Ok(true);
    }
    // The window search can take up to WINDOW_WAIT (20 s). Never hold the
    // global lock across it: the GUI thread calls capture_pointer(pid, false)
    // on exit, and blocking there would freeze the window.
    let (conn, screen_num) = connect()?;
    let window = find_window(&conn, screen_num, pid)?;
    let mut guard = POINTER_CAPTURE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    // Another thread may have won the race while we searched.
    if guard.as_ref().is_some_and(|(owner, _)| *owner == pid) {
        return Ok(true);
    }
    conn.grab_pointer(
        true,
        window,
        EventMask::NO_EVENT,
        GrabMode::ASYNC,
        GrabMode::ASYNC,
        window,
        x11rb::NONE,
        x11rb::CURRENT_TIME,
    )
    .map_err(|error| EmulatorError::Window(format!("could not capture the pointer: {error}")))?;
    conn.flush().map_err(|error| {
        EmulatorError::Window(format!("could not capture the pointer: {error}"))
    })?;
    // Replacing the old owner drops its connection and releases its grab.
    *guard = Some((pid, conn));
    Ok(true)
}

/// Ask the window manager to put the emulator window in fullscreen.
///
/// The Qt window resizes itself to the guest aspect ratio after the first
/// state change and silently drops `_NET_WM_STATE_FULLSCREEN`. The state is
/// therefore re-asserted until it stays applied for a few polling rounds;
/// the same message with `fullscreen = false` removes it.
pub(crate) fn set_fullscreen(pid: u32, fullscreen: bool) -> Result<bool, EmulatorError> {
    let (conn, screen_num) = connect()?;
    let window = find_window(&conn, screen_num, pid)?;
    let root = conn.setup().roots[screen_num].root;
    // Interning is two X11 round trips; hoist it out of the polling loop so
    // each 250 ms tick only reads/writes the property.
    let state = intern(&conn, b"_NET_WM_STATE")?;
    let fullscreen_atom = intern(&conn, b"_NET_WM_STATE_FULLSCREEN")?;
    let deadline = Instant::now() + Duration::from_secs(6);
    let mut stable = 0;
    loop {
        let applied = window_is_fullscreen(&conn, window, state, fullscreen_atom)?;
        if applied == fullscreen {
            stable += 1;
            if stable >= 4 {
                return Ok(true);
            }
        } else {
            stable = 0;
            send_fullscreen_state(&conn, root, window, state, fullscreen_atom, fullscreen)?;
        }
        if Instant::now() >= deadline {
            send_fullscreen_state(&conn, root, window, state, fullscreen_atom, fullscreen)?;
            return Ok(window_is_fullscreen(&conn, window, state, fullscreen_atom)? == fullscreen);
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

fn window_is_fullscreen(
    conn: &RustConnection,
    window: Window,
    state: u32,
    fullscreen_atom: u32,
) -> Result<bool, EmulatorError> {
    let reply = conn
        .get_property(false, window, state, AtomEnum::ATOM, 0, 1024)
        .map_err(|error| {
            EmulatorError::Window(format!("could not read the fullscreen state: {error}"))
        })?
        .reply()
        .map_err(|error| {
            EmulatorError::Window(format!("could not read the fullscreen state: {error}"))
        })?;
    Ok(reply
        .value32()
        .is_some_and(|mut values| values.any(|value| value == fullscreen_atom)))
}

fn send_fullscreen_state(
    conn: &RustConnection,
    root: Window,
    window: Window,
    state: u32,
    fullscreen_atom: u32,
    fullscreen: bool,
) -> Result<(), EmulatorError> {
    // EWMH action 1 adds the state, 0 removes it. Source indication 2 is an
    // external tool, so the window manager does not attribute it to the app.
    let action = u32::from(fullscreen);
    let event = ClientMessageEvent::new(32, window, state, [action, fullscreen_atom, 0, 2, 0]);
    conn.send_event(
        false,
        root,
        EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
        event,
    )
    .map_err(|error| {
        EmulatorError::Window(format!("could not change the fullscreen state: {error}"))
    })?;
    conn.flush().map_err(|error| {
        EmulatorError::Window(format!("could not flush the fullscreen state: {error}"))
    })
}

/// Re-assert fullscreen while the emulator settles after boot.
///
/// The keeper stops itself after 20 seconds (or when the watcher is dropped)
/// so it never fights a user who leaves fullscreen later.
pub(crate) fn spawn_fullscreen_keeper(
    pid: u32,
    stop: Arc<AtomicBool>,
) -> Result<std::thread::JoinHandle<()>, EmulatorError> {
    if stop.load(Ordering::SeqCst) {
        return Ok(std::thread::spawn(|| {}));
    }
    let (conn, screen_num) = connect()?;
    let window = find_window(&conn, screen_num, pid)?;
    let root = conn.setup().roots[screen_num].root;
    let state = intern(&conn, b"_NET_WM_STATE")?;
    let fullscreen_atom = intern(&conn, b"_NET_WM_STATE_FULLSCREEN")?;
    Ok(std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !stop.load(Ordering::SeqCst) && Instant::now() < deadline {
            if !window_is_fullscreen(&conn, window, state, fullscreen_atom).unwrap_or(false)
                && let Err(error) =
                    send_fullscreen_state(&conn, root, window, state, fullscreen_atom, true)
            {
                tracing::debug!(%error, "fullscreen keepalive stopped");
                break;
            }
            for _ in 0..4 {
                if stop.load(Ordering::SeqCst) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(250));
            }
        }
    }))
}

/// Grab the gaming hotkeys on the emulator window and watch for them in a
/// background thread. `start` is called when the emulator starts, so the
/// window may still be mapping; that wait happens inside the thread.
pub(crate) fn spawn_hotkey_watcher<F>(
    pid: u32,
    on_hotkey: F,
    stop: Arc<AtomicBool>,
    escape: Arc<AtomicBool>,
) -> Result<std::thread::JoinHandle<()>, EmulatorError>
where
    F: Fn(GamingHotkey) + Send + 'static,
{
    let (conn, screen_num) = connect()?;
    let window = find_window(&conn, screen_num, pid)?;
    let f11 = keysym_to_keycode(&conn, KEYSYM_F11)?;
    let esc = keysym_to_keycode(&conn, KEYSYM_ESCAPE)?;
    grab_hotkey(&conn, window, f11)?;
    conn.change_window_attributes(
        window,
        &ChangeWindowAttributesAux::new().event_mask(EventMask::KEY_PRESS),
    )
    .map_err(|error| EmulatorError::Window(format!("could not watch emulator keys: {error}")))?;
    conn.flush().map_err(|error| {
        EmulatorError::Window(format!("could not watch emulator keys: {error}"))
    })?;

    // x11rb's poll_for_event reads from the socket into an internal buffer.
    // Blocking on poll() alone would miss events already buffered, so drain
    // first, then sleep on the fd with a bounded control timeout.
    Ok(std::thread::spawn(move || {
        let mut escape_grabbed = false;
        let mut last_sent: [Option<Instant>; 2] = [None, None];
        'outer: while !stop.load(Ordering::SeqCst) {
            let want_escape = escape.load(Ordering::SeqCst);
            if want_escape != escape_grabbed {
                let result = if want_escape {
                    grab_hotkey(&conn, window, esc)
                } else {
                    conn.ungrab_key(esc, window, ModMask::ANY)
                        .map_err(|error| {
                            EmulatorError::Window(format!("could not ungrab Escape: {error}"))
                        })
                        .and_then(|_| {
                            conn.flush().map_err(|error| {
                                EmulatorError::Window(format!("could not ungrab Escape: {error}"))
                            })
                        })
                };
                match result {
                    Ok(()) => escape_grabbed = want_escape,
                    Err(error) => tracing::debug!(%error, "could not update the Escape grab"),
                }
            }

            // Drain every event that is buffered or ready now. This also
            // surfaces a closed connection as an error, which ends the loop.
            loop {
                match conn.poll_for_event() {
                    Ok(Some(Event::KeyPress(event))) => {
                        let index = if event.detail == f11 {
                            Some(0)
                        } else if escape_grabbed && event.detail == esc {
                            Some(1)
                        } else {
                            None
                        };
                        if let Some(index) = index
                            && last_sent[index].is_none_or(|at| at.elapsed() >= HOTKEY_DEBOUNCE)
                        {
                            last_sent[index] = Some(Instant::now());
                            let hotkey = if index == 0 {
                                GamingHotkey::Toggle
                            } else {
                                GamingHotkey::Exit
                            };
                            on_hotkey(hotkey);
                        }
                    }
                    Ok(Some(_)) => {} // uninteresting event: keep draining
                    Ok(None) => break,
                    Err(error) => {
                        tracing::debug!(%error, "hotkey event connection closed");
                        break 'outer;
                    }
                }
            }

            if stop.load(Ordering::SeqCst) {
                break;
            }
            #[cfg(target_os = "linux")]
            {
                // No 40 ms busy-poll: sleep until a key arrives or the control
                // timeout expires, then recheck stop/escape.
                let mut descriptor = [rustix::event::PollFd::new(
                    conn.stream(),
                    rustix::event::PollFlags::IN,
                )];
                let _ = rustix::event::poll(&mut descriptor, Some(&HOTKEY_CONTROL_TIMEOUT));
            }
            #[cfg(not(target_os = "linux"))]
            std::thread::sleep(Duration::from_millis(40));
        }
        let _ = conn.ungrab_key(f11, window, ModMask::ANY);
        if escape_grabbed {
            let _ = conn.ungrab_key(esc, window, ModMask::ANY);
        }
        let _ = conn.flush();
    }))
}

fn grab_hotkey(conn: &RustConnection, window: Window, keycode: u8) -> Result<(), EmulatorError> {
    conn.grab_key(
        false,
        window,
        // AnyModifier is required: NumLock/Lock bits would prevent an exact
        // zero-modifier grab from ever matching the user's key press.
        ModMask::ANY,
        keycode,
        GrabMode::ASYNC,
        GrabMode::ASYNC,
    )
    .map_err(|error| EmulatorError::Window(format!("could not grab a hotkey: {error}")))?;
    conn.flush()
        .map_err(|error| EmulatorError::Window(format!("could not grab a hotkey: {error}")))
}

fn keysym_to_keycode(conn: &RustConnection, keysym: u32) -> Result<u8, EmulatorError> {
    let setup = conn.setup();
    let count = setup.max_keycode - setup.min_keycode + 1;
    let reply = conn
        .get_keyboard_mapping(setup.min_keycode, count)
        .map_err(|error| {
            EmulatorError::Window(format!("could not read the keyboard mapping: {error}"))
        })?
        .reply()
        .map_err(|error| {
            EmulatorError::Window(format!("could not read the keyboard mapping: {error}"))
        })?;
    let per_keycode = usize::from(reply.keysyms_per_keycode.max(1));
    for (keycode, chunk) in
        (setup.min_keycode..=setup.max_keycode).zip(reply.keysyms.chunks(per_keycode))
    {
        if chunk.contains(&keysym) {
            return Ok(keycode);
        }
    }
    Err(EmulatorError::Window(format!(
        "no keycode is mapped to keysym 0x{keysym:x}"
    )))
}

#[cfg(test)]
fn send_key(conn: &RustConnection, keycode: u8, press: bool) -> Result<(), EmulatorError> {
    let type_ = if press { KEY_PRESS } else { KEY_RELEASE };
    xtest::fake_input(
        conn,
        type_,
        keycode,
        x11rb::CURRENT_TIME,
        x11rb::NONE,
        0,
        0,
        0,
    )
    .map_err(|error| EmulatorError::Window(format!("could not synthesize a key event: {error}")))?;
    Ok(())
}

fn connect() -> Result<(RustConnection, usize), EmulatorError> {
    x11rb::connect(None).map_err(|error| {
        EmulatorError::Window(format!(
            "could not connect to the X11 display; ensure DISPLAY is set: {error}"
        ))
    })
}

fn intern(conn: &RustConnection, name: &[u8]) -> Result<u32, EmulatorError> {
    conn.intern_atom(false, name)
        .map_err(|error| {
            EmulatorError::Window(format!(
                "could not intern `{}`: {error}",
                String::from_utf8_lossy(name)
            ))
        })?
        .reply()
        .map_err(|error| {
            EmulatorError::Window(format!(
                "could not intern `{}`: {error}",
                String::from_utf8_lossy(name)
            ))
        })
        .map(|reply| reply.atom)
}

fn find_window(
    conn: &RustConnection,
    screen_num: usize,
    pid: u32,
) -> Result<Window, EmulatorError> {
    let root = conn.setup().roots[screen_num].root;
    let pid_atom = intern(conn, b"_NET_WM_PID")?;
    let family = process_family(pid);
    let deadline = Instant::now() + WINDOW_WAIT;
    loop {
        let mut candidates = Vec::new();
        collect_windows(conn, root, pid_atom, &family, &mut candidates)?;
        if let Some(window) = prefer_titled(conn, &candidates) {
            return Ok(window);
        }
        if Instant::now() >= deadline {
            return Err(EmulatorError::Window(format!(
                "no emulator window appeared for process {pid} within {}s",
                WINDOW_WAIT.as_secs()
            )));
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}

fn collect_windows(
    conn: &RustConnection,
    parent: Window,
    pid_atom: u32,
    family: &[u32],
    found: &mut Vec<Window>,
) -> Result<(), EmulatorError> {
    let tree = match conn.query_tree(parent) {
        Ok(cookie) => match cookie.reply() {
            Ok(tree) => tree,
            Err(_) => return Ok(()),
        },
        Err(error) => {
            return Err(EmulatorError::Window(format!(
                "could not enumerate X11 windows: {error}"
            )));
        }
    };
    // Send every property request before waiting on replies. Waiting on each
    // cookie immediately makes one X11 round trip per window (~N × RTT per
    // pass over the whole tree); pipelining collapses that to roughly one.
    let mut cookies = Vec::with_capacity(tree.children.len());
    for &child in &tree.children {
        cookies.push(conn.get_property(false, child, pid_atom, AtomEnum::CARDINAL, 0, 1));
    }
    for (&child, cookie) in tree.children.iter().zip(cookies) {
        let property = cookie.ok().and_then(|cookie| cookie.reply().ok());
        if property
            .as_ref()
            .and_then(x11rb::protocol::xproto::GetPropertyReply::value32)
            .and_then(|mut values| values.next())
            .is_some_and(|window_pid| family.contains(&window_pid))
        {
            found.push(child);
        }
    }
    for &child in &tree.children {
        collect_windows(conn, child, pid_atom, family, found)?;
    }
    Ok(())
}

fn prefer_titled(conn: &RustConnection, candidates: &[Window]) -> Option<Window> {
    let mut fallback = None;
    for &window in candidates {
        let title = window_title(conn, window);
        if title
            .as_deref()
            .is_some_and(|title| title.starts_with("Android Emulator"))
        {
            return Some(window);
        }
        fallback.get_or_insert(window);
    }
    fallback
}

fn window_title(conn: &RustConnection, window: Window) -> Option<String> {
    let reply = conn
        .get_property(false, window, AtomEnum::WM_NAME, AtomEnum::STRING, 0, 1024)
        .ok()?
        .reply()
        .ok()?;
    String::from_utf8(reply.value).ok()
}

/// qemu may be a child of the launcher rather than the exact spawned pid.
/// `/proc/<pid>/task/<pid>/children` gives the process family without
/// depending on an external `pgrep` or window-title convention.
fn process_family(root: u32) -> Vec<u32> {
    let mut pids = vec![root];
    let mut index = 0;
    while index < pids.len() {
        let pid = pids[index];
        index += 1;
        let path = format!("/proc/{pid}/task/{pid}/children");
        let Ok(text) = std::fs::read_to_string(path) else {
            continue;
        };
        for child in text
            .split_whitespace()
            .filter_map(|value| value.parse::<u32>().ok())
        {
            if !pids.contains(&child) {
                pids.push(child);
            }
        }
    }
    pids
}

/// Test helper: synthesize a key press/release by keysym on the active X
/// display. Used by the ignored end-to-end gaming-mode test.
#[cfg(test)]
pub(crate) fn press_test_key(keysym: u32) -> Result<(), EmulatorError> {
    let (conn, _) = connect()?;
    let keycode = keysym_to_keycode(&conn, keysym)?;
    send_key(&conn, keycode, true)?;
    std::thread::sleep(Duration::from_millis(60));
    send_key(&conn, keycode, false)?;
    conn.flush()
        .map_err(|error| EmulatorError::Window(format!("could not flush the key event: {error}")))
}

/// Test helper: give the emulator window the input focus so the synthetic
/// hotkeys used by the ignored end-to-end test reach it.
#[cfg(test)]
pub(crate) fn focus_test_window(pid: u32) -> Result<(), EmulatorError> {
    let (conn, screen) = connect()?;
    let window = find_window(&conn, screen, pid)?;
    conn.set_input_focus(
        x11rb::protocol::xproto::InputFocus::PARENT,
        window,
        x11rb::CURRENT_TIME,
    )
    .map_err(|error| EmulatorError::Window(format!("could not focus the window: {error}")))?;
    conn.flush()
        .map_err(|error| EmulatorError::Window(format!("could not focus the window: {error}")))
}
