//! The settings form uses native controls for editing, focus and keyboard input.
use super::*;
use windows::{
    Win32::Graphics::{
        Direct2D::{Common::*, *},
        DirectWrite::*,
    },
    core::{PCWSTR, Result, w},
};

const INK: u32 = 0x182333;
const MUTED: u32 = 0x536378;
const GREEN: u32 = 0x00765e;
const WHITE: u32 = 0xffffff;
const FONT: PCWSTR = w!("Segoe UI");
const ICON: PCWSTR = w!("Segoe MDL2 Assets");

struct Canvas {
    target: ID2D1DCRenderTarget,
    write: IDWriteFactory,
    brush: ID2D1SolidColorBrush,
    chinese: PCWSTR,
}

impl Canvas {
    unsafe fn begin(dc: HDC, r: RECT, dpi: u32) -> Result<Self> {
        unsafe {
            let (target, write, brush) = panel::canvas(dc, r, dpi)?;
            let chinese = panel::chinese_font(&write)?;
            target.BeginDraw();
            target.Clear(Some(&panel::color(WHITE)));
            target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            Ok(Self {
                target,
                write,
                brush,
                chinese,
            })
        }
    }

    fn fill(&self, [left, top, right, bottom]: [f32; 4], radius: f32, hex: u32) {
        unsafe {
            self.brush.SetColor(&panel::color(hex));
            self.target.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left,
                        top,
                        right,
                        bottom,
                    },
                    radiusX: radius,
                    radiusY: radius,
                },
                &self.brush,
            );
        }
    }

    fn text(
        &self,
        value: &str,
        [left, top, right, bottom]: [f32; 4],
        font: (PCWSTR, f32, bool),
        hex: u32,
        center: bool,
    ) -> Result<()> {
        unsafe {
            let format = self.write.CreateTextFormat(
                font.0,
                None,
                if font.2 {
                    DWRITE_FONT_WEIGHT_SEMI_BOLD
                } else {
                    DWRITE_FONT_WEIGHT_NORMAL
                },
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                font.1,
                w!("zh-CN"),
            )?;
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            if center {
                format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
            }
            self.brush.SetColor(&panel::color(hex));
            self.target.DrawText(
                &value.encode_utf16().collect::<Vec<_>>(),
                &format,
                &D2D_RECT_F {
                    left,
                    top,
                    right,
                    bottom,
                },
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
        Ok(())
    }
}

pub(super) unsafe fn shadow(dc: HDC, r: RECT, dpi: u32) -> Result<()> {
    unsafe {
        let (target, _, brush) = panel::canvas(dc, r, dpi)?;
        target.BeginDraw();
        target.Clear(None);
        panel::shadow(&target, &brush, WIDTH as f32, HEIGHT as f32);
        // Blend the outside edge behind the native window region.
        let (w, h) = (WIDTH as f32, HEIGHT as f32);
        for (inset, hex) in [(-0.6, 0xdce3e9), (0., WHITE)] {
            brush.SetColor(&panel::color(hex));
            target.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: panel::rect(inset, inset, w - inset, h - inset),
                    radiusX: 16. - inset,
                    radiusY: 16. - inset,
                },
                &brush,
            );
        }
        target.EndDraw(None, None)
    }
}

pub(super) unsafe fn body(dc: HDC, r: RECT, dpi: u32, state: &State, focus: bool) -> Result<()> {
    unsafe {
        let c = Canvas::begin(dc, r, dpi)?;
        c.fill([24., 16., 52., 44.], 8., 0x162927);
        c.text(
            ">_",
            [24., 15., 52., 43.],
            (w!("Consolas"), 16., true),
            WHITE,
            true,
        )?;
        c.text(
            "startChatGPT",
            [62., 0., 204., 60.],
            (FONT, 18., true),
            INK,
            false,
        )?;
        c.text(
            "代理设置",
            [183., 2., 330., 60.],
            (c.chinese, 14., false),
            MUTED,
            false,
        )?;
        c.fill([24., 59., 408., 60.], 0., 0xeaf0f2);
        c.text(
            "代理服务器地址",
            [24., 121., 290., 151.],
            (c.chinese, 14., true),
            if state.direct { MUTED } else { INK },
            false,
        )?;
        let line = if state.error.is_some() {
            0xd33f51
        } else if focus {
            0x0aa784
        } else {
            0xd6dfe6
        };
        let border = if focus { 1.5 } else { 1. };
        c.fill([24., 154., 408., 196.], 10., line);
        c.fill(
            [24. + border, 154. + border, 408. - border, 196. - border],
            10. - border,
            if state.direct { 0xf6f8fa } else { WHITE },
        );
        c.text(
            "\u{e71b}",
            [26., 154., 60., 196.],
            (ICON, 15., false),
            if focus { GREEN } else { MUTED },
            true,
        )?;
        let hint = state.error.as_deref().unwrap_or(if state.direct {
            "直接连接时不会使用上面的代理地址"
        } else {
            "支持 HTTP、HTTPS、SOCKS4 和 SOCKS5"
        });
        c.text(
            hint,
            [24., 199., 411., 226.],
            (c.chinese, 13., false),
            if state.error.is_some() {
                0xbc354b
            } else {
                MUTED
            },
            false,
        )?;
        c.target.EndDraw(None, None)
    }
}

