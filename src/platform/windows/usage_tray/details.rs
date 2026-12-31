//! One modeless quota dialog per tray, sharing its latest snapshot.
use super::*;
use windows::{
    Win32::Graphics::{
        Direct2D::{Common::*, *},
        DirectWrite::*,
        Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
    },
    core::{Result, w},
};
use windows_sys::Win32::UI::Controls::WM_MOUSELEAVE;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_F5,
};

pub(super) const PAD: i32 = 24;
#[derive(Clone, Copy)]
pub(super) enum Surface {
    Details,
    Hover,
    Menu(Option<menu::Action>),
}
const WIDTH: i32 = 340;
const HEADER: i32 = 52;
const HEIGHT: i32 = 218 + HEADER;
const COUNTDOWN_TIMER: usize = 1;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Button {
    Refresh,
    Close,
}

impl Button {
    fn left(self) -> i32 {
        match self {
            Self::Refresh => 258,
            Self::Close => 294,
        }
    }

    fn hit(x: i32, y: i32) -> Option<Self> {
        [Self::Refresh, Self::Close].into_iter().find(|button| {
            (10..42).contains(&y) && (button.left()..button.left() + 32).contains(&x)
        })
    }
}

#[derive(Default, Clone, Copy)]
struct Controls {
    hover: Option<Button>,
    pressed: Option<Button>,
}

thread_local! {
    static CONTROLS: std::cell::Cell<Controls> = const { std::cell::Cell::new(Controls{hover:None,pressed:None}) };
}

// A layered window keeps the same antialiased corners on older Windows desktops.
pub(super) unsafe fn present(hwnd: HWND, state: &usage::State, surface: Surface) -> bool {
    unsafe {
        let mut bounds = RECT::default();
        GetClientRect(hwnd, &mut bounds);
        let size = SIZE {
            cx: bounds.right,
            cy: bounds.bottom,
        };
        let mut info = BITMAPINFO::default();
        info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = size.cx;
        info.bmiHeader.biHeight = -size.cy;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            return false;
        }
        let mut pixels = null_mut();
        let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut pixels, null_mut(), 0);
        if bitmap.is_null() {
            DeleteDC(dc);
            return false;
        }
        let old = SelectObject(dc, bitmap);
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let ok = paint(dc, bounds, GetDpiForWindow(hwnd), state, surface).is_ok()
            && UpdateLayeredWindow(
                hwnd,
                null_mut(),
                null(),
                &size,
                dc,
                &POINT::default(),
                0,
                &blend,
                ULW_ALPHA,
            ) != 0;
        SelectObject(dc, old);
        DeleteObject(bitmap);
        DeleteDC(dc);
        ok
    }
}

fn dialog() -> HWND {
    UI.with(|ui| ui.borrow().as_ref().map_or(null_mut(), |ui| ui.details))
}

pub(super) unsafe fn redraw() {
    let hwnd = dialog();
    if !hwnd.is_null() {
        unsafe {
            InvalidateRect(hwnd, null(), 0);
        }
    }
}

