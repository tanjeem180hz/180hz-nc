use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreatePen,
    CreateRoundRectRgn, CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, Ellipse, EndPaint,
    FillRect, GetDeviceCaps, InvalidateRect, LineTo, MoveToEx, Rectangle, RoundRect,
    ScreenToClient, SelectObject, SetBkMode, SetTextColor, SetWindowRgn, CLIP_DEFAULT_PRECIS,
    CLEARTYPE_QUALITY, DEFAULT_CHARSET, DEFAULT_PITCH, DRAW_TEXT_FORMAT, DT_CENTER, DT_LEFT,
    DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, FF_SWISS, FW_BOLD, FW_NORMAL, FW_SEMIBOLD, HDC,
    LOGPIXELSX, OUT_DEFAULT_PRECIS, PAINTSTRUCT, PS_SOLID, SRCCOPY, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetCursorPos,
    GetMessageW, GetSystemMetrics, LoadCursorW, PostMessageW, PostQuitMessage, RegisterClassExW,
    SendMessageW, SetTimer, ShowWindow, TranslateMessage,
    CS_HREDRAW, CS_VREDRAW, HTCAPTION, IDC_ARROW, IDC_HAND, MSG, SM_CXSCREEN, SM_CYSCREEN,
    SW_SHOW, WM_APP, WM_CLOSE, WM_DESTROY, WM_ERASEBKGND, WM_LBUTTONDOWN, WM_MOUSEMOVE,
    WM_NCLBUTTONDOWN, WM_PAINT, WM_SETCURSOR, WM_TIMER, WNDCLASSEXW, WS_CLIPCHILDREN, WS_POPUP,
    WS_VISIBLE,
};

const WM_APP_PROGRESS: u32 = WM_APP + 101;
const WM_APP_DONE: u32 = WM_APP + 102;
const TIMER_ANIM_ID: usize = 1;

const BASE_W: i32 = 580;
const BASE_H: i32 = 448;

