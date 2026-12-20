/* xinput1_3.c —— EfootballBot 虚拟手柄「进程内代理」DLL
 *
 * 目的：让 bot 的手柄状态只出现在目标游戏进程里，系统 XInput 与前台其他应用完全不受影响。
 * 原理：游戏目录下的 xinput1_3.dll 先于 System32 被加载（xinput1_3 不是 KnownDLL，
 *       eFootball.exe 静态按序号导入 #2/#3）；本 DLL 转发所有调用到 System32 真身，
 *       仅当「共享内存 ACTIVE + 心跳新鲜 + 进程名在名单 + 目标位匹配」时，把 slot0
 *       替换成 Worker 写入的状态。
 *
 * 零泄漏：不创建任何设备、不注入任何进程、不碰系统 XInput 状态；其他应用调用的是
 *         System32\xinput1_3.dll 本体，看不到这里发生的一切。
 */
/* 调用方模块门禁：Steam overlay（gameoverlayrenderer64.dll）会被注入游戏进程，
 * 它内部的 XInput 轮询同样会走到本代理的导出上——若不加区分，bot 状态会"外泄"给 Steam
 * （覆盖层弹手柄提示 / Steam Input 把按键当输入）。这里用调用栈回溯找到**第一个非本模块**
 * 的调用方，只对它自己的游戏目录放行。 */
#define _CRT_SECURE_NO_WARNINGS
#include <windows.h>
#include <stdint.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <wchar.h>
#include "pad_shared.h"

#ifndef _countof
#define _countof(a) (sizeof(a) / sizeof((a)[0]))
#endif

/* ---------------- XInput 类型/常量（不链接 xinput.lib，避免自引用） ---------------- */
#define XINPUT_GAMEPAD_DPAD_UP        0x0001
#define XINPUT_GAMEPAD_GUIDE          0x0400
/* 与 winerror.h 的 ERROR_* 同名会撞，前缀化；数值取自 xinput.h */
#define XI_ERROR_DEVICE_NOT_CONNECTED 1167L
#define XI_ERROR_EMPTY                1168L
#define XINPUT_FLAG_GAMEPAD           0x00000001
#define XINPUT_DEVTYPE_GAMEPAD        0x01
#define XINPUT_DEVSUBTYPE_GAMEPAD     0x01
#define BATTERY_TYPE_WIRED            0x01
#define BATTERY_LEVEL_FULL            0x03

typedef struct { WORD wButtons; BYTE bLeftTrigger, bRightTrigger;
                 SHORT sThumbLX, sThumbLY, sThumbRX, sThumbRY; } XINPUT_GAMEPAD;
typedef struct { DWORD dwPacketNumber; XINPUT_GAMEPAD Gamepad; } XINPUT_STATE;
typedef struct { WORD wLeftMotorSpeed, wRightMotorSpeed; } XINPUT_VIBRATION;
typedef struct { BYTE Type, SubType; WORD Flags; XINPUT_GAMEPAD Gamepad; XINPUT_VIBRATION Vibration; } XINPUT_CAPABILITIES;
typedef struct { BYTE BatteryType, BatteryLevel; } XINPUT_BATTERY_INFORMATION;
typedef struct { WORD VirtualKey; WCHAR Unicode; WORD Flags; BYTE UserIndex; BYTE HidCode; } XINPUT_KEYSTROKE;

typedef DWORD (WINAPI *PFN_GET_STATE)(DWORD, XINPUT_STATE*);
typedef DWORD (WINAPI *PFN_SET_STATE)(DWORD, XINPUT_VIBRATION*);
typedef DWORD (WINAPI *PFN_GET_CAPS)(DWORD, DWORD, XINPUT_CAPABILITIES*);
typedef void  (WINAPI *PFN_ENABLE)(BOOL);
typedef DWORD (WINAPI *PFN_GET_BATTERY)(DWORD, BYTE, XINPUT_BATTERY_INFORMATION*);
typedef DWORD (WINAPI *PFN_GET_KEYSTROKE)(DWORD, DWORD, XINPUT_KEYSTROKE*);
typedef DWORD (WINAPI *PFN_GET_GUIDS)(DWORD, GUID*, GUID*);
typedef DWORD (WINAPI *PFN_GET_AUDIO_IDS)(DWORD, WCHAR*, UINT*, WCHAR*, UINT*);

/* ---------------- 全局状态 ---------------- */
static struct {
    PFN_GET_STATE      GetState;
    PFN_GET_STATE      GetStateEx;
    PFN_SET_STATE      SetState;
    PFN_GET_CAPS       GetCaps;
    PFN_ENABLE         Enable;
    PFN_GET_BATTERY    GetBattery;
    PFN_GET_KEYSTROKE  GetKeystroke;
    PFN_GET_GUIDS      GetGuids;
    PFN_GET_AUDIO_IDS  GetAudioIds;
} g_real;

