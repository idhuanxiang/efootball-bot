using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;

namespace EfootballBot.Core.System;

/// <summary>游戏进程窗口信息。各模块通过进程名区分。</summary>
public sealed record GameWindowInfo(nint Handle, int ProcessId, string ProcessName, string Title)
{
    public bool IsGlobal => ProcessName.Equals("eFootball", StringComparison.OrdinalIgnoreCase)
                        || ProcessName.Equals("eFootball2024", StringComparison.OrdinalIgnoreCase)
                        || ProcessName.Equals("efootballsteam", StringComparison.OrdinalIgnoreCase);
}

public static class GameWindow
{
    public const string GlobalProcessName = "eFootball";

    public static IReadOnlyList<GameWindowInfo> FindAll(string processName = GlobalProcessName)
    {
        var list = new List<GameWindowInfo>();
        foreach (var proc in Process.GetProcessesByName(processName))
        {
            using (proc)
            {
                try
                {
                    var h = proc.MainWindowHandle;
                    if (h != nint.Zero && IsWindowVisible(h))
                        list.Add(new GameWindowInfo(h, proc.Id, proc.ProcessName, proc.MainWindowTitle ?? ""));
                }
                catch { /* 进程可能已退出 */ }
            }
        }
        return list;
    }

    public static GameWindowInfo? FindFirst(string processName = GlobalProcessName)
        => FindAll(processName).FirstOrDefault();

    /// <summary>窗口客户区物理像素尺寸（用于捕获诊断）。</summary>
    public static (int Width, int Height) GetClientSize(nint hwnd)
    {
        if (!GetClientRect(hwnd, out var rc)) return (0, 0);
        var pt = new POINT { X = 0, Y = 0 };
        ClientToScreen(hwnd, ref pt);
        return (rc.Right - rc.Left, rc.Bottom - rc.Top);
    }

    /// <summary>
    /// 整窗外框尺寸 + 客户区在整窗内的偏移（物理像素）。
    /// WGC 输出的是含标题栏的整窗帧，用它把客户区归一化坐标映射到帧坐标。
    /// </summary>
    public static (int WinW, int WinH, int OffX, int OffY, int CliW, int CliH) GetWindowFrame(nint hwnd)
    {
        if (!GetWindowRect(hwnd, out var wr) || !GetClientRect(hwnd, out var cr))
            return (0, 0, 0, 0, 0, 0);
        var pt = new POINT { X = 0, Y = 0 };
        ClientToScreen(hwnd, ref pt);
        return (wr.Right - wr.Left, wr.Bottom - wr.Top,
                pt.X - wr.Left, pt.Y - wr.Top,
                cr.Right - cr.Left, cr.Bottom - cr.Top);
    }

    /// <summary>
    /// 窗口是否响应窗口消息（WM_NULL 探测，500ms 超时）。
    /// 「窗口还在」与「窗口还活着」是两件事：游戏卡死（渲染线程挂起）时窗口句柄仍有效、
    /// 进程仍在跑，但 PrintWindow 会阻塞在窗口消息里迟迟返回不了——这是捕获"无帧且无日志"
    /// 最常见的成因之一，必须能与"显卡/环境问题"区分开（2026-10-29 实机：游戏先卡成空画面，
    /// 之后三层捕获全部无帧，最终报错却甩给显卡）。
    /// </summary>
    public static bool IsResponding(nint hwnd)
    {
        if (hwnd == nint.Zero) return false;
        try
        {
            nint ok = SendMessageTimeout(hwnd, WM_NULL, nint.Zero, nint.Zero, SMTO_ABORTIFHUNG, 500, out _);
            return ok != nint.Zero;
        }
        catch { return false; }
    }

    /// <summary>
    /// 客户区中心点上最顶层的窗口是否已经不是游戏本身（= 游戏被别的窗口盖住）。
    ///
    /// 只在桌面复制类捕获上有意义：DXGI 拍的是整屏，游戏被遮挡时整帧都是别人的画面，
    /// 识别与按键必然错位（2026-11-29 实机：聊天窗口压在游戏上，OCR 读到的是聊天正文，
    /// 引擎把它判成 InMatch 一路按 A，满级计数还跟着误报）。
    /// 句柄无效/取不到信息时返回 false（未知不阻塞），避免因为探测失败把挂机卡死。
    /// </summary>
    public static bool IsClientCovered(nint hwnd)
    {
        if (hwnd == nint.Zero || !IsWindowVisible(hwnd)) return false;
        if (IsIconic(hwnd)) return true;
        if (!GetClientRect(hwnd, out var rc)) return false;
        int w = rc.Right - rc.Left, h = rc.Bottom - rc.Top;
        if (w <= 0 || h <= 0) return false;
        var center = new POINT { X = w / 2, Y = h / 2 };
        if (!ClientToScreen(hwnd, ref center)) return false;
        nint top = WindowFromPoint(new POINT { X = center.X, Y = center.Y });
        if (top == nint.Zero) return false;
        return GetAncestor(top, GA_ROOT) != GetAncestor(hwnd, GA_ROOT);
    }

    /// <summary>
    /// 句柄是否仍指向"还活着"的游戏窗口：IsWindow 通过 + 属主进程仍在运行。
    ///
    /// 只查 <see cref="IsWindow"/> 不够——游戏退出后 Windows 会把同一个 HWND 值复用给别的窗口，
    /// 桌面复制（DXGI / 侧车 dxgi）又不依赖窗口是否有效，照常出帧，于是引擎会以为"游戏还在"，
    /// 继续对着桌面或别的窗口按键（2026-11-29 实机：游戏进程已不存在，挂机仍在按 A）。
    /// </summary>
    public static bool IsGameWindowAlive(nint hwnd)
    {
        if (hwnd == nint.Zero || !IsWindow(hwnd)) return false;
        if (GetWindowThreadProcessId(hwnd, out int pid) == 0 || pid == 0) return false;
        try
        {
            using var p = Process.GetProcessById(pid);
            return !p.HasExited;
        }
        catch { return false; }
    }

    [DllImport("user32.dll")] private static extern bool IsWindow(nint h);
    [DllImport("user32.dll")] private static extern uint GetWindowThreadProcessId(nint hWnd, out int pid);
    [DllImport("user32.dll")] private static extern bool IsWindowVisible(nint h);
    [DllImport("user32.dll")] private static extern bool IsIconic(nint h);
    [DllImport("user32.dll")] private static extern nint WindowFromPoint(POINT pt);
    [DllImport("user32.dll")] private static extern nint GetAncestor(nint hwnd, uint flags);
    [DllImport("user32.dll")] private static extern bool GetClientRect(nint h, out RECT rc);
    [DllImport("user32.dll")] private static extern bool GetWindowRect(nint h, out RECT rc);
    [DllImport("user32.dll")] private static extern bool ClientToScreen(nint h, ref POINT pt);
    [DllImport("user32.dll", SetLastError = true)] private static extern nint SendMessageTimeout(
        nint hWnd, uint msg, nint wParam, nint lParam, uint flags, uint timeout, out nint result);

    private const uint WM_NULL = 0x0000;
    private const uint SMTO_ABORTIFHUNG = 0x0002;
    private const uint GA_ROOT = 2;

    [StructLayout(LayoutKind.Sequential)]
    private struct RECT { public int Left, Top, Right, Bottom; }
    [StructLayout(LayoutKind.Sequential)]
    private struct POINT { public int X; internal int Y; }
}
