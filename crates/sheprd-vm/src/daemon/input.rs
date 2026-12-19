//! What the user does in an app's tab, posted to the machine's view as if it
//! had happened there.

use super::screen::Screen;
use crate::protocol::{Button, Gesture, Input, Pointer};
use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType, NSResponder};
use objc2_core_foundation::{CFData, CGPoint};
use objc2_core_graphics::CGEvent;
use objc2_foundation::{NSProcessInfo, NSString};

fn now() -> f64 {
    NSProcessInfo::processInfo().systemUptime()
}

pub(super) fn post(screen: &Screen, input: &Input) {
    let view = &screen.view;
    match input {
        Input::Key {
            down,
            code,
            modifiers,
            characters,
            plain,
            repeat,
        } => {
            let kind = if *down {
                NSEventType::KeyDown
            } else {
                NSEventType::KeyUp
            };
            let Some(event) = key(screen, kind, *code, *modifiers, characters, plain, *repeat)
            else {
                return;
            };
            if *down {
                view.keyDown(&event);
            } else {
                view.keyUp(&event);
            }
        }
        Input::Modifiers { code, modifiers } => {
            if let Some(event) = key(
                screen,
                NSEventType::FlagsChanged,
                *code,
                *modifiers,
                "",
                "",
                false,
            ) {
                view.flagsChanged(&event);
            }
        }
        Input::Pointer {
            pointer,
            x,
            y,
            modifiers,
            clicks,
        } => self::pointer(screen, *pointer, (*x, *y), *modifiers, *clicks),
        Input::Gesture { gesture, event } => {
            let data = CFData::from_bytes(event);
            let Some(event) = CGEvent::from_data(None, Some(&data))
                .and_then(|event| NSEvent::eventWithCGEvent(&event))
            else {
                return;
            };
            // Each takes only its own kind of event.
            match (gesture, event.r#type()) {
                (Gesture::Scroll, NSEventType::ScrollWheel) => view.scrollWheel(&event),
                (Gesture::Magnify, NSEventType::Magnify) => view.magnifyWithEvent(&event),
                (Gesture::Rotate, NSEventType::Rotate) => view.rotateWithEvent(&event),
                (Gesture::SmartMagnify, NSEventType::SmartMagnify) => {
                    view.smartMagnifyWithEvent(&event);
                }
                _ => {}
            }
        }
        Input::Focus { focused } => {
            let responder: &NSResponder = view;
            screen
                .window
                .makeFirstResponder(focused.then_some(responder));
        }
    }
}

fn key(
    screen: &Screen,
    kind: NSEventType,
    code: u16,
    modifiers: usize,
    characters: &str,
    plain: &str,
    repeat: bool,
) -> Option<objc2::rc::Retained<NSEvent>> {
    NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
        kind,
        CGPoint::ZERO,
        NSEventModifierFlags(modifiers),
        now(),
        screen.window.windowNumber(),
        None,
        &NSString::from_str(characters),
        &NSString::from_str(plain),
        repeat,
        code,
    )
}

fn kind(pointer: Pointer) -> NSEventType {
    match pointer {
        Pointer::Moved => NSEventType::MouseMoved,
        Pointer::Down(Button::Left) => NSEventType::LeftMouseDown,
        Pointer::Down(Button::Right) => NSEventType::RightMouseDown,
        Pointer::Down(Button::Other) => NSEventType::OtherMouseDown,
        Pointer::Up(Button::Left) => NSEventType::LeftMouseUp,
        Pointer::Up(Button::Right) => NSEventType::RightMouseUp,
        Pointer::Up(Button::Other) => NSEventType::OtherMouseUp,
        Pointer::Dragged(Button::Left) => NSEventType::LeftMouseDragged,
        Pointer::Dragged(Button::Right) => NSEventType::RightMouseDragged,
        Pointer::Dragged(Button::Other) => NSEventType::OtherMouseDragged,
    }
}

fn pointer(screen: &Screen, pointer: Pointer, (x, y): (f64, f64), modifiers: usize, clicks: isize) {
    let view = &screen.view;
    let size = view.frame().size;
    let at = |fraction: f64, length: f64| {
        let fraction = if fraction.is_finite() { fraction } else { 0. };
        fraction.clamp(0., 1.) * length
    };
    let pressure = if matches!(pointer, Pointer::Down(_) | Pointer::Dragged(_)) {
        1.
    } else {
        0.
    };
    let Some(event) = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
        kind(pointer),
        // The view fills its window, so a place in one is the same in both.
        CGPoint::new(at(x, size.width), at(y, size.height)),
        NSEventModifierFlags(modifiers),
        now(),
        screen.window.windowNumber(),
        None,
        0,
        clicks,
        pressure,
    ) else {
        return;
    };
    match pointer {
        Pointer::Moved => view.mouseMoved(&event),
        Pointer::Down(Button::Left) => view.mouseDown(&event),
        Pointer::Down(Button::Right) => view.rightMouseDown(&event),
        Pointer::Down(Button::Other) => view.otherMouseDown(&event),
        Pointer::Up(Button::Left) => view.mouseUp(&event),
        Pointer::Up(Button::Right) => view.rightMouseUp(&event),
        Pointer::Up(Button::Other) => view.otherMouseUp(&event),
        Pointer::Dragged(Button::Left) => view.mouseDragged(&event),
        Pointer::Dragged(Button::Right) => view.rightMouseDragged(&event),
        Pointer::Dragged(Button::Other) => view.otherMouseDragged(&event),
    }
}