static WCHAR        g_dllDir[MAX_PATH];
static WCHAR        g_iniPath[MAX_PATH];
static WCHAR        g_logPath[MAX_PATH];
static WCHAR        g_targets[8][64];
static int          g_targetCount;
static UINT         g_targetBit = PAD_TARGET_GLOBAL;
static PadSharedV1* g_shm;
static HANDLE       g_shmHandle;
static HMODULE      g_realMod;
static HANDLE       g_watchdogThread;
static volatile LONG g_watchdogStop;
static BOOL         g_whitelisted;
static BOOL         g_proxyEnabled = TRUE;
static BOOL         g_logEnabled = TRUE;
static BOOL         g_counterHook;
static ULONGLONG    g_heartbeatTimeout = PAD_HEARTBEAT_TIMEOUT_MS;
static volatile LONG g_initState;          /* 0=未初始化 1=初始化中 2=完成 */
static volatile LONG g_packet;
static volatile LONG g_userEnabled = 1;
static volatile LONG g_syntheticCalls;
static void*        g_steamTarget;
static LONG64       g_steamOrigBytes;
static BOOL         g_steamHookSaved;
static BOOL         g_ownHookActive;
static CRITICAL_SECTION g_hookCs;
static volatile LONG g_hookCsReady;
static CRITICAL_SECTION g_logCs;
static volatile LONG g_logCsReady;
static HMODULE      g_selfModule;
static BOOL         g_callerScope = TRUE;
static ULONGLONG    g_lastScopeLog;
static ULONGLONG    g_lastShmRetry;
static volatile LONG g_shmRetryBusy;
static volatile LONG g_lastExternalOverwriteWarn;
typedef struct CallerCacheEntry {
    void* addr;
    LONG  inside; /* 1=inside game dir, 0=outside, -1=empty */
} CallerCacheEntry;
static CallerCacheEntry g_callerCache[16];
static SRWLOCK          g_callerCacheLock = SRWLOCK_INIT;
static const char   g_proxyVersionMarker[] = "EFOOTBALL_BOT_PROXY_V2";
typedef USHORT (WINAPI *PFN_RTL_CAPTURE)(ULONG FramesToSkip, ULONG FramesToCapture, PVOID* BackTrace, PULONG BackTraceHash);
static PFN_RTL_CAPTURE g_capture;

/* ---------------- 日志 ---------------- */
static void LogW(const WCHAR* fmt, ...)
{
    if (!g_logEnabled || !g_logPath[0]) return;
    WCHAR buf[1024];
    va_list ap; va_start(ap, fmt);
    vswprintf(buf, _countof(buf), fmt, ap);
    va_end(ap);
    buf[_countof(buf) - 1] = 0;

    /* UTF-8 落盘：不依赖 locale，MSVC / mingw 行为一致 */
    char utf8[4096];
    int n = WideCharToMultiByte(CP_UTF8, 0, buf, -1, utf8, (int)sizeof(utf8) - 1, NULL, NULL);
    if (n <= 0) return;
    utf8[n - 1] = 0;

    if (g_logCsReady) EnterCriticalSection(&g_logCs);
    FILE* f = _wfopen(g_logPath, L"ab");
    if (f) {
        SYSTEMTIME st; GetLocalTime(&st);
        char head[64];
        int h = sprintf(head, "[%04d-%02d-%02d %02d:%02d:%02d] ",
                        st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond);
        if (h > 0) fwrite(head, 1, (size_t)h, f);
        fwrite(utf8, 1, strlen(utf8), f);
        fwrite("\r\n", 1, 2, f);
        fclose(f);
    }
    if (g_logCsReady) LeaveCriticalSection(&g_logCs);
}

/* 序号 1 占位：System32 里导出名是 DllMain（真实入口），这里放个空桩保证
 * 「按序号导入」的游戏不会因为查不到 #1 而加载失败（没有任何游戏导它）。 */
void __stdcall ProxyOrdinal1(void) { }

/* 导出函数前置声明（EnsureOwnHook 需要取地址） */
#if defined(__GNUC__)
__attribute__((aligned(16)))
#endif
DWORD WINAPI XInputGetState(DWORD idx, XINPUT_STATE* st);

/* ---------------- 内联 JMP 改写（可逆反 Steam Input hook，8B 原子 CAS 避免撕裂） ---------------- */
static BOOL PatchBytes8(void* at, LONG64 desired)
{
    if ((((uintptr_t)at) & 7u) != 0) return FALSE;
    DWORD old = 0;
    if (!VirtualProtect(at, 8, PAGE_EXECUTE_READWRITE, &old)) return FALSE;
    BOOL ok = FALSE;
    volatile LONG64* slot = (volatile LONG64*)at;
    for (int i = 0; i < 4; i++) {
        LONG64 cur = *slot;
        if (InterlockedCompareExchange64(slot, desired, cur) == cur) {
            ok = TRUE;
            break;
        }
    }
    VirtualProtect(at, 8, old, &old);
    if (ok) FlushInstructionCache(GetCurrentProcess(), at, 8);
    return ok;
}

static LONG64 MakeJmpBytes8(void* at, void* to, LONG64 cur)
{
    int32_t rel = (int32_t)((unsigned char*)to - ((unsigned char*)at + 5));
    unsigned char bytes[8];
    memcpy(bytes, &cur, 8);
    bytes[0] = 0xE9;
    memcpy(bytes + 1, &rel, sizeof(rel));
    LONG64 next = 0;
    memcpy(&next, bytes, 8);
    return next;
}

static DWORD WINAPI FilterGetState(DWORD idx, XINPUT_STATE* st);
static BOOL ReadSnapshot(PadSharedV1* out);

