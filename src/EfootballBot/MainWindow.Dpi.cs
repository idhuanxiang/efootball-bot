using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Threading;
using EfootballBot.Core.UI;

namespace EfootballBot;

public partial class MainWindow
{
    private const int WmDisplayChange = 0x007E;
    private const int WmSettingChange = 0x001A;
    private const int WmEnterSizeMove = 0x0231;
    private const int WmExitSizeMove = 0x0232;
    private const uint MonitorDefaultToNearest = 2;
    private const uint FitWindowPosFlags = 0x0004 | 0x0010 | 0x0200; // NoZOrder | NoActivate | NoOwnerZOrder

    private readonly record struct WorkAreaBasis(
        nint Monitor, int Left, int Top, int Right, int Bottom, double ScaleX, double ScaleY);

    private HwndSource? _workAreaSource;
    private WorkAreaBasis? _workAreaBasis;
    private double _designedMinWidth, _designedMinHeight;
    private bool _workAreaFitQueued, _insideSizeMove;

    private void InstallWorkAreaFit()
    {
        // Remember the existing design minima before temporarily relaxing them.
        _designedMinWidth = MinWidth;
        _designedMinHeight = MinHeight;
        SourceInitialized += (_, _) =>
        {
            _workAreaSource = HwndSource.FromHwnd(new WindowInteropHelper(this).Handle);
            _workAreaSource?.AddHook(WorkAreaWindowMessage);
        };
        Loaded += (_, _) => ApplyWorkAreaFit();
        LocationChanged += (_, _) => QueueWorkAreaFit();
        SizeChanged += (_, _) => QueueWorkAreaFit();
        DpiChanged += (_, _) => QueueWorkAreaFit();
        StateChanged += (_, _) =>
        {
            if (WindowState != WindowState.Normal) return;
            _workAreaBasis = null;
            QueueWorkAreaFit();
        };
        Closed += (_, _) =>
        {
            if (_workAreaSource is { IsDisposed: false } source)
                source.RemoveHook(WorkAreaWindowMessage);
            _workAreaSource = null;
        };
    }

    private nint WorkAreaWindowMessage(nint hwnd, int msg, nint wParam, nint lParam, ref bool handled)
    {
        switch (msg)
        {
            case WmEnterSizeMove:
                _insideSizeMove = true;
                break;
            case WmExitSizeMove:
                _insideSizeMove = false;
                QueueWorkAreaFit();
                break;
            case WmDisplayChange:
            case WmSettingChange:
                QueueWorkAreaFit();
                break;
        }

        // Keep the native drag/settings handling and WPF layout events intact.
        return 0;
    }

    private void QueueWorkAreaFit()
    {
        if (_insideSizeMove || _workAreaFitQueued || Dispatcher.HasShutdownStarted)
            return;

        _workAreaFitQueued = true;
        Dispatcher.BeginInvoke(DispatcherPriority.Loaded, new Action(() =>
        {
            _workAreaFitQueued = false;
            ApplyWorkAreaFit();
        }));
    }

    private void ApplyWorkAreaFit()
    {
        if (!IsLoaded || _insideSizeMove || WindowState != WindowState.Normal ||
            _workAreaSource is not { IsDisposed: false } source)
            return;

        nint hwnd = source.Handle;
        nint monitor = MonitorFromWindow(hwnd, MonitorDefaultToNearest);
        var info = new WorkAreaMonitorInfo { Size = Marshal.SizeOf<WorkAreaMonitorInfo>() };
        if (monitor == 0 || !GetMonitorInfoW(monitor, ref info) || !GetWindowRect(hwnd, out var window))
            return;

        var dpi = VisualTreeHelper.GetDpi(this);
        NativeWorkAreaRect work = info.WorkArea;
        int workWidth = work.Right - work.Left;
        int workHeight = work.Bottom - work.Top;
        int width = window.Right - window.Left;
        int height = window.Bottom - window.Top;
        if (workWidth <= 0 || workHeight <= 0 || width <= 0 || height <= 0)
            return;

        var x = MonitorWorkAreaFit.FitAxis(work.Left, workWidth, window.Left, width,
            _designedMinWidth, dpi.DpiScaleX);
        var y = MonitorWorkAreaFit.FitAxis(work.Top, workHeight, window.Top, height,
            _designedMinHeight, dpi.DpiScaleY);
        var basis = new WorkAreaBasis(monitor, work.Left, work.Top, work.Right, work.Bottom,
            dpi.DpiScaleX, dpi.DpiScaleY);
        bool basisChanged = _workAreaBasis != basis;
        bool needsResize = width != x.Length || height != y.Length;
        bool needsMove = window.Left != x.Start || window.Top != y.Start;

        if (MinWidth != x.MinimumDip) SetCurrentValue(MinWidthProperty, x.MinimumDip);
        if (MinHeight != y.MinimumDip) SetCurrentValue(MinHeightProperty, y.MinimumDip);

        // Clamp position only when the work area/DPI changes or we must resize.
        // Normal dragging on the same monitor remains unconstrained.
        if ((needsResize || (basisChanged && needsMove)) &&
            !SetWindowPos(hwnd, 0, x.Start, y.Start, x.Length, y.Length, FitWindowPosFlags))
            return;

        _workAreaBasis = basis;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct NativeWorkAreaRect
    {
        public int Left, Top, Right, Bottom;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct WorkAreaMonitorInfo
    {
        public int Size;
        public NativeWorkAreaRect MonitorArea, WorkArea;
        public uint Flags;
    }

    [DllImport("user32.dll")]
    private static extern nint MonitorFromWindow(nint hwnd, uint flags);

    [DllImport("user32.dll", ExactSpelling = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetMonitorInfoW(nint monitor, ref WorkAreaMonitorInfo info);

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetWindowRect(nint hwnd, out NativeWorkAreaRect rect);

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool SetWindowPos(nint hwnd, nint hwndInsertAfter,
        int x, int y, int width, int height, uint flags);
}
