use super::{
    check_login_progress, parse_users, prepare_fresh_game, reuse_game_or_launch, select_saved, steam_id64, LoginProgress,
    SwitchOutcome,
};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use windows::{
    core::{w, PCWSTR},
    Win32::{
        Foundation::{CloseHandle, ERROR_FILE_NOT_FOUND, HANDLE, LPARAM, WPARAM},
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
                TH32CS_SNAPPROCESS,
            },
            Registry::{
                RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ,
                RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
            },
        },
        UI::WindowsAndMessaging::{GetClientRect, PostMessageW, WM_CLOSE},
    },
};

const STEAM_KEY: PCWSTR = w!("Software\\Valve\\Steam");
const ACTIVE_KEY: PCWSTR = w!("Software\\Valve\\Steam\\ActiveProcess");
const LOGIN_PREF: PCWSTR = w!("AutoLoginUser");
const MAX_VDF: u64 = 1024 * 1024;

fn reg_text(value: PCWSTR) -> Result<Option<String>, String> {
    let mut chars = [0_u16; 1024];
    let mut bytes = std::mem::size_of_val(&chars) as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            STEAM_KEY,
            value,
            RRF_RT_REG_SZ,
            None,
            Some(chars.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    if status == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    status
        .ok()
        .map_err(|e| format!("读取 Steam 本机设置失败：{e}"))?;
    let end = chars.iter().position(|&c| c == 0).unwrap_or(chars.len());
    String::from_utf16(&chars[..end])
        .map(Some)
        .map_err(|_| "Steam 本机设置编码无效".into())
}

fn reg_dword(value: PCWSTR) -> Option<u32> {
    let mut data = 0_u32;
    let mut bytes = 4_u32;
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            ACTIVE_KEY,
            value,
            RRF_RT_REG_DWORD,
            None,
            Some((&mut data as *mut u32).cast()),
            Some(&mut bytes),
        )
    }
    .ok()
    .ok()?;
    (data != 0).then_some(data)
}

fn set_login_pref(name: Option<&str>) -> Result<(), String> {
    let status = match name {
        Some(name) => {
            let text: Vec<_> = name.encode_utf16().chain(Some(0)).collect();
            unsafe {
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    STEAM_KEY,
                    LOGIN_PREF,
                    REG_SZ.0,
                    Some(text.as_ptr().cast()),
                    (text.len() * 2) as u32,
                )
            }
        }
        None => unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, STEAM_KEY, LOGIN_PREF) },
    };
    if name.is_none() && status == ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    status
        .ok()
        .map_err(|e| format!("写入 Steam 账号选择失败：{e}"))
}

fn steam_exe() -> Result<PathBuf, String> {
    let exe = PathBuf::from(reg_text(w!("SteamExe"))?.ok_or("没有找到 Steam 安装路径")?);
    if !exe.is_absolute()
        || !exe
            .file_name()
            .and_then(|x| x.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case("steam.exe"))
        || !exe.is_file()
    {
        return Err("Steam 安装路径不可用".into());
    }
    Ok(exe)
}