static BOOL BotIsActiveNow(void)
{
    if (!g_proxyEnabled || !g_whitelisted) return FALSE;
    if (InterlockedCompareExchange(&g_userEnabled, 1, 1) == 0) return FALSE;
    PadSharedV1 snap;
    if (!ReadSnapshot(&snap)) return FALSE;
    if (snap.magic != PAD_SHM_MAGIC || snap.version != PAD_SHM_VERSION) return FALSE;
    if (snap.structSize != (uint32_t)sizeof(PadSharedV1)) return FALSE;
    if (!(snap.flags & PAD_FLAG_ACTIVE)) return FALSE;
    if (snap.flags & PAD_FLAG_PANIC) return FALSE;
    if (!(snap.targetMask & g_targetBit)) return FALSE;
    if (snap.heartbeatMs <= 0) return FALSE;
    ULONGLONG now = GetTickCount64();
    ULONGLONG hb = (ULONGLONG)snap.heartbeatMs;
    if (hb > now || (now - hb) > g_heartbeatTimeout) return FALSE;
    return TRUE;
}

static void SyncCounterHook(void)
{
    if (!g_counterHook || InterlockedCompareExchange(&g_hookCsReady, 1, 1) == 0) return;
    EnterCriticalSection(&g_hookCs);
    unsigned char* p = (unsigned char*)&XInputGetState;
    LONG64 cur = 0;
    memcpy(&cur, p, 8);
    unsigned char curBytes[8];
    memcpy(curBytes, &cur, 8);

    if (BotIsActiveNow()) {
        if (curBytes[0] == 0xE9) {
            int32_t rel = 0;
            memcpy(&rel, curBytes + 1, sizeof(rel));
            void* target = (void*)(p + 5 + rel);
            if (target != (void*)&FilterGetState) {
                g_steamOrigBytes = cur;
                g_steamHookSaved = TRUE;
                g_steamTarget = target;
                LONG64 next = MakeJmpBytes8(p, (void*)&FilterGetState, cur);
                if (PatchBytes8(p, next)) {
                    g_ownHookActive = TRUE;
                    LogW(L"反 hook(v2)：Bot 激活，已临时接管 Steam hook (%p)", target);
                }
            }
        }
    } else if (g_ownHookActive && g_steamHookSaved) {
        if (curBytes[0] == 0xE9) {
            int32_t rel = 0;
            memcpy(&rel, curBytes + 1, sizeof(rel));
            void* target = (void*)(p + 5 + rel);
            if (target == (void*)&FilterGetState) {
                if (PatchBytes8(p, g_steamOrigBytes)) {
                    g_ownHookActive = FALSE;
                    LogW(L"反 hook(v2)：Bot 已停机/心跳过期，已原子还原 Steam 原 hook 字节");
                }
            } else {
                g_ownHookActive = FALSE;
                if (InterlockedCompareExchange(&g_lastExternalOverwriteWarn, 1, 0) == 0) {
                    LogW(L"反 hook(v2)：检测到 XInputGetState 跳转到外部模块 (%p)，已放弃还原", target);
                }
            }
        } else {
            g_ownHookActive = FALSE;
            if (InterlockedCompareExchange(&g_lastExternalOverwriteWarn, 1, 0) == 0) {
                LogW(L"反 hook(v2)：检测到 XInputGetState 入口被外部改写，已放弃还原");
            }
        }
    }
    LeaveCriticalSection(&g_hookCs);
}

static DWORD WINAPI HookWatchdog(LPVOID unused)
{
    (void)unused;
    while (InterlockedCompareExchange(&g_watchdogStop, 0, 0) == 0) {
        Sleep(250);
        if (InterlockedCompareExchange(&g_watchdogStop, 0, 0) != 0) break;
        SyncCounterHook();
    }
    return 0;
}

/* ---------------- 初始化 ---------------- */
static void BuildPath(WCHAR* out, size_t cch, const WCHAR* name)
{
    size_t len = 0;
    if (cch == 0) return;
    while (g_dllDir[len] && len + 1 < cch) { out[len] = g_dllDir[len]; len++; }
    out[len] = 0;
    if (len + 1 < cch) { out[len++] = L'\\'; out[len] = 0; }
    wcsncat(out, name, cch - len - 1);
}

/* 部署脚本常把 ini 存成 UTF-8 with BOM：GetPrivateProfileStringW 会把 BOM 当成
 * 第一行的第一个字符，导致 [proxy] 段读不到（表现：白名单永远判非目标）。
 * 这里就地去掉 BOM（幂等，只改前 3 字节）。 */
static void NormalizeIni(void)
{
    HANDLE f = CreateFileW(g_iniPath, GENERIC_READ | GENERIC_WRITE, FILE_SHARE_READ, NULL,
                           OPEN_EXISTING, 0, NULL);
    if (f == INVALID_HANDLE_VALUE) return;
    BYTE head[3] = {0};
    DWORD read = 0;
    if (ReadFile(f, head, 3, &read, NULL) && read == 3 &&
        head[0] == 0xEF && head[1] == 0xBB && head[2] == 0xBF) {
        LARGE_INTEGER size; GetFileSizeEx(f, &size);
        DWORD rest = (DWORD)(size.QuadPart - 3);
        BYTE* buf = (BYTE*)malloc(rest ? rest : 1);
        if (buf) {
            DWORD got = 0;
            SetFilePointer(f, 3, NULL, FILE_BEGIN);
            if (ReadFile(f, buf, rest, &got, NULL) && got == rest) {
                SetFilePointer(f, 0, NULL, FILE_BEGIN);
                DWORD wrote = 0;
                if (WriteFile(f, buf, got, &wrote, NULL) && wrote == got) {
                    SetFilePointer(f, got, NULL, FILE_BEGIN);
                    SetEndOfFile(f);
                }
            }
            free(buf);
        }
    }
    CloseHandle(f);
}