const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF((r as u32) | ((g as u32) << 8) | ((b as u32) << 16))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum GuiFlow {
    Install,
    Uninstall,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Screen {
    Welcome,
    Running,
    Done,
    Error,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HitTarget {
    None,
    Close,
    PrimaryBtn,
    SecondaryBtn,
    AutostartCheck,
    TitleDrag,
}

#[derive(Clone)]
struct ProgressPayload {
    percent: u32,
    step_idx: usize,
    status: String,
}

#[derive(Clone)]
struct DonePayload {
    success: bool,
    message: String,
    exe_path: Option<PathBuf>,
}

pub type ProgressCallback = Box<dyn FnMut(u32, usize, &str) + Send>;
pub type WorkerFn = fn(bool, ProgressCallback) -> Result<Option<PathBuf>, String>;

struct InstallerUiState {
    flow: GuiFlow,
    screen: Screen,
    autostart_checked: bool,
    percent: u32,
    visual_percent: f32,
    active_step: usize,
    status_text: String,
    error_text: String,
    installed_exe: Option<PathBuf>,
    hover: HitTarget,
    pulse_tick: u32,
    dpi: i32,
    shared_progress: Arc<Mutex<Option<ProgressPayload>>>,
    shared_done: Arc<Mutex<Option<DonePayload>>>,
    initial_autostart: Option<bool>,
    run_worker: WorkerFn,
}

thread_local! {
    static UI_STATE: RefCell<Option<Box<InstallerUiState>>> = const { RefCell::new(None) };
}

fn sc(v: i32, dpi: i32) -> i32 {
    ((v as i64 * dpi as i64 + 48) / 96) as i32
}

fn pt_in_rect(pt: POINT, r: RECT) -> bool {
    pt.x >= r.left && pt.x < r.right && pt.y >= r.top && pt.y < r.bottom
}

struct LayoutRects {
    close_btn: RECT,
    title_bar: RECT,
    autostart_row: RECT,
    primary_btn: RECT,
    secondary_btn: RECT,
}

fn compute_layout(w: i32, h: i32, dpi: i32) -> LayoutRects {
    let s = |v| sc(v, dpi);
    LayoutRects {
        close_btn: RECT {
            left: w - s(44),
            top: s(10),
            right: w - s(12),
            bottom: s(42),
        },
        title_bar: RECT {
            left: 0,
            top: 0,
            right: w - s(48),
            bottom: s(54),
        },
        autostart_row: RECT {
            left: s(28),
            top: h - s(112),
            right: w - s(28),
            bottom: h - s(78),
        },
        primary_btn: RECT {
            left: w - s(206),
            top: h - s(64),
            right: w - s(28),
            bottom: h - s(22),
        },
        secondary_btn: RECT {
            left: w - s(324),
            top: h - s(64),
            right: w - s(218),
            bottom: h - s(22),
        },
    }
}

fn hit_test(state: &InstallerUiState, pt: POINT, w: i32, h: i32) -> HitTarget {
    let layout = compute_layout(w, h, state.dpi);
    if state.screen != Screen::Running && pt_in_rect(pt, layout.close_btn) {
        return HitTarget::Close;
    }
    match state.screen {
        Screen::Welcome => {
            if pt_in_rect(pt, layout.primary_btn) {
                return HitTarget::PrimaryBtn;
            }
            if pt_in_rect(pt, layout.secondary_btn) {
                return HitTarget::SecondaryBtn;
            }
            if state.flow == GuiFlow::Install && pt_in_rect(pt, layout.autostart_row) {
                return HitTarget::AutostartCheck;
            }
        }
        Screen::Done => {
            if state.flow == GuiFlow::Install && pt_in_rect(pt, layout.primary_btn) {
                return HitTarget::PrimaryBtn;
            }
            if state.flow == GuiFlow::Install && pt_in_rect(pt, layout.secondary_btn) {
                return HitTarget::SecondaryBtn;
            }
            if state.flow == GuiFlow::Uninstall && pt_in_rect(pt, layout.primary_btn) {
                return HitTarget::PrimaryBtn;
            }
        }
        Screen::Error => {
            if pt_in_rect(pt, layout.primary_btn) {
                return HitTarget::PrimaryBtn;
            }
        }
        Screen::Running => {}
    }
    if pt_in_rect(pt, layout.title_bar) {
        return HitTarget::TitleDrag;
    }
    HitTarget::None
}

unsafe fn make_font(height: i32, weight: u32) -> windows::Win32::Graphics::Gdi::HFONT {
    let face = HSTRING::from("Segoe UI");
    CreateFontW(
        height,
        0,
        0,
        0,
        weight as i32,
        0,
        0,
        0,
        DEFAULT_CHARSET.0 as u32,
        OUT_DEFAULT_PRECIS.0 as u32,
        CLIP_DEFAULT_PRECIS.0 as u32,
        CLEARTYPE_QUALITY.0 as u32,
        (DEFAULT_PITCH.0 | FF_SWISS.0) as u32,
        &face,
    )
}

unsafe fn draw_round_box(
    hdc: HDC,
    r: RECT,
    radius: i32,
    fill: COLORREF,
    border: COLORREF,
    border_w: i32,
) {
    let brush = CreateSolidBrush(fill);
    let pen = CreatePen(PS_SOLID, border_w, border);
    let old_b = SelectObject(hdc, brush);
    let old_p = SelectObject(hdc, pen);
    let _ = RoundRect(hdc, r.left, r.top, r.right, r.bottom, radius, radius);
    SelectObject(hdc, old_b);
    SelectObject(hdc, old_p);
    let _ = DeleteObject(brush);
    let _ = DeleteObject(pen);
}

unsafe fn draw_text_rect(hdc: HDC, text: &str, mut r: RECT, color: COLORREF, flags: DRAW_TEXT_FORMAT) {
    SetTextColor(hdc, color);
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    DrawTextW(hdc, &mut wide, &mut r, flags);
}

unsafe fn draw_brand_emblem(hdc: HDC, cx: i32, cy: i32, r_outer: i32, pulse_tick: u32, active: bool) {
    let bg = CreateSolidBrush(rgb(13, 24, 42));
    let ring = CreatePen(
        PS_SOLID,
        2,
        if active {
            rgb(16, 185, 129)
        } else {
            rgb(6, 182, 212)
        },
    );
    let old_b = SelectObject(hdc, bg);
    let old_p = SelectObject(hdc, ring);
    let _ = Ellipse(hdc, cx - r_outer, cy - r_outer, cx + r_outer, cy + r_outer);

    // Subtle animated outer ring when running
    if active {
        let phase = (pulse_tick % 24) as i32;
        let pulse_r = r_outer + 3 + (phase / 4);
        let null_b = CreateSolidBrush(rgb(11, 16, 29));
        let pulse_pen = CreatePen(PS_SOLID, 1, rgb(8, 120, 145));
        let prev_b = SelectObject(hdc, null_b);
        let prev_p = SelectObject(hdc, pulse_pen);
        let _ = MoveToEx(hdc, cx - pulse_r, cy, None);
        let _ = LineTo(hdc, cx - pulse_r + 3, cy);
        let _ = MoveToEx(hdc, cx + pulse_r - 3, cy, None);
        let _ = LineTo(hdc, cx + pulse_r, cy);
        SelectObject(hdc, prev_b);
        SelectObject(hdc, prev_p);
        let _ = DeleteObject(null_b);
        let _ = DeleteObject(pulse_pen);
    }

    // Minimal acoustic bars inside emblem
    let bar_pen = CreatePen(PS_SOLID, 2, rgb(0, 232, 255));
    let _ = SelectObject(hdc, bar_pen);
    let bar_h = [4, 8, 11, 7, 4];
    for (idx, &h) in bar_h.iter().enumerate() {
        let bx = cx - 8 + (idx as i32) * 4;
        let _ = MoveToEx(hdc, bx, cy - h / 2, None);
        let _ = LineTo(hdc, bx, cy + h / 2 + 1);
    }

    SelectObject(hdc, old_b);
    SelectObject(hdc, old_p);
    let _ = DeleteObject(bg);
    let _ = DeleteObject(ring);
    let _ = DeleteObject(bar_pen);
}

unsafe fn paint_window(hwnd: HWND, state: &InstallerUiState) {
    let mut ps = PAINTSTRUCT::default();
    let hdc = BeginPaint(hwnd, &mut ps);
    let mut rc = RECT::default();
    let _ = GetClientRect(hwnd, &mut rc);
    let w = rc.right - rc.left;
    let h = rc.bottom - rc.top;
    let dpi = state.dpi;
    let s = |v| sc(v, dpi);

    let mem_dc = CreateCompatibleDC(hdc);
    let mem_bmp = CreateCompatibleBitmap(hdc, w, h);
    let old_bmp = SelectObject(mem_dc, mem_bmp);
    let _ = SetBkMode(mem_dc, TRANSPARENT);

    // 1. Deep dark studio backdrop & subtle top glow band
    let bg_brush = CreateSolidBrush(rgb(10, 15, 28));
    FillRect(mem_dc, &rc, bg_brush);
    let _ = DeleteObject(bg_brush);

    let header_rect = RECT {
        left: 1,
        top: 1,
        right: w - 1,
        bottom: s(58),
    };
    let header_brush = CreateSolidBrush(rgb(14, 21, 38));
    FillRect(mem_dc, &header_rect, header_brush);
    let _ = DeleteObject(header_brush);

    let sep_pen = CreatePen(PS_SOLID, 1, rgb(28, 41, 68));
    let old_pen = SelectObject(mem_dc, sep_pen);
    let _ = MoveToEx(mem_dc, 0, s(58), None);
    let _ = LineTo(mem_dc, w, s(58));
    SelectObject(mem_dc, old_pen);
    let _ = DeleteObject(sep_pen);

    // Fonts
    let f_brand = make_font(-s(15), FW_BOLD.0);
    let f_badge = make_font(-s(10), FW_SEMIBOLD.0);
    let f_title = make_font(-s(22), FW_BOLD.0);
    let f_sub = make_font(-s(13), FW_NORMAL.0);
    let f_card_t = make_font(-s(13), FW_SEMIBOLD.0);
    let f_card_d = make_font(-s(11), FW_NORMAL.0);
    let f_btn = make_font(-s(13), FW_SEMIBOLD.0);

    // 2. Top Header Brand + Close button
    draw_brand_emblem(
        mem_dc,
        s(32),
        s(29),
        s(14),
        state.pulse_tick,
        state.screen == Screen::Running,
    );

    let old_font = SelectObject(mem_dc, f_brand);
    draw_text_rect(
        mem_dc,
        "180hz nc",
        RECT {
            left: s(54),
            top: s(15),
            right: s(150),
            bottom: s(43),
        },
        rgb(241, 245, 249),
        DT_LEFT | DT_VCENTER | DT_SINGLELINE,
    );

    let badge_rect = RECT {
        left: s(134),
        top: s(20),
        right: s(232),
        bottom: s(38),
    };
    draw_round_box(mem_dc, badge_rect, s(9), rgb(13, 46, 62), rgb(6, 182, 212), 1);
    let _ = SelectObject(mem_dc, f_badge);
    draw_text_rect(
        mem_dc,
        "STUDIO VOICE",
        badge_rect,
        rgb(103, 232, 249),
        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
    );

    let layout = compute_layout(w, h, dpi);
    if state.screen != Screen::Running {
        let close_bg = if state.hover == HitTarget::Close {
            rgb(127, 29, 29)
        } else {
            rgb(20, 29, 48)
        };
        let close_bd = if state.hover == HitTarget::Close {
            rgb(239, 68, 68)
        } else {
            rgb(41, 56, 86)
        };
        draw_round_box(mem_dc, layout.close_btn, s(8), close_bg, close_bd, 1);
        let _ = SelectObject(mem_dc, f_card_t);
        draw_text_rect(
            mem_dc,
            "×",
            layout.close_btn,
            rgb(226, 232, 240),
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
    }

    // 3. Body Screens
    match state.screen {
        Screen::Welcome => {
            let _ = SelectObject(mem_dc, f_title);
            let heading = if state.flow == GuiFlow::Uninstall {
                "Uninstall 180hz nc"
            } else {
                "Pure Studio Voice. Zero Noise."
            };
            draw_text_rect(
                mem_dc,
                heading,
                RECT {
                    left: s(28),
                    top: s(74),
                    right: w - s(28),
                    bottom: s(108),
                },
                rgb(248, 250, 252),
                DT_LEFT | DT_SINGLELINE,
            );

            let _ = SelectObject(mem_dc, f_sub);
            let sub = if state.flow == GuiFlow::Uninstall {
                "Removes 180hz nc binaries, shortcuts, and Windows startup integration."
            } else {
                "Clean real-time noise & echo cancellation with the 180Hz Mic virtual input."
            };
            draw_text_rect(
                mem_dc,
                sub,
                RECT {
                    left: s(28),
                    top: s(108),
                    right: w - s(28),
                    bottom: s(134),
                },
                rgb(148, 163, 184),
                DT_LEFT | DT_SINGLELINE,
            );

            if state.flow == GuiFlow::Install {
                let cards = [
                    (
                        "180Hz Mic Virtual Microphone (48,000 Hz)",
                        "Lossless studio endpoint configured with Windows enhancements off for Discord, Zoom & OBS.",
                        rgb(6, 182, 212),
                    ),
                    (
                        "Extreme Noise & Echo Cancellation",
                        "Suppresses fans, clicks, room bleed & speaker echo cleanly — clear human voice only.",
                        rgb(16, 185, 129),
                    ),
                    (
                        "Zero-Cracking Broadcast Voice",
                        "Peak-hold studio limiter & warm presence EQ — crisp, smooth speech with zero AI bloat.",
                        rgb(56, 189, 248),
                    ),
                ];

                for (idx, (title, desc, accent)) in cards.iter().enumerate() {
                    let top = s(142 + idx as i32 * 60);
                    let card_rect = RECT {
                        left: s(28),
                        top,
                        right: w - s(28),
                        bottom: top + s(52),
                    };
                    draw_round_box(mem_dc, card_rect, s(10), rgb(17, 24, 43), rgb(33, 47, 77), 1);
                    let bar = RECT {
                        left: card_rect.left + s(10),
                        top: card_rect.top + s(12),
                        right: card_rect.left + s(14),
                        bottom: card_rect.bottom - s(12),
                    };
                    let ab = CreateSolidBrush(*accent);
                    FillRect(mem_dc, &bar, ab);
                    let _ = DeleteObject(ab);

                    let _ = SelectObject(mem_dc, f_card_t);
                    draw_text_rect(
                        mem_dc,
                        title,
                        RECT {
                            left: card_rect.left + s(24),
                            top: card_rect.top + s(8),
                            right: card_rect.right - s(14),
                            bottom: card_rect.top + s(27),
                        },
                        rgb(241, 245, 249),
                        DT_LEFT | DT_SINGLELINE,
                    );
                    let _ = SelectObject(mem_dc, f_card_d);
                    draw_text_rect(
                        mem_dc,
                        desc,
                        RECT {
                            left: card_rect.left + s(24),
                            top: card_rect.top + s(28),
                            right: card_rect.right - s(14),
                            bottom: card_rect.bottom - s(6),
                        },
                        rgb(148, 163, 184),
                        DT_LEFT | DT_SINGLELINE,
                    );
                }

                // Autostart checkbox row
                let box_r = RECT {
                    left: layout.autostart_row.left,
                    top: layout.autostart_row.top + s(8),
                    right: layout.autostart_row.left + s(18),
                    bottom: layout.autostart_row.top + s(26),
                };
                draw_round_box(
                    mem_dc,
                    box_r,
                    s(5),
                    if state.autostart_checked {
                        rgb(6, 182, 212)
                    } else {
                        rgb(22, 31, 52)
                    },
                    rgb(56, 189, 248),
                    1,
                );
                if state.autostart_checked {
                    let _ = SelectObject(mem_dc, f_card_t);
                    draw_text_rect(
                        mem_dc,
                        "✓",
                        box_r,
                        rgb(7, 17, 30),
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                    );
                }
                let _ = SelectObject(mem_dc, f_sub);
                draw_text_rect(
                    mem_dc,
                    "Start 180hz nc automatically with Windows (minimized to tray)",
                    RECT {
                        left: box_r.right + s(10),
                        top: layout.autostart_row.top,
                        right: layout.autostart_row.right,
                        bottom: layout.autostart_row.bottom,
                    },
                    rgb(203, 213, 225),
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                );
            } else {
                let card = RECT {
                    left: s(28),
                    top: s(156),
                    right: w - s(28),
                    bottom: s(258),
                };
                draw_round_box(mem_dc, card, s(12), rgb(24, 24, 40), rgb(71, 45, 58), 1);
                let _ = SelectObject(mem_dc, f_card_d);
                draw_text_rect(
                    mem_dc,
                    "Click Uninstall below to cleanly stop running instances and remove 180hz nc from C:\\Program Files\\180hz nc\\.",
                    RECT {
                        left: card.left + s(20),
                        top: card.top + s(28),
                        right: card.right - s(20),
                        bottom: card.bottom - s(20),
                    },
                    rgb(203, 213, 225),
                    DT_LEFT | DT_WORDBREAK,
                );
            }

            // Secondary Cancel button
            let sec_bg = if state.hover == HitTarget::SecondaryBtn {
                rgb(30, 41, 68)
            } else {
                rgb(18, 26, 46)
            };
            draw_round_box(
                mem_dc,
                layout.secondary_btn,
                s(10),
                sec_bg,
                rgb(51, 65, 95),
                1,
            );
            let _ = SelectObject(mem_dc, f_btn);
            draw_text_rect(
                mem_dc,
                "Cancel",
                layout.secondary_btn,
                rgb(203, 213, 225),
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );

            // Primary Install / Uninstall button
            let (pri_bg, pri_bd, pri_txt_c, pri_label) = if state.flow == GuiFlow::Uninstall {
                (
                    if state.hover == HitTarget::PrimaryBtn {
                        rgb(220, 38, 38)
                    } else {
                        rgb(185, 28, 28)
                    },
                    rgb(248, 113, 113),
                    rgb(255, 255, 255),
                    "Uninstall",
                )
            } else {
                (
                    if state.hover == HitTarget::PrimaryBtn {
                        rgb(14, 211, 238)
                    } else {
                        rgb(6, 182, 212)
                    },
                    rgb(103, 232, 249),
                    rgb(7, 17, 30),
                    "Install 180hz nc",
                )
            };
            draw_round_box(mem_dc, layout.primary_btn, s(10), pri_bg, pri_bd, 1);
            draw_text_rect(
                mem_dc,
                pri_label,
                layout.primary_btn,
                pri_txt_c,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
        }

        Screen::Running => {
            let _ = SelectObject(mem_dc, f_title);
            let head = if state.flow == GuiFlow::Uninstall {
                "Removing 180hz nc..."
            } else {
                "Installing 180hz nc..."
            };
            draw_text_rect(
                mem_dc,
                head,
                RECT {
                    left: s(28),
                    top: s(78),
                    right: w - s(110),
                    bottom: s(112),
                },
                rgb(248, 250, 252),
                DT_LEFT | DT_SINGLELINE,
            );

            draw_text_rect(
                mem_dc,
                &format!("{}%", state.percent),
                RECT {
                    left: w - s(110),
                    top: s(78),
                    right: w - s(28),
                    bottom: s(112),
                },
                rgb(34, 211, 238),
                DT_LEFT | DT_SINGLELINE,
            );

            let _ = SelectObject(mem_dc, f_sub);
            draw_text_rect(
                mem_dc,
                &state.status_text,
                RECT {
                    left: s(28),
                    top: s(114),
                    right: w - s(28),
                    bottom: s(138),
                },
                rgb(148, 163, 184),
                DT_LEFT | DT_SINGLELINE,
            );

            // Progress Track & Glow Fill
            let track = RECT {
                left: s(28),
                top: s(148),
                right: w - s(28),
                bottom: s(162),
            };
            draw_round_box(mem_dc, track, s(7), rgb(22, 31, 52), rgb(41, 58, 92), 1);
            let track_w = (track.right - track.left - 4).max(1);
            let fill_w = ((track_w as f32 * (state.visual_percent.clamp(2.0, 100.0) / 100.0)) as i32)
                .clamp(s(12), track_w);
            let fill = RECT {
                left: track.left + 2,
                top: track.top + 2,
                right: track.left + 2 + fill_w,
                bottom: track.bottom - 2,
            };
            let fill_color = if state.percent >= 90 {
                rgb(16, 185, 129)
            } else {
                rgb(6, 182, 212)
            };
            draw_round_box(mem_dc, fill, s(5), fill_color, fill_color, 1);

            // Step checklist panel
            let panel = RECT {
                left: s(28),
                top: s(182),
                right: w - s(28),
                bottom: h - s(30),
            };
            draw_round_box(mem_dc, panel, s(12), rgb(15, 22, 39), rgb(31, 45, 74), 1);

            let steps: &[&str] = if state.flow == GuiFlow::Uninstall {
                &[
                    "Stopping active background instances",
                    "Removing shortcuts and registry keys",
                    "Cleaning up application folder",
                ]
            } else {
                &[
                    "Verifying security publisher certificate",
                    "Deploying 180hz nc application & shortcuts",
                    "Installing virtual audio driver",
                    "Configuring '180Hz Mic' at 48,000 Hz (SysFx off)",
                    "Registering startup & uninstall entries",
                ]
            };

            for (idx, label) in steps.iter().enumerate() {
                let row_top = panel.top + s(18 + idx as i32 * 38);
                let (marker, m_col, t_col) = if idx < state.active_step {
                    ("✓", rgb(52, 211, 153), rgb(203, 213, 225))
                } else if idx == state.active_step {
                    ("●", rgb(34, 211, 238), rgb(248, 250, 252))
                } else {
                    ("○", rgb(71, 85, 105), rgb(100, 116, 139))
                };
                let _ = SelectObject(mem_dc, f_card_t);
                draw_text_rect(
                    mem_dc,
                    marker,
                    RECT {
                        left: panel.left + s(18),
                        top: row_top,
                        right: panel.left + s(40),
                        bottom: row_top + s(26),
                    },
                    m_col,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                );
                let _ = SelectObject(mem_dc, f_sub);
                draw_text_rect(
                    mem_dc,
                    label,
                    RECT {
                        left: panel.left + s(46),
                        top: row_top,
                        right: panel.right - s(16),
                        bottom: row_top + s(26),
                    },
                    t_col,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                );
            }
        }

        Screen::Done => {
            let badge = RECT {
                left: s(28),
                top: s(78),
                right: s(72),
                bottom: s(122),
            };
            draw_round_box(mem_dc, badge, s(22), rgb(10, 56, 46), rgb(16, 185, 129), 2);
            let _ = SelectObject(mem_dc, f_title);
            draw_text_rect(
                mem_dc,
                "✓",
                badge,
                rgb(52, 211, 153),
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );

            let done_title = if state.flow == GuiFlow::Uninstall {
                "180hz nc Uninstalled"
            } else {
                "180hz nc is Ready"
            };
            draw_text_rect(
                mem_dc,
                done_title,
                RECT {
                    left: s(86),
                    top: s(82),
                    right: w - s(28),
                    bottom: s(116),
                },
                rgb(248, 250, 252),
                DT_LEFT | DT_SINGLELINE,
            );

            let summary = RECT {
                left: s(28),
                top: s(142),
                right: w - s(28),
                bottom: h - s(92),
            };
            draw_round_box(mem_dc, summary, s(12), rgb(16, 24, 43), rgb(30, 64, 72), 1);

            let _ = SelectObject(mem_dc, f_card_t);
            let headline = if state.flow == GuiFlow::Uninstall {
                "Cleanup Complete"
            } else {
                "Microphone Ready: 180Hz Mic (180Hz NC)"
            };
            draw_text_rect(
                mem_dc,
                headline,
                RECT {
                    left: summary.left + s(20),
                    top: summary.top + s(20),
                    right: summary.right - s(20),
                    bottom: summary.top + s(46),
                },
                rgb(52, 211, 153),
                DT_LEFT | DT_SINGLELINE,
            );

            let _ = SelectObject(mem_dc, f_sub);
            let detail = if state.flow == GuiFlow::Uninstall {
                "180hz nc has been removed cleanly from your system."
            } else {
                "• Application installed to C:\\Program Files\\180hz nc\\\n\
                 • Virtual mic configured as '180Hz Mic' at 48,000 Hz (SysFx off)\n\
                 • Noise & Echo Cancellation + Broadcast Limiter enabled by default\n\n\
                 Select '180Hz Mic' as your Input Microphone in Discord, Zoom, or OBS."
            };
            draw_text_rect(
                mem_dc,
                detail,
                RECT {
                    left: summary.left + s(20),
                    top: summary.top + s(56),
                    right: summary.right - s(20),
                    bottom: summary.bottom - s(16),
                },
                rgb(203, 213, 225),
                DT_LEFT | DT_WORDBREAK,
            );

            let _ = SelectObject(mem_dc, f_btn);
            if state.flow == GuiFlow::Install {
                let sec_bg = if state.hover == HitTarget::SecondaryBtn {
                    rgb(30, 41, 68)
                } else {
                    rgb(18, 26, 46)
                };
                draw_round_box(mem_dc, layout.secondary_btn, s(10), sec_bg, rgb(51, 65, 95), 1);
                draw_text_rect(
                    mem_dc,
                    "Close",
                    layout.secondary_btn,
                    rgb(203, 213, 225),
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                );

                let pri_bg = if state.hover == HitTarget::PrimaryBtn {
                    rgb(52, 211, 153)
                } else {
                    rgb(16, 185, 129)
                };
                draw_round_box(
                    mem_dc,
                    layout.primary_btn,
                    s(10),
                    pri_bg,
                    rgb(110, 231, 183),
                    1,
                );
                draw_text_rect(
                    mem_dc,
                    "Launch 180hz nc",
                    layout.primary_btn,
                    rgb(6, 22, 18),
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                );
            } else {
                let pri_bg = if state.hover == HitTarget::PrimaryBtn {
                    rgb(14, 211, 238)
                } else {
                    rgb(6, 182, 212)
                };
                draw_round_box(
                    mem_dc,
                    layout.primary_btn,
                    s(10),
                    pri_bg,
                    rgb(103, 232, 249),
                    1,
                );
                draw_text_rect(
                    mem_dc,
                    "Finish",
                    layout.primary_btn,
                    rgb(7, 17, 30),
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                );
            }
        }

        Screen::Error => {
            let _ = SelectObject(mem_dc, f_title);
            draw_text_rect(
                mem_dc,
                "Setup Encountered an Error",
                RECT {
                    left: s(28),
                    top: s(82),
                    right: w - s(28),
                    bottom: s(118),
                },
                rgb(248, 113, 113),
                DT_LEFT | DT_SINGLELINE,
            );
            let card = RECT {
                left: s(28),
                top: s(136),
                right: w - s(28),
                bottom: h - s(92),
            };
            draw_round_box(mem_dc, card, s(12), rgb(34, 18, 26), rgb(153, 27, 27), 1);
            let _ = SelectObject(mem_dc, f_sub);
            draw_text_rect(
                mem_dc,
                &state.error_text,
                RECT {
                    left: card.left + s(18),
                    top: card.top + s(18),
                    right: card.right - s(18),
                    bottom: card.bottom - s(18),
                },
                rgb(254, 202, 202),
                DT_LEFT | DT_WORDBREAK,
            );
            let _ = SelectObject(mem_dc, f_btn);
            draw_round_box(
                mem_dc,
                layout.primary_btn,
                s(10),
                rgb(51, 65, 85),
                rgb(100, 116, 139),
                1,
            );
            draw_text_rect(
                mem_dc,
                "Close",
                layout.primary_btn,
                rgb(241, 245, 249),
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
        }
    }

    // 4. Crisp outer frame border
    let frame_pen = CreatePen(PS_SOLID, 1, rgb(32, 50, 82));
    let null_brush = windows::Win32::Graphics::Gdi::GetStockObject(
        windows::Win32::Graphics::Gdi::NULL_BRUSH,
    );
    let old_fb = SelectObject(mem_dc, null_brush);
    let old_fp = SelectObject(mem_dc, frame_pen);
    let _ = Rectangle(mem_dc, 0, 0, w, h);
    SelectObject(mem_dc, old_fb);
    SelectObject(mem_dc, old_fp);
    let _ = DeleteObject(frame_pen);

    let _ = SelectObject(mem_dc, old_font);
    let _ = DeleteObject(f_brand);
    let _ = DeleteObject(f_badge);
    let _ = DeleteObject(f_title);
    let _ = DeleteObject(f_sub);
    let _ = DeleteObject(f_card_t);
    let _ = DeleteObject(f_card_d);
    let _ = DeleteObject(f_btn);

    let _ = BitBlt(hdc, 0, 0, w, h, mem_dc, 0, 0, SRCCOPY);
    SelectObject(mem_dc, old_bmp);
    let _ = DeleteObject(mem_bmp);
    let _ = DeleteDC(mem_dc);
    let _ = EndPaint(hwnd, &ps);
}

fn start_worker(hwnd: HWND, state: &mut InstallerUiState) {
    state.screen = Screen::Running;
    state.percent = 5;
    state.visual_percent = 5.0;
    state.active_step = 0;
    state.status_text = if state.flow == GuiFlow::Uninstall {
        "Stopping running processes...".to_string()
    } else {
        "Preparing studio installation...".to_string()
    };

    let autostart = state.initial_autostart.unwrap_or(state.autostart_checked);
    let shared_prog = Arc::clone(&state.shared_progress);
    let shared_done = Arc::clone(&state.shared_done);
    let run_fn = state.run_worker;
    let hwnd_raw = hwnd.0 as isize;

    std::thread::spawn(move || {
        let sp = Arc::clone(&shared_prog);
        let cb: ProgressCallback =
            Box::new(move |pct, step, text| {
                if let Ok(mut g) = sp.lock() {
                    *g = Some(ProgressPayload {
                        percent: pct,
                        step_idx: step,
                        status: text.to_string(),
                    });
                }
                unsafe {
                    let _ = PostMessageW(
                        HWND(hwnd_raw as *mut _),
                        WM_APP_PROGRESS,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            });

        let result = run_fn(autostart, cb);
        if let Ok(mut g) = shared_done.lock() {
            *g = Some(match result {
                Ok(exe) => DonePayload {
                    success: true,
                    message: String::new(),
                    exe_path: exe,
                },
                Err(err) => DonePayload {
                    success: false,
                    message: err,
                    exe_path: None,
                },
            });
        }
        unsafe {
            let _ = PostMessageW(
                HWND(hwnd_raw as *mut _),
                WM_APP_DONE,
                WPARAM(0),
                LPARAM(0),
            );
        }
    });
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            UI_STATE.with(|cell| {
                if let Some(ref state) = *cell.borrow() {
                    paint_window(hwnd, state);
                }
            });
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let mut is_hand = false;
            UI_STATE.with(|cell| {
                if let Some(ref state) = *cell.borrow() {
                    is_hand = matches!(
                        state.hover,
                        HitTarget::Close
                            | HitTarget::PrimaryBtn
                            | HitTarget::SecondaryBtn
                            | HitTarget::AutostartCheck
                    );
                }
            });
            if is_hand {
                if let Ok(cur) = LoadCursorW(HINSTANCE::default(), IDC_HAND) {
                    windows::Win32::UI::WindowsAndMessaging::SetCursor(cur);
                    return LRESULT(1);
                }
            } else if let Ok(cur) = LoadCursorW(HINSTANCE::default(), IDC_ARROW) {
                windows::Win32::UI::WindowsAndMessaging::SetCursor(cur);
                return LRESULT(1);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_MOUSEMOVE => {
            let mut pt = POINT::default();
            if GetCursorPos(&mut pt).is_ok() && ScreenToClient(hwnd, &mut pt).as_bool() {
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                UI_STATE.with(|cell| {
                    if let Some(ref mut state) = *cell.borrow_mut() {
                        let next_hover = hit_test(state, pt, rc.right, rc.bottom);
                        if next_hover != state.hover {
                            state.hover = next_hover;
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    }
                });
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let mut pt = POINT::default();
            if GetCursorPos(&mut pt).is_ok() && ScreenToClient(hwnd, &mut pt).as_bool() {
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                let mut action = HitTarget::None;
                UI_STATE.with(|cell| {
                    if let Some(ref state) = *cell.borrow() {
                        action = hit_test(state, pt, rc.right, rc.bottom);
                    }
                });
                match action {
                    HitTarget::TitleDrag => {
                        let _ = ReleaseCapture();
                        let _ = SendMessageW(hwnd, WM_NCLBUTTONDOWN, WPARAM(HTCAPTION as usize), LPARAM(0));
                    }
                    HitTarget::Close | HitTarget::SecondaryBtn => {
                        let _ = DestroyWindow(hwnd);
                    }
                    HitTarget::AutostartCheck => {
                        UI_STATE.with(|cell| {
                            if let Some(ref mut state) = *cell.borrow_mut() {
                                state.autostart_checked = !state.autostart_checked;
                            }
                        });
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    HitTarget::PrimaryBtn => {
                        let mut should_close = false;
                        let mut launch_path: Option<PathBuf> = None;
                        UI_STATE.with(|cell| {
                            if let Some(ref mut state) = *cell.borrow_mut() {
                                match state.screen {
                                    Screen::Welcome => start_worker(hwnd, state),
                                    Screen::Done => {
                                        launch_path = state.installed_exe.clone();
                                        should_close = true;
                                    }
                                    Screen::Error => should_close = true,
                                    Screen::Running => {}
                                }
                            }
                        });
                        let _ = InvalidateRect(hwnd, None, false);
                        if let Some(exe) = launch_path {
                            let _ = std::process::Command::new(exe).spawn();
                        }
                        if should_close {
                            let _ = DestroyWindow(hwnd);
                        }
                    }
                    HitTarget::None => {}
                }
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_ANIM_ID {
                UI_STATE.with(|cell| {
                    if let Some(ref mut state) = *cell.borrow_mut() {
                        state.pulse_tick = state.pulse_tick.wrapping_add(1);
                        if state.screen == Screen::Running {
                            let target = state.percent as f32;
                            if (target - state.visual_percent).abs() > 0.2 {
                                state.visual_percent += (target - state.visual_percent) * 0.25;
                            } else {
                                state.visual_percent = target;
                            }
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    }
                });
            }
            LRESULT(0)
        }
        WM_APP_PROGRESS => {
            UI_STATE.with(|cell| {
                if let Some(ref mut state) = *cell.borrow_mut() {
                    let payload = state.shared_progress.lock().ok().and_then(|mut g| g.take());
                    if let Some(p) = payload {
                        state.percent = p.percent.min(100);
                        state.active_step = p.step_idx;
                        state.status_text = p.status;
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
            });
            LRESULT(0)
        }
        WM_APP_DONE => {
            UI_STATE.with(|cell| {
                if let Some(ref mut state) = *cell.borrow_mut() {
                    let payload = state.shared_done.lock().ok().and_then(|mut g| g.take());
                    if let Some(d) = payload {
                        if d.success {
                            state.percent = 100;
                            state.visual_percent = 100.0;
                            state.installed_exe = d.exe_path;
                            state.screen = Screen::Done;
                        } else {
                            state.error_text = d.message;
                            state.screen = Screen::Error;
                        }
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
            });
            LRESULT(0)
        }
        WM_CLOSE => {
            let mut allow_close = true;
            UI_STATE.with(|cell| {
                if let Some(ref state) = *cell.borrow() {
                    if state.screen == Screen::Running {
                        allow_close = false;
                    }
                }
            });
            if allow_close {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub fn run_gui_installer(
    flow: GuiFlow,
    initial_autostart: Option<bool>,
    run_worker: WorkerFn,
) -> Result<(), String> {
    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(PCWSTR::null())
            .map(|h| HINSTANCE(h.0))
            .unwrap_or_default();

        // Read system DPI cleanly
        let screen_dc = windows::Win32::Graphics::Gdi::GetDC(HWND::default());
        let dpi = if !screen_dc.is_invalid() {
            let d = GetDeviceCaps(screen_dc, LOGPIXELSX);
            let _ = windows::Win32::Graphics::Gdi::ReleaseDC(HWND::default(), screen_dc);
            if d > 0 { d } else { 96 }
        } else {
            96
        };

        let win_w = sc(BASE_W, dpi);
        let win_h = sc(BASE_H, dpi);
        let screen_w = GetSystemMetrics(SM_CXSCREEN);
        let screen_h = GetSystemMetrics(SM_CYSCREEN);
        let x = ((screen_w - win_w) / 2).max(0);
        let y = ((screen_h - win_h) / 2).max(0);

        let class_name = HSTRING::from("180hzNcSetupWindowClass");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinst,
            hCursor: LoadCursorW(HINSTANCE::default(), IDC_ARROW).unwrap_or_default(),
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassExW(&wc);

        let state = Box::new(InstallerUiState {
            flow,
            screen: Screen::Welcome,
            autostart_checked: initial_autostart.unwrap_or(true),
            percent: 0,
            visual_percent: 0.0,
            active_step: 0,
            status_text: String::new(),
            error_text: String::new(),
            installed_exe: None,
            hover: HitTarget::None,
            pulse_tick: 0,
            dpi,
            shared_progress: Arc::new(Mutex::new(None)),
            shared_done: Arc::new(Mutex::new(None)),
            initial_autostart,
            run_worker,
        });

        UI_STATE.with(|cell| {
            *cell.borrow_mut() = Some(state);
        });

        let win_title = HSTRING::from("180hz nc Setup");
        let hwnd = CreateWindowExW(
            Default::default(),
            &class_name,
            &win_title,
            WS_POPUP | WS_VISIBLE | WS_CLIPCHILDREN,
            x,
            y,
            win_w,
            win_h,
            None,
            None,
            hinst,
            None,
        )
        .map_err(|e| format!("Failed to create installer UI window: {}", e))?;

        let rgn = CreateRoundRectRgn(0, 0, win_w + 1, win_h + 1, sc(16, dpi), sc(16, dpi));
        let _ = SetWindowRgn(hwnd, rgn, true);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetTimer(hwnd, TIMER_ANIM_ID, 33, None);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        UI_STATE.with(|cell| {
            *cell.borrow_mut() = None;
        });
    }
    Ok(())
}