pub(super) unsafe fn show(owner: HWND) {
    unsafe {
        let class = wide("StartChatGPTQuotaDetails");
        let instance = GetModuleHandleW(null());
        let style = WS_POPUP;
        let ex = WS_EX_TOOLWINDOW | WS_EX_LAYERED;
        let wc = WNDCLASSW {
            hInstance: instance,
            lpszClassName: class.as_ptr(),
            lpfnWndProc: Some(proc),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            ..zeroed()
        };
        if RegisterClassW(&wc) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
            return;
        }
        let mut cursor = POINT::default();
        GetCursorPos(&mut cursor);
        let monitor = MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..zeroed()
        };
        if GetMonitorInfoW(monitor, &mut info) == 0 {
            return;
        }
        let work = info.rcWork;
        let mut dpi = 0;
        let mut dy = 0;
        if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dy) != 0 {
            dpi = GetDpiForSystem();
        }
        let s = |n| (n * dpi as i32 + 48) / 96;
        let (w, h) = (s(WIDTH + 2 * PAD), s(HEIGHT + 2 * PAD));
        let screen = info.rcMonitor;
        let x = (screen.left + (screen.right - screen.left - w) / 2)
            .min(work.right - w)
            .max(work.left);
        let y = (screen.top + (screen.bottom - screen.top - h) / 2)
            .min(work.bottom - h)
            .max(work.top);
        let existing = dialog();
        if !existing.is_null() {
            SetWindowPos(
                existing,
                null_mut(),
                x,
                y,
                w,
                h,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            SetForegroundWindow(existing);
            return;
        }
        let hwnd = CreateWindowExW(
            ex,
            class.as_ptr(),
            wide("Codex 剩余额度").as_ptr(),
            style,
            x,
            y,
            w,
            h,
            owner,
            null_mut(),
            instance,
            null(),
        );
        if hwnd.is_null() {
            return;
        }
        UI.with(|ui| ui.borrow_mut().as_mut().unwrap().details = hwnd);

        // Only update the visible clock. Quota polling stays on the service's schedule.
        SetTimer(hwnd, COUNTDOWN_TIMER, 1000, None);
        if !present(hwnd, &current_state(), Surface::Details) {
            DestroyWindow(hwnd);
            MessageBoxW(
                owner,
                wide(&tooltip(&current_state())).as_ptr(),
                wide("Codex 剩余额度").as_ptr(),
                MB_OK,
            );
            return;
        }
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_NCHITTEST => {
                let mut pt = POINT {
                    x: l as i16 as i32,
                    y: (l >> 16) as i16 as i32,
                };
                ScreenToClient(hwnd, &mut pt);
                let dpi = GetDpiForWindow(hwnd).max(1) as i32;
                if !(PAD..PAD + WIDTH).contains(&(pt.x * 96 / dpi))
                    || !(PAD..PAD + HEIGHT).contains(&(pt.y * 96 / dpi))
                {
                    return HTTRANSPARENT as isize;
                }
                return HTCLIENT as isize;
            }
            WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP => {
                let dpi = GetDpiForWindow(hwnd).max(1) as i32;
                let x = (l as i16 as i32 * 96).div_euclid(dpi) - PAD;
                let y = ((l >> 16) as i16 as i32 * 96).div_euclid(dpi) - PAD;
                let hit = Button::hit(x, y);
                let mut controls = CONTROLS.get();
                if controls.hover != hit {
                    controls.hover = hit;
                    CONTROLS.set(controls);
                    TrackMouseEvent(&mut TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        ..zeroed()
                    });
                    InvalidateRect(hwnd, null(), 0);
                }
                if msg == WM_LBUTTONDOWN {
                    if hit.is_some() {
                        controls.pressed = hit;
                        CONTROLS.set(controls);
                        SetCapture(hwnd);
                        InvalidateRect(hwnd, null(), 0);
                    } else if y < HEADER {
                        let pos = GetMessagePos();
                        SendMessageW(hwnd, WM_NCLBUTTONDOWN, HTCAPTION as usize, pos as isize);
                    }
                } else if msg == WM_LBUTTONUP && controls.pressed.is_some() {
                    ReleaseCapture();
                    if controls.pressed == hit {
                        match hit {
                            Some(Button::Close) => {
                                DestroyWindow(hwnd);
                            }
                            Some(Button::Refresh) => refresh(),
                            None => {}
                        }
                    }
                }
            }
            WM_CAPTURECHANGED | WM_MOUSELEAVE => {
                let mut controls = CONTROLS.get();
                if msg == WM_CAPTURECHANGED {
                    controls.pressed = None;
                } else {
                    controls.hover = None;
                }
                CONTROLS.set(controls);
                InvalidateRect(hwnd, null(), 0);
            }
            WM_KEYDOWN if w == VK_F5 as usize => refresh(),
            WM_TIMER if w == COUNTDOWN_TIMER => {
                InvalidateRect(hwnd, null(), 0);
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                BeginPaint(hwnd, &mut ps);
                present(hwnd, &current_state(), Surface::Details);
                EndPaint(hwnd, &ps);
            }
            WM_KEYDOWN if w == 27 || w == 13 => {
                DestroyWindow(hwnd);
            }
            WM_DPICHANGED => {
                let r = &*(l as *const RECT);
                SetWindowPos(
                    hwnd,
                    null_mut(),
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );

                InvalidateRect(hwnd, null(), 0);
            }
            WM_DESTROY => UI.with(|ui| {
                CONTROLS.set(Controls::default());
                KillTimer(hwnd, COUNTDOWN_TIMER);
                if let Some(ui) = ui.borrow_mut().as_mut() {
                    ui.details = null_mut();
                }
            }),
            _ => return DefWindowProcW(hwnd, msg, w, l),
        }
        0
    }
}