static void LoadIni(void)
{
    WCHAR tmp[512];
    GetPrivateProfileStringW(L"proxy", L"TargetProcess", L"eFootball.exe", tmp, _countof(tmp), g_iniPath);
    g_targetCount = 0;
    WCHAR* cursor = tmp;
    while (*cursor && g_targetCount < 8) {
        WCHAR* start = cursor;
        while (*cursor && *cursor != L';' && *cursor != L',') cursor++;
        WCHAR* end = cursor;
        if (*cursor) *cursor++ = 0;
        while (start < end && *start == L' ') start++;
        while (end > start && end[-1] == L' ') end--;
        if (end > start) {
            size_t n = (size_t)(end - start);
            if (n > 63) n = 63;
            memcpy(g_targets[g_targetCount], start, n * sizeof(WCHAR));
            g_targets[g_targetCount][n] = 0;
            g_targetCount++;
        }
    }
    UINT id = GetPrivateProfileIntW(L"proxy", L"TargetId", 1, g_iniPath);
    g_logEnabled = GetPrivateProfileIntW(L"proxy", L"Log", 1, g_iniPath) != 0;
    /* 目标位固定 PAD_TARGET_GLOBAL（0x0001）：本仓库只支持国际服，Worker 写侧也只写这一位。
     * 旧双服部署残留的 TargetId=2 曾映射到 0x0002，而 0x0002 现在没有任何一方会写 ——
     * 按它算 targetMask 会恒不匹配，表现为「BotOwns 永远 false、按键全无反应」。
     * 所以非 1 的值一律归一到 GLOBAL，并留一条日志便于排查旧 ini。 */
    g_targetBit = PAD_TARGET_GLOBAL;
    if (id != 1)
        LogW(L"xinput_proxy.ini 的 TargetId=%u 已废弃（本仓库只支持国际服），已按 TargetId=1（PAD_TARGET_GLOBAL）处理", id);
    g_proxyEnabled = GetPrivateProfileIntW(L"proxy", L"Enable", 1, g_iniPath) != 0;
    g_counterHook = GetPrivateProfileIntW(L"proxy", L"CounterHook", 1, g_iniPath) != 0;
    g_callerScope = GetPrivateProfileIntW(L"proxy", L"CallerScope", 1, g_iniPath) != 0;
    INT rawTimeout = (INT)GetPrivateProfileIntW(L"proxy", L"HeartbeatTimeoutMs",
                                                PAD_HEARTBEAT_TIMEOUT_MS, g_iniPath);
    if (rawTimeout <= 0) {
        g_heartbeatTimeout = PAD_HEARTBEAT_TIMEOUT_MS;
        LogW(L"xinput_proxy.ini 的 HeartbeatTimeoutMs=%d 无效，已回退默认 %dms",
             rawTimeout, PAD_HEARTBEAT_TIMEOUT_MS);
    } else if (rawTimeout < PAD_HEARTBEAT_TIMEOUT_MIN_MS) {
        g_heartbeatTimeout = PAD_HEARTBEAT_TIMEOUT_MIN_MS;
        LogW(L"xinput_proxy.ini 的 HeartbeatTimeoutMs=%d 过小，已钳制为 %dms",
             rawTimeout, PAD_HEARTBEAT_TIMEOUT_MIN_MS);
    } else if (rawTimeout > PAD_HEARTBEAT_TIMEOUT_MAX_MS) {
        g_heartbeatTimeout = PAD_HEARTBEAT_TIMEOUT_MAX_MS;
        LogW(L"xinput_proxy.ini 的 HeartbeatTimeoutMs=%d 过大，已钳制为 %dms",
             rawTimeout, PAD_HEARTBEAT_TIMEOUT_MAX_MS);
    } else {
        g_heartbeatTimeout = (ULONGLONG)rawTimeout;
    }
}

static BOOL ProcessIsTarget(void)
{
    WCHAR exe[MAX_PATH] = {0};
    GetModuleFileNameW(NULL, exe, MAX_PATH);
    const WCHAR* base = wcsrchr(exe, L'\\');
    base = base ? base + 1 : exe;
    for (int i = 0; i < g_targetCount; i++)
        if (_wcsicmp(base, g_targets[i]) == 0) return TRUE;
    return FALSE;
}

