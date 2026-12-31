//! Shared Direct2D drawing primitives for Windows panels.
use std::{
    mem::size_of,
    ptr::{null, null_mut},
};
use windows::{
    Win32::Graphics::{
        Direct2D::{Common::*, *},
        DirectWrite::*,
        Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
    },
    core::{PCWSTR, Result, w},
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    UI::{HiDpi::*, WindowsAndMessaging::*},
};
pub(super) const PAD: i32 = 24;

// A layered window keeps the same antialiased corners on older Windows desktops.
pub(super) unsafe fn layered(hwnd: HWND, paint: impl FnOnce(HDC, RECT, u32) -> Result<()>) -> bool {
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
        let ok = paint(dc, bounds, GetDpiForWindow(hwnd)).is_ok()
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

pub(super) fn color(hex: u32) -> D2D1_COLOR_F {
    let channel = |shift: u32| ((hex >> shift) & 255) as f32 / 255.;
    D2D1_COLOR_F {
        r: channel(16),
        g: channel(8),
        b: channel(0),
        a: 1.,
    }
}

pub(super) fn rect(left: f32, top: f32, right: f32, bottom: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left: left + PAD as f32,
        top: top + PAD as f32,
        right: right + PAD as f32,
        bottom: bottom + PAD as f32,
    }
}

pub(super) unsafe fn canvas(
    dc: HDC,
    bounds: RECT,
    dpi: u32,
) -> Result<(ID2D1DCRenderTarget, IDWriteFactory, ID2D1SolidColorBrush)> {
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
                left: bounds.left,
                top: bounds.top,
                right: bounds.right,
                bottom: bounds.bottom,
            },
        )?;
        let brush = target.CreateSolidColorBrush(&color(0), None)?;
        Ok((target, write, brush))
    }
}

pub(super) unsafe fn chinese_font(write: &IDWriteFactory) -> Result<PCWSTR> {
    unsafe {
        let mut fonts = None;
        write.GetSystemFontCollection(&mut fonts, false)?;
        let mut available = windows::core::BOOL::default();
        if let Some(fonts) = fonts {
            fonts.FindFamilyName(w!("Noto Sans SC"), &mut 0, &mut available)?;
        }
        Ok(if available.as_bool() {
            w!("Noto Sans SC")
        } else {
            w!("Microsoft YaHei UI")
        })
    }
}

pub(super) unsafe fn shadow(
    target: &ID2D1DCRenderTarget,
    brush: &ID2D1SolidColorBrush,
    w: f32,
    h: f32,
) {
    unsafe {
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
                brush,
            );
        }
    }
}
