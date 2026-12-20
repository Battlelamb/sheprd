//! What the user does in an app's tab, posted to the machine's view as if it
//! had happened there.

use super::screen::Screen;
use crate::protocol::{Button, Gesture, Input, Pointer};
use objc2::rc::Retained;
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
        Input::Gesture {
            gesture,
            x,
            y,
            event,
        } => {
            let data = CFData::from_bytes(event);
            let Some(event) = CGEvent::from_data(None, Some(&data))
                .and_then(|event| placed(&event, place(screen, (*x, *y))))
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
) -> Option<Retained<NSEvent>> {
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

/// Fractions of the guest's screen as a place in the view, which fills its
/// window, so it is the same in both.
fn place(screen: &Screen, (x, y): (f64, f64)) -> CGPoint {
    let size = screen.view.frame().size;
    let at = |fraction: f64, length: f64| {
        let fraction = if fraction.is_finite() { fraction } else { 0. };
        fraction.clamp(0., 1.) * length
    };
    CGPoint::new(at(x, size.width), at(y, size.height))
}

/// `event`, which has no window here, at `to` in the view. AppKit gives such
/// an event a place on the host's screen as its place in the window, so this
/// moves it by how far that is off. Core Graphics counts down from the top.
fn placed(event: &CGEvent, to: CGPoint) -> Option<Retained<NSEvent>> {
    let on_screen = CGEvent::location(Some(event));
    let now = NSEvent::eventWithCGEvent(event)?.locationInWindow();
    let moved = CGPoint::new(on_screen.x + to.x - now.x, on_screen.y - (to.y - now.y));
    CGEvent::set_location(Some(event), moved);
    NSEvent::eventWithCGEvent(event)
}

fn pointer(screen: &Screen, pointer: Pointer, at: (f64, f64), modifiers: usize, clicks: isize) {
    let view = &screen.view;
    let pressure = if matches!(pointer, Pointer::Down(_) | Pointer::Dragged(_)) {
        1.
    } else {
        0.
    };
    let Some(event) = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
        kind(pointer),
        place(screen, at),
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

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_core_graphics::{CGEventField, CGEventType};

    #[test]
    fn a_gesture_moves_from_the_apps_window_to_the_guests_screen() {
        let event = CGEvent::new(None);
        CGEvent::set_type(event.as_deref(), CGEventType::ScrollWheel);
        CGEvent::set_location(event.as_deref(), CGPoint::new(700., 300.));
        // Of a window in the app's process, as a live event's is.
        CGEvent::set_integer_value_field(
            event.as_deref(),
            CGEventField::MouseEventWindowUnderMousePointer,
            4384,
        );
        for to in [CGPoint::new(100., 200.), CGPoint::ZERO] {
            let placed = event.as_deref().and_then(|event| placed(event, to));
            let placed = placed.map(|event| (event.r#type(), event.locationInWindow()));
            assert_eq!(placed, Some((NSEventType::ScrollWheel, to)));
        }
    }
}
