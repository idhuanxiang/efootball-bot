/* pad_shared.h —— EfootballBot 虚拟手柄共享内存 ABI v1
 * 代理 DLL（xinput1_3.dll）与 Worker 之间唯一的耦合点。
 * 规则：只允许追加字段；已有字段的偏移/语义永不改动（版本号 + structSize 双校验）。
 */
#pragma once
#include <stdint.h>
#include <windows.h>

/* 共享内存名必须与 Worker 侧 Core/System/AppIdentity.cs 的 PadSharedMemory 完全一致。
 * "-Intl" 后缀是刻意加的：与上游分叉版同进程名，若共用一块映射，一边写的按键会被
 * 另一边的代理读到（两套软件同时开着时表现为手柄乱跳）。 */
#define PAD_SHM_NAME      L"Local\\EfootballBot-Intl.Pad.v1"
#define PAD_SHM_MAGIC     0x44415045u   /* 'EPAD' */
#define PAD_SHM_VERSION   1u

/* flags */
#define PAD_FLAG_ACTIVE   0x0001u  /* bot 接管 slot0；0 = 代理完全透传 */
#define PAD_FLAG_READY    0x0002u  /* Worker 已完成初始化（供 UI/诊断） */
#define PAD_FLAG_PANIC    0x0004u  /* 紧急全松手（停止挂机/看门狗） */

/* targetMask 位：一个进程一个 bit，允许同一 Worker 喂多个目标 */
#define PAD_TARGET_GLOBAL 0x0001u  /* eFootball.exe（当前唯一目标）*/
#define PAD_TARGET_CN     0x0002u  /* 保留位：历史双目标 ABI，写侧已不再使用（勿复用）*/
#define PAD_TARGET_ALL    0xFFFFFFFFu

/* 心跳超时（ms）：超过即视为 Worker 已死，代理立刻退回透传（fail-safe） */
#define PAD_HEARTBEAT_TIMEOUT_MS     1500
#define PAD_HEARTBEAT_TIMEOUT_MIN_MS 250
#define PAD_HEARTBEAT_TIMEOUT_MAX_MS 10000

/* 代理调用分类（用于区分真实输入读取、设备查询与震动，避免健康状态误报） */
#define PROXY_CALL_STATE     1
#define PROXY_CALL_QUERY     2
#define PROXY_CALL_VIBRATION 3

#pragma pack(push, 1)
typedef struct PadSharedV1 {
    uint32_t magic;          /* PAD_SHM_MAGIC */
    uint32_t version;        /* PAD_SHM_VERSION */
    uint32_t structSize;     /* sizeof(PadSharedV1) */

    volatile LONG64 seq;         /* seqlock：奇数=正在写，偶数=稳定 */
    volatile LONG64 heartbeatMs; /* Worker 的 GetTickCount64() */
    uint32_t writerPid;
    uint32_t flags;              /* PAD_FLAG_* */
    uint32_t targetMask;         /* PAD_TARGET_* */

    /* 以下 12 字节为一次原子快照（seqlock 保护） */
    uint16_t buttons;        /* XINPUT_GAMEPAD_* 位掩码 */
    uint8_t  leftTrigger;    /* 0..255 */
    uint8_t  rightTrigger;
    int16_t  thumbLX;
    int16_t  thumbLY;
    int16_t  thumbRX;
    int16_t  thumbRY;

    /* 代理回写（Worker 据此判断“游戏真的在读我们的状态”） */
    volatile LONG64 proxySeenMs;
    uint32_t proxyPid;
    volatile LONG proxyCalls;
    uint32_t proxyFlags;     /* bit0=本进程已加载并接管 */

    /* reserved[0]: 手动总闸世代号（CONTROL_EPOCH）；
     * reserved[1]: XInputGetState(Ex) 实际输入读取次数；
     * reserved[2]: 设备查询（Caps/Battery/Keystroke/AudioIds）次数；
     * reserved[3]: XInputSetState 震动调用次数；
     * reserved[4]: 最近一次喂给游戏的快照 seq 低 32 位。 */
    uint32_t reserved[8];
} PadSharedV1;
#pragma pack(pop)

#ifdef __cplusplus
static_assert(sizeof(PadSharedV1) == 104, "PadSharedV1 布局变化必须升版本号");
#endif
