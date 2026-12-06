//! 游戏内延迟悬浮窗（对齐 C# `ConnectionOverlay`）。
//!
//! 手动打比赛时看不到延迟/丢包，只能 Alt-Tab 回主窗——这个悬浮窗就是
//! 贴在游戏画面右上角的一小块读数，边打边看。
//!
//! 「融进游戏」的四件事，C# 版踩过的坑这里一个不落：
//! 1. **不抢焦点**：`WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW`（不进 Alt-Tab、
//!    点它不打断游戏前台状态，否则一碰就掉帧/掉手柄）；
//! 2. **不被自己抓到**：`SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)`。
//!    DXGI 桌面复制模式下，置顶小窗会被抓进画面，污染 OCR 与实时预览
//!    （预览里出现几个延迟数字，OCR 多出无关词）；
//! 3. **跟随游戏**：250ms 一次贴住游戏窗口客户区右上角；游戏最小化/退出
//!    就藏起来，回来再出现；
//! 4. **位置不记忆**：C# 支持拖动脱离跟随、双击贴回。v2 这里保持简单：
//!    永远跟随右上角，点右上角 × 关闭（下次从主窗网络页再开）。
//!
//! 前端页由 `App.tsx` 按窗口 label `"overlay"` 分流渲染 `OverlayPage`。

use std::sync::atomic::{AtomicU64, Ordering};

use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};

/// 悬浮窗 label（capabilities 白名单里要有同名项，否则 invoke 全被拒）。
pub const LABEL: &str = "overlay";

/// 当前跟随线程的代号：`0` = 没有线程在跟，非 0 = 该代号的线程在跟。
///
/// 用「代号」而不是 bool：`close()` 把代号清 0 后旧线程就失效，紧接着
/// `open()` 起的新线程拿新代号。若只用一个 bool，旧线程醒来时看到的是
/// **新线程**置的 true，会继续跑下去——它的 `WebviewWindow` 句柄属于已经
/// 关掉的旧窗，于是每 250ms 对失效 HWND 调一次 SetWindowPos，永远不退出。
/// 反复开关几次就会攒下几个空转线程。
static FOLLOWING: AtomicU64 = AtomicU64::new(0);
/// 代号发号器（单调递增，只用于区分「这一次的线程」和「上一次的」）。
static NEXT_FOLLOW_GEN: AtomicU64 = AtomicU64::new(0);

/// 打开悬浮窗。已存在就只显示并置顶，不重复建。
pub fn open(app: &AppHandle) -> Result<String, String> {
    if let Some(w) = app.get_webview_window(LABEL) {
        let _ = w.show();
        let _ = w.set_always_on_top(true);
        // 窗口还在但跟随线程可能已经退出（取句柄失败等）；start_follow
        // 内部会按代号判断，已有活线程时直接返回，不会起第二个。
        start_follow(app.clone(), w.clone());
        return Ok("悬浮窗已显示".to_string());
    }
    let win = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("index.html".into()))
        .title("eFootball Bot · 延迟")
        .inner_size(196.0, 72.0)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        // 置顶：游戏全屏（无边框窗口模式）下也在最上层。
        .always_on_top(true)
        // 不进任务栏、不进 Alt-Tab。
        .skip_taskbar(true)
        .resizable(false)
        .maximizable(false)
        .minimizable(false)
        // 建窗时不抢焦点：不要因为开个悬浮窗把游戏切到后台。
        .focused(false)
        .visible(false)
        .build()
        .map_err(|e| format!("创建悬浮窗失败：{e}"))?;

    if let Err(e) = apply_no_activate(&win) {
        // 窗口已经建好了：直接返回 Err 会留下一个 visible=false 的僵尸窗口，
        // 下次开启只会 show 它，永远补不上 NOACTIVATE / 排除捕获两道样式
        //（结果就是悬浮窗抢游戏焦点、还被自己的 DXGI 抓进画面）。
        let _ = win.close();
        return Err(e);
    }
    let _ = win.show();
    start_follow(app.clone(), win.clone());
    Ok("悬浮窗已开启（贴在游戏画面右上角）".to_string())
}

/// 关闭悬浮窗（前端 × 与主窗按钮都走这里）。
pub fn close(app: &AppHandle) {
    // 只清「当前代号」：旧线程下一次循环发现对不上就退出；即使紧接着
    // open() 起了新线程（新代号），旧线程也不会把新代号误认成自己的。
    FOLLOWING.store(0, Ordering::SeqCst);
    if let Some(w) = app.get_webview_window(LABEL) {
        let _ = w.close();
    }
}

/// 悬浮窗是否开着。
#[must_use]
pub fn is_open(app: &AppHandle) -> bool {
    app.get_webview_window(LABEL).is_some()
}

