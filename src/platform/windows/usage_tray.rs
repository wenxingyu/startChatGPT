//! Native notification-area quota icon, owned and positioned by Windows Explorer.
use crate::{config::ProxySetting, usage};
use std::{
    cell::RefCell,
    mem::{size_of, zeroed},
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    sync::{Arc, Mutex, mpsc::Sender},
    thread,
    time::{SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::{LibraryLoader::*, Time::*},
    UI::{HiDpi::*, Shell::*, WindowsAndMessaging::*},
};

mod details;
mod hover;
mod menu;

const CALLBACK: u32 = WM_APP + 20;
const USAGE_UPDATED: u32 = WM_APP + 21;
const APP_EXITED: u32 = WM_APP + 22;
const EXIT_RECHECK_TIMER: usize = 2;
struct Ui {
    state: Arc<Mutex<usage::State>>,
    action: Sender<usage::Action>,
    added: bool,
    restart: u32,
    last_render: Option<RenderKey>,
    app: Option<PathBuf>,
    watching_app: bool,
    details: HWND,
    hover: HWND,
}

#[derive(Clone, Eq, PartialEq)]
struct RenderKey {
    tooltip: String,
    size: i32,
}
thread_local! { static UI: RefCell<Option<Ui>> = const { RefCell::new(None) }; }
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

pub(super) fn run(app: &Path, proxy: ProxySetting, exit_with_app: bool) -> Result<(), String> {
    unsafe {
        let class = wide("StartChatGPTQuotaTray");
        if !FindWindowW(class.as_ptr(), null()).is_null() {
            return Ok(());
        }
        let instance = GetModuleHandleW(null());
        let wc = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: class.as_ptr(),
            ..zeroed()
        };
        if RegisterClassW(&wc) == 0 {
            return Err("无法注册托盘窗口".into());
        }
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class.as_ptr(),
            wide("Codex 额度托盘").as_ptr(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        let state = Arc::new(Mutex::new(usage::State::default()));
        let mut action = None;
        let mut worker = None;
        let mut success = false;
        if !hwnd.is_null() {
            let (worker_action, worker_handle) = super::start_usage(
                app.to_owned(),
                proxy,
                state.clone(),
                Some((hwnd as usize, USAGE_UPDATED)),
            );
            UI.with(|ui| {
                *ui.borrow_mut() = Some(Ui {
                    state,
                    action: worker_action.clone(),
                    added: false,
                    restart: RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()),
                    last_render: None,
                    app: exit_with_app.then(|| app.to_owned()),
                    watching_app: false,
                    details: null_mut(),
                    hover: null_mut(),
                })
            });
            action = Some(worker_action);
            worker = Some(worker_handle);
            success = update(hwnd);
            if success {
                if !arm_app_watch(hwnd) {
                    DestroyWindow(hwnd);
                }
                let mut msg: MSG = zeroed();
                while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            } else {
                DestroyWindow(hwnd);
            }
        }
        if let Some(action) = action {
            let _ = action.send(usage::Action::Stop);
        }
        if let Some(worker) = worker {
            let _ = worker.join();
        }
        UI.with(|ui| *ui.borrow_mut() = None);
        if success {
            Ok(())
        } else {
            Err("无法添加 Codex 系统托盘图标".into())
        }
    }
}

fn arm_app_watch(hwnd: HWND) -> bool {
    enum WatchSetup {
        NotRequired,
        AppMissing,
        Armed(super::process::ProcessWait),
    }

    let setup = UI.with(|ui| {
        let mut ui = ui.borrow_mut();
        let Some(ui) = ui.as_mut() else {
            return WatchSetup::AppMissing;
        };
        let Some(app) = ui.app.as_ref() else {
            return WatchSetup::NotRequired;
        };
        if ui.watching_app {
            return WatchSetup::NotRequired;
        }
        let Some(wait) = super::process::process_wait_for(app) else {
            return WatchSetup::AppMissing;
        };
        ui.watching_app = true;
        WatchSetup::Armed(wait)
    });

    let wait = match setup {
        WatchSetup::NotRequired => return true,
        WatchSetup::AppMissing => return false,
        WatchSetup::Armed(wait) => wait,
    };
    let window = hwnd as usize;
    thread::spawn(move || {
        wait.wait();
        unsafe {
            PostMessageW(window as HWND, APP_EXITED, 0, 0);
        }
    });
    true
}

