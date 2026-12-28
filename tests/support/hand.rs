//! Operates the window without a person: finds things in it by what they are called and clicks, drags
//! and types like a person would.
#![allow(dead_code)]

use fast_image_print::app::{self, window::Main};
use i_slint_backend_testing::{ElementHandle, ElementQuery, TestingBackend, TestingBackendOptions};
use slint::platform::{Key, PointerEventButton, WindowEvent};
use slint::winit_030::WinitWindowAccessor;
use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::{ComponentHandle, LogicalPosition, LogicalSize, SharedString, Weak};
use std::collections::HashSet;
use std::fmt::Write as _;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, POINTL};
use windows::Win32::System::Com::IDataObject;
use windows::Win32::System::Ole::{DROPEFFECT_COPY, IDropTarget};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Shell::{BHID_DataObject, ILCreateFromPathW, SHCreateShellItemArrayFromIDLists};
use windows::Win32::UI::WindowsAndMessaging::GetPropW;
use windows::core::{HSTRING, Interface, w};

/// The window will not need a screen.
pub fn without_screen() {
    let how = TestingBackendOptions { threading: true, renderer_name: Some("software".into()), ..Default::default() };
    slint::platform::set_platform(Box::new(TestingBackend::new(how))).unwrap();
}

/// Does something with the window on its own thread and waits for the result.
pub fn ask<R: Send + 'static>(window: &Weak<Main>, f: impl FnOnce(Main) -> R + Send + 'static) -> R {
    let (tell, told) = channel();
    window.upgrade_in_event_loop(move |ui| tell.send(f(ui)).unwrap()).unwrap();
    told.recv().unwrap()
}