/// 不抢焦点 + 排除在捕获之外。
#[cfg(target_os = "windows")]
fn apply_no_activate(win: &tauri::WebviewWindow) -> Result<(), String> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, SetWindowDisplayAffinity, SetWindowLongPtrW, GWL_EXSTYLE,
        WDA_EXCLUDEFROMCAPTURE, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    };

    let hwnd: HWND = win
        .hwnd()
        .map_err(|e| format!("取悬浮窗句柄失败：{e}"))?;
    // SAFETY: hwnd 来自本窗口；只改扩展样式位与显示亲和性，无内存操作。
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let want = ex | (WS_EX_NOACTIVATE.0 as isize) | (WS_EX_TOOLWINDOW.0 as isize);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, want);
        // 失败不算致命（老系统不支持），但要不被捕获就靠这一句。
        let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
    }
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn apply_no_activate(_win: &tauri::WebviewWindow) -> Result<(), String> {
    Err("游戏内悬浮窗仅支持 Windows".to_string())
}

/// 跟随线程：把悬浮窗贴到游戏客户区右上角；游戏不在/最小化就藏起来。
#[cfg(target_os = "windows")]
fn start_follow(app: AppHandle, win: tauri::WebviewWindow) {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Gdi::ClientToScreen;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetClientRect, GetSystemMetrics, IsIconic, IsWindow, SetWindowPos, HWND_TOPMOST,
        SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
        SWP_NOACTIVATE, SWP_SHOWWINDOW,
    };

    if FOLLOWING.load(Ordering::SeqCst) != 0 {
        return; // 已经有一个活着的跟随线程
    }
    let gen = NEXT_FOLLOW_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    FOLLOWING.store(gen, Ordering::SeqCst);
    std::thread::spawn(move || {
        // 悬浮窗物理尺寸（建窗 196×72 逻辑像素；跟随用实际窗口矩形更稳）。
        while FOLLOWING.load(Ordering::SeqCst) == gen {
            // 窗口被关掉（用户 ×/主窗关闭）→ 线程退出。
            if app.get_webview_window(LABEL).is_none() || !win.is_visible().unwrap_or(false) {
                // 不可见也可能是刚 show 之前的一拍，用 is_visible 判两次。
                if app.get_webview_window(LABEL).is_none() {
                    break;
                }
            }
            let game = crate::tools::find_game_window();
            // SAFETY: 全部是对合法 HWND 的只读查询/位置设置。
            unsafe {
                let Some(game) = game else {
                    let _ = win.hide();
                    std::thread::sleep(std::time::Duration::from_millis(600));
                    continue;
                };
                if IsIconic(game).as_bool() {
                    let _ = win.hide();
                    std::thread::sleep(std::time::Duration::from_millis(600));
                    continue;
                }
                if !IsWindow(Some(game)).as_bool() {
                    let _ = win.hide();
                    std::thread::sleep(std::time::Duration::from_millis(600));
                    continue;
                }
                let mut client = RECT::default();
                if GetClientRect(game, &mut client).is_err() {
                    std::thread::sleep(std::time::Duration::from_millis(600));
                    continue;
                }
                // 客户区左上角 → 屏幕坐标（GetClientRect 的左上角恒为 0,0）。
                let mut origin = windows::Win32::Foundation::POINT { x: 0, y: 0 };
                let _ = ClientToScreen(game, &mut origin);
                let margin = 14;
                let our = win.outer_size().unwrap_or_default();
                let (ow, oh) = (our.width as i32, our.height as i32);
                let x = origin.x + (client.right - client.left) - ow - margin;
                let y = origin.y + margin;
                let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
                let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
                let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
                let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
                let tx = x.max(origin.x);
                let ty = y.max(origin.y);
                if tx + ow <= vx || ty + oh <= vy || tx >= vx + vw || ty >= vy + vh {
                    if win.is_visible().unwrap_or(true) {
                        let _ = win.hide();
                    }
                    std::thread::sleep(std::time::Duration::from_millis(600));
                    continue;
                }
                let Ok(hwnd) = win.hwnd() else { break };
                // 已隐藏的先显示（首次 / 游戏从最小化回来）。
                if !win.is_visible().unwrap_or(true) {
                    let _ = win.show();
                }
                let _ = SetWindowPos(
                    HWND(hwnd.0),
                    Some(HWND_TOPMOST),
                    tx,
                    ty,
                    ow,
                    oh,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        // 只有「当前代号仍是自己」时才清 0：窗口被动关闭走的是另一条
        // 退出路径，此时新的 open() 可能已经起了新线程，不能把它的代号抹掉。
        let _ = FOLLOWING.compare_exchange(gen, 0, Ordering::SeqCst, Ordering::SeqCst);
    });
}

#[cfg(not(target_os = "windows"))]
fn start_follow(_app: AppHandle, _win: tauri::WebviewWindow) {}

// ---------------------------------------------------------------------------
// 命令
// ---------------------------------------------------------------------------

/// 打开游戏内延迟悬浮窗（网络页按钮）。
#[tauri::command(rename_all = "snake_case")]
pub fn overlay_open(app: AppHandle) -> Result<String, String> {
    open(&app)
}

/// 关闭悬浮窗。
#[tauri::command(rename_all = "snake_case")]
pub fn overlay_close(app: AppHandle) {
    close(&app);
}

/// 悬浮窗当前是否开着（主窗按钮据此显示「开启/关闭」）。
#[tauri::command(rename_all = "snake_case")]
pub fn overlay_status(app: AppHandle) -> bool {
    is_open(&app)
}
