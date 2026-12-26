/* selftest.c —— 代理 DLL 的功能自测（无需游戏）
 *
 * 思路：本进程伪造 Worker 侧共享内存，然后 LoadLibrary 代理 DLL，按序号取函数指针，
 *       验证「ACTIVE + 心跳新鲜 + 目标位命中」时 slot0 返回合成状态，其余情况一律透传。
 * 这能证明：ABI 偏移一致、序号导出可用、透传链路（System32）正常、心跳失效 fail-safe 生效。
 */
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <stddef.h>
#include <stdbool.h>
#include <stdio.h>
#include <string.h>
#include "../pad_shared.h"

#define XI_ERROR_DEVICE_NOT_CONNECTED 1167L
#define XI_ERROR_EMPTY                1168L

typedef struct { WORD wButtons; BYTE bLeftTrigger, bRightTrigger;
                 SHORT sThumbLX, sThumbLY, sThumbRX, sThumbRY; } XI_GAMEPAD;
typedef struct { DWORD dwPacketNumber; XI_GAMEPAD Gamepad; } XI_STATE;
typedef struct { WORD wLeftMotorSpeed, wRightMotorSpeed; } XI_VIBRATION;
typedef struct { BYTE Type, SubType; WORD Flags; XI_GAMEPAD Gamepad; XI_VIBRATION Vibration; } XI_CAPS;
typedef struct { WORD VirtualKey; WCHAR Unicode; WORD Flags; BYTE UserIndex; BYTE HidCode; } XI_KEYSTROKE;

static PadSharedV1* g_shm;
static int g_fail;
static int g_pass;

static void Check(int cond, const char* what, long long got, long long want)
{
    if (cond) { g_pass++; printf("  PASS  %s\n", what); }
    else { g_fail++; printf("  FAIL  %s (got=%lld want=%lld)\n", what, got, want); }
}

static void Publish(WORD buttons, short lx, short ly)
{
    g_shm->seq++;
    MemoryBarrier();
    g_shm->buttons = buttons;
    g_shm->leftTrigger = 11;
    g_shm->rightTrigger = 22;
    g_shm->thumbLX = lx; g_shm->thumbLY = ly;
    g_shm->thumbRX = 0; g_shm->thumbRY = 0;
    MemoryBarrier();
    g_shm->seq++;
    g_shm->heartbeatMs = (LONG64)GetTickCount64();
}