pub fn obey(command: &str, window: &Weak<Main>) -> String {
    let (verb, rest) = command.split_once(' ').unwrap_or((command, ""));
    let rest = rest.to_string();
    let number = |i: usize| rest.split(' ').nth(i).and_then(|n| n.parse::<f32>().ok()).unwrap_or(0.0);
    let pause = |ms| std::thread::sleep(Duration::from_millis(ms));
    match verb {
        "add" => ask(window, move |_| app::add(vec![rest.into()])),
        "output" => ask(window, move |_| app::print_to(rest.into())),
        "size" => {
            let size = LogicalSize::new(number(0), number(1));
            ask(window, move |ui| ui.window().set_size(size));
        }
        "wait" => pause(number(0) as u64),
        "until" => {
            let start = Instant::now();
            while !ask(window, {
                let rest = rest.clone();
                move |ui| tree(&ui).contains(&rest)
            }) {
                if start.elapsed() > Duration::from_secs(20) {
                    return format!("never: {rest}\n");
                }
                pause(20);
            }
            return format!("{rest}: after {} ms\n", start.elapsed().as_millis());
        }
        "tree" => return ask(window, |ui| tree(&ui)),
        "boxes" => return ask(window, |ui| boxes(&ui)),
        "click" | "hover" => {
            let click = verb == "click";
            let (tell, told) = channel();
            let wanted = rest.clone();
            ask(window, move |ui| match find(&ui, &wanted) {
                None => tell.send(false).unwrap(),
                Some(element) if click => {
                    let done = async move {
                        element.single_click(PointerEventButton::Left).await;
                        tell.send(true).unwrap();
                    };
                    slint::spawn_local(done).unwrap();
                }
                Some(element) => {
                    let (at, size) = (element.absolute_position(), element.size());
                    let position = LogicalPosition::new(at.x + size.width / 2.0, at.y + size.height / 2.0);
                    ui.window().dispatch_event(WindowEvent::PointerMoved { position });
                    tell.send(true).unwrap();
                }
            });
            if !told.recv().unwrap() {
                return format!("not there: {rest}\n");
            }
            pause(30);
        }
        // Only the mouse, over whatever is there.
        "move" => {
            let position = LogicalPosition::new(number(0), number(1));
            ask(window, move |ui| ui.window().dispatch_event(WindowEvent::PointerMoved { position }));
            pause(30);
        }
        // From one point to another, slowly enough to be seen.
        "drag" => {
            let (from, to) = ((number(0), number(1)), (number(2), number(3)));
            let at = move |t: f32| LogicalPosition::new(from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t);
            let button = PointerEventButton::Left;
            let send = |event: WindowEvent| ask(window, move |ui| ui.window().dispatch_event(event));
            send(WindowEvent::PointerMoved { position: at(0.0) });
            send(WindowEvent::PointerPressed { position: at(0.0), button });
            for i in 1..=20 {
                pause(10);
                send(WindowEvent::PointerMoved { position: at(i as f32 / 20.0) });
            }
            if !rest.ends_with("hold") {
                send(WindowEvent::PointerReleased { position: at(1.0), button });
            }
        }
        // Lets go what was dragged and held.
        "release" => {
            let position = LogicalPosition::new(number(0), number(1));
            ask(window, move |ui| ui.window().dispatch_event(WindowEvent::PointerReleased { position, button: PointerEventButton::Left }));
        }
        // With "ctrl" at the end, that key is held.
        "scroll" => {
            let (position, delta_y) = (LogicalPosition::new(number(0), number(1)), number(2));
            let held = rest.ends_with("ctrl").then(|| SharedString::from(Key::Control));
            ask(window, move |ui| {
                let window = ui.window();
                held.iter().for_each(|text| window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() }));
                window.dispatch_event(WindowEvent::PointerScrolled { position, delta_x: 0.0, delta_y });
                held.iter().for_each(|text| window.dispatch_event(WindowEvent::KeyReleased { text: text.clone() }));
            });
        }
        "key" | "type" => {
            let keys: Vec<SharedString> = if verb == "type" { rest.chars().map(Into::into).collect() } else { rest.split('+').map(key).collect() };
            ask(window, move |ui| {
                let (window, held) = (ui.window(), if keys.len() > 1 { keys[0].clone() } else { SharedString::new() });
                let combined = held == SharedString::from(Key::Control) || held == SharedString::from(Key::Shift);
                for text in &keys {
                    window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
                    if !combined {
                        window.dispatch_event(WindowEvent::KeyReleased { text: text.clone() });
                    }
                }
                if combined {
                    for text in keys.iter().rev() {
                        window.dispatch_event(WindowEvent::KeyReleased { text: text.clone() });
                    }
                }
            });
            pause(30);
        }
        "dark" => ask(window, move |ui| {
            let scheme = if rest == "on" { slint::language::ColorScheme::Dark } else { slint::language::ColorScheme::Light };
            ui.global::<app::window::Palette>().set_color_scheme(scheme);
        }),
        "shot" => {
            pause(60);
            let picture = ask(window, |ui| ui.window().take_snapshot().map_err(|e| e.to_string()));
            match picture {
                Ok(p) => image::save_buffer(&rest, p.as_bytes(), p.width(), p.height(), image::ExtendedColorType::Rgba8).unwrap(),
                Err(error) => return format!("no picture: {error}\n"),
            }
        }
        // Several files are separated by a bar.
        "drop" => {
            let files = rest.clone();
            return ask(window, move |ui| match drop_files(&ui, &files) {
                Ok(()) => String::new(),
                Err(error) => format!("not dropped: {error}\n"),
            });
        }
        "close" => ask(window, |ui| ui.window().dispatch_event(WindowEvent::CloseRequested)),
        "quit" => ask(window, |_| slint::quit_event_loop().unwrap()),
        "" => {}
        _ => return format!("unknown: {command}\n"),
    }
    String::new()
}

