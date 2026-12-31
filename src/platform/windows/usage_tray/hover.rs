//! Non-activating preview anchored to Explorer's notification icon.
use super::*;

pub(super) const WIDTH: i32 = 272;
pub(super) const HEIGHT: i32 = 178;

pub(super) fn countdown(reset: u64, now: u64) -> String {
    let seconds = reset.saturating_sub(now);
    match seconds {
        0 => "已到重置时间".into(),
        1..=59 => format!("还剩 {seconds} 秒"),
        60..=3599 => format!("还剩 {} 分", seconds / 60),
        3600..=86399 => format!("还剩 {} 小时 {} 分", seconds / 3600, seconds / 60 % 60),
        _ => format!("还剩 {} 天 {} 小时", seconds / 86400, seconds / 3600 % 24),
    }
}

fn window() -> HWND {
    UI.with(|ui| ui.borrow().as_ref().map_or(null_mut(), |ui| ui.hover))
}

pub(super) unsafe fn close() {
    let hwnd = window();
    if !hwnd.is_null() {
        unsafe {
            DestroyWindow(hwnd);
        }
    }
}

pub(super) unsafe fn redraw() {
    let hwnd = window();
    if !hwnd.is_null() {
        unsafe {
            details::present(hwnd, &current_state(), details::Surface::Hover);
        }
    }
}

fn position(anchor: RECT, work: RECT, dpi: u32, height: i32) -> RECT {
    let scale = |v: i32| (v * dpi as i32 + 48) / 96;
    let (w, h, pad, gap) = (scale(WIDTH), scale(height), scale(details::PAD), scale(8));
    let x = ((anchor.left + anchor.right - w) / 2)
        .min(work.right - gap - w)
        .max(work.left + gap);
    let above = anchor.top - gap - h;
    let y = if above >= work.top + gap {
        above
    } else {
        anchor.bottom + gap
    }
    .min(work.bottom - gap - h)
    .max(work.top + gap);
    RECT {
        left: x - pad,
        top: y - pad,
        right: x + w + pad,
        bottom: y + h + pad,
    }
}

pub(super) unsafe fn popup_bounds(owner: HWND, height: i32) -> Option<RECT> {
    unsafe {
        let id = NOTIFYICONIDENTIFIER {
            cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
            hWnd: owner,
            uID: 1,
            ..zeroed()
        };
        let mut anchor = RECT::default();
        let mut cursor = POINT::default();
        GetCursorPos(&mut cursor);
        // Explorer can return the overflow chevron instead of the actual icon.
        if Shell_NotifyIconGetRect(&id, &mut anchor) != 0 || PtInRect(&anchor, cursor) == 0 {
            anchor = RECT {
                left: cursor.x - 12,
                right: cursor.x + 12,
                top: cursor.y - 12,
                bottom: cursor.y + 12,
            };
        }
        let monitor = MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..zeroed()
        };
        if GetMonitorInfoW(monitor, &mut info) == 0 {
            return None;
        }
        let mut dpi = 0;
        let mut dy = 0;
        if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dy) != 0 {
            dpi = GetDpiForSystem();
        }
        Some(position(anchor, info.rcWork, dpi, height))
    }
}

pub(super) unsafe fn show(owner: HWND) {
    unsafe {
        if !window().is_null() {
            return;
        }
        let Some(r) = popup_bounds(owner, HEIGHT) else {
            return;
        };
        let class = wide("StartChatGPTQuotaHover");
        let instance = GetModuleHandleW(null());
        let wc = WNDCLASSW {
            hInstance: instance,
            lpszClassName: class.as_ptr(),
            lpfnWndProc: Some(proc),
            ..zeroed()
        };
        if RegisterClassW(&wc) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
            return;
        }
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_TOPMOST,
            class.as_ptr(),
            wide("Codex 剩余额度").as_ptr(),
            WS_POPUP,
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top,
            owner,
            null_mut(),
            instance,
            null(),
        );
        if hwnd.is_null() {
            return;
        }
        UI.with(|ui| ui.borrow_mut().as_mut().unwrap().hover = hwnd);
        if !details::present(hwnd, &current_state(), details::Surface::Hover) {
            close();
            // Let Explorer draw the text on machines without Direct2D.
            let mut data: NOTIFYICONDATAW = zeroed();
            data.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
            data.hWnd = owner;
            data.uID = 1;
            data.uFlags = NIF_SHOWTIP | NIF_TIP;
            for (dst, src) in data
                .szTip
                .iter_mut()
                .take(127)
                .zip(tooltip(&current_state()).encode_utf16())
            {
                *dst = src;
            }
            Shell_NotifyIconW(NIM_MODIFY, &data);
            return;
        }
        SetTimer(hwnd, 1, 1000, None);
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER => {
            unsafe {
                redraw();
            }
            0
        }
        WM_NCHITTEST => HTTRANSPARENT as isize,
        WM_DESTROY => {
            UI.with(|ui| {
                if let Some(ui) = ui.borrow_mut().as_mut() {
                    ui.hover = null_mut();
                }
            });
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, w, l) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn relative_reset_times() {
        assert_eq!(countdown(2, 3), "已到重置时间");
        assert_eq!(countdown(60, 1), "还剩 59 秒");
        assert_eq!(countdown(3600, 1), "还剩 59 分");
        assert_eq!(countdown(7560, 0), "还剩 2 小时 6 分");
        assert_eq!(countdown(489600, 0), "还剩 5 天 16 小时");
    }
    #[test]
    fn card_fits_above_or_below_icons_on_secondary_monitors() {
        let work = RECT {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1040,
        };
        for dpi in [96, 120, 144, 192] {
            let pad = details::PAD * dpi as i32 / 96;
            for (x, y) in [(-1920, 0), (-30, 1040), (-450, 600)] {
                let icon = RECT {
                    left: x,
                    top: y,
                    right: x + 30,
                    bottom: y + 32,
                };
                let r = position(icon, work, dpi, HEIGHT);
                assert!(r.left + pad >= work.left && r.right - pad <= work.right);
                assert!(r.top + pad >= work.top && r.bottom - pad <= work.bottom);
                assert!(r.bottom - pad <= icon.top || r.top + pad >= icon.bottom);
            }
        }
    }
}