fn countdown(reset: u64, now: u64) -> String {
    let seconds = reset.saturating_sub(now);
    if seconds == 0 {
        return "已到重置时间".into();
    }
    let days = seconds / 86_400;
    let clock = format!(
        "{:02}:{:02}:{:02}",
        seconds / 3600 % 24,
        seconds / 60 % 60,
        seconds % 60
    );
    if days == 0 {
        format!("还剩 {clock}")
    } else {
        format!("还剩 {days} 天 {clock}")
    }
}

fn status(state: &usage::State) -> String {
    if let Some(err) = &state.error {
        format!("刷新失败 · {err}")
    } else if state.updated.is_none() {
        "正在连接 Codex…".into()
    } else if state.stale() {
        "数据已过期，显示上次结果".into()
    } else {
        format!("每 {} 秒自动刷新", usage::REFRESH_INTERVAL.as_secs())
    }
}

fn color(hex: u32) -> D2D1_COLOR_F {
    let channel = |shift: u32| ((hex >> shift) & 255) as f32 / 255.;
    D2D1_COLOR_F {
        r: channel(16),
        g: channel(8),
        b: channel(0),
        a: 1.,
    }
}

fn rect(left: f32, top: f32, right: f32, bottom: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left: left + PAD as f32,
        top: top + PAD as f32,
        right: right + PAD as f32,
        bottom: bottom + PAD as f32,
    }
}