pub(super) unsafe fn button(item: &DRAWITEMSTRUCT, dpi: u32, state: &State) -> Result<()> {
    unsafe {
        let c = Canvas::begin(item.hDC, item.rcItem, dpi)?;
        let id = item.CtlID as u16;
        let Some((_, label, [_, _, width, height])) =
            CONTROLS.iter().find(|(key, _, _)| *key == id)
        else {
            return c.target.EndDraw(None, None);
        };
        let (w, h) = (*width as f32, *height as f32);
        let area = [0., 0., w, h];
        let key_focus = state.keyboard && item.itemState & ODS_FOCUS != 0;
        let pressed = item.itemState & ODS_SELECTED != 0;
        let hot = state.hover == id || pressed || key_focus;
        let normal = (c.chinese, 14., false);
        let icon = (ICON, 14., false);
        let stroke = if key_focus { GREEN } else { 0xdbe3e9 };
        match id {
            ID_CLOSE => {
                if hot {
                    c.fill(area, 9., if pressed { 0xe2e8eb } else { 0xeff3f5 });
                }
                c.text(
                    "\u{e711}",
                    area,
                    (ICON, 13., false),
                    if hot { INK } else { MUTED },
                    true,
                )?;
            }
            ID_PROXY | ID_DIRECT => {
                let active = state.direct == (id == ID_DIRECT);
                c.fill(
                    area,
                    10.,
                    if active {
                        if key_focus { GREEN } else { 0x83d6c0 }
                    } else {
                        stroke
                    },
                );
                c.fill(
                    [1., 1., w - 1., h - 1.],
                    9.,
                    if active {
                        if hot { 0xd8f4eb } else { 0xe9f9f3 }
                    } else if hot {
                        0xf3f6f8
                    } else {
                        WHITE
                    },
                );
                let fg = if active { GREEN } else { MUTED };
                c.text(
                    if id == ID_PROXY {
                        "\u{e968}"
                    } else {
                        "\u{e774}"
                    },
                    [46., 0., 70., h],
                    icon,
                    fg,
                    true,
                )?;
                c.text(
                    label,
                    [75., 0., 148., h],
                    (c.chinese, 14., active),
                    fg,
                    false,
                )?;
                if active {
                    c.text(
                        "\u{e73e}",
                        [w - 33., 0., w - 7., h],
                        (ICON, 12., false),
                        GREEN,
                        true,
                    )?;
                }
            }
            ID_DEFAULT => {
                if hot {
                    c.fill(area, 7., 0xe9f9f3);
                }
                c.text(
                    "\u{e777}",
                    [7., 0., 29., h],
                    (ICON, 12., false),
                    GREEN,
                    true,
                )?;
                c.text(
                    label,
                    [31., 0., w, h],
                    (c.chinese, 13., false),
                    GREEN,
                    false,
                )?;
            }
            ID_CANCEL => {
                c.fill(area, 9., stroke);
                c.fill(
                    [1., 1., w - 1., h - 1.],
                    8.,
                    if hot { 0xf1f4f6 } else { WHITE },
                );
                c.text(label, area, normal, INK, true)?;
            }
            ID_SAVE => {
                c.fill(
                    area,
                    9.,
                    if pressed {
                        0x005e4a
                    } else if hot {
                        GREEN
                    } else {
                        0x00866b
                    },
                );
                c.text(label, area, (c.chinese, 14., true), WHITE, true)?;
            }
            _ => {}
        }
        c.target.EndDraw(None, None)
    }
}