fn icon_text(state: &usage::State) -> String {
    state.windows[0]
        .as_ref()
        .map(|w| format!("{:.0}", w.remaining))
        .unwrap_or("--".into())
}

unsafe fn icon_size(hwnd: HWND) -> i32 {
    unsafe {
        // The hidden owner window may be on another monitor. Query the actual
        // notification icon first, then the taskbar while the icon is being added.
        let id = NOTIFYICONIDENTIFIER {
            cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
            hWnd: hwnd,
            uID: 1,
            ..zeroed()
        };
        let mut rect: RECT = zeroed();
        let mut dpi = 0;
        if Shell_NotifyIconGetRect(&id, &mut rect) == 0 {
            let monitor = MonitorFromRect(&rect, MONITOR_DEFAULTTONEAREST);
            let mut dpi_y = 0;
            if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y) != 0 {
                dpi = 0;
            }
        }
        if dpi == 0 {
            let taskbar = FindWindowW(wide("Shell_TrayWnd").as_ptr(), null());
            dpi = GetDpiForWindow(taskbar);
        }
        if dpi == 0 {
            dpi = GetDpiForSystem();
        }
        GetSystemMetricsForDpi(SM_CXSMICON, dpi.max(96)).max(16)
    }
}

unsafe fn numeral_bounds(dc: HDC, value: &str) -> Option<RECT> {
    unsafe {
        let one = FIXED { fract: 0, value: 1 };
        let matrix = MAT2 {
            eM11: one,
            eM12: zeroed(),
            eM21: zeroed(),
            eM22: one,
        };
        let mut metrics: TEXTMETRICW = zeroed();
        if GetTextMetricsW(dc, &mut metrics) == 0 {
            return None;
        }
        let mut bounds = RECT {
            left: i32::MAX,
            top: i32::MAX,
            right: i32::MIN,
            bottom: i32::MIN,
        };
        let mut pen = 0;
        for ch in value.encode_utf16() {
            let mut glyph: GLYPHMETRICS = zeroed();
            if GetGlyphOutlineW(
                dc,
                ch as u32,
                GGO_METRICS,
                &mut glyph,
                0,
                null_mut(),
                &matrix,
            ) == GDI_ERROR as u32
            {
                return None;
            }
            let left = pen + glyph.gmptGlyphOrigin.x;
            let top = metrics.tmAscent - glyph.gmptGlyphOrigin.y;
            bounds.left = bounds.left.min(left);
            bounds.top = bounds.top.min(top);
            bounds.right = bounds.right.max(left + glyph.gmBlackBoxX as i32);
            bounds.bottom = bounds.bottom.max(top + glyph.gmBlackBoxY as i32);
            pen += glyph.gmCellIncX as i32;
        }
        Some(bounds)
    }
}

