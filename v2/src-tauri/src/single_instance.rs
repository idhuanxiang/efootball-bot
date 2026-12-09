//! 单实例保护（C# `App.xaml.cs` 的 `Local\EfootballBot-SingleInstance-Mutex`
//! + 唤醒管道的同款目的）。
//!
//! 为什么必须有：v2 之前没有任何互斥。用户双击两次图标就是**两个进程**，
//! 两个 BotHost 各自开捕获器、各自建虚拟手柄、各自对着同一个游戏窗口按键，
//! 轻则动作翻倍（A 按两次把菜单点进下一层），重则两个 worker 抢同一个
//! 游戏窗口手柄状态、互相把对方的按键当成自己的确认。用户只会看到
//! “挂机乱跳”，且日志里两个进程各写各的，永远对不上。
//!
//! 做法：进程启动时创建一个 **本会话命名 Mutex**（`Local\` 前缀 = 每个
//! 登录会话独立，不同 Windows 用户各跑一份互不影响，和 C# 一致）。
//! 已存在同名 Mutex → 说明已有一个实例在跑：把它的主窗口叫到前台，
//! 然后本进程安静退出。命名 Mutex 随进程退出由系统释放，不需要手动清理，
//! 也不怕上次崩溃留下“僵尸锁”（这点比锁文件强）。
//!
//! 非 Windows 平台：直接放行（Linux 分支只是开发机跑 UI，不装手柄代理，
//! 两实例互不干扰；真要做再用 flock，这里不引入平台特有分支）。

/// 单实例 Mutex 名。带 `v2` 与产品标识，避免与 C# 版（v1）互相排斥——
/// 两个大版本允许同时装、同时开，各自挂不同账号。
#[cfg(target_os = "windows")]
const MUTEX_NAME: &str = "Local\\efootball-bot-v2-single-instance";

/// 主窗口标题（`tauri.conf.json` 的 `app.windows[0].title`）。
/// 二次启动靠它在系统里找回已有窗口。
#[cfg(target_os = "windows")]
const WINDOW_TITLE: &str = "eFootball Bot";

/// 尝试取得单实例所有权。
///
/// 返回 `true` = 本进程是唯一实例，继续启动；
/// 返回 `false` = 已有实例在跑，调用方应激活它并退出。
#[cfg(target_os = "windows")]
fn acquire_windows(update_handoff: bool) -> bool {
    use windows::core::HSTRING;
    use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE};
    use windows::Win32::System::Threading::CreateMutexW;

    // 不请求初始所有权（bInitialOwner=false）：我们只关心“名字是否已存在”，
    // 拿不拿所有权都无所谓，也不需要在退出时 ReleaseMutex——进程结束时
    // 句柄由系统关闭，名字随之消失。
    // SAFETY: 只传一个合法名字指针，无输出指针、无缓冲区。
    let handle: HANDLE = unsafe { CreateMutexW(None, false, &HSTRING::from(MUTEX_NAME)) }
        .unwrap_or(HANDLE(std::ptr::null_mut()));
    if handle.0.is_null() {
        // 建不出来（极端情况：句柄耗尽/权限）时不能把用户挡在门外，
        // 放行并让上层日志记一笔。
        crate::file_log::write("warn", "单实例锁创建失败，本次未做单实例保护");
        return true;
    }
    // 只有获准实例持有句柄。等待者若也泄漏，会让旧实例退出后 mutex 仍然存活。
    let exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    if exists && !update_handoff {
        // 本进程尚不拥有实例，必须立即关闭其试探句柄。
        let _ = unsafe { CloseHandle(handle) };
        return false;
    }
    // 启动获准后由操作系统在进程退出时关闭（交接时新旧进程各持一份）。
    true
}

#[cfg(target_os = "windows")]
pub fn acquire() -> bool {
    acquire_windows(false)
}

/// Only call after consuming the single-use update ticket, before creating the new host.
pub fn acquire_update_handoff() -> bool {
    #[cfg(target_os = "windows")]
    { acquire_windows(true) }
    #[cfg(not(target_os = "windows"))]
    { true }
}

/// 非 Windows：不做单实例保护（见模块文档）。
#[cfg(not(target_os = "windows"))]
pub fn acquire() -> bool {
    true
}

/// 等前一个实例退出后再拿锁（更新重启专用）。
///
/// 自动更新的最后一步是「spawn 新实例 → 当前进程 exit」，两者有几十到
/// 几百毫秒的重叠。新实例此时必然看到同名 Mutex 还在——若直接判成
/// “已有实例在跑”就退出，更新完用户会发现程序没了。这里按 300ms 一次
/// 重试，最多等 `max_wait_ms`。
pub fn acquire_waiting(max_wait_ms: u64) -> bool {
    if acquire() {
        return true;
    }
    let step = 300u64;
    let mut waited = 0u64;
    while waited < max_wait_ms {
        std::thread::sleep(std::time::Duration::from_millis(step));
        waited += step;
        if acquire() {
            return true;
        }
    }
    false
}

/// 把已在运行的实例叫到前台（二次启动时调用）。
///
/// 尽力而为：窗口被最小化就还原，能抢到焦点就抢（Windows 允许
/// 前台进程调用 `SetForegroundWindow`，这里正是前台，所以通常成功）。
/// 失败不报错——用户至少看到程序没再起第二个。
#[cfg(target_os = "windows")]
pub fn activate_existing() {
    use windows::core::HSTRING;
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowW, IsIconic, IsWindowVisible, SetForegroundWindow, ShowWindow, SW_RESTORE,
        SW_SHOW,
    };

    // SAFETY: 只读查询 + 两个作用于合法 HWND 的窗口调用；HWND 由系统返回，
    // 失败时为空句柄（下面直接返回）。
    unsafe {
        let Ok(hwnd) = FindWindowW(None, &HSTRING::from(WINDOW_TITLE)) else {
            return;
        };
        if hwnd.0.is_null() {
            return;
        }
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        } else if !IsWindowVisible(hwnd).as_bool() {
            // 收进托盘时窗口是隐藏态，只还原不够，要显式显示。
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
        let _ = SetForegroundWindow(hwnd);
    }
}

/// 非 Windows：无窗口可激活。
#[cfg(not(target_os = "windows"))]
pub fn activate_existing() {}
