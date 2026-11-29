// AppIdentity.cs —— 跨进程对象命名空间（单实例锁、唤醒管道、配置锁、手柄共享内存、临时目录）
//
// 为什么单独收口：
//   本项目由独立仓库维护，与上游分叉版同源、同进程名（EfootballBot.exe）。上游所有跨进程
//   对象都是硬编码的 "EfootballBot-..."，两套装在同一台机器上就会抢同一把单实例锁——后启动
//   的那个被当成"第二个实例"，唤醒前一个后自己退出，表现就是「跟原作者的软件不能分别打开」。
//   手柄共享内存同理：两套程序共用一块映射，一边写的按键会被另一边的代理读到。
//
//   所以所有跨进程对象名都必须带本项目专属后缀，且只能从这里取。散落在各处手写的字符串
//   迟早会漏掉一个（1.0.2 之前就是四处各写各的）。改这里之前先读一遍：C 侧
//   tools/xinput-proxy/pad_shared.h 的 PAD_SHM_NAME 必须与 PadSharedMemory 完全一致。

namespace EfootballBot.Core.System;

/// <summary>跨进程对象名的唯一来源（C# 侧；C 侧见 tools/xinput-proxy/pad_shared.h）。</summary>
public static class AppIdentity
{
    /// <summary>本项目专属后缀，插在公共前缀 "EfootballBot" 与后续段之间。
    /// 目的只有一个：与上游分叉版在系统命名空间里彻底分开。</summary>
    public const string Tag = "-Intl";

    /// <summary>单实例互斥锁（GUI 模式）。多开时再拼 profile 后缀，见 App。</summary>
    public const string SingleInstanceMutex = @"Local\EfootballBot" + Tag + "-SingleInstance-Mutex";

    /// <summary>第二个实例唤醒第一个实例用的命名管道。多开时再拼 profile 后缀。</summary>
    public const string SingleInstancePipe = "EfootballBot" + Tag + "-SingleInstance-Pipe";

    /// <summary>配置文件写入锁（GUI 与 Worker 跨进程串行化）。多开时再拼 profile 后缀。</summary>
    public const string ConfigSaveMutex = @"Local\EfootballBot" + Tag + "-Config-Save";

    /// <summary>虚拟手柄共享内存（必须与 C 侧 PAD_SHM_NAME 一致）。</summary>
    public const string PadSharedMemory = @"Local\EfootballBot" + Tag + ".Pad.v1";

    /// <summary>预览帧环名前缀，后接 Worker 的 PID（同机唯一，不与上游撞）。</summary>
    public const string PreviewRingPrefix = @"Local\EfootballBot" + Tag + "-Preview-";

    /// <summary>系统临时目录下的私有子目录名（代理 DLL 解压缓存等）。</summary>
    public const string TempFolderName = "EfootballBot" + Tag;
}