unsafe fn make_icon(state: &usage::State, size: i32) -> HICON {
    unsafe {
        let mut info: BITMAPINFO = zeroed();
        info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = size;
        info.bmiHeader.biHeight = -size;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            return null_mut();
        }
        let mut bits = null_mut();
        let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if bitmap.is_null() {
            DeleteDC(dc);
            return null_mut();
        }
        let old = SelectObject(dc, bitmap);
        let pixels = std::slice::from_raw_parts_mut(bits as *mut u32, (size * size) as usize);
        pixels.fill(0);
        let remaining = state.windows[0].as_ref().map(|w| w.remaining);
        let color = if state.stale() {
            0x00afa39a
        } else if remaining.is_some_and(|v| v <= 10.0) {
            0x007e75ff
        } else if remaining.is_some_and(|v| v <= 25.0) {
            0x005ec3f6
        } else {
            0x00aadc66
        };
        let value = icon_text(state);
        // Keep the same font-size ceiling for every value. Narrow glyphs such as
        // "1" otherwise grow much larger than wider two-digit values like "80".
        // Three digits use a condensed face so "100" can share this ceiling.
        let encoded = wide(&value);
        let mut font_size = (size - 1).max(5);
        let (font, old_font, ink) = loop {
            let font = CreateFontW(
                -font_size,
                if value.len() > 2 {
                    (font_size / 3).max(3)
                } else {
                    0
                },
                0,
                0,
                700,
                0,
                0,
                0,
                DEFAULT_CHARSET as u32,
                0,
                0,
                ANTIALIASED_QUALITY as u32,
                0,
                wide("Bahnschrift").as_ptr(),
            );
            let old_font = SelectObject(dc, font);
            let ink = numeral_bounds(dc, &value);
            if ink
                .as_ref()
                .is_some_and(|r| r.right - r.left <= size - 2 && r.bottom - r.top <= size - 3)
                || font_size <= 5
            {
                break (
                    font,
                    old_font,
                    ink.unwrap_or(RECT {
                        left: 0,
                        top: 0,
                        right: size,
                        bottom: size,
                    }),
                );
            }
            SelectObject(dc, old_font);
            DeleteObject(font);
            font_size -= 1;
        };
        SetBkMode(dc, TRANSPARENT as i32);
        // Render white onto black to get grayscale glyph coverage. GDI text
        // output does not populate the DIB's alpha channel itself.
        SetTextColor(dc, 0x00ff_ffff);
        // Center visible ink rather than the font's line box and unused descender space.
        TextOutW(
            dc,
            (size - (ink.right - ink.left)) / 2 - ink.left,
            (size - (ink.bottom - ink.top)) / 2 - ink.top,
            encoded.as_ptr(),
            (encoded.len() - 1) as i32,
        );
        GdiFlush();
        for pixel in pixels {
            let alpha = *pixel & 0xff;
            let red = (color & 0xff) * alpha / 255;
            let green = ((color >> 8) & 0xff) * alpha / 255;
            let blue = ((color >> 16) & 0xff) * alpha / 255;
            *pixel = (alpha << 24) | (red << 16) | (green << 8) | blue;
        }
        SelectObject(dc, old_font);
        DeleteObject(font);
        SelectObject(dc, old);
        let mask_bytes = vec![0u8; ((size + 15) / 16 * 2 * size) as usize];
        let mask = CreateBitmap(size, size, 1, 1, mask_bytes.as_ptr().cast());
        let icon = if mask.is_null() {
            null_mut()
        } else {
            CreateIconIndirect(&ICONINFO {
                fIcon: 1,
                xHotspot: 0,
                yHotspot: 0,
                hbmMask: mask,
                hbmColor: bitmap,
            })
        };
        DeleteObject(mask);
        DeleteObject(bitmap);
        DeleteDC(dc);
        icon
    }
}

fn local_time(seconds: u64) -> Option<String> {
    // FILETIME counts 100 ns intervals since 1601, resetsAt counts seconds since 1970.
    let ticks = seconds
        .checked_add(11_644_473_600)?
        .checked_mul(10_000_000)?;
    let file_time = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    unsafe {
        if FileTimeToSystemTime(&file_time, &mut utc) == 0
            || SystemTimeToTzSpecificLocalTime(null(), &utc, &mut local) == 0
        {
            return None;
        }
    }
    Some(format!(
        "{:02}/{:02} {:02}:{:02}",
        local.wMonth, local.wDay, local.wHour, local.wMinute
    ))
}

fn tooltip(state: &usage::State) -> String {
    let mut tip = String::from("Codex 剩余额度");
    if state.stale() {
        tip.push_str(if state.error.is_some() {
            "（刷新失败）"
        } else if state.updated.is_some() {
            "（数据已过期）"
        } else {
            "（正在连接…）"
        });
    }
    for window in state.windows.iter().flatten() {
        // Match the digit and space in "5 小时". A full-width space fills the second Han cell.
        let period = match window.minutes {
            10080 => "7 天　".to_owned(),
            _ => window.period(),
        };
        // The Windows Chinese UI font renders U+2007 as a regular space.
        let percent = format!("{:3.0}", window.remaining).replace(' ', "  ");
        tip.push_str(&format!("\n{period}　{percent}%"));
        if let Some(reset) = window.resets_at.and_then(local_time) {
            tip.push_str(&format!("　{reset} 重置"));
        }
    }
    tip
}

