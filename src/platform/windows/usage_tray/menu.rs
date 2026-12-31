//! Tray menu. Keep a snapshot while open so a refresh cannot move a command under the pointer.
use super::*;
use windows_sys::Win32::UI::{
    Controls::WM_MOUSELEAVE,
    Input::KeyboardAndMouse::{
        SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_DOWN, VK_ESCAPE, VK_F5,
        VK_RETURN, VK_SPACE, VK_TAB, VK_UP,
    },
};

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Action {
    Refresh,
    Exit,
}

pub(super) fn first_row(state: &usage::State) -> i32 {
    if state.error.is_some() { 102 } else { 78 }
}

pub(super) fn height(state: &usage::State) -> i32 {
    first_row(state) + 84
}

impl Action {
    pub(super) fn top(self, state: &usage::State) -> i32 {
        first_row(state) + if self == Self::Refresh { 0 } else { 40 }
    }
    fn hit(x: i32, y: i32, state: &usage::State) -> Option<Self> {
        if !(8..hover::WIDTH - 8).contains(&x) {
            return None;
        }
        [Self::Refresh, Self::Exit]
            .into_iter()
            .find(|item| (item.top(state)..item.top(state) + 36).contains(&y))
    }
}

#[derive(Default)]
struct Menu {
    hwnd: HWND,
    state: usage::State,
    selected: Option<Action>,
    pressed: Option<Action>,
}
thread_local! {static MENU:RefCell<Menu>=RefCell::new(Menu::default());}

fn window() -> HWND {
    MENU.with(|menu| menu.borrow().hwnd)
}
pub(super) fn is_open() -> bool {
    !window().is_null()
}
pub(super) unsafe fn close() {
    let hwnd = window();
    if !hwnd.is_null() {
        unsafe {
            DestroyWindow(hwnd);
        }
    }
}

unsafe fn select(hwnd: HWND, action: Option<Action>) {
    let state = MENU.with(|menu| {
        let mut m = menu.borrow_mut();
        if m.selected == action {
            return None;
        }
        m.selected = action;
        Some(m.state.clone())
    });
    if let Some(state) = state {
        unsafe {
            details::present(hwnd, &state, details::Surface::Menu(action));
        }
    }
}

unsafe fn invoke(hwnd: HWND, action: Action) {
    unsafe {
        let owner = GetWindow(hwnd, GW_OWNER);
        DestroyWindow(hwnd);
        match action {
            Action::Refresh => refresh(),
            Action::Exit => {
                if !owner.is_null() {
                    PostMessageW(owner, WM_CLOSE, 0, 0);
                }
            }
        }
    }
}

pub(super) unsafe fn open(owner: HWND) {
    unsafe {
        if !show(owner) {
            native_menu(owner);
        }
    }
}

unsafe fn show(owner: HWND) -> bool {
    unsafe {
        close();
        let state = current_state();
        let Some(r) = hover::popup_bounds(owner, height(&state)) else {
            return false;
        };
        let class = wide("StartChatGPTQuotaMenu");
        let instance = GetModuleHandleW(null());
        let wc = WNDCLASSW {
            hInstance: instance,
            lpszClassName: class.as_ptr(),
            lpfnWndProc: Some(proc),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            ..zeroed()
        };
        if RegisterClassW(&wc) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
            return false;
        }
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TOPMOST,
            class.as_ptr(),
            wide("Codex 额度菜单").as_ptr(),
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
            return false;
        }
        if !details::present(hwnd, &state, details::Surface::Menu(None)) {
            DestroyWindow(hwnd);
            return false;
        }
        MENU.with(|menu| {
            *menu.borrow_mut() = Menu {
                hwnd,
                state,
                ..Default::default()
            }
        });
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        SetFocus(hwnd);
        true
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_ACTIVATE if w as u16 == WA_INACTIVE as u16 => {
                PostMessageW(hwnd, WM_CLOSE, 0, 0);
            }
            WM_CANCELMODE | WM_DISPLAYCHANGE | WM_DPICHANGED => {
                DestroyWindow(hwnd);
            }
            WM_DESTROY => MENU.with(|menu| *menu.borrow_mut() = Menu::default()),
            WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP => {
                let dpi = GetDpiForWindow(hwnd).max(1) as i32;
                let x = (l as i16 as i32 * 96).div_euclid(dpi) - details::PAD;
                let y = ((l >> 16) as i16 as i32 * 96).div_euclid(dpi) - details::PAD;
                let hit = MENU.with(|menu| Action::hit(x, y, &menu.borrow().state));
                if msg == WM_LBUTTONDOWN
                    && (!(0..hover::WIDTH).contains(&x)
                        || y < 0
                        || y >= MENU.with(|m| height(&m.borrow().state)))
                {
                    DestroyWindow(hwnd);
                    return 0;
                }
                select(hwnd, hit);
                match msg {
                    WM_MOUSEMOVE => {
                        TrackMouseEvent(&mut TRACKMOUSEEVENT {
                            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: hwnd,
                            ..zeroed()
                        });
                    }
                    WM_LBUTTONDOWN => MENU.with(|m| m.borrow_mut().pressed = hit),
                    _ => {
                        let pressed = MENU.with(|m| m.borrow_mut().pressed.take());
                        if let Some(action) = hit
                            && pressed == hit
                        {
                            invoke(hwnd, action);
                        }
                    }
                }
            }
            WM_MOUSELEAVE => {
                MENU.with(|m| m.borrow_mut().pressed = None);
                select(hwnd, None);
            }
            WM_KEYDOWN => {
                let selected = MENU.with(|menu| menu.borrow().selected);
                match w as u16 {
                    VK_ESCAPE => {
                        DestroyWindow(hwnd);
                    }
                    VK_F5 => invoke(hwnd, Action::Refresh),
                    VK_RETURN | VK_SPACE => {
                        if let Some(action) = selected {
                            invoke(hwnd, action);
                        }
                    }
                    VK_UP | VK_DOWN | VK_TAB => {
                        let next = match selected {
                            Some(Action::Refresh) => Action::Exit,
                            Some(Action::Exit) => Action::Refresh,
                            None if w as u16 == VK_UP => Action::Exit,
                            None => Action::Refresh,
                        };
                        select(hwnd, Some(next));
                    }
                    _ => {}
                }
            }
            _ => return DefWindowProcW(hwnd, msg, w, l),
        }
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn menu_commands_exclude_padding_status_and_gap() {
        for error in [None, Some("网络错误".into())] {
            let s = usage::State {
                error,
                ..Default::default()
            };
            let y = first_row(&s);
            assert_eq!(Action::hit(25, y - 1, &s), None);
            assert_eq!(Action::hit(25, y + 18, &s), Some(Action::Refresh));
            assert_eq!(Action::hit(25, y + 38, &s), None);
            assert_eq!(Action::hit(25, y + 58, &s), Some(Action::Exit));
            assert_eq!(Action::hit(3, y + 58, &s), None);
        }
    }
}
