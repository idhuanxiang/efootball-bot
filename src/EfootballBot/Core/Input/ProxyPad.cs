using System.Diagnostics;

namespace EfootballBot.Core.Input;

/// <summary>
/// XInput 进程内代理后端：本类只负责把按键写进共享内存，真正的"变成 slot0"发生在
/// 目标游戏进程里（游戏目录下的 xinput1_3.dll，见 tools/xinput-proxy）。
///
/// 为什么它比 ViGEm 更符合"完全后台 + 不串前台"：
/// - 不创建任何系统设备，其他进程的 XInput 调用完全不受影响（HidHide 那条路对 XInput 不生效）；
/// - 不抢 XInput 槽位，真实手柄可以照常插着、照常给别的游戏用；
/// - 游戏失焦/最小化/停靠在虚拟显示器上照常轮询，输入持续生效；
/// - 心跳断了（Worker 崩了）代理 1 秒内退回透传，游戏立刻回到真实手柄，不会卡键。
///
/// 判活：<see cref="SharedPadWriter.ProxySeen"/>（代理回写的 proxyCalls/proxySeenMs）。
/// 代理没加载（Steam overlay 绕过、DLL 被更新覆盖）时返回 false，由引擎降级到 ViGEm。
/// </summary>
public sealed class ProxyPad : IVirtualPad
{
    /// <summary>eFootball 只认玩家 1；代理固定把它映射到 slot0。</summary>
    public const int ProxySlot = 0;

    /// <summary>等待"游戏真的读到我们的状态"的默认超时。</summary>
    public const int DefaultProbeTimeoutMs = 15000;

    private readonly SharedPadWriter _writer;
    private readonly Action<string>? _log;
    private readonly object _gate = new();

    private ushort _buttons;
    private byte _leftTrigger;
    private byte _rightTrigger;
    private short _leftX, _leftY, _rightX, _rightY;
    private int _controlEpoch;
    private DateTime _lastControlWarn = DateTime.MinValue;

    public ProxyPad(uint targetMask = SharedPadWriter.TargetGlobal,
                    string sharedName = EfootballBot.Core.System.AppIdentity.PadSharedMemory,
                    Action<string>? log = null)
    {
        _writer = new SharedPadWriter(sharedName);
        _writer.SetTargets(targetMask);
        _log = log;
    }

    public PadBackendKind Kind => PadBackendKind.XInputProxy;

    /// <summary>代理恒为玩家 1。</summary>
    public int UserIndex => ProxySlot;

    private volatile bool _connected;
    public bool IsConnected => _connected;

    /// <summary>接管 slot0：此后目标游戏读到的是本对象写入的状态。</summary>
    public void Connect()
    {
        lock (_gate)
        {
            _buttons = 0; _leftTrigger = _rightTrigger = 0;
            _leftX = _leftY = _rightX = _rightY = 0;
            _writer.ResetAll();
            _writer.SetActive(true);
            _controlEpoch = _writer.ControlEpoch;
            _connected = true;
        }
        // 这里只是 bot 侧把状态写进共享内存，游戏是否读到由 WaitForProxy 判定；
        // 不要提前说“已接管”，否则探测失败时用户会看到自相矛盾的两条日志。
        _log?.Invoke("已连接代理（共享内存通道），等待游戏读取输入…");
    }

    /// <summary>
    /// 等游戏真的读一次我们的状态（代理回写 proxySeenMs）。
    /// 返回 false = 代理没被加载/被绕过（调用方应降级 ViGEm）。
    /// </summary>
    public bool WaitForProxy(int timeoutMs = DefaultProbeTimeoutMs, Func<bool>? cancel = null)
    {
        var sw = Stopwatch.StartNew();
        while (sw.ElapsedMilliseconds < timeoutMs)
        {
            if (cancel?.Invoke() == true) return false;
            if (_writer.ProxySeen(3000)) return true;
            Thread.Sleep(100);
        }
        return _writer.ProxySeen(3000);
    }

    /// <summary>交还 slot0：先 PANIC（全松手）再撤 ACTIVE，避免游戏里卡着半按下的键。</summary>
    public void Disconnect()
    {
        lock (_gate)
        {
            if (!_connected) return;
            _connected = false;
            _buttons = 0; _leftTrigger = _rightTrigger = 0;
            _leftX = _leftY = _rightX = _rightY = 0;
            _writer.ResetAll();
            _writer.SetActive(true, panic: true);
            Thread.Sleep(50);
            _writer.SetActive(false, panic: true);
        }
        _log?.Invoke("代理手柄已交还 XInput 玩家 1。");
    }