fn pids(name: &str) -> Result<Vec<u32>, String> {
    struct Snapshot(HANDLE);
    impl Drop for Snapshot {
        fn drop(&mut self) {
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
    let snap = Snapshot(
        unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }
            .map_err(|e| format!("无法核对 Windows 进程：{e}"))?,
    );
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    unsafe { Process32FirstW(snap.0, &mut entry) }
        .map_err(|e| format!("无法读取 Windows 进程：{e}"))?;
    let mut pids = Vec::new();
    loop {
        let end = entry
            .szExeFile
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(entry.szExeFile.len());
        if String::from_utf16_lossy(&entry.szExeFile[..end]).eq_ignore_ascii_case(name) {
            pids.push(entry.th32ProcessID);
        }
        if unsafe { Process32NextW(snap.0, &mut entry) }.is_err() {
            break;
        }
    }
    Ok(pids)
}

pub fn active_user() -> Result<Option<u32>, String> {
    let Some(pid) = reg_dword(w!("pid")) else {
        return Ok(None);
    };
    let Some(user) = reg_dword(w!("ActiveUser")) else {
        return Ok(None);
    };
    Ok((user != 0 && pids("steam.exe")?.contains(&pid)
        && reg_dword(w!("pid")) == Some(pid)
        && reg_dword(w!("ActiveUser")) == Some(user))
    .then_some(user))
}

/// Pin the Steam process object, not just its reusable numeric PID.
pub struct SteamInputSession {
    pid: u32,
    account: u32,
    process: HANDLE,
    lost: std::cell::Cell<bool>,
}

impl SteamInputSession {
    pub fn bind(account: u32) -> Result<Self, String> {
        use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE};
        let pid = reg_dword(w!("pid")).ok_or("未找到 Steam 登录进程")?;
        if active_user()? != Some(account) || reg_dword(w!("pid")) != Some(pid) {
            return Err("Steam 当前登录账号不等于队列目标".into());
        }
        let process = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }
            .map_err(|e| format!("无法监测 Steam 登录进程：{e}"))?;
        let session = Self {
            pid,
            account,
            process,
            lost: std::cell::Cell::new(false),
        };
        if active_user()? != Some(account) || !session.verified() {
            return Err("Steam 登录会话在绑定时发生变化".into());
        }
        Ok(session)
    }

    /// Registry reads + polling a pinned process handle; no process enumeration per input.
    pub fn verified(&self) -> bool {
        use windows::Win32::{Foundation::WAIT_TIMEOUT, System::Threading::WaitForSingleObject};
        if self.lost.get() {
            return false;
        }
        let correct = reg_dword(w!("pid")) == Some(self.pid)
            && reg_dword(w!("ActiveUser")) == Some(self.account)
            && unsafe { WaitForSingleObject(self.process, 0) } == WAIT_TIMEOUT
            && reg_dword(w!("pid")) == Some(self.pid)
            && reg_dword(w!("ActiveUser")) == Some(self.account);
        if !correct {
            self.lost.set(true);
        }
        correct
    }

    pub fn request_game_launch(&self, stop: &AtomicBool, exe: &Path) -> Result<(), String> {
        check_cancel(stop)?;
        if !self.verified() {
            return Err("Steam 登录账号已变化，未启动游戏".into());
        }
        Command::new(exe)
            .args(["-applaunch", crate::tools::STEAM_APP_ID])
            .spawn()
            .map_err(|e| format!("启动 eFootball 失败：{e}"))?;
        Ok(())
    }

    pub fn restart_game_client(&self, stop: &AtomicBool) -> Result<(), String> {
        self.request_game_launch(stop, &steam_exe()?)
    }
}

impl Drop for SteamInputSession {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.process) };
    }
}

fn read_users(path: &Path) -> Result<String, String> {
    let mut content = String::new();
    fs::File::open(path)
        .and_then(|f| f.take(MAX_VDF + 1).read_to_string(&mut content))
        .map_err(|e| format!("读取 Steam 已记住账号失败：{e}"))?;
    if content.len() as u64 > MAX_VDF {
        return Err("Steam 账号列表过大".into());
    }
    Ok(content)
}

pub fn remembered_ids() -> Result<Vec<u32>, String> {
    let exe = steam_exe()?;
    let path = exe
        .parent()
        .ok_or("Steam 安装路径不可用")?
        .join("config/loginusers.vdf");
    let text = read_users(&path)?;
    Ok(parse_users(&text)?
        .into_iter()
        .filter(|user| user.usable_login().is_some())
        .map(|user| user.id)
        .collect())
}