static void OpenShared(void)
{
    /* 共享内存名固定用编译期常量 PAD_SHM_NAME，不跟 ini 里的 SharedName 走。
     * 原因：旧版本（以及上游分叉版）投放时会在 ini 里写各自的名字，跟着 ini 打开就可能
     * 连到另一套程序的映射上——读到的是别人的按键状态，或者自己写的按键被对方覆盖。
     * ini 里的值只在名字不一致时留一条日志，便于排查"为什么改了名却没生效"。 */
    WCHAR iniName[256] = {0};
    GetPrivateProfileStringW(L"proxy", L"SharedName", PAD_SHM_NAME, iniName, _countof(iniName), g_iniPath);
    if (iniName[0] && _wcsicmp(iniName, PAD_SHM_NAME) != 0)
        LogW(L"ini 里的 SharedName=%ls 与内置名 %ls 不一致，已忽略 ini、按内置名连接", iniName, PAD_SHM_NAME);

    g_shmHandle = OpenFileMappingW(FILE_MAP_READ | FILE_MAP_WRITE, FALSE, PAD_SHM_NAME);
    if (!g_shmHandle) {
        // Worker 没起：自己建一个空映射，避免崩溃，但必须留下可诊断的日志。
        g_shmHandle = CreateFileMappingW(INVALID_HANDLE_VALUE, NULL, PAGE_READWRITE, 0,
                                         sizeof(PadSharedV1), PAD_SHM_NAME);
        LogW(L"共享内存不存在，已自建空映射：名字=%ls（Worker 未启动）", PAD_SHM_NAME);
    }
    if (g_shmHandle) {
        g_shm = (PadSharedV1*)MapViewOfFile(g_shmHandle, FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, sizeof(PadSharedV1));
        if (!g_shm) {
            CloseHandle(g_shmHandle);
            g_shmHandle = NULL;
        }
    }
}

static void InitOnce(void)
{
    if (InterlockedCompareExchange(&g_initState, 1, 0) != 0) {
        while (g_initState != 2) Sleep(1);
        return;
    }

    for (int i = 0; i < 16; i++) {
        g_callerCache[i].addr = NULL;
        g_callerCache[i].inside = -1;
    }
    if (!g_logCsReady) {
        InitializeCriticalSection(&g_logCs);
        InterlockedExchange(&g_logCsReady, 1);
    }

    HMODULE self = NULL;
    GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                       (LPCWSTR)&InitOnce, &self);
    g_selfModule = self;
    g_capture = (PFN_RTL_CAPTURE)GetProcAddress(GetModuleHandleW(L"ntdll.dll"), "RtlCaptureStackBackTrace");
    WCHAR selfPath[MAX_PATH] = {0};
    GetModuleFileNameW(self, selfPath, MAX_PATH);
    wcsncpy(g_dllDir, selfPath, MAX_PATH - 1);
    g_dllDir[MAX_PATH - 1] = 0;
    WCHAR* slash = wcsrchr(g_dllDir, L'\\');
    if (slash) *slash = 0;
    const WCHAR* selfName = wcsrchr(selfPath, L'\\');
    selfName = selfName ? selfName + 1 : L"xinput1_3.dll";
    BuildPath(g_iniPath, MAX_PATH, L"xinput_proxy.ini");
    BuildPath(g_logPath, MAX_PATH, L"xinput_proxy.log");

    NormalizeIni();
    LoadIni();
    g_whitelisted = ProcessIsTarget();

    const WCHAR* candidates[4] = { selfName, L"xinput1_4.dll", L"xinput1_3.dll", L"xinput9_1_0.dll" };
    const WCHAR* loadedRealName = L"";
    HMODULE real = NULL;
    for (int i = 0; i < 4 && !real; i++) {
        const WCHAR* cand = candidates[i];
        BOOL dup = FALSE;
        for (int j = 0; j < i; j++) {
            if (_wcsicmp(candidates[j], cand) == 0) { dup = TRUE; break; }
        }
        if (dup) continue;
        WCHAR sys[MAX_PATH];
        GetSystemDirectoryW(sys, MAX_PATH);
        wcsncat(sys, L"\\", MAX_PATH - wcslen(sys) - 1);
        wcsncat(sys, cand, MAX_PATH - wcslen(sys) - 1);
        real = LoadLibraryExW(sys, NULL, LOAD_LIBRARY_SEARCH_SYSTEM32 | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS);
        if (!real) real = LoadLibraryExW(sys, NULL, 0);
        if (real) loadedRealName = cand;
    }
    g_realMod = real;
    if (real) {
        g_real.GetState     = (PFN_GET_STATE)GetProcAddress(real, "XInputGetState");
        g_real.GetStateEx   = (PFN_GET_STATE)GetProcAddress(real, (LPCSTR)100);
        g_real.SetState     = (PFN_SET_STATE)GetProcAddress(real, "XInputSetState");
        g_real.GetCaps      = (PFN_GET_CAPS)GetProcAddress(real, "XInputGetCapabilities");
        g_real.Enable       = (PFN_ENABLE)GetProcAddress(real, "XInputEnable");
        g_real.GetBattery   = (PFN_GET_BATTERY)GetProcAddress(real, "XInputGetBatteryInformation");
        g_real.GetKeystroke = (PFN_GET_KEYSTROKE)GetProcAddress(real, "XInputGetKeystroke");
        g_real.GetGuids     = (PFN_GET_GUIDS)GetProcAddress(real, "XInputGetDSoundAudioDeviceGuids");
        g_real.GetAudioIds  = (PFN_GET_AUDIO_IDS)GetProcAddress(real, "XInputGetAudioDeviceIds");
    }
    if (g_proxyEnabled) OpenShared();

    LogW(L"代理(%ls/%hs)已加载：Enable=%d 进程=%ls 白名单=%d 目标位=0x%X 心跳超时=%llums 共享内存=%p 真身=%p(%ls)",
         selfName, g_proxyVersionMarker, g_proxyEnabled, g_whitelisted ? L"命中" : L"非目标",
         g_whitelisted, g_targetBit, (unsigned long long)g_heartbeatTimeout, g_shm, real,
         loadedRealName[0] ? loadedRealName : L"无");

    if (g_proxyEnabled && g_whitelisted) {
        HMODULE pinned = NULL;
        GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_PIN,
                           (LPCWSTR)&InitOnce, &pinned);
    }
    if (g_proxyEnabled && g_whitelisted && g_counterHook) {
        InitializeCriticalSection(&g_hookCs);
        InterlockedExchange(&g_hookCsReady, 1);
        SyncCounterHook();
        g_watchdogThread = CreateThread(NULL, 0, HookWatchdog, NULL, 0, NULL);
    }

    InterlockedExchange(&g_initState, 2);
}