fn current_state() -> usage::State {
    UI.with(|ui| ui.borrow().as_ref().unwrap().state.lock().unwrap().clone())
}

unsafe fn update(hwnd: HWND) -> bool {
    unsafe {
        let state = current_state();
        let size = icon_size(hwnd);
        let key = RenderKey {
            tooltip: tooltip(&state),
            size,
        };
        let unchanged = UI.with(|ui| {
            let ui = ui.borrow();
            let ui = ui.as_ref().unwrap();
            ui.added && ui.last_render.as_ref() == Some(&key)
        });
        if unchanged {
            return true;
        }
        let icon = make_icon(&state, size);
        if icon.is_null() {
            return false;
        }
        let mut data: NOTIFYICONDATAW = zeroed();
        data.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        data.hWnd = hwnd;
        data.uID = 1;
        data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        data.uCallbackMessage = CALLBACK;
        data.hIcon = icon;
        for (dst, src) in data
            .szTip
            .iter_mut()
            .take(127)
            .zip(key.tooltip.encode_utf16())
        {
            *dst = src;
        }
        let added = UI.with(|ui| ui.borrow().as_ref().unwrap().added);
        let ok = Shell_NotifyIconW(if added { NIM_MODIFY } else { NIM_ADD }, &data) != 0;
        if ok && !added {
            // Keep szTip for accessibility and legacy Explorer. Version 4 replaces
            // the standard tooltip with NIN_POPUPOPEN / NIN_POPUPCLOSE callbacks.
            data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            Shell_NotifyIconW(NIM_SETVERSION, &data);
        }
        UI.with(|ui| {
            let mut ui = ui.borrow_mut();
            let ui = ui.as_mut().unwrap();
            ui.added = ok;
            if ok {
                ui.last_render = Some(key);
            }
        });
        DestroyIcon(icon);
        if ok {
            // Icon creation loads comparatively large font/GDI pages. The tray
            // is idle almost all the time, so return those pages to Windows.
            super::memory::current_process();
        }
        ok
    }
}

fn refresh() {
    UI.with(|ui| {
        if let Some(ui) = ui.borrow().as_ref() {
            let _ = ui.action.send(usage::Action::Refresh);
        }
    });
}

fn last_update(state: &usage::State) -> String {
    match state.updated {
        Some(t) => {
            let elapsed = t.elapsed();
            SystemTime::now()
                .checked_sub(elapsed)
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .and_then(|time| local_time(time.as_secs()))
                .unwrap_or_else(|| format!("{} 秒前", elapsed.as_secs()))
        }
        None if state.error.is_some() => "暂无".into(),
        None => "正在连接…".into(),
    }
}

fn menu_status(state: &usage::State) -> Vec<String> {
    let mut lines = vec![format!("上次成功更新：{}", last_update(state))];
    if let Some(error) = &state.error {
        lines.push(format!("刷新失败：{}", error.replace('&', "&&")));
    }
    lines
}

