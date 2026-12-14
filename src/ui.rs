//! Win32 desktop UI (Windows only, `--features gui`).
//!
//! Dark Gruvbox-inspired theme with a Fluent-style dockable left panel of
//! collapsible drawers, a results list, and plain-English tooltips.

#![cfg(all(windows, feature = "gui"))]

use crate::compare::{compare, Threshold};
use crate::profiler::{run_target, RunConfig};
use crate::report::render_comparison_console;
use crate::store::{RunRecord, Store};
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Mutex;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::core::PCWSTR;
use windows_sys::Win32::Graphics::Gdi::{
    CreateSolidBrush, ScreenToClient, SetBkColor, SetTextColor, HBRUSH,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{
    InitCommonControlsEx, ICC_WIN95_CLASSES, LVITEMW, LVCOLUMNW, LVM_INSERTCOLUMNW,
    LVM_INSERTITEMW, LVM_SETEXTENDEDLISTVIEWSTYLE, LVCF_TEXT, LVCF_WIDTH,
    LVS_EX_FULLROWSELECT, LVS_EX_GRIDLINES, LVS_REPORT, TTM_ADDTOOLW, TTF_IDISHWND,
    TTF_SUBCLASS, TTTOOLINFOW, INITCOMMONCONTROLSEX,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

// Gruvbox Dark palette + crimson accent.
const BG: u32 = 0x00211D1D; // #1D2021
const PANEL: u32 = 0x00282828; // #282828
const PANEL2: u32 = 0x003C3836; // #3C3836
const FG: u32 = 0x00B2DBEB; // #EBDBB2
const MUTED: u32 = 0x00928374; // #928374
const CRIMSON: u32 = 0x003449FB; // #FB4934
const GREEN: u32 = 0x0026BB8B; // #B8BB26
const YELLOW: u32 = 0x00D8A657; // #D8A657

const WM_APP_DONE: u32 = WM_APP + 1;

const ID_DOCK: usize = 100;
const ID_RUN: usize = 101;
const ID_BASELINE: usize = 102;
const ID_COMPARE: usize = 103;
const ID_LIST: usize = 104;
const ID_STATUS: usize = 105;
const ID_EDIT_CMD: usize = 110;
const ID_EDIT_ARGS: usize = 111;
const ID_EDIT_DIR: usize = 112;
const ID_EDIT_TAG: usize = 113;
const ID_EDIT_TIMEOUT: usize = 114;
const ID_EDIT_INTERVAL: usize = 115;
const ID_EDIT_SPIKE: usize = 116;
const ID_EDIT_THRESHOLD: usize = 117;
const ID_EDIT_FRAMELOG: usize = 118;
const ID_DRAWER_TARGET: usize = 200;
const ID_DRAWER_OPTS: usize = 201;
const ID_DRAWER_ACTIONS: usize = 202;

fn wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

fn class(name: &str) -> Vec<u16> {
    wide(name)
}

fn cw(s: &str) -> PCWSTR {
    // UI strings are tiny and created once at startup; leaking is fine.
    let v: Vec<u16> = wide(s);
    Box::leak(v.into_boxed_slice()).as_ptr() as PCWSTR
}

struct Theme {
    #[allow(dead_code)]
    bg: HBRUSH,
    #[allow(dead_code)]
    panel: HBRUSH,
    panel2: HBRUSH,
    #[allow(dead_code)]
    crimson: HBRUSH,
}

#[allow(dead_code)]
const MUTED_REF: u32 = MUTED;
#[allow(dead_code)]
const GREEN_REF: u32 = GREEN;
#[allow(dead_code)]
const YELLOW_REF: u32 = YELLOW;

struct App {
    hwnd: HWND,
    dock: HWND,
    list: HWND,
    status: HWND,
    edits: Vec<(usize, HWND)>,
    drawers: Vec<(HWND, HWND)>, // (header button, container)
    theme: Theme,
    tips: HWND,
    results: std::sync::Arc<Mutex<Option<String>>>,
}

fn get_text(hwnd: HWND) -> String {
    let len = unsafe { GetWindowTextLengthW(hwnd) } as usize + 1;
    let mut buf = vec![0u16; len];
    unsafe {
        GetWindowTextW(hwnd, buf.as_mut_ptr(), len as i32);
    }
    String::from_utf16_lossy(&buf[..buf.len().saturating_sub(1)])
}

fn parse_f64(hwnd: HWND) -> Option<f64> {
    get_text(hwnd).trim().parse().ok()
}

fn parse_u64(hwnd: HWND) -> Option<u64> {
    get_text(hwnd).trim().parse().ok()
}

fn edit_value(app: &App, id: usize) -> String {
    app.edits
        .iter()
        .find(|(i, _)| *i == id)
        .map(|(_, h)| get_text(*h))
        .unwrap_or_default()
}

fn add_tip(app: &App, control: HWND, text: &str) {
    let mut ti: TTTOOLINFOW = unsafe { std::mem::zeroed() };
    ti.cbSize = std::mem::size_of::<TTTOOLINFOW>() as u32;
    ti.uFlags = TTF_SUBCLASS | TTF_IDISHWND;
    ti.hwnd = app.hwnd;
    ti.uId = control as usize;
    let mut w = wide(text);
    ti.lpszText = w.as_mut_ptr();
    unsafe {
        SendMessageW(app.tips, TTM_ADDTOOLW, 0, &ti as *const _ as LPARAM);
    }
}

fn make_button(parent: HWND, id: usize, x: i32, y: i32, w: i32, h: i32, label: &str) -> HWND {
    unsafe {
        CreateWindowExW(
            0,
            cw("BUTTON"),
            cw(label),
            WS_CHILD | WS_VISIBLE | BS_PUSHBUTTON,
            x,
            y,
            w,
            h,
            parent,
            id as HMENU,
            GetModuleHandleW(std::ptr::null()),
            std::ptr::null(),
        )
    }
}

fn make_edit(parent: HWND, id: usize, x: i32, y: i32, w: i32, h: i32, text: &str) -> HWND {
    unsafe {
        CreateWindowExW(
            WS_EX_CLIENTEDGE,
            cw("EDIT"),
            cw(text),
            WS_CHILD | WS_VISIBLE | ES_AUTOHSCROLL,
            x,
            y,
            w,
            h,
            parent,
            id as HMENU,
            GetModuleHandleW(std::ptr::null()),
            std::ptr::null(),
        )
    }
}

fn make_static(parent: HWND, x: i32, y: i32, w: i32, h: i32, text: &str) -> HWND {
    unsafe {
        CreateWindowExW(
            0,
            cw("STATIC"),
            cw(text),
            WS_CHILD | WS_VISIBLE,
            x,
            y,
            w,
            h,
            parent,
            std::ptr::null_mut(),
            GetModuleHandleW(std::ptr::null()),
            std::ptr::null(),
        )
    }
}

fn layout_drawer(app: &App, header: HWND, container: HWND) {
    let visible = unsafe { IsWindowVisible(container) } != 0;
    let mut rc: RECT = unsafe { std::mem::zeroed() };
    unsafe { GetWindowRect(header, &mut rc) };
    let mut pt = POINT { x: rc.left, y: rc.bottom };
    unsafe { ScreenToClient(app.dock, &mut pt) };
    unsafe {
        MoveWindow(container, pt.x, pt.y, 280, if visible { 150 } else { 0 }, 1);
        // reposition subsequent drawers below
        let mut y = pt.y + if visible { 150 } else { 30 };
        for (h, c) in &app.drawers {
            if *h == header {
                continue;
            }
            MoveWindow(*h, 10, y, 280, 26, 1);
            let vis = IsWindowVisible(*c) != 0;
            let mut rcc: RECT = std::mem::zeroed();
            GetWindowRect(*h, &mut rcc);
            let mut p2 = POINT { x: rcc.left, y: rcc.bottom };
            ScreenToClient(app.dock, &mut p2);
            MoveWindow(*c, p2.x, p2.y, 280, if vis { 150 } else { 0 }, 1);
            y = p2.y + if vis { 150 } else { 30 };
        }
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let app_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const App };
    if app_ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let app = unsafe { &*app_ptr };
    match msg {
        WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORBTN => {
            let hdc = wparam as _;
            unsafe {
                SetTextColor(hdc, FG);
                SetBkColor(hdc, PANEL);
            }
            return app.theme.panel2 as LRESULT;
        }
        WM_COMMAND => {
            let id = (wparam & 0xFFFF) as usize;
            let code = (wparam >> 16) as u16;
            if code == BN_CLICKED {
                match id {
                    ID_RUN => do_run(app),
                    ID_BASELINE => do_run_and_baseline(app),
                    ID_COMPARE => do_compare(app),
                    ID_DRAWER_TARGET | ID_DRAWER_OPTS | ID_DRAWER_ACTIONS => {
                        if let Some((h, c)) = app.drawers.iter().find(|(h, _)| {
                            *h as usize == id
                        }) {
                            let vis = unsafe { IsWindowVisible(*c) } != 0;
                            unsafe { ShowWindow(*c, if vis { SW_HIDE } else { SW_SHOW }) };
                            layout_drawer(app, *h, *c);
                        }
                    }
                    _ => {}
                }
            }
            0
        }
        WM_APP_DONE => {
            let text = app.results.lock().unwrap().take().unwrap_or_default();
            set_status(app, &text);
            populate_list(app, &text);
            0
        }
        WM_SIZE => {
            let w = (lparam & 0xFFFF) as i32;
            let h = (lparam >> 16) as i32;
            unsafe {
                MoveWindow(app.dock, 0, 0, 300, h, 1);
                MoveWindow(app.list, 308, 8, w - 316, h - 60, 1);
                MoveWindow(app.status, 308, h - 46, w - 316, 38, 1);
            }
            0
        }
        WM_DESTROY => unsafe {
            PostQuitMessage(0);
            0
        },
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn set_status(app: &App, text: &str) {
    let w = wide(&text.chars().take(400).collect::<String>());
    unsafe { SetWindowTextW(app.status, w.as_ptr()) };
}

fn populate_list(app: &App, text: &str) {
    unsafe {
        SendMessageW(app.list, WM_SETREDRAW, 0, 0);
        // clear
        SendMessageW(app.list, LVM_DELETEALLITEMS, 0, 0);
        for (i, line) in text.lines().enumerate() {
            if line.trim().is_empty() || line.contains("metric ") || line.contains("----") {
                continue;
            }
            let mut w = wide(line.trim());
            let mut item: LVITEMW = std::mem::zeroed();
            item.mask = LVIF_TEXT;
            item.iItem = i as i32;
            item.iSubItem = 0;
            item.pszText = w.as_mut_ptr();
            SendMessageW(app.list, LVM_INSERTITEMW, 0, &item as *const _ as LPARAM);
        }
        SendMessageW(app.list, WM_SETREDRAW, 1, 0);
    }
}

const LVIF_TEXT: u32 = 0x1;
const LVM_DELETEALLITEMS: u32 = LVM_FIRST + 8;
const LVM_FIRST: u32 = 0x1000;
const WS_EX_CLIENTEDGE: u32 = 0x200;
const ES_AUTOHSCROLL: u32 = 0x80;
const BN_CLICKED: u16 = 0;
const GWLP_USERDATA: i32 = -21;
const SW_HIDE: i32 = 0;
const SW_SHOW: i32 = 5;
const WM_SETREDRAW: u32 = 0x000B;

fn collect_config(app: &App) -> Result<RunConfig, String> {
    let cmd_text = edit_value(app, ID_EDIT_CMD);
    if cmd_text.trim().is_empty() {
        return Err("Enter a target executable or command first.".into());
    }
    let mut command = vec![cmd_text.trim().to_string()];
    let args = edit_value(app, ID_EDIT_ARGS);
    for a in args.split_whitespace() {
        command.push(a.to_string());
    }
    let dir = edit_value(app, ID_EDIT_DIR);
    Ok(RunConfig {
        working_dir: if dir.trim().is_empty() {
            None
        } else {
            Some(PathBuf::from(dir.trim()))
        },
        timeout_secs: parse_u64(
            app.edits.iter().find(|(i, _)| *i == ID_EDIT_TIMEOUT).map(|(_, h)| *h).unwrap(),
        ),
        sample_interval_ms: parse_u64(
            app.edits.iter().find(|(i, _)| *i == ID_EDIT_INTERVAL).map(|(_, h)| *h).unwrap(),
        )
        .unwrap_or(100),
        frame_log: {
            let f = edit_value(app, ID_EDIT_FRAMELOG);
            if f.trim().is_empty() {
                None
            } else {
                Some(PathBuf::from(f.trim()))
            }
        },
        spike_ms: app
            .edits
            .iter()
            .find(|(i, _)| *i == ID_EDIT_SPIKE)
            .and_then(|(_, h)| parse_f64(*h)),
        command,
        ..Default::default()
    })
}

fn do_run(app: &App) {
    do_run_inner(app, false);
}

fn do_run_and_baseline(app: &App) {
    do_run_inner(app, true);
}

fn do_run_inner(app: &App, as_baseline: bool) {
    let cfg = match collect_config(app) {
        Ok(c) => c,
        Err(e) => {
            set_status(app, &e);
            return;
        }
    };
    let tag = edit_value(app, ID_EDIT_TAG);
    let tag = if tag.trim().is_empty() { "gui-run".to_string() } else { tag.trim().to_string() };
    let hwnd = app.hwnd as usize;
    let results = std::sync::Arc::clone(&app.results);
    set_status(app, "Running target...");
    std::thread::spawn(move || {
        let hwnd = hwnd as HWND;
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let store = Store::discover(&cwd);
        let outcome = run_target(&cfg);
        let text = match outcome {
            Ok(o) => {
                let rec = RunRecord::new(
                    &tag,
                    "gui",
                    cfg.command.clone(),
                    cfg,
                    o.metrics,
                    o.timed_out,
                    o.exit_code,
                    &cwd,
                );
                let id = store.save_run(&rec).unwrap_or_else(|e| format!("save error: {e}"));
                let mut text = crate::report::render_run_console(&rec);
                if as_baseline {
                    // A failed or timed-out run is refused as a
                    // baseline by the store; say so in the results.
                    if let Err(e) = store.set_baseline(&id) {
                        text.push_str(&format!("\nbaseline not set: {e}\n"));
                    }
                }
                if let Ok(Some(bid)) = store.baseline_id() {
                    if bid != id {
                        if let Ok(base) = store.load_run(&bid) {
                            let threshold = Threshold::default();
                            let cmp = compare(&base, &rec, threshold);
                            text.push('\n');
                            text.push_str(&render_comparison_console(&cmp));
                        }
                    }
                }
                text
            }
            Err(e) => format!("error: {e}"),
        };
        *results.lock().unwrap() = Some(text);
        unsafe { PostMessageW(hwnd, WM_APP_DONE, 0, 0) };
    });
}

fn do_compare(app: &App) {
    let hwnd = app.hwnd as usize;
    let results = std::sync::Arc::clone(&app.results);
    let threshold_pct = app
        .edits
        .iter()
        .find(|(i, _)| *i == ID_EDIT_THRESHOLD)
        .and_then(|(_, h)| parse_f64(*h))
        .unwrap_or(5.0);
    std::thread::spawn(move || {
        let hwnd = hwnd as HWND;
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let store = Store::discover(&cwd);
        let text = (|| -> Result<String, String> {
            let runs = store.list_runs().map_err(|e| e.to_string())?;
            let bid = store
                .baseline_id()
                .map_err(|e| e.to_string())?
                .ok_or("No baseline set yet - run once with 'Save as Baseline'.")?;
            let cand = runs
                .first()
                .ok_or("No saved runs yet - press Run first.")?;
            let base = store.load_run(&bid).map_err(|e| e.to_string())?;
            let cmp = compare(&base, cand, Threshold { pct: threshold_pct, abs: None });
            Ok(render_comparison_console(&cmp))
        })()
        .unwrap_or_else(|e| e);
        *results.lock().unwrap() = Some(text);
        unsafe { PostMessageW(hwnd, WM_APP_DONE, 0, 0) };
    });
}

fn build_ui(app: &mut App) {
    let hinst = unsafe { GetModuleHandleW(std::ptr::null()) };
    unsafe {
        // left dock
        app.dock = CreateWindowExW(
            0,
            cw("STATIC"),
            cw(""),
            WS_CHILD | WS_VISIBLE,
            0,
            0,
            300,
            600,
            app.hwnd,
            ID_DOCK as HMENU,
            hinst,
            std::ptr::null(),
        );
        let mut y = 10;
        let mut add_drawer = |app: &mut App, id: usize, title: &str| -> (HWND, HWND) {
            let header = make_button(app.dock, id, 10, y, 280, 26, title);
            let container = CreateWindowExW(
                0,
                cw("STATIC"),
                cw(""),
                WS_CHILD,
                10,
                y + 26,
                280,
                0,
                app.dock,
                std::ptr::null_mut(),
                hinst,
                std::ptr::null(),
            );
            y += 26;
            (header, container)
        };
        let (h1, c1) = add_drawer(app, ID_DRAWER_TARGET, "▸ Target");
        let (h2, c2) = add_drawer(app, ID_DRAWER_OPTS, "▸ Run options");
        let (h3, c3) = add_drawer(app, ID_DRAWER_ACTIONS, "▸ Actions");
        app.drawers = vec![(h1, c1), (h2, c2), (h3, c3)];

        // target drawer fields
        let fields1 = [
            (ID_EDIT_CMD, "Target executable or command", "cmd.exe"),
            (ID_EDIT_ARGS, "Arguments", "/c echo hello"),
            (ID_EDIT_DIR, "Working directory (optional)", ""),
            (ID_EDIT_TAG, "Build tag", "v1.0"),
            (ID_EDIT_FRAMELOG, "Frame log file (optional)", ""),
        ];
        let mut fy = 6;
        for (id, label, def) in fields1 {
            make_static(c1, 8, fy, 264, 14, label);
            let e = make_edit(c1, id, 8, fy + 15, 264, 22, def);
            app.edits.push((id, e));
            add_tip(app, e, label);
            fy += 44;
        }
        // options drawer fields
        let fields2 = [
            (ID_EDIT_TIMEOUT, "Timeout seconds (0 = none)", "0"),
            (ID_EDIT_INTERVAL, "Sample interval ms", "100"),
            (ID_EDIT_SPIKE, "Frame spike threshold ms (blank = 2x avg)", ""),
            (ID_EDIT_THRESHOLD, "Regression threshold %", "5.0"),
        ];
        let mut oy = 6;
        for (id, label, def) in fields2 {
            make_static(c2, 8, oy, 264, 14, label);
            let e = make_edit(c2, id, 8, oy + 15, 264, 22, def);
            app.edits.push((id, e));
            add_tip(app, e, label);
            oy += 44;
        }
        // actions drawer
        let b_run = make_button(c3, ID_RUN, 8, 6, 128, 28, "▶ Run");
        let b_base = make_button(c3, ID_BASELINE, 144, 6, 128, 28, "Save as Baseline");
        let b_cmp = make_button(c3, ID_COMPARE, 8, 40, 264, 28, "Compare vs Baseline");
        add_tip(app, b_run, "Run the target now and record metrics. Compares against the baseline automatically.");
        add_tip(app, b_base, "Run the target and store this run as the baseline for future comparisons.");
        add_tip(app, b_cmp, "Compare the latest saved run against the saved baseline and flag regressions.");

        // expand first drawer by default
        ShowWindow(c1, SW_SHOW);
        MoveWindow(c1, 10, 36, 280, fy + 6, 1);

        // results list
        app.list = CreateWindowExW(
            WS_EX_CLIENTEDGE,
            cw("SysListView32"),
            cw("Results"),
            WS_CHILD | WS_VISIBLE | LVS_REPORT,
            308,
            8,
            600,
            400,
            app.hwnd,
            ID_LIST as HMENU,
            hinst,
            std::ptr::null(),
        );
        SendMessageW(
            app.list,
            LVM_SETEXTENDEDLISTVIEWSTYLE,
            (LVS_EX_FULLROWSELECT | LVS_EX_GRIDLINES) as WPARAM,
            (LVS_EX_FULLROWSELECT | LVS_EX_GRIDLINES) as LPARAM,
        );
        let mut col: LVCOLUMNW = std::mem::zeroed();
        col.mask = LVCF_TEXT | LVCF_WIDTH;
        let mut w = wide("Output");
        col.pszText = w.as_mut_ptr();
        col.cx = 560;
        SendMessageW(app.list, LVM_INSERTCOLUMNW, 0, &col as *const _ as LPARAM);

        // status bar
        app.status = CreateWindowExW(
            0,
            cw("STATIC"),
            cw("Ready. 100% local - no telemetry."),
            WS_CHILD | WS_VISIBLE | SS_LEFT,
            308,
            420,
            600,
            38,
            app.hwnd,
            ID_STATUS as HMENU,
            hinst,
            std::ptr::null(),
        );
        add_tip(app, app.status, "Latest run summary and comparison verdict appear here.");

        // tooltip host
        app.tips = CreateWindowExW(
            WS_EX_TOPMOST,
            cw("tooltips_class32"),
            cw(""),
            WS_POPUP | TTS_ALWAYSTIP,
            0,
            0,
            0,
            0,
            app.hwnd,
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        );
    }
}

const WS_POPUP: u32 = 0x8000_0000;
const TTS_ALWAYSTIP: u32 = 0x01;
const WS_EX_TOPMOST: u32 = 0x8;
const SS_LEFT: u32 = 0;
const BS_PUSHBUTTON: u32 = 0;

pub fn run_gui() -> Result<ExitCode, String> {
    unsafe {
        let icc = INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_WIN95_CLASSES,
        };
        InitCommonControlsEx(&icc);

        let hinst = GetModuleHandleW(std::ptr::null());
        let wcname = class("BuildBenchWindow");
        let mut wc: WNDCLASSEXW = std::mem::zeroed();
        wc.cbSize = std::mem::size_of::<WNDCLASSEXW>() as u32;
        wc.lpfnWndProc = Some(wnd_proc);
        wc.hInstance = hinst;
        wc.hbrBackground = CreateSolidBrush(BG) as HBRUSH;
        wc.lpszClassName = wcname.as_ptr();
        if RegisterClassExW(&wc) == 0 {
            return Err(format!("could not register the main window: {}", std::io::Error::last_os_error()));
        }

        let title = wide("TickGauge - Performance Regression Bench");
        let hwnd = CreateWindowExW(
            0,
            wcname.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            960,
            640,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            return Err("failed to create main window".into());
        }

        let app = Box::new(App {
            hwnd,
            dock: std::ptr::null_mut(),
            list: std::ptr::null_mut(),
            status: std::ptr::null_mut(),
            edits: Vec::new(),
            drawers: Vec::new(),
            theme: Theme {
                bg: CreateSolidBrush(BG) as HBRUSH,
                panel: CreateSolidBrush(PANEL) as HBRUSH,
                panel2: CreateSolidBrush(PANEL2) as HBRUSH,
                crimson: CreateSolidBrush(CRIMSON) as HBRUSH,
            },
            tips: std::ptr::null_mut(),
            results: std::sync::Arc::new(Mutex::new(None)),
        });
        let app_ptr = Box::into_raw(app);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, app_ptr as isize);
        build_ui(&mut *app_ptr);

        ShowWindow(hwnd, SW_SHOW);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        drop(Box::from_raw(app_ptr));
        Ok(ExitCode::SUCCESS)
    }
}