/* ---------------- 调用方模块门禁 ---------------- */

/* 返回调用方是否属于"游戏自己的目录"（游戏 exe / EF*.dll / SDL2.dll 都在同一个 Binaries\Win64）。 */
static BOOL CallerIsGameModule(void)
{
    if (!g_callerScope) return TRUE;
    if (!g_capture) return TRUE;   /* 取不到回溯 API 时退回旧行为，避免误杀输入 */

    void* frames[16];
    USHORT n = g_capture(1, 16, frames, NULL);
    for (USHORT i = 0; i < n; i++) {
        void* addr = frames[i];
        size_t slot = (((uintptr_t)addr) >> 4) & 15u;
        AcquireSRWLockShared(&g_callerCacheLock);
        void* cachedAddr = g_callerCache[slot].addr;
        LONG cachedInside = g_callerCache[slot].inside;
        ReleaseSRWLockShared(&g_callerCacheLock);
        if (cachedAddr == addr && (cachedInside == 0 || cachedInside == 1)) {
            return cachedInside == 1;
        }
        HMODULE m = NULL;
        if (!GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS |
                                GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                                (LPCWSTR)addr, &m) || !m) continue;
        if (m == g_selfModule) continue;   /* 跳过本代理自己的导出/过滤函数 */

        WCHAR path[MAX_PATH];
        if (!GetModuleFileNameW(m, path, MAX_PATH)) return FALSE;
        size_t d = wcslen(g_dllDir);
        BOOL inside = _wcsnicmp(path, g_dllDir, d) == 0 && (path[d] == L'\\' || path[d] == 0);
        AcquireSRWLockExclusive(&g_callerCacheLock);
        g_callerCache[slot].addr = addr;
        g_callerCache[slot].inside = inside ? 1 : 0;
        ReleaseSRWLockExclusive(&g_callerCacheLock);

        ULONGLONG now = GetTickCount64();
        ULONGLONG prev = (ULONGLONG)InterlockedCompareExchange64((volatile LONG64*)&g_lastScopeLog, 0, 0);
        if (!inside && now > prev && (now - prev) > 5000 &&
            InterlockedCompareExchange64((volatile LONG64*)&g_lastScopeLog, (LONG64)now, (LONG64)prev) == (LONG64)prev) {
            LogW(L"非游戏模块的 XInput 调用已透传（不喂合成状态）：%ls", path);
        }
        return inside;
    }
    return FALSE;   /* 调用方不在任何模块（JIT 等）：不喂，安全优先 */
}

/* ---------------- 共享内存读取（seqlock） ---------------- */
static BOOL ReadSnapshot(PadSharedV1* out)
{
    if (!g_shm) {
        ULONGLONG now = GetTickCount64();
        ULONGLONG prev = (ULONGLONG)InterlockedCompareExchange64((volatile LONG64*)&g_lastShmRetry, 0, 0);
        if (now >= prev && (now - prev) > 1000 && InterlockedCompareExchange(&g_shmRetryBusy, 1, 0) == 0) {
            InterlockedExchange64((volatile LONG64*)&g_lastShmRetry, (LONG64)now);
            OpenShared();
            InterlockedExchange(&g_shmRetryBusy, 0);
        }
        if (!g_shm) return FALSE;
    }
    for (int i = 0; i < 8; i++) {
        LONG64 s1 = g_shm->seq;
        if (s1 & 1) { YieldProcessor(); continue; }
        MemoryBarrier();
        memcpy(out, g_shm, sizeof(*out));
        MemoryBarrier();
        if (g_shm->seq == s1) return TRUE;
        YieldProcessor();
    }
    return FALSE;
}