// Keep Explorer's native menu available if the layered renderer is unavailable.
unsafe fn native_menu(owner: HWND) {
    unsafe {
        let menu = CreatePopupMenu();
        for line in menu_status(&current_state()) {
            AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, wide(&line).as_ptr());
        }
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        AppendMenuW(menu, MF_STRING, 1, wide("立即刷新").as_ptr());
        AppendMenuW(menu, MF_STRING, 3, wide("退出额度显示").as_ptr());
        let mut point: POINT = zeroed();
        GetCursorPos(&mut point);
        SetForegroundWindow(owner);
        let choice = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            point.x,
            point.y,
            0,
            owner,
            null(),
        );
        DestroyMenu(menu);
        match choice {
            1 => refresh(),
            3 => {
                DestroyWindow(owner);
            }
            _ => {}
        }
        PostMessageW(owner, WM_NULL, 0, 0);
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        let restart = UI.with(|ui| ui.borrow().as_ref().map(|ui| ui.restart));
        if restart == Some(message) && message != 0 {
            hover::close();
            menu::close();
            UI.with(|ui| {
                let mut ui = ui.borrow_mut();
                let ui = ui.as_mut().unwrap();
                ui.added = false;
                ui.last_render = None;
            });
            update(hwnd);
            return 0;
        }
        match message {
            USAGE_UPDATED => {
                details::redraw();
                hover::redraw();
                update(hwnd);
                0
            }
            APP_EXITED => {
                UI.with(|ui| {
                    if let Some(ui) = ui.borrow_mut().as_mut() {
                        ui.watching_app = false;
                    }
                });
                // Give an app update or automatic restart a brief opportunity
                // to replace the process before closing the tray.
                SetTimer(hwnd, EXIT_RECHECK_TIMER, 1500, None);
                0
            }
            WM_TIMER => {
                if w == EXIT_RECHECK_TIMER {
                    KillTimer(hwnd, EXIT_RECHECK_TIMER);
                    if !arm_app_watch(hwnd) {
                        DestroyWindow(hwnd);
                    }
                }
                0
            }
            WM_DPICHANGED | WM_DISPLAYCHANGE | WM_SETTINGCHANGE => {
                hover::close();
                menu::close();
                update(hwnd);
                0
            }
            CALLBACK => {
                // Version 4 packs the icon ID in the high word of lParam.
                let event = l as u32 & 0xffff;
                let legacy = l as u32 >> 16 == 0;
                if matches!(
                    event,
                    NIN_POPUPCLOSE
                        | WM_LBUTTONDOWN
                        | WM_LBUTTONUP
                        | WM_RBUTTONDOWN
                        | WM_RBUTTONUP
                        | WM_CONTEXTMENU
                        | NIN_SELECT
                ) || event == (NIN_SELECT | NINF_KEY)
                {
                    hover::close();
                }
                match event {
                    NIN_POPUPOPEN if !menu::is_open() => hover::show(hwnd),
                    WM_LBUTTONUP => details::show(hwnd),
                    // NIN_KEYSELECT is NIN_SELECT | NINF_KEY.
                    e if e == (NIN_SELECT | NINF_KEY) => details::show(hwnd),
                    NIN_SELECT
                        if UI.with(|ui| {
                            ui.borrow().as_ref().is_some_and(|ui| ui.details.is_null())
                        }) =>
                    {
                        details::show(hwnd)
                    }
                    e if e == WM_CONTEXTMENU || (legacy && e == WM_RBUTTONUP) => {
                        menu::open(hwnd);
                    }
                    _ => {}
                }
                0
            }
            WM_DESTROY => {
                hover::close();
                let mut data: NOTIFYICONDATAW = zeroed();
                data.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
                data.hWnd = hwnd;
                data.uID = 1;
                Shell_NotifyIconW(NIM_DELETE, &data);
                KillTimer(hwnd, EXIT_RECHECK_TIMER);
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, message, w, l),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_refresh_sends_one_request() {
        let (action, requests) = std::sync::mpsc::channel();
        UI.with(|ui| {
            *ui.borrow_mut() = Some(Ui {
                state: Arc::default(),
                action,
                added: true,
                restart: 0,
                last_render: None,
                app: None,
                watching_app: false,
                details: null_mut(),
                hover: null_mut(),
            });
        });
        refresh();
        UI.with(|ui| ui.borrow_mut().take());
        assert!(matches!(requests.try_recv(), Ok(usage::Action::Refresh)));
        assert!(requests.try_recv().is_err());
    }

    #[test]
    fn menu_keeps_last_success_on_failure_and_clears_error_on_recovery() {
        let mut state = usage::State::default();
        assert_eq!(menu_status(&state), ["上次成功更新：正在连接…"]);
        state.error = Some("Codex 连接已断开".into());
        assert_eq!(
            menu_status(&state),
            ["上次成功更新：暂无", "刷新失败：Codex 连接已断开"]
        );
        state.updated = Some(std::time::Instant::now());
        let failed = menu_status(&state);
        assert!(failed[0].starts_with("上次成功更新："));
        assert!(failed[0].contains('/'));
        assert_eq!(failed[1], "刷新失败：Codex 连接已断开");
        state.error = None;
        assert_eq!(menu_status(&state).len(), 1);
    }

    #[test]
    fn tooltip_shows_each_available_reset_even_when_percentages_stay_the_same() {
        let mut state = usage::State {
            windows: [
                Some(usage::Window {
                    remaining: 77.0,
                    minutes: 300,
                    resets_at: Some(1_735_689_600),
                }),
                Some(usage::Window {
                    remaining: 96.0,
                    minutes: 10080,
                    resets_at: None,
                }),
            ],
            updated: Some(std::time::Instant::now()),
            error: None,
        };
        let short = local_time(1_735_689_600).unwrap();
        let weekly = local_time(1_736_294_400).unwrap();
        assert_ne!(short, weekly);
        assert_eq!(
            tooltip(&state),
            format!("Codex 剩余额度\n5 小时　  77%　{short} 重置\n7 天　　  96%")
        );
        state.windows[1].as_mut().unwrap().resets_at = Some(1_736_294_400);
        let tip = tooltip(&state);
        assert!(tip.ends_with(&format!("7 天　　  96%　{weekly} 重置")));
        assert!(tip.encode_utf16().count() <= 127);
        assert!(local_time(u64::MAX).is_none());
    }

    #[test]
    fn tooltip_pads_percentages_and_marks_stale_values_in_the_title() {
        let state = usage::State {
            windows: [
                Some(usage::Window {
                    remaining: 5.0,
                    minutes: 300,
                    resets_at: None,
                }),
                Some(usage::Window {
                    remaining: 100.0,
                    minutes: 10080,
                    resets_at: None,
                }),
            ],
            updated: Some(std::time::Instant::now()),
            error: Some("连接已断开".into()),
        };
        assert_eq!(
            tooltip(&state),
            "Codex 剩余额度（刷新失败）\n5 小时　    5%\n7 天　　100%"
        );
    }

    unsafe fn icon_pixels(remaining: f64, size: i32) -> Vec<u32> {
        unsafe {
            let state = usage::State {
                windows: [
                    Some(usage::Window {
                        remaining,
                        minutes: 300,
                        resets_at: None,
                    }),
                    None,
                ],
                updated: Some(std::time::Instant::now()),
                error: None,
            };
            let icon = make_icon(&state, size);
            assert!(!icon.is_null());
            let mut info: ICONINFO = zeroed();
            assert_ne!(GetIconInfo(icon, &mut info), 0);
            let dc = CreateCompatibleDC(null_mut());
            let mut bitmap_info: BITMAPINFO = zeroed();
            bitmap_info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            bitmap_info.bmiHeader.biWidth = size;
            bitmap_info.bmiHeader.biHeight = -size;
            bitmap_info.bmiHeader.biPlanes = 1;
            bitmap_info.bmiHeader.biBitCount = 32;
            bitmap_info.bmiHeader.biCompression = BI_RGB;
            let mut pixels = vec![0u32; (size * size) as usize];
            assert_eq!(
                GetDIBits(
                    dc,
                    info.hbmColor,
                    0,
                    size as u32,
                    pixels.as_mut_ptr().cast(),
                    &mut bitmap_info,
                    DIB_RGB_COLORS,
                ),
                size
            );
            DeleteDC(dc);
            DeleteObject(info.hbmColor);
            DeleteObject(info.hbmMask);
            DestroyIcon(icon);
            pixels
        }
    }

    unsafe fn icon_ink_height(remaining: f64, size: i32) -> i32 {
        let pixels = unsafe { icon_pixels(remaining, size) };
        let rows: Vec<_> = pixels
            .chunks_exact(size as usize)
            .enumerate()
            .filter_map(|(y, row)| row.iter().any(|pixel| pixel >> 24 != 0).then_some(y as i32))
            .collect();
        rows.last().unwrap() - rows.first().unwrap() + 1
    }

    #[test]
    fn tray_icon_has_transparent_background_and_antialiased_digits() {
        unsafe {
            for size in [16, 32, 48] {
                let pixels = icon_pixels(91.0, size);
                assert_eq!(pixels[0], 0);
                assert!(pixels.contains(&0xff66_dcaa));
                assert!(pixels.iter().any(|pixel| (1..255).contains(&(pixel >> 24))));
                for pixel in pixels {
                    let alpha = pixel >> 24;
                    assert!(pixel >> 16 & 0xff <= alpha);
                    assert!(pixel >> 8 & 0xff <= alpha);
                    assert!(pixel & 0xff <= alpha);
                }
            }
        }
    }

    #[test]
    fn tray_icon_blends_over_light_and_dark_backgrounds() {
        unsafe {
            let state = usage::State {
                windows: [
                    Some(usage::Window {
                        remaining: 91.0,
                        minutes: 300,
                        resets_at: None,
                    }),
                    None,
                ],
                updated: Some(std::time::Instant::now()),
                error: None,
            };
            let size = 32;
            let icon = make_icon(&state, size);
            assert!(!icon.is_null());
            let dc = CreateCompatibleDC(null_mut());
            let mut info: BITMAPINFO = zeroed();
            info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            info.bmiHeader.biWidth = size;
            info.bmiHeader.biHeight = -size;
            info.bmiHeader.biPlanes = 1;
            info.bmiHeader.biBitCount = 32;
            let mut bits = null_mut();
            let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            assert!(!bitmap.is_null());
            let old = SelectObject(dc, bitmap);
            let pixels = std::slice::from_raw_parts_mut(bits as *mut u32, (size * size) as usize);
            for background in [0xffee_eeee, 0xff20_2020] {
                pixels.fill(background);
                assert_ne!(
                    DrawIconEx(dc, 0, 0, icon, size, size, 0, null_mut(), DI_NORMAL),
                    0
                );
                GdiFlush();
                assert_eq!(pixels[0] & 0x00ff_ffff, background & 0x00ff_ffff);
                assert!(
                    pixels
                        .iter()
                        .any(|pixel| pixel & 0x00ff_ffff != background & 0x00ff_ffff)
                );
            }
            SelectObject(dc, old);
            DeleteObject(bitmap);
            DeleteDC(dc);
            DestroyIcon(icon);
        }
    }

    #[test]
    fn two_digit_values_have_consistent_ink_height_at_200_percent_dpi() {
        unsafe {
            let heights: Vec<_> = (80..=99)
                .map(|value| icon_ink_height(value as f64, 32))
                .collect();
            assert!(
                heights.iter().max().unwrap() - heights.iter().min().unwrap() <= 2,
                "{heights:?}"
            );
        }
    }

    #[test]
    fn renders_native_bitmaps_for_common_dpi_scales() {
        let state = usage::State {
            windows: [
                Some(usage::Window {
                    remaining: 100.0,
                    minutes: 300,
                    resets_at: None,
                }),
                None,
            ],
            updated: Some(std::time::Instant::now()),
            error: None,
        };
        unsafe {
            for size in [16, 20, 24, 28, 32, 40, 48] {
                let icon = make_icon(&state, size);
                assert!(!icon.is_null());
                let mut info: ICONINFO = zeroed();
                assert_ne!(GetIconInfo(icon, &mut info), 0);
                let mut bitmap: BITMAP = zeroed();
                assert_ne!(
                    GetObjectW(
                        info.hbmColor,
                        size_of::<BITMAP>() as i32,
                        (&mut bitmap as *mut BITMAP).cast()
                    ),
                    0
                );
                assert_eq!((bitmap.bmWidth, bitmap.bmHeight), (size, size));
                DeleteObject(info.hbmColor);
                DeleteObject(info.hbmMask);
                DestroyIcon(icon);
            }
        }
    }
}