// Draw at the monitor's native resolution. Only the layout is in logical pixels.
unsafe fn paint(
    dc: HDC,
    bounds: RECT,
    dpi: u32,
    state: &usage::State,
    surface: Surface,
) -> Result<()> {
    unsafe {
        let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
        let target = factory.CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: dpi as f32,
            dpiY: dpi as f32,
            ..Default::default()
        })?;
        target.BindDC(
            windows::Win32::Graphics::Gdi::HDC(dc),
            &windows::Win32::Foundation::RECT {
                left: 0,
                top: 0,
                right: bounds.right,
                bottom: bounds.bottom,
            },
        )?;
        let brush = target.CreateSolidColorBrush(&color(0), None)?;
        let format = |family, size, weight, align| -> Result<IDWriteTextFormat> {
            let style = write.CreateTextFormat(
                family,
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                w!("zh-CN"),
            )?;
            style.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            style.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            style.SetTextAlignment(align)?;
            Ok(style)
        };
        let mut fonts = None;
        write.GetSystemFontCollection(&mut fonts, false)?;
        let mut available = windows::core::BOOL::default();
        if let Some(fonts) = fonts {
            fonts.FindFamilyName(w!("Noto Sans SC"), &mut 0, &mut available)?;
        }
        let chinese = if available.as_bool() {
            w!("Noto Sans SC")
        } else {
            w!("Microsoft YaHei UI")
        };
        let title = format(
            chinese,
            14.,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        )?;
        let brand = format(
            w!("Segoe UI"),
            17.,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        )?;
        let terminal = format(
            w!("Consolas"),
            15.,
            DWRITE_FONT_WEIGHT_BOLD,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        )?;
        let icon = format(
            w!("Segoe MDL2 Assets"),
            13.,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        )?;
        let compact = !matches!(surface, Surface::Details);
        let number = format(
            w!("Segoe UI"),
            if compact { 16. } else { 20. },
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_TEXT_ALIGNMENT_TRAILING,
        )?;
        let caption = format(
            chinese,
            13.,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        )?;
        let timestamp = format(
            chinese,
            13.,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_TEXT_ALIGNMENT_TRAILING,
        )?;
        let ellipsis = write.CreateEllipsisTrimmingSign(&caption)?;
        caption.SetTrimming(
            &DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                ..Default::default()
            },
            &ellipsis,
        )?;
        let label = |value: &str, font: &IDWriteTextFormat, area: D2D_RECT_F, hex| {
            brush.SetColor(&color(hex));
            target.DrawText(
                &value.encode_utf16().collect::<Vec<_>>(),
                font,
                &area,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        };
        let pill = |area: D2D_RECT_F, radius, hex| {
            brush.SetColor(&color(hex));
            target.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: area,
                    radiusX: radius,
                    radiusY: radius,
                },
                &brush,
            );
        };
        let ink = 0x182333;
        let muted = 0x536378;
        let stale = state.stale();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        target.BeginDraw();
        target.Clear(None);
        let (w, h) = match surface {
            Surface::Details => (WIDTH as f32, HEIGHT as f32),
            Surface::Hover => (hover::WIDTH as f32, hover::HEIGHT as f32),
            Surface::Menu(_) => (hover::WIDTH as f32, menu::height(state) as f32),
        };
        // Feather the shadow more below the panel than above it.
        for step in (1..=18).rev() {
            let spread = step as f32;
            let radius = 16. + spread;
            brush.SetColor(&D2D1_COLOR_F {
                a: (19. - spread) * 0.00085,
                ..color(0x0b1a30)
            });
            target.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: rect(-spread, 5. - spread, w + spread, h + 5. + spread),
                    radiusX: radius,
                    radiusY: radius,
                },
                &brush,
            );
        }
        pill(rect(-0.6, -0.6, w + 0.6, h + 0.6), 16.6, 0xdce3e9);
        pill(rect(0., 0., w, h), 16., 0xffffff);
        target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        if compact {
            pill(rect(15., 11., 37., 33.), 6., 0x162927);
            label(">_", &terminal, rect(15., 10., 37., 32.), 0xffffff);
            label("Codex", &brand, rect(45., 0., 101., 44.), ink);
            label("剩余额度", &caption, rect(102., 1., 171., 44.), muted);
            if stale {
                let message = if state.error.is_some() {
                    "刷新失败"
                } else if state.updated.is_some() {
                    "已过期"
                } else {
                    "连接中…"
                };
                label(message, &timestamp, rect(172., 0., w - 16., 44.), 0x99510b);
            }
            if let Surface::Menu(selected) = surface {
                use menu::Action;
                if !stale {
                    pill(rect(w - 22., 19., w - 16., 25.), 3., 0x0aad87);
                }
                label("上次成功更新", &caption, rect(16., 40., 118., 62.), muted);
                label(
                    &last_update(state),
                    &timestamp,
                    rect(119., 40., w - 16., 62.),
                    muted,
                );
                if let Some(error) = &state.error {
                    label(error, &caption, rect(16., 63., w - 16., 86.), 0x99510b);
                }
                let divider = menu::first_row(state) as f32 - 8.;
                pill(rect(16., divider, w - 16., divider + 1.), 0., 0xeaf0f2);
                for (action, glyph, name) in [
                    (Action::Refresh, "\u{e72c}", "立即刷新"),
                    (Action::Exit, "\u{e7e8}", "退出额度显示"),
                ] {
                    let y = action.top(state) as f32;
                    let hot = selected == Some(action);
                    let exit = action == Action::Exit;
                    if hot {
                        pill(
                            rect(8., y, w - 8., y + 36.),
                            9.,
                            if exit { 0xffeff1 } else { 0xe5f7f2 },
                        );
                    }
                    let fg = if exit {
                        0xbc354b
                    } else if hot {
                        0x00765e
                    } else {
                        ink
                    };
                    label(glyph, &icon, rect(14., y, 40., y + 36.), fg);
                    label(name, &caption, rect(47., y, w - 50., y + 36.), fg);
                    if !exit {
                        label("F5", &timestamp, rect(w - 50., y, w - 19., y + 36.), muted);
                    }
                }
                return target.EndDraw(None, None);
            }
            pill(rect(16., 43., w - 16., 44.), 0., 0xeaf0f2);
        } else {
            pill(rect(20., 13., 46., 39.), 7., 0x162927);
            label(">_", &terminal, rect(20., 12., 46., 38.), 0xffffff);
            label("Codex", &brand, rect(55., 0., 110., 52.), ink);
            label("剩余额度", &caption, rect(113., 2., 222., 52.), muted);
            let controls = CONTROLS.get();
            for (button, glyph) in [(Button::Refresh, "\u{e72c}"), (Button::Close, "\u{e711}")] {
                let x = button.left() as f32;
                let area = rect(x, 10., x + 32., 42.);
                let hot = controls.hover == Some(button);
                if hot {
                    pill(
                        area,
                        9.,
                        if controls.pressed == Some(button) {
                            0xe2e8eb
                        } else {
                            0xeff3f5
                        },
                    );
                }
                label(glyph, &icon, area, if hot { ink } else { muted });
            }
            pill(rect(20., 51., 320., 52.), 0., 0xeaf0f2);
        }
        let top = HEADER as f32;
        for (i, window) in state.windows.iter().enumerate() {
            let y = top + 12. + i as f32 * 80.;
            let window = window.as_ref();
            let name = window
                .map(usage::Window::description)
                .unwrap_or_else(|| ["5 小时额度", "每周额度"][i].into());
            let value = window.map(|w| w.remaining);
            let (accent, bar) = match value {
                Some(v) if !stale && v <= 10. => (0xc7324c, 0xec526a),
                Some(v) if !stale && v <= 25. => (0xa95b08, 0xf3a12c),
                Some(_) if !stale => (0x00765e, 0x0aad87),
                _ => (muted, 0x97a6b7),
            };
            let percent = value.map_or("—".into(), |v| format!("{v:.0}%"));
            if compact {
                let y = 49. + i as f32 * 61.;
                label(&name, &title, rect(16., y, 155., y + 23.), ink);
                label(&percent, &number, rect(158., y, w - 16., y + 23.), accent);
                pill(rect(16., y + 26., w - 16., y + 30.), 2., 0xeaf0f4);
                if let Some(v) = value.filter(|v| *v > 0.) {
                    pill(
                        rect(16., y + 26., 16. + (w - 32.) * v as f32 / 100., y + 30.),
                        2.,
                        bar,
                    );
                }
                let left = rect(16., y + 33., 126., y + 54.);
                if let Some(reset) = window.and_then(|w| w.resets_at)
                    && let Some(time) = local_time(reset)
                {
                    label(&format!("{time} 重置"), &caption, left, muted);
                    label(
                        &hover::countdown(reset, now),
                        &timestamp,
                        rect(129., y + 33., w - 16., y + 54.),
                        muted,
                    );
                } else {
                    label("暂无重置时间", &caption, left, muted);
                }
                continue;
            }
            label(&name, &title, rect(20., y, 228., y + 28.), ink);
            label(&percent, &number, rect(228., y, 320., y + 28.), accent);
            pill(rect(20., y + 34., 320., y + 40.), 3., 0xeaf0f4);
            if let Some(v) = value.filter(|v| *v > 0.) {
                pill(rect(20., y + 34., 20. + v as f32 * 3., y + 40.), 3., bar);
            }
            let left = rect(20., y + 46., 166., y + 66.);
            if let Some(reset) = window.and_then(|w| w.resets_at)
                && let Some(time) = local_time(reset)
            {
                label(&format!("{time} 重置"), &caption, left, muted);
                label(
                    &countdown(reset, now),
                    &timestamp,
                    rect(170., y + 46., 320., y + 66.),
                    muted,
                );
            } else {
                label("暂无重置时间", &caption, left, muted);
            }
        }
        if compact {
            return target.EndDraw(None, None);
        }
        pill(rect(20., top + 176., 320., top + 177.), 0., 0xeaf0f2);
        pill(
            rect(20., top + 194., 26., top + 200.),
            4.,
            if stale { 0xd8861e } else { 0x0aad87 },
        );
        let updated = state.updated.is_some();
        label(
            &status(state),
            &caption,
            rect(
                34.,
                top + 176.,
                if updated { 178. } else { 320. },
                HEIGHT as f32,
            ),
            if stale { 0x99510b } else { muted },
        );
        if updated {
            label(
                &format!("更新于 {}", last_update(state)),
                &timestamp,
                rect(180., top + 176., 320., HEIGHT as f32),
                muted,
            );
        }
        target.EndDraw(None, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_buttons_leave_the_title_draggable() {
        assert_eq!(Button::hit(32, 26), None);
        assert_eq!(Button::hit(274, 26), Some(Button::Refresh));
        assert_eq!(Button::hit(310, 26), Some(Button::Close));
        assert_eq!(Button::hit(310, 60), None);
    }
    #[test]
    fn countdown_handles_day_boundaries_and_elapsed_resets() {
        let now = 1000;
        assert_eq!(countdown(now + 604799, now), "还剩 6 天 23:59:59");
        assert_eq!(countdown(now + 86400, now), "还剩 1 天 00:00:00");
        assert_eq!(countdown(now + 86399, now), "还剩 23:59:59");
        assert_eq!(countdown(now + 3723, now), "还剩 01:02:03");
        assert_eq!(countdown(now + 1, now), "还剩 00:00:01");
        assert_eq!(countdown(now, now), "已到重置时间");
        assert_eq!(countdown(now - 1, now), "已到重置时间");
    }
    #[test]
    fn dialog_distinguishes_connecting_failed_and_current_data() {
        let mut state = usage::State::default();
        assert!(status(&state).contains("连接"));
        state.updated = Some(std::time::Instant::now());
        assert!(status(&state).contains("自动刷新"));
        state.error = Some("网络中断".into());
        assert!(status(&state).contains("网络中断"));
        state.error = None;
        state.updated = std::time::Instant::now().checked_sub(std::time::Duration::from_secs(180));
        assert!(status(&state).contains("过期"));
    }
}