    /// <summary>
    /// 每次下发输入前确认这块映射还是我们在接管。别的进程（另一个实例、跑在实机上的测试、
    /// 另一套分叉软件）用同一个名字建过映射时，会把 writerPid/ACTIVE 改掉甚至置成 PANIC，
    /// 表现是决策层还在记「手柄 A」，游戏却一点反应都没有。手动总闸用世代号区分，
    /// 世代变了就不再夺回，尊重用户主动停止。
    /// </summary>
    private void EnsureControl()
    {
        if (!_connected) return;
        int epoch = _writer.ControlEpoch;
        if (epoch != _controlEpoch)
        {
            _connected = false;
            _log?.Invoke("[手柄代理] 检测到手动总闸已拉下，本次挂机不再接管手柄；要继续请重新开始挂机。");
            return;
        }
        if (_writer.IsOwned()) return;
        _writer.Reclaim();
        if ((DateTime.Now - _lastControlWarn).TotalMinutes >= 1)
        {
            _lastControlWarn = DateTime.Now;
            _log?.Invoke("[手柄代理] 共享内存被别的进程改写，已自动夺回接管权；若按键仍无反应请重启软件。");
        }
    }

    public void SetButton(PadButton btn, bool pressed)
    {
        lock (_gate)
        {
            if (!_connected) return;
            EnsureControl();
            if (!_connected) return;
            var bit = (ushort)btn;
            _buttons = pressed ? (ushort)(_buttons | bit) : (ushort)(_buttons & ~bit);
            _writer.SetButton(_buttons);
        }
    }

    public void SetDpad(PadDir? dir)
    {
        const ushort mask = (ushort)(PadButton.DpadUp | PadButton.DpadDown | PadButton.DpadLeft | PadButton.DpadRight);
        lock (_gate)
        {
            if (!_connected) return;
            EnsureControl();
            if (!_connected) return;
            _buttons = (ushort)(_buttons & ~mask);
            _buttons |= dir switch
            {
                PadDir.Up => (ushort)PadButton.DpadUp,
                PadDir.Down => (ushort)PadButton.DpadDown,
                PadDir.Left => (ushort)PadButton.DpadLeft,
                PadDir.Right => (ushort)PadButton.DpadRight,
                _ => (ushort)0,
            };
            _writer.SetButton(_buttons);
        }
    }

    public void SetLeftStick(short x, short y)
    {
        lock (_gate)
        {
            if (!_connected) return;
            EnsureControl();
            if (!_connected) return;
            _leftX = x; _leftY = y; _writer.SetLeftStick(x, y);
        }
    }

    public void SetRightStick(short x, short y)
    {
        lock (_gate)
        {
            if (!_connected) return;
            EnsureControl();
            if (!_connected) return;
            _rightX = x; _rightY = y; _writer.SetRightStick(x, y);
        }
    }

    public void SetLeftTrigger(byte value)
    {
        lock (_gate)
        {
            if (!_connected) return;
            EnsureControl();
            if (!_connected) return;
            _leftTrigger = value; _writer.SetTriggers(_leftTrigger, _rightTrigger);
        }
    }

    public void SetRightTrigger(byte value)
    {
        lock (_gate)
        {
            if (!_connected) return;
            EnsureControl();
            if (!_connected) return;
            _rightTrigger = value; _writer.SetTriggers(_leftTrigger, _rightTrigger);
        }
    }

    public void ResetAll()
    {
        lock (_gate)
        {
            if (!_connected) return;
            EnsureControl();
            if (!_connected) return;
            _buttons = 0; _leftTrigger = _rightTrigger = 0;
            _leftX = _leftY = _rightX = _rightY = 0;
            _writer.ResetAll();
        }
    }

    /// <summary>供诊断面板展示的当前快照（不含共享内存副作用）。</summary>
    public string Describe()
        => $"代理后端：slot={ProxySlot} 按键=0x{_buttons:X4} LT={_leftTrigger} RT={_rightTrigger} " +
           $"LX={_leftX} LY={_leftY} RX={_rightX} RY={_rightY} 已接管={IsConnected}";

    public void Dispose()
    {
        try { Disconnect(); } catch { }
        _writer.Dispose();
    }
}
