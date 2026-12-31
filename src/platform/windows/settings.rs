use crate::config::{DEFAULT_PROXY, ProxySetting};
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::LibraryLoader::*,
    UI::{
        Controls::*,
        HiDpi::*,
        Input::KeyboardAndMouse::*,
        Shell::{DefSubclassProc, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};

mod draw;
use super::panel;

const WIDTH: i32 = 432;
const HEIGHT: i32 = 302;
const ID_SAVE: u16 = 1001;
const ID_CANCEL: u16 = 1002;
const ID_DIRECT: u16 = 1003;
const ID_DEFAULT: u16 = 1004;
const ID_PROXY: u16 = 1005;
const ID_CLOSE: u16 = 1006;
const ID_ADDRESS: u16 = 1007;

// Logical coordinates shared by creation and per-monitor DPI changes.
const CONTROLS: [(u16, &str, [i32; 4]); 7] = [
    (ID_PROXY, "使用代理", [24, 76, 188, 38]),
    (ID_DIRECT, "直接连接", [220, 76, 188, 38]),
    (ID_ADDRESS, "", [60, 166, 336, 20]),
    (ID_DEFAULT, "恢复默认", [316, 122, 92, 28]),
    (ID_CANCEL, "取消", [194, 244, 86, 36]),
    (ID_SAVE, "保存并启动", [290, 244, 118, 36]),
    (ID_CLOSE, "关闭", [384, 14, 32, 32]),
];

#[derive(Default)]
struct State {
    direct: bool,
    error: Option<String>,
    result: Option<ProxySetting>,
    finished: bool,
    render_failed: bool,
    font: HFONT,
    shadow: HWND,
    hover: u16,
    keyboard: bool,
}

pub(super) fn shift_pressed() -> bool {
    unsafe { GetAsyncKeyState(VK_SHIFT.into()) < 0 }
}

pub(super) fn show(current: &ProxySetting) -> Result<Option<ProxySetting>, String> {
    unsafe {
        let mut point = POINT::default();
        GetCursorPos(&mut point);
        let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..zeroed()
        };
        if GetMonitorInfoW(monitor, &mut info) == 0 {
            return Err("无法获取显示器信息".into());
        }
        let mut dpi = 0;
        let mut dy = 0;
        if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dy) != 0 {
            dpi = GetDpiForSystem();
        }
        let width = scale(WIDTH, dpi);
        let height = scale(HEIGHT, dpi);
        let x = info.rcWork.left + (info.rcWork.right - info.rcWork.left - width) / 2;
        let y = info.rcWork.top + (info.rcWork.bottom - info.rcWork.top - height) / 2;
        let instance = GetModuleHandleW(null());
        let name = wide("StartChatGPTSettings");
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            hIcon: LoadIconW(instance, std::ptr::without_provenance(1)),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            lpszClassName: name.as_ptr(),
            ..zeroed()
        };
        if RegisterClassW(&class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
            return Err("无法注册设置窗口".into());
        }

        // Keep the native edit and its caret on a normal window. Its transparent
        // owner supplies only the shadow and never receives mouse input.
        let shadow = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
            wide("STATIC").as_ptr(),
            null(),
            WS_POPUP,
            x,
            y,
            width,
            height,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        let mut state = State {
            direct: matches!(current, ProxySetting::Direct),
            shadow,
            ..Default::default()
        };
        let hwnd = CreateWindowExW(
            WS_EX_APPWINDOW,
            name.as_ptr(),
            wide("startChatGPT 代理设置").as_ptr(),
            WS_POPUP | WS_CLIPCHILDREN,
            x,
            y,
            width,
            height,
            shadow,
            null_mut(),
            instance,
            null(),
        );
        if hwnd.is_null() {
            if !shadow.is_null() {
                DestroyWindow(shadow);
            }
            return Err("无法创建代理设置窗口".into());
        }
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&raw mut state) as isize);
        let result = run(hwnd, instance, current, &raw mut state);
        if IsWindow(hwnd) != 0 {
            DestroyWindow(hwnd);
        }
        if !shadow.is_null() {
            DestroyWindow(shadow);
        }
        if !state.font.is_null() {
            DeleteObject(state.font);
        }
        result?;
        if state.render_failed {
            return Err("无法绘制代理设置窗口，请检查 Windows 图形组件。".into());
        }
        Ok(state.result)
    }
}

