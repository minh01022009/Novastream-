use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_HWHEEL,
    MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN,
    MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, MOUSEINPUT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};

use crate::capture::DisplayRect;
use crate::protocol::{InputAction, TouchInputPacket};

/// Inject touch/mouse events from iPhone onto the exact virtual desktop region of the streamed display.
pub fn inject_touch_input(pkt: &TouchInputPacket, display_rect: DisplayRect) {
    let x_clamped = pkt.x_norm.clamp(0.0, 1.0);
    let y_clamped = pkt.y_norm.clamp(0.0, 1.0);

    let target_px_x = display_rect.left as f32 + x_clamped * display_rect.width as f32;
    let target_px_y = display_rect.top as f32 + y_clamped * display_rect.height as f32;

    let (abs_x, abs_y) = pixel_to_virtual_desktop_abs(target_px_x, target_px_y);

    match pkt.action {
        InputAction::Move => {
            send_mouse(
                abs_x,
                abs_y,
                0,
                MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
            );
        }
        InputAction::LeftDown => {
            send_mouse(
                abs_x,
                abs_y,
                0,
                MOUSEEVENTF_MOVE
                    | MOUSEEVENTF_LEFTDOWN
                    | MOUSEEVENTF_ABSOLUTE
                    | MOUSEEVENTF_VIRTUALDESK,
            );
        }
        InputAction::LeftUp => {
            send_mouse(
                abs_x,
                abs_y,
                0,
                MOUSEEVENTF_MOVE
                    | MOUSEEVENTF_LEFTUP
                    | MOUSEEVENTF_ABSOLUTE
                    | MOUSEEVENTF_VIRTUALDESK,
            );
        }
        InputAction::RightClick => {
            send_mouse(
                abs_x,
                abs_y,
                0,
                MOUSEEVENTF_MOVE
                    | MOUSEEVENTF_RIGHTDOWN
                    | MOUSEEVENTF_ABSOLUTE
                    | MOUSEEVENTF_VIRTUALDESK,
            );
            send_mouse(
                abs_x,
                abs_y,
                0,
                MOUSEEVENTF_RIGHTUP | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
            );
        }
        InputAction::Scroll => {
            // Move cursor into target display first so wheel targets the right window
            send_mouse(
                abs_x,
                abs_y,
                0,
                MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
            );
            let dy = (pkt.delta_y * 120.0).round() as i32;
            if dy != 0 {
                send_mouse(0, 0, dy as u32, MOUSEEVENTF_WHEEL);
            }
            let dx = (pkt.delta_x * 120.0).round() as i32;
            if dx != 0 {
                send_mouse(0, 0, dx as u32, MOUSEEVENTF_HWHEEL);
            }
        }
    }
}

fn pixel_to_virtual_desktop_abs(px_x: f32, px_y: f32) -> (i32, i32) {
    unsafe {
        let v_left = GetSystemMetrics(SM_XVIRTUALSCREEN) as f32;
        let v_top = GetSystemMetrics(SM_YVIRTUALSCREEN) as f32;
        let v_width = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1) as f32;
        let v_height = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1) as f32;

        let nx = ((px_x - v_left) * 65535.0 / v_width).clamp(0.0, 65535.0);
        let ny = ((px_y - v_top) * 65535.0 / v_height).clamp(0.0, 65535.0);
        (nx.round() as i32, ny.round() as i32)
    }
}

fn send_mouse(
    dx: i32,
    dy: i32,
    mouse_data: u32,
    flags: windows::Win32::UI::Input::KeyboardAndMouse::MOUSE_EVENT_FLAGS,
) {
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: mouse_data,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    unsafe {
        let _ = SendInput(&[input], std::mem::size_of::<INPUT>() as i32);
    }
}