fn replace_file(path: &Path, content: &str) -> Result<(), String> {
    let tmp = path.with_extension(format!("vdf.efb-{}.tmp", std::process::id()));
    let file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&tmp)
        .map_err(|e| format!("无法创建 Steam 选择临时文件：{e}"))?;
    let result = (|| {
        let mut file = file;
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result.map_err(|e| format!("无法保存 Steam 账号选择：{e}"))
}

fn check_cancel(stop: &AtomicBool) -> Result<(), String> {
    if stop.load(Ordering::Acquire) {
        Err("用户已取消".into())
    } else {
        Ok(())
    }
}

fn wait(
    stop: &AtomicBool,
    secs: u64,
    timeout: &str,
    mut ready: impl FnMut() -> Result<bool, String>,
) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(secs);
    loop {
        check_cancel(stop)?;
        if ready()? {
            return check_cancel(stop);
        }
        if Instant::now() >= deadline {
            return Err(timeout.into());
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

pub fn switch_and_launch(
    from: Option<u32>,
    target: u32,
    stop: &AtomicBool,
    mut stage: impl FnMut(&str),
) -> Result<SwitchOutcome, String> {
    check_cancel(stop)?;
    if active_user()? != from {
        return Err("当前 Steam 账号已变化，未自动切换".into());
    }
    let exe = steam_exe()?;
    let path = exe
        .parent()
        .ok_or("Steam 安装路径不可用")?
        .join("config/loginusers.vdf");
    select_saved(&read_users(&path)?, target)?;
    if from.is_some() {
        stage("正常退出 eFootball；不强制结束进程");
        close_game(stop)?;
    } else if !pids(crate::restart::GAME_EXE)?.is_empty() {
        return Err("游戏还在运行且 Steam 登录状态不明，未自动切换".into());
    }
    if active_user()? != from {
        return Err("Steam 账号在退出游戏时已变化，未自动切换".into());
    }
    if !pids("steam.exe")?.is_empty() {
        stage("等待 Steam 正常退出并完成同步");
        check_cancel(stop)?;
        Command::new(&exe)
            .arg("-shutdown")
            .spawn()
            .map_err(|e| format!("无法请求 Steam 退出：{e}"))?;
        wait(
            stop,
            60,
            "Steam 未正常退出；请检查云同步或其他正在运行的 Steam 游戏",
            || Ok(pids("steam.exe")?.is_empty()),
        )?;
    }
    let old = read_users(&path)?;
    let (name, next) = select_saved(&old, target)?;
    let prev = reg_text(LOGIN_PREF)?;
    check_cancel(stop)?;
    if !pids("steam.exe")?.is_empty() || !pids(crate::restart::GAME_EXE)?.is_empty() {
        return Err("Steam 或游戏已被重新打开，未改动账号选择".into());
    }
    replace_file(&path, &next)?;
    let launch = (|| {
        check_cancel(stop)?;
        set_login_pref(Some(&name))?;
        check_cancel(stop)?;
        Command::new(&exe)
            .spawn()
            .map_err(|e| format!("Steam 启动失败：{e}"))?;
        Ok::<_, String>(())
    })();
    if let Err(e) = launch {
        let file_restored = read_users(&path).ok().as_deref() == Some(next.as_str())
            && replace_file(&path, &old).is_ok();
        let reg_restored = if reg_text(LOGIN_PREF).ok().flatten().as_deref() == Some(&name) {
            set_login_pref(prev.as_deref()).is_ok()
        } else {
            true
        };
        return Err(if file_restored && reg_restored {
            e
        } else {
            format!("{e}；账号选择未完全恢复，请在 Steam 手动选号")
        });
    }
    stage("核对 Steam 登录；45 秒内未确认会报错并跳过");
    let deadline = Instant::now() + Duration::from_secs(45);
    loop {
        check_cancel(stop)?;
        let observed = active_user()?;
        let expired = Instant::now() >= deadline;
        let steam_running = !expired || !pids("steam.exe")?.is_empty();
        let game_running =
            (expired || observed.is_some()) && !pids(crate::restart::GAME_EXE)?.is_empty();
        match check_login_progress(observed, target, expired, steam_running, game_running)? {
            LoginProgress::Wait => std::thread::sleep(Duration::from_millis(250)),
            LoginProgress::NotConfirmed => {
                check_cancel(stop)?;
                return Ok(SwitchOutcome::LoginNotConfirmed);
            }
            LoginProgress::Confirmed => break,
        }
    }
    stage("已核对 Steam 账号，正在启动 eFootball");
    launch_game(target, stop, &exe)?;
    Ok(SwitchOutcome::GameStarted)
}

fn close_game(stop: &AtomicBool) -> Result<(), String> {
    if !pids(crate::restart::GAME_EXE)?.is_empty() {
        let hwnd =
            crate::tools::find_game_window().ok_or("游戏仍在运行，但找不到可正常关闭的窗口")?;
        check_cancel(stop)?;
        unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) }
            .map_err(|e| format!("无法正常关闭游戏窗口：{e}"))?;
        wait(
            stop,
            45,
            "游戏未退出；请检查游戏退出确认",
            || Ok(pids(crate::restart::GAME_EXE)?.is_empty()),
        )?;
    }
    Ok(())
}

/// Do not look up public profiles or send Steam IDs to external services.
pub fn cached_avatar(id: &str) -> Option<Vec<u8>> {
    if id.len() != 17 || !id.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let numeric = super::account_id(id.parse().ok()?)?;
    let exe = steam_exe().ok()?;
    let config = exe.parent()?.join("config");
    let users = read_users(&config.join("loginusers.vdf")).ok()?;
    if !parse_users(&users)
        .ok()?
        .iter()
        .any(|user| user.id == numeric)
    {
        return None;
    }
    super::read_cached_avatar_png(&config.join("avatarcache"), id)
}

pub fn list_saved() -> Result<Vec<(String, String, bool, bool)>, String> {
    let exe = steam_exe()?;
    let path = exe
        .parent()
        .ok_or("Steam 安装路径不可用")?
        .join("config/loginusers.vdf");
    let text = read_users(&path)?;
    let current = active_user()?;
    Ok(parse_users(&text)?
        .into_iter()
        .map(|user| {
            let id = steam_id64(user.id);
            let display: String = user
                .persona
                .unwrap_or_default()
                .chars()
                .filter(|c| !c.is_control())
                .take(60)
                .collect();
            let display = if display.trim().is_empty() {
                user.login
                    .map(|login| {
                        login
                            .chars()
                            .filter(|c| !c.is_control())
                            .take(60)
                            .collect::<String>()
                    })
                    .filter(|name| !name.trim().is_empty())
                    .unwrap_or_else(|| format!("Steam 账号 · {}", &id[id.len() - 4..]))
            } else {
                display
            };
            (
                id,
                display,
                user.usable_login().is_some(),
                current == Some(user.id),
            )
        })
        .collect())
}

pub fn prepare_game(target: u32, stop: &AtomicBool) -> Result<(), String> {
    check_cancel(stop)?;
    let exe = steam_exe()?;
    let session = SteamInputSession::bind(target)?;
    prepare_fresh_game(
        || {
            check_cancel(stop)?;
            if !session.verified() {
                return Err("Steam 登录会话已变化，未启动任务".into());
            }
            Ok(())
        },
        || close_game(stop),
        || launch_game_in_session(&session, stop, &exe),
    )
}

/// The initial, already logged-in account keeps its running game. Identity
/// is pinned and rechecked before and after waiting; a partial startup
/// never causes us to close or start another instance.
pub fn prepare_current_game(target: u32, stop: &AtomicBool) -> Result<(), String> {
    check_cancel(stop)?;
    let session = SteamInputSession::bind(target)?;
    reuse_game_or_launch(
        || {
            check_cancel(stop)?;
            if !session.verified() {
                return Err("Steam 登录会话已变化，未启动任务".into());
            }
            Ok(())
        },
        || Ok(!pids(crate::restart::GAME_EXE)?.is_empty()),
        || wait_for_game_window(&session, stop),
        || launch_game_in_session(&session, stop, &steam_exe()?),
    )
}

fn launch_game(target: u32, stop: &AtomicBool, exe: &Path) -> Result<(), String> {
    let session = SteamInputSession::bind(target)?;
    launch_game_in_session(&session, stop, exe)
}

fn launch_game_in_session(
    session: &SteamInputSession,
    stop: &AtomicBool,
    exe: &Path,
) -> Result<(), String> {
    if !pids(crate::restart::GAME_EXE)?.is_empty() {
        return Err("开游戏前发现游戏已运行，已停止换号".into());
    }
    session.request_game_launch(stop, exe)?;
    wait_for_game_window(session, stop)
}

fn wait_for_game_window(session: &SteamInputSession, stop: &AtomicBool) -> Result<(), String> {
    wait(
        stop,
        120,
        "未等到游戏窗口；请检查 Steam 下载、许可或游戏更新",
        || {
            if !session.verified() {
                return Err("游戏启动期间 Steam 账号变化，未恢复任务".into());
            }
            Ok(crate::tools::find_game_window().is_some_and(|hwnd| {
                let mut rect = windows::Win32::Foundation::RECT::default();
                unsafe { GetClientRect(hwnd, &mut rect) }.is_ok()
                    && rect.right > 100
                    && rect.bottom > 100
            }))
        },
    )
}