static BOOL BotOwns(DWORD idx, PadSharedV1* snap)
{
    if (!g_proxyEnabled || !g_whitelisted || idx != 0) return FALSE;
    if (InterlockedCompareExchange(&g_userEnabled, 1, 1) == 0) return FALSE; /* XInputEnable(FALSE) 期间透传 */
    /* 先校验共享内存与活跃状态，再做调用方栈回溯，避免未挂机时高频栈回溯开销 */
    if (!ReadSnapshot(snap)) return FALSE;
    if (snap->magic != PAD_SHM_MAGIC || snap->version != PAD_SHM_VERSION) return FALSE;
    if (snap->structSize != (uint32_t)sizeof(PadSharedV1)) return FALSE;
    if (!(snap->flags & PAD_FLAG_ACTIVE)) return FALSE;
    if (snap->flags & PAD_FLAG_PANIC) return FALSE;
    if (!(snap->targetMask & g_targetBit)) return FALSE;
    if (snap->heartbeatMs <= 0) return FALSE;
    ULONGLONG now = GetTickCount64();
    ULONGLONG hb = (ULONGLONG)snap->heartbeatMs;
    if (hb > now || (now - hb) > g_heartbeatTimeout) return FALSE; /* 未来时间戳或 Worker 已死 → 透传 */
    if (!CallerIsGameModule()) return FALSE;   /* Steam overlay 等非游戏模块一律透传 */
    return TRUE;
}

/* Record consumption by call kind, preserving ABI v1 (size=104).
 * Only actual XInputGetState(Ex) reads update proxySeenMs and proxyCalls. */
static void NoteProxyUse(int kind, LONG64 snapSeq)
{
    PadSharedV1* mapping = g_shm;
    if (!mapping) return;
    mapping->proxyPid = GetCurrentProcessId();
    InterlockedOr((volatile LONG*)&mapping->proxyFlags, 1);
    if (kind == PROXY_CALL_STATE) {
        InterlockedIncrement(&g_syntheticCalls);
        InterlockedIncrement(&mapping->proxyCalls);
        InterlockedIncrement((volatile LONG*)&mapping->reserved[1]);
        mapping->reserved[4] = (uint32_t)(snapSeq & 0xFFFFFFFFLL);
        MemoryBarrier();
        mapping->proxySeenMs = (LONG64)GetTickCount64();
    } else if (kind == PROXY_CALL_QUERY) {
        InterlockedIncrement((volatile LONG*)&mapping->reserved[2]);
    } else if (kind == PROXY_CALL_VIBRATION) {
        InterlockedIncrement((volatile LONG*)&mapping->reserved[3]);
    }
}

static DWORD WINAPI FilterGetStateCore(DWORD idx, XINPUT_STATE* st, BOOL isEx)
{
    PadSharedV1 snap;
    if (st && BotOwns(idx, &snap)) {
        memset(st, 0, sizeof(*st));
        st->dwPacketNumber = (DWORD)InterlockedIncrement(&g_packet);
        if (!(snap.flags & PAD_FLAG_PANIC)) {
            st->Gamepad.wButtons       = snap.buttons;
            st->Gamepad.bLeftTrigger   = snap.leftTrigger;
            st->Gamepad.bRightTrigger  = snap.rightTrigger;
            st->Gamepad.sThumbLX       = snap.thumbLX;
            st->Gamepad.sThumbLY       = snap.thumbLY;
            st->Gamepad.sThumbRX       = snap.thumbRX;
            st->Gamepad.sThumbRY       = snap.thumbRY;
        }
        NoteProxyUse(PROXY_CALL_STATE, snap.seq);
        return ERROR_SUCCESS;
    }
    if (isEx && g_real.GetStateEx) return g_real.GetStateEx(idx, st);
    if (!g_real.GetState) return XI_ERROR_DEVICE_NOT_CONNECTED;
    return g_real.GetState(idx, st);
}

static DWORD WINAPI FilterGetState(DWORD idx, XINPUT_STATE* st)
{
    return FilterGetStateCore(idx, st, FALSE);
}

/* ---------------- 导出函数（名称 + 序号，见 xinput1_3.def） ---------------- */
#if defined(__GNUC__)
__attribute__((aligned(16)))
#endif
DWORD WINAPI XInputGetState(DWORD idx, XINPUT_STATE* st)
{
    InitOnce();
    return FilterGetStateCore(idx, st, FALSE);
}

DWORD WINAPI XInputGetStateEx(DWORD idx, XINPUT_STATE* st)
{
    InitOnce();
    return FilterGetStateCore(idx, st, TRUE);
}

DWORD WINAPI XInputSetState(DWORD idx, XINPUT_VIBRATION* vib)
{
    InitOnce();
    PadSharedV1 snap;
    if (BotOwns(idx, &snap)) { NoteProxyUse(PROXY_CALL_VIBRATION, snap.seq); return ERROR_SUCCESS; } /* 震动不落到真实手柄 */
    return g_real.SetState ? g_real.SetState(idx, vib) : ERROR_DEVICE_NOT_CONNECTED;
}

DWORD WINAPI XInputGetCapabilities(DWORD idx, DWORD flags, XINPUT_CAPABILITIES* caps)
{
    InitOnce();
    PadSharedV1 snap;
    if (caps && BotOwns(idx, &snap)) {
        memset(caps, 0, sizeof(*caps));
        caps->Type      = XINPUT_DEVTYPE_GAMEPAD;
        caps->SubType   = XINPUT_DEVSUBTYPE_GAMEPAD;
        caps->Flags     = 0;
        caps->Gamepad.wButtons       = 0xF3FF;
        caps->Gamepad.bLeftTrigger   = 0xFF;
        caps->Gamepad.bRightTrigger  = 0xFF;
        caps->Gamepad.sThumbLX       = (SHORT)0xFFC0;
        caps->Gamepad.sThumbLY       = (SHORT)0xFFC0;
        caps->Gamepad.sThumbRX       = (SHORT)0xFFC0;
        caps->Gamepad.sThumbRY       = (SHORT)0xFFC0;
        caps->Vibration.wLeftMotorSpeed  = 0xFF;
        caps->Vibration.wRightMotorSpeed = 0xFF;
        NoteProxyUse(PROXY_CALL_QUERY, snap.seq);
        return ERROR_SUCCESS;
    }
    return g_real.GetCaps ? g_real.GetCaps(idx, flags, caps) : ERROR_DEVICE_NOT_CONNECTED;
}