/// Lets files go over the real window, the way Windows does it for Explorer.
fn drop_files(ui: &Main, files: &str) -> windows::core::Result<()> {
    let window = ui.window().with_winit_window(|w| match w.window_handle().unwrap().as_raw() {
        RawWindowHandle::Win32(handle) => HWND(handle.hwnd.get() as _),
        _ => unreachable!(),
    });
    let files: Vec<_> = files.split('|').map(|f| unsafe { ILCreateFromPathW(&HSTRING::from(f)) }.cast_const()).collect();
    unsafe {
        // Where Windows notes down who takes what is dropped on a window.
        let target = GetPropW(window.expect("no real window"), w!("OleDropTargetInterface"));
        let target = IDropTarget::from_raw_borrowed(&target.0).expect("the window takes no files");
        let files: IDataObject = SHCreateShellItemArrayFromIDLists(&files)?.BindToHandler(None, &BHID_DataObject)?;
        let mut effect = DROPEFFECT_COPY;
        target.DragEnter(&files, MODIFIERKEYS_FLAGS(0), POINTL::default(), &mut effect)?;
        target.Drop(&files, MODIFIERKEYS_FLAGS(0), POINTL::default(), &mut effect)
    }
}

fn key(name: &str) -> SharedString {
    match name {
        "Tab" => Key::Tab.into(),
        "Enter" => Key::Return.into(),
        "Escape" => Key::Escape.into(),
        "Left" => Key::LeftArrow.into(),
        "Right" => Key::RightArrow.into(),
        "Up" => Key::UpArrow.into(),
        "Down" => Key::DownArrow.into(),
        "Home" => Key::Home.into(),
        "End" => Key::End.into(),
        "PageUp" => Key::PageUp.into(),
        "PageDown" => Key::PageDown.into(),
        "Delete" => Key::Delete.into(),
        "Backspace" => Key::Backspace.into(),
        "Control" => Key::Control.into(),
        "Shift" => Key::Shift.into(),
        "Space" => " ".into(),
        other => other.into(),
    }
}

/// The first element whose label begins with the text, or that is just called so.
fn find(ui: &Main, label: &str) -> Option<ElementHandle> {
    let named = |test: fn(&str, &str) -> bool| {
        let label = label.to_string();
        let test = move |e: &ElementHandle| e.accessible_role().is_some() && e.accessible_label().is_some_and(|l| test(&l, &label));
        ElementQuery::from_root(ui).match_descendants().match_predicate(test).find_first()
    };
    named(|l, wanted| l == wanted).or_else(|| named(|l, wanted| l.starts_with(wanted)))
}

/// Every element with its place.
fn boxes(ui: &Main) -> String {
    let mut text = String::new();
    for e in ElementQuery::from_root(ui).match_descendants().find_all() {
        let (at, size) = (e.absolute_position(), e.size());
        let name = e.id().or(e.type_name()).unwrap_or_default();
        let _ = writeln!(text, "{name} {:.0},{:.0} {:.0}x{:.0}", at.x, at.y, size.width, size.height);
    }
    text
}

/// Everything that has a role, with what can be known about it.
pub fn tree(ui: &Main) -> String {
    let mut text = String::new();
    for e in ElementQuery::from_root(ui).match_descendants().find_all() {
        let (Some(role), Some(label)) = (e.accessible_role(), e.accessible_label()) else { continue };
        let (at, size) = (e.absolute_position(), e.size());
        let _ = write!(text, "{role:?} \"{label}\" {:.0},{:.0} {:.0}x{:.0}", at.x, at.y, size.width, size.height);
        for (name, value) in [("=", e.accessible_value()), ("~", e.accessible_description())] {
            if let Some(value) = value.filter(|v| !v.is_empty()) {
                let _ = write!(text, " {name}{value}");
            }
        }
        if e.accessible_checked() == Some(true) || e.accessible_item_selected() == Some(true) {
            text += " on";
        }
        if e.accessible_enabled() == Some(false) {
            text += " off";
        }
        text.push('\n');
    }
    // Elements that the compiler has merged turn up several times.
    let mut seen = HashSet::new();
    text.lines().filter(|line| seen.insert(*line)).fold(String::new(), |all, line| all + line + "\n")
}