int main(int argc, char** argv)
{
    /* ABI 自描述：与 C# SharedPadWriter 的常量逐个比对（跨语言唯一真凭据是偏移，不是名字） */
    printf("ABI size=%zu seq=%zu hb=%zu flags=%zu mask=%zu buttons=%zu lt=%zu rt=%zu lx=%zu ly=%zu rx=%zu ry=%zu seen=%zu calls=%zu\n",
           sizeof(PadSharedV1),
           offsetof(PadSharedV1, seq), offsetof(PadSharedV1, heartbeatMs),
           offsetof(PadSharedV1, flags), offsetof(PadSharedV1, targetMask),
           offsetof(PadSharedV1, buttons), offsetof(PadSharedV1, leftTrigger),
           offsetof(PadSharedV1, rightTrigger), offsetof(PadSharedV1, thumbLX),
           offsetof(PadSharedV1, thumbLY), offsetof(PadSharedV1, thumbRX),
           offsetof(PadSharedV1, thumbRY), offsetof(PadSharedV1, proxySeenMs),
           offsetof(PadSharedV1, proxyCalls));

    const char* dllOverride = NULL;
    int readSlot = 0;
    bool expectPassthrough = false;
    bool expectForeignCaller = false;
    for (int i = 1; i < argc; i++) {
        if (strncmp(argv[i], "--dll=", 6) == 0) dllOverride = argv[i] + 6;
        else if (strcmp(argv[i], "--read-slot=1_3") == 0) readSlot = 5;
        else if (strcmp(argv[i], "--read-slot=1_4") == 0) readSlot = 6;
        else if (strcmp(argv[i], "--expect-passthrough") == 0) expectPassthrough = true;
        else if (strcmp(argv[i], "--expect-foreign-caller") == 0) expectForeignCaller = true;
    }
    const char* shmName = "Local\\EfootballBot-Intl.Pad.v1";   // 必须与 pad_shared.h 一致
    HANDLE map = CreateFileMappingA(INVALID_HANDLE_VALUE, NULL, PAGE_READWRITE, 0,
                                    sizeof(PadSharedV1), shmName);
    if (map && GetLastError() == ERROR_ALREADY_EXISTS) {
        CloseHandle(map);
        fprintf(stderr, "Shared controller already in use; refusing to modify a live session.\n");
        return 2;
    }
    if (!map) { printf("FATAL: CreateFileMapping failed %lu\n", GetLastError()); return 2; }
    g_shm = (PadSharedV1*)MapViewOfFile(map, FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, sizeof(PadSharedV1));
    if (!g_shm) { printf("FATAL: MapViewOfFile failed\n"); return 2; }
    memset(g_shm, 0, sizeof(*g_shm));
    g_shm->magic = PAD_SHM_MAGIC;
    g_shm->version = PAD_SHM_VERSION;
    g_shm->structSize = (uint32_t)sizeof(PadSharedV1);
    g_shm->writerPid = GetCurrentProcessId();
    g_shm->targetMask = PAD_TARGET_GLOBAL;
    g_shm->flags = PAD_FLAG_ACTIVE | PAD_FLAG_READY;

    /* 代理按“自己所在目录”找 ini，因此 DLL 与 ini 都在 exe 同目录 */
    char dllPath[MAX_PATH];
    if (dllOverride) {
        strncpy_s(dllPath, sizeof(dllPath), dllOverride, _TRUNCATE);
    } else {
        GetModuleFileNameA(NULL, dllPath, MAX_PATH);
        char* slash = strrchr(dllPath, '\\');
        if (slash) strcpy(slash + 1, "xinput1_3.dll");
    }
    printf("== load %s ==\n", dllPath);
    HMODULE h = LoadLibraryA(dllPath);
    if (!h) { printf("FATAL: LoadLibrary failed %lu\n", GetLastError()); return 2; }

    /* 按序号取（与 eFootball 的导入方式一致） */
    typedef DWORD (WINAPI *PFN_GET)(DWORD, XI_STATE*);
    typedef DWORD (WINAPI *PFN_SET)(DWORD, XI_VIBRATION*);
    typedef DWORD (WINAPI *PFN_CAPS)(DWORD, DWORD, XI_CAPS*);
    typedef DWORD (WINAPI *PFN_KEY)(DWORD, DWORD, XI_KEYSTROKE*);
    typedef void (WINAPI *PFN_ENABLE)(BOOL);
    PFN_GET  GetState  = (PFN_GET)GetProcAddress(h, MAKEINTRESOURCEA(2));
    PFN_SET  SetState  = (PFN_SET)GetProcAddress(h, MAKEINTRESOURCEA(3));
    PFN_CAPS GetCaps   = (PFN_CAPS)GetProcAddress(h, MAKEINTRESOURCEA(4));
    PFN_KEY  GetKey    = (PFN_KEY)GetProcAddress(h, MAKEINTRESOURCEA(8));
    PFN_GET GetStateEx = (PFN_GET)GetProcAddress(h, MAKEINTRESOURCEA(100));
    PFN_ENABLE Enable = (PFN_ENABLE)GetProcAddress(h, MAKEINTRESOURCEA(5));
    Check(GetState && SetState && GetCaps && GetKey && GetStateEx && Enable,
          "按序号取到 #2/#3/#4/#5/#8/#100", 0, 0);
    if (g_fail) return 1;

    XI_STATE st; memset(&st, 0, sizeof(st));
    Publish(0x1000 /* XINPUT_GAMEPAD_A */, 12345, -12345);

    if (expectForeignCaller) {
        DWORD r0 = GetState(0, &st);
        bool leaked = (r0 == 0 && st.Gamepad.sThumbLX == 12345 && st.Gamepad.wButtons == 0x1000);
        Check(!leaked, "非游戏目录的调用方（模拟 Steam overlay）：拿不到 bot 状态", leaked ? 1 : 0, 0);
        printf("\n%d passed, %d failed\n", g_pass, g_fail);
        FreeLibrary(h);
        return g_fail == 0 ? 0 : 1;
    }

    if (expectPassthrough) {
        DWORD r0 = GetState(0, &st);
        bool leaked = (r0 == 0 && st.Gamepad.sThumbLX == 12345 && st.Gamepad.wButtons == 0x1000);
        Check(!leaked, "非白名单进程：拿不到 bot 状态（不串台）", leaked ? 1 : 0, 0);
        printf("\n%d passed, %d failed\n", g_pass, g_fail);
        FreeLibrary(h);
        return g_fail == 0 ? 0 : 1;
    }

    DWORD r = GetState(0, &st);
    Check(r == 0 && st.Gamepad.wButtons == 0x1000 && st.Gamepad.sThumbLX == 12345
          && st.Gamepad.bLeftTrigger == 11, "ACTIVE: slot0 = 共享内存快照", r, 0);

    st.dwPacketNumber = 0; memset(&st, 0, sizeof(st));
    r = GetState(1, &st);
    Check(r == XI_ERROR_DEVICE_NOT_CONNECTED, "slot1 透传（无设备 → 1167）", r, XI_ERROR_DEVICE_NOT_CONNECTED);

    const LONG stateBeforeQuery = g_shm->proxyCalls;
    const LONG64 seenBeforeQuery = g_shm->proxySeenMs;
    const uint32_t seqBeforeQuery = g_shm->reserved[4];
    Check(stateBeforeQuery == 1 && g_shm->reserved[1] == 1 &&
          seqBeforeQuery == (uint32_t)g_shm->seq, "状态消费记录实际序号", stateBeforeQuery, 1);

    XI_CAPS caps; memset(&caps, 0, sizeof(caps));
    r = GetCaps(0, 0, &caps);
    Check(r == 0 && caps.Type == 1 && caps.SubType == 1 && caps.Gamepad.wButtons != 0,
          "ACTIVE: 能力表 = 标准 Xbox360 手柄", r, 0);

    r = SetState(0, NULL);
    Check(r == 0, "ACTIVE: SetState 返回成功（不震真实手柄）", r, 0);

    XI_KEYSTROKE ks; memset(&ks, 0, sizeof(ks));
    r = GetKey(0, 0, &ks);
    Check(r == XI_ERROR_EMPTY, "ACTIVE: GetKeystroke = 1168", r, XI_ERROR_EMPTY);

    Check(g_shm->proxyCalls == stateBeforeQuery && g_shm->proxySeenMs == seenBeforeQuery
          && g_shm->reserved[4] == seqBeforeQuery && g_shm->reserved[1] == 1
          && g_shm->reserved[2] == 2 && g_shm->reserved[3] == 1,
          "查询与震动不能冒充状态消费", g_shm->proxyCalls, stateBeforeQuery);

    /* Both variants must support the ordinal-only extended read. */
    Publish(0x2000, -321, 456);
    memset(&st, 0, sizeof(st));
    r = GetStateEx(0, &st);
    Check(r == 0 && st.Gamepad.wButtons == 0x2000 && st.Gamepad.sThumbLX == -321
          && g_shm->reserved[4] == (uint32_t)g_shm->seq && g_shm->proxyCalls == 2
          && g_shm->reserved[1] == 2, "GetStateEx 确实消费新序号", g_shm->proxyCalls, 2);
    /* Neutral is an actual state, not a physical-controller passthrough. */
    Publish(0, 0, 0);
    g_shm->seq++;
    MemoryBarrier();
    g_shm->leftTrigger = 0; g_shm->rightTrigger = 0;
    MemoryBarrier();
    g_shm->seq++;
    memset(&st, 0xff, sizeof(st));
    r = GetState(0, &st);
    Check(r == 0 && st.Gamepad.wButtons == 0 && st.Gamepad.bLeftTrigger == 0 &&
          st.Gamepad.bRightTrigger == 0 && st.Gamepad.sThumbLX == 0 &&
          g_shm->proxyCalls == 3 && g_shm->reserved[4] == (uint32_t)g_shm->seq,
          "ACTIVE 中性帧正常消费", g_shm->proxyCalls, 3);
    Publish(0x1000, 12345, -12345);

    /* 心跳失效 → 立刻透传，透传不能冒充消费回报。 */
    const LONG callsBeforePass = g_shm->proxyCalls;
    const LONG64 seenBeforePass = g_shm->proxySeenMs;
    g_shm->heartbeatMs = 0;
    memset(&st, 0, sizeof(st));
    r = GetState(0, &st);
    Check(!(r == 0 && st.Gamepad.sThumbLX == 12345), "心跳过期: 不再返回合成状态", r, 0);
    Check(g_shm->proxyCalls == callsBeforePass && g_shm->proxySeenMs == seenBeforePass,
          "透传不推进消费回报", g_shm->proxyCalls, callsBeforePass);

    Publish(0x1000, 12345, -12345);
    g_shm->heartbeatMs = (LONG64)GetTickCount64() + 5000;
    memset(&st, 0, sizeof(st));
    r = GetState(0, &st);
    Check(!(r == 0 && st.Gamepad.sThumbLX == 12345), "未来心跳: 透传", r, 0);
    Publish(0x1000, 12345, -12345);
    g_shm->structSize = sizeof(PadSharedV1) - 1;
    memset(&st, 0, sizeof(st));
    r = GetState(0, &st);
    Check(!(r == 0 && st.Gamepad.sThumbLX == 12345), "ABI 大小错误: 透传", r, 0);
    g_shm->structSize = sizeof(PadSharedV1);
    g_shm->seq++;
    memset(&st, 0, sizeof(st));
    r = GetState(0, &st);
    Check(!(r == 0 && st.Gamepad.sThumbLX == 12345), "写入中奇数序号: 透传", r, 0);
    g_shm->seq++;
    Publish(0x1000, 12345, -12345);
    Enable(FALSE);
    memset(&st, 0, sizeof(st));
    r = GetState(0, &st);
    Check(!(r == 0 && st.Gamepad.sThumbLX == 12345), "XInputEnable(FALSE): 透传", r, 0);
    Enable(TRUE);
    Check(g_shm->proxyCalls == callsBeforePass && g_shm->proxySeenMs == seenBeforePass,
          "异常条件不增加消费", g_shm->proxyCalls, callsBeforePass);

    /* 目标位不匹配 → 透传。用一个真正未分配的位：PAD_TARGET_CN(0x0002) 已标为保留位，
       拿它当负例会让「保留位被复用」这种事故测不出来。 */
    Publish(0x1000, 12345, -12345);
    g_shm->targetMask = 0x0080u;
    memset(&st, 0, sizeof(st));
    r = GetState(0, &st);
    Check(!(r == 0 && st.Gamepad.sThumbLX == 12345), "目标位不匹配: 透传", r, 0);
    g_shm->targetMask = PAD_TARGET_GLOBAL;

    /* ACTIVE=0 → 透传 */
    Publish(0x1000, 12345, -12345);
    g_shm->flags = 0;
    memset(&st, 0, sizeof(st));
    r = GetState(0, &st);
    Check(!(r == 0 && st.Gamepad.sThumbLX == 12345), "ACTIVE=0: 透传（游戏回到真实手柄）", r, 0);

    /* PANIC → 全松手，避免卡键 */
    g_shm->flags = PAD_FLAG_ACTIVE | PAD_FLAG_PANIC;
    Publish(0x1000, 12345, -12345);
    memset(&st, 0, sizeof(st));
    r = GetState(0, &st);
    Check(r == 0 && st.Gamepad.wButtons == 0 && st.Gamepad.sThumbLX == 0,
          "PANIC: 全零状态（无卡键）", r, 0);

    Check(g_shm->proxyCalls == callsBeforePass + 1 && g_shm->reserved[1] == (uint32_t)(callsBeforePass + 1)
          && g_shm->reserved[4] == (uint32_t)g_shm->seq,
          "PANIC 状态只回报一次实际序号", g_shm->proxyCalls, callsBeforePass + 1);
    Check(g_shm->proxyPid == GetCurrentProcessId(), "代理回写 proxyPid = 本进程", g_shm->proxyPid, GetCurrentProcessId());
    Check(g_shm->proxySeenMs > 0, "代理回写 proxySeenMs", g_shm->proxySeenMs, 1);

    g_shm->proxyFlags = 0x40;
    /* Confirm that a fresh session recovers after panic, with every axis intact. */
    g_shm->flags = PAD_FLAG_ACTIVE | PAD_FLAG_READY;
    Publish(0x2000, -1234, 5678);
    r = GetState(0, &st);
    Check(r == 0 && st.Gamepad.wButtons == 0x2000 && st.Gamepad.sThumbLX == -1234
          && st.Gamepad.sThumbLY == 5678 && st.Gamepad.bRightTrigger == 22
          && g_shm->reserved[4] == (uint32_t)g_shm->seq, "resume after PANIC", r, 0);
    Check(g_shm->proxyFlags == 0x41, "reassert flag after reset without losing unrelated bits", g_shm->proxyFlags, 0x41);
    if (readSlot) {
        Check(g_shm->reserved[readSlot] == (uint32_t)g_shm->seq,
              "DLL reports sequence", g_shm->reserved[readSlot], (uint32_t)g_shm->seq);
        Check(g_shm->reserved[11 - readSlot] == 0,
              "other DLL slot untouched", g_shm->reserved[11 - readSlot], 0);
    }
    if (GetEnvironmentVariableA("EFB_AB_TIMING", NULL, 0)) {
        LARGE_INTEGER freq, start, end;
        QueryPerformanceFrequency(&freq);
        unsigned errors = 0;
        for (int k = 0; k < 12; ++k) {
            const WORD button = k % 2 ? 0x1000 : 0x2000;
            const short lx = (short)(-1234 - k);
            Publish(button, lx, 5678);
            const DWORD cpu = GetCurrentProcessorNumber();
            LONG before = g_shm->proxyCalls;
            QueryPerformanceCounter(&start);
            for (int j = 0; j < 10000; ++j) {
                if (GetState(0, &st) || st.Gamepad.wButtons != button
                    || st.Gamepad.sThumbLX != lx || st.Gamepad.sThumbLY != 5678
                    || st.Gamepad.sThumbRX || st.Gamepad.sThumbRY
                    || st.Gamepad.bLeftTrigger != 11 || st.Gamepad.bRightTrigger != 22
                    || g_shm->reserved[4] != (uint32_t)g_shm->seq) ++errors;
            }
            QueryPerformanceCounter(&end);
            const DWORD after = GetCurrentProcessorNumber();
            if (g_shm->proxyCalls - before != 10000) ++errors;
            if (k >= 2) printf("cpu_start=%lu cpu_end=%lu\n", cpu, after);
            if (k >= 2) printf("read_ns=%.2f\n", (end.QuadPart-start.QuadPart)*1e5/freq.QuadPart);
        }
        Check(!errors, "timed reads and consumption count", errors, 0);
    }
    printf("\n%d passed, %d failed\n", g_pass, g_fail);
    FreeLibrary(h);
    return g_fail == 0 ? 0 : 1;
}