void WINAPI XInputEnable(BOOL enable)
{
    InitOnce();
    InterlockedExchange(&g_userEnabled, enable ? 1 : 0);
    if (g_real.Enable) g_real.Enable(enable);
}

DWORD WINAPI XInputGetBatteryInformation(DWORD idx, BYTE devType, XINPUT_BATTERY_INFORMATION* b)
{
    InitOnce();
    PadSharedV1 snap;
    if (b && BotOwns(idx, &snap)) {
        b->BatteryType  = BATTERY_TYPE_WIRED;
        b->BatteryLevel = BATTERY_LEVEL_FULL;
        NoteProxyUse(PROXY_CALL_QUERY, snap.seq);
        return ERROR_SUCCESS;
    }
    return g_real.GetBattery ? g_real.GetBattery(idx, devType, b) : ERROR_DEVICE_NOT_CONNECTED;
}

DWORD WINAPI XInputGetKeystroke(DWORD idx, DWORD reserved, XINPUT_KEYSTROKE* ks)
{
    InitOnce();
    PadSharedV1 snap;
    if (BotOwns(idx, &snap)) { NoteProxyUse(PROXY_CALL_QUERY, snap.seq); return XI_ERROR_EMPTY; }
    return g_real.GetKeystroke ? g_real.GetKeystroke(idx, reserved, ks) : ERROR_DEVICE_NOT_CONNECTED;
}

DWORD WINAPI XInputGetDSoundAudioDeviceGuids(DWORD idx, GUID* render, GUID* capture)
{
    InitOnce();
    PadSharedV1 snap;
    if (BotOwns(idx, &snap)) {
        if (render)  memset(render, 0, sizeof(GUID));
        if (capture) memset(capture, 0, sizeof(GUID));
        return ERROR_SUCCESS;
    }
    return g_real.GetGuids ? g_real.GetGuids(idx, render, capture) : ERROR_DEVICE_NOT_CONNECTED;
}

/* 以下为未文档化接口的占位：返回“未连接”，避免依赖真身缺失 */
/* xinput1_4 独有导出：音频设备 ID（1_3 没有；靠 .def 决定导不导出） */
DWORD WINAPI XInputGetAudioDeviceIds(DWORD idx, WCHAR* render, UINT* renderCount,
                                     WCHAR* capture, UINT* captureCount)
{
    InitOnce();
    PadSharedV1 snap;
    if (BotOwns(idx, &snap)) {
        if (render && renderCount) *renderCount = 0;
        if (capture && captureCount) *captureCount = 0;
        NoteProxyUse(PROXY_CALL_QUERY, snap.seq);
        return ERROR_SUCCESS;
    }
    return g_real.GetAudioIds ? g_real.GetAudioIds(idx, render, renderCount, capture, captureCount) : XI_ERROR_DEVICE_NOT_CONNECTED;
}

DWORD WINAPI XInputWaitForGuideButton(DWORD idx, DWORD flags, void* p) { (void)idx; (void)flags; (void)p; return XI_ERROR_DEVICE_NOT_CONNECTED; }
DWORD WINAPI XInputCancelGuideButtonWait(DWORD idx) { (void)idx; return XI_ERROR_DEVICE_NOT_CONNECTED; }
DWORD WINAPI XInputPowerOffController(DWORD idx) { (void)idx; return XI_ERROR_DEVICE_NOT_CONNECTED; }

BOOL WINAPI DllMain(HINSTANCE inst, DWORD reason, LPVOID reserved)
{
    (void)inst;
    if (reason == DLL_PROCESS_ATTACH) {
        DisableThreadLibraryCalls(inst);
    } else if (reason == DLL_PROCESS_DETACH) {
        InterlockedExchange(&g_watchdogStop, 1);
        if (g_ownHookActive && g_steamHookSaved) {
            unsigned char* p = (unsigned char*)&XInputGetState;
            if (p[0] == 0xE9) {
                int32_t rel = 0;
                memcpy(&rel, p + 1, sizeof(rel));
                if ((void*)(p + 5 + rel) == (void*)&FilterGetState) {
                    PatchBytes8(p, g_steamOrigBytes);
                }
            }
            g_ownHookActive = FALSE;
        }
        if (g_watchdogThread) {
            /* DllMain 持 OS Loader Lock，绝不可 WaitForSingleObject 等线程退出或调 FreeLibrary */
            CloseHandle(g_watchdogThread);
            g_watchdogThread = NULL;
        }
        if (reserved == NULL) {
            if (g_shm) { UnmapViewOfFile(g_shm); g_shm = NULL; }
            if (g_shmHandle) { CloseHandle(g_shmHandle); g_shmHandle = NULL; }
        }
    }
    return TRUE;
}