unsafe fn run(
    hwnd: HWND,
    instance: HINSTANCE,
    current: &ProxySetting,
    state: *mut State,
) -> Result<(), String> {
    unsafe {
        for (id, label, _) in CONTROLS {
            let (class, text, style) = if id == ID_ADDRESS {
                (
                    "EDIT",
                    current.proxy_url().unwrap_or(DEFAULT_PROXY),
                    ES_AUTOHSCROLL as u32,
                )
            } else {
                ("BUTTON", label, BS_OWNERDRAW as u32)
            };
            let child = CreateWindowExW(
                0,
                wide(class).as_ptr(),
                wide(text).as_ptr(),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | style,
                0,
                0,
                1,
                1,
                hwnd,
                std::ptr::without_provenance_mut(id as usize),
                instance,
                null(),
            );
            if child.is_null() {
                return Err("无法创建设置控件".into());
            }
            if id != ID_ADDRESS {
                SetWindowSubclass(child, Some(button_proc), id as usize, 0);
            }
        }
        layout(hwnd, state);
        let edit = GetDlgItem(hwnd, ID_ADDRESS as i32);
        EnableWindow(edit, (!(*state).direct).into());
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        SetFocus(if (*state).direct {
            GetDlgItem(hwnd, ID_DIRECT as i32)
        } else {
            edit
        });
        let mut msg: MSG = zeroed();
        while !(*state).finished {
            let status = GetMessageW(&mut msg, null_mut(), 0, 0);
            if status == -1 {
                return Err("无法读取设置窗口消息".into());
            }
            if status == 0 {
                break;
            }
            if msg.message == WM_KEYDOWN {
                match msg.wParam as u16 {
                    VK_ESCAPE => {
                        DestroyWindow(hwnd);
                        continue;
                    }
                    VK_TAB => {
                        (*state).keyboard = true;
                        let next = GetNextDlgTabItem(hwnd, GetFocus(), shift_pressed().into());
                        SetFocus(next);
                        continue;
                    }
                    VK_RETURN => {
                        let id = GetDlgCtrlID(GetFocus()) as u16;
                        command(
                            hwnd,
                            state,
                            if id == ID_ADDRESS || id == 0 {
                                ID_SAVE
                            } else {
                                id
                            },
                        );
                        continue;
                    }
                    VK_A if GetKeyState(VK_CONTROL as i32) < 0 && GetFocus() == edit => {
                        SendMessageW(edit, EM_SETSEL, 0, -1);
                        continue;
                    }
                    _ => {}
                }
            }
            if msg.message == WM_LBUTTONDOWN {
                (*state).keyboard = false;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        Ok(())
    }
}

unsafe fn align_shadow(hwnd: HWND, state: *mut State, repaint: bool) {
    unsafe {
        let shadow = (*state).shadow;
        if shadow.is_null() {
            return;
        }
        let mut r = RECT::default();
        GetWindowRect(hwnd, &mut r);
        let pad = scale(panel::PAD, GetDpiForWindow(hwnd));
        SetWindowPos(
            shadow,
            hwnd,
            r.left - pad,
            r.top - pad,
            r.right - r.left + pad * 2,
            r.bottom - r.top + pad * 2,
            SWP_NOACTIVATE,
        );
        if repaint {
            let ok = panel::layered(shadow, |dc, r, dpi| draw::shadow(dc, r, dpi));
            ShowWindow(shadow, if ok { SW_SHOWNOACTIVATE } else { SW_HIDE });
        }
    }
}

unsafe fn layout(hwnd: HWND, state: *mut State) {
    unsafe {
        let dpi = GetDpiForWindow(hwnd);
        let s = |n| scale(n, dpi);
        let region = CreateRoundRectRgn(0, 0, s(WIDTH) + 1, s(HEIGHT) + 1, s(40), s(40));
        if SetWindowRgn(hwnd, region, 1) == 0 {
            DeleteObject(region);
        }
        let font = CreateFontW(
            -s(16),
            0,
            0,
            0,
            FW_NORMAL as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            0,
            0,
            ANTIALIASED_QUALITY as u32,
            0,
            wide("Consolas").as_ptr(),
        );
        let old = (*state).font;
        (*state).font = font;
        for (id, _, [x, y, w, h]) in CONTROLS {
            let child = GetDlgItem(hwnd, id as i32);
            SendMessageW(child, WM_SETFONT, font as usize, 0);
            SetWindowPos(
                child,
                null_mut(),
                s(x),
                s(y),
                s(w),
                s(h),
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        if !old.is_null() {
            DeleteObject(old);
        }
        align_shadow(hwnd, state, true);
        RedrawWindow(hwnd, null(), null_mut(), RDW_INVALIDATE | RDW_ALLCHILDREN);
    }
}

unsafe extern "system" fn button_proc(
    child: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    unsafe {
        if matches!(msg, WM_MOUSEMOVE | WM_MOUSELEAVE) {
            let parent = GetParent(child);
            let state = GetWindowLongPtrW(parent, GWLP_USERDATA) as *mut State;
            if !state.is_null() {
                let hot = if msg == WM_MOUSEMOVE { id as u16 } else { 0 };
                if (*state).hover != hot {
                    (*state).hover = hot;
                    if hot != 0 {
                        TrackMouseEvent(&mut TRACKMOUSEEVENT {
                            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: child,
                            ..zeroed()
                        });
                    }
                    InvalidateRect(child, null(), 0);
                }
            }
        }
        DefSubclassProc(child, msg, w, l)
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        let state = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut State;
        if state.is_null() {
            return DefWindowProcW(hwnd, msg, w, l);
        }
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                let mut r = RECT::default();
                GetClientRect(hwnd, &mut r);
                let focus = GetFocus() == GetDlgItem(hwnd, ID_ADDRESS as i32);
                if draw::body(dc, r, GetDpiForWindow(hwnd), &*state, focus).is_err() {
                    (*state).render_failed = true;
                    PostMessageW(hwnd, WM_CLOSE, 0, 0);
                }
                EndPaint(hwnd, &ps);
            }
            WM_ERASEBKGND => return 1,
            WM_DRAWITEM => {
                if let Some(item) = (l as *const DRAWITEMSTRUCT).as_ref()
                    && draw::button(item, GetDpiForWindow(hwnd), &*state).is_err()
                {
                    (*state).render_failed = true;
                    PostMessageW(hwnd, WM_CLOSE, 0, 0);
                }
                return 1;
            }
            WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC => {
                let dc = w as HDC;
                SetTextColor(dc, if (*state).direct { 0x998b80 } else { 0x332318 });
                let bg = if (*state).direct { 0xfaf8f6 } else { 0xffffff };
                SetBkColor(dc, bg);
                SetDCBrushColor(dc, bg);
                return GetStockObject(DC_BRUSH) as isize;
            }
            WM_COMMAND => {
                let id = w as u16;
                let event = (w >> 16) as u32;
                if id == ID_ADDRESS {
                    if event == EN_CHANGE {
                        (*state).error = None;
                    }
                    if matches!(event, EN_CHANGE | EN_SETFOCUS | EN_KILLFOCUS) {
                        InvalidateRect(hwnd, null(), 0);
                    }
                } else if event == BN_CLICKED {
                    command(hwnd, state, id);
                }
            }
            WM_LBUTTONDOWN => {
                let dpi = GetDpiForWindow(hwnd);
                let y = (l >> 16) as i16 as i32;
                if y < scale(60, dpi) {
                    SendMessageW(
                        hwnd,
                        WM_NCLBUTTONDOWN,
                        HTCAPTION as usize,
                        GetMessagePos() as isize,
                    );
                } else if (scale(154, dpi)..scale(196, dpi)).contains(&y) && !(*state).direct {
                    SetFocus(GetDlgItem(hwnd, ID_ADDRESS as i32));
                }
            }
            WM_SIZE if w == SIZE_MINIMIZED as usize => {
                if !(*state).shadow.is_null() {
                    ShowWindow((*state).shadow, SW_HIDE);
                }
            }
            WM_SIZE if IsWindowVisible(hwnd) != 0 => align_shadow(hwnd, state, true),
            WM_MOVE if IsIconic(hwnd) == 0 => align_shadow(hwnd, state, false),
            WM_DPICHANGED => {
                let r = &*(l as *const RECT);
                SetWindowPos(
                    hwnd,
                    null_mut(),
                    r.left,
                    r.top,
                    scale(WIDTH, w as u16 as u32),
                    scale(HEIGHT, w as u16 as u32),
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                layout(hwnd, state);
            }
            WM_DESTROY => {
                (*state).finished = true;
            }
            _ => return DefWindowProcW(hwnd, msg, w, l),
        }
        0
    }
}

unsafe fn command(hwnd: HWND, state: *mut State, id: u16) {
    unsafe {
        let edit = GetDlgItem(hwnd, ID_ADDRESS as i32);
        match id {
            ID_PROXY | ID_DIRECT | ID_DEFAULT => {
                (*state).direct = id == ID_DIRECT;
                (*state).error = None;
                EnableWindow(edit, (!(*state).direct).into());
                if id == ID_DEFAULT {
                    SetWindowTextW(edit, wide(DEFAULT_PROXY).as_ptr());
                }
                if !(*state).direct {
                    SetFocus(edit);
                }
                RedrawWindow(hwnd, null(), null_mut(), RDW_INVALIDATE | RDW_ALLCHILDREN);
            }
            ID_CANCEL | ID_CLOSE => {
                DestroyWindow(hwnd);
            }
            ID_SAVE => {
                let setting = if (*state).direct {
                    Ok(ProxySetting::Direct)
                } else {
                    ProxySetting::proxy(window_text(edit))
                };
                match setting {
                    Ok(setting) => {
                        (*state).result = Some(setting);
                        DestroyWindow(hwnd);
                    }
                    Err(error) => {
                        (*state).error = Some(error);
                        SetFocus(edit);
                        InvalidateRect(hwnd, null(), 0);
                    }
                }
            }
            _ => {}
        }
    }
}

unsafe fn window_text(hwnd: HWND) -> String {
    let length = unsafe { GetWindowTextLengthW(hwnd) };
    let mut buffer = vec![0u16; length as usize + 1];
    let copied = unsafe { GetWindowTextW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32) };
    String::from_utf16_lossy(&buffer[..copied as usize])
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}

fn scale(value: i32, dpi: u32) -> i32 {
    ((value as i64 * dpi as i64 + 48) / 96) as i32
}
