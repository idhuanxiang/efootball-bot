using System.Collections.Specialized;
using System.Runtime.CompilerServices;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Threading;

namespace EfootballBot.Core.UI;

/// <summary>
/// H5 右栏实时日志（LogList）：新行淡入 + 平滑滚动到底部。
/// 只做右栏实时日志，不动 LogViewerPage。
///
/// 规则（审计 H5 + 监控页 monitor.js 照搬）：
///   · 新行 120ms 透明度淡入，只在用户停留在底部时播；上翻看旧日志时不播、不打扰；
///   · 近底部阈值 40px（monitor.js:109 同款；MainWindow.Logs.cs 的
///     IsScrollAtBottom 也用同一常量 NearBottomThreshold，不再打架）；
///   · 同一帧多行到达只播一次淡入（只对最后一行做动画），不要每行都起 Storyboard；
///   · 滚动到底部用 180ms 平滑滚动（NormalDuration）；ScrollViewer.VerticalOffset 是只读 DP，
///     不能直接动画，动画本文件的 SmoothOffset 附加属性，回调里调 ScrollToVerticalOffset；
///   · 虚拟化下的容器用 ItemContainerGenerator.ContainerFromItem 获取，拿不到就跳过淡入。
///
///   · 起播前复核跟随：排队期间用户上翻即不再淡入/滚动（跟随标志已关）；滚动中
///     用户上翻立即取消未播完的平滑滚动，不把人拽回底部。
///
/// 与既有逻辑的关系：跟随路径（新行到达）由本行为负责平滑滚动——
/// MainWindow.Logs.cs 在动效开时不做瞬时 ScrollToEnd（AppendLogItem 与 ScrollChanged
/// 的跟随分支都让路），只在减弱动态时瞬时到底；显式跳到底（回到最新按钮、
/// 面板重现、过滤重建）仍走 ScrollLogsToBottom 瞬时跳转。
/// 门控：AnimationsEnabled 为 false 时不挂任何动画，瞬时行为保持原样。
/// </summary>
public static class ScrollViewerHelper
{
    /// <summary>近底部阈值 40px：照搬 Assets/web/monitor.js:109。</summary>
    public const double NearBottomThreshold = 40;


    public static readonly DependencyProperty EnableSmoothLogFollowProperty =
        DependencyProperty.RegisterAttached(
            "EnableSmoothLogFollow", typeof(bool), typeof(ScrollViewerHelper),
            new PropertyMetadata(false, OnEnableSmoothLogFollowChanged));

    public static bool GetEnableSmoothLogFollow(DependencyObject d)
        => (bool)d.GetValue(EnableSmoothLogFollowProperty);

    public static void SetEnableSmoothLogFollow(DependencyObject d, bool value)
        => d.SetValue(EnableSmoothLogFollowProperty, value);

    /// <summary>滚动代理属性：动画它，回调里调 ScrollToVerticalOffset。</summary>
    private static readonly DependencyProperty SmoothOffsetProperty =
        DependencyProperty.RegisterAttached(
            "SmoothOffset", typeof(double), typeof(ScrollViewerHelper),
            new PropertyMetadata(0.0, OnSmoothOffsetChanged));

    private static void OnSmoothOffsetChanged(DependencyObject d, DependencyPropertyChangedEventArgs e)
    {
        if (d is ScrollViewer sv && e.NewValue is double v)
            sv.ScrollToVerticalOffset(v);
    }

    private sealed class LogFollowState
    {
        public ScrollViewer? ScrollViewer;
        public bool Pending;
        public object? LastAdded;
        /// <summary>排队时的 VerticalOffset：复核时据此区分“用户上翻”（偏移变小）与“extent 长大”（偏移没动）。</summary>
        public double QueuedOffset;
        public NotifyCollectionChangedEventHandler? ItemsHandler;
        public RoutedEventHandler? LoadedHandler;
        public ScrollChangedEventHandler? ScrollHandler;
    }

    private static readonly ConditionalWeakTable<ListBox, LogFollowState> _states = new();

    /// <summary>
    /// 取当前在用的 ScrollViewer：缓存只在实例仍在视觉树上时有效。
    /// ListBox 模板重建会换掉里面的 ScrollViewer，旧实例脱离视觉树（IsLoaded=false）；
    /// ??= 永不刷新会让跟随静默失效（之后读到的偏移/可滚高度全是旧实例的残值），
    /// 所以每次用之前都复核，失效就重新查找并回填缓存。
    /// 四处读缓存的地方（LoadedHandler、OnLogItemsChanged、RequestLogFollow、PlayFollowBatch）
    /// 都走这里：只在 PlayFollowBatch 里复核不够——OnLogItemsChanged 的近底部门控
    /// 也读缓存，重建时用户若正好上翻过，门控会一直用旧值拦住跟随，PlayFollowBatch 永远等不到执行。
    /// </summary>
    private static ScrollViewer? GetScrollViewer(ListBox listBox, LogFollowState state)
    {
        if (state.ScrollViewer is { IsLoaded: true } live) return live;
        state.ScrollViewer = FindScrollViewer(listBox);
        return state.ScrollViewer;
    }

    private static void OnEnableSmoothLogFollowChanged(DependencyObject d, DependencyPropertyChangedEventArgs e)
    {
        if (d is not ListBox listBox) return;
        if (e.NewValue is true)
        {
            var state = _states.GetOrCreateValue(listBox);
            if (state.ItemsHandler is not null) return; // 已挂过，不重复挂
            state.ItemsHandler = (_, args) => OnLogItemsChanged(listBox, state, args);
            ((INotifyCollectionChanged)listBox.Items).CollectionChanged += state.ItemsHandler;
            state.LoadedHandler = (_, _) => { GetScrollViewer(listBox, state); };
            listBox.Loaded += state.LoadedHandler;
            state.ScrollViewer = FindScrollViewer(listBox);
        }
        else if (_states.TryGetValue(listBox, out var old))
        {
            if (old.ItemsHandler is not null)
                ((INotifyCollectionChanged)listBox.Items).CollectionChanged -= old.ItemsHandler;
            if (old.LoadedHandler is not null)
                listBox.Loaded -= old.LoadedHandler;
            _states.Remove(listBox);
        }
    }

    private static void OnLogItemsChanged(ListBox listBox, LogFollowState state, NotifyCollectionChangedEventArgs e)
    {
        if (e.Action != NotifyCollectionChangedAction.Add || e.NewItems is null || e.NewItems.Count == 0) return;
        if (!MotionGate.AnimationsEnabled) return;
        var sv = GetScrollViewer(listBox, state);
        if (sv is null || !listBox.IsVisible) return;
        // 只在用户停留在底部（40px）时播；上翻阅读旧日志时不播、不打扰。
        // 此刻布局还没跑，ScrollableHeight 还是加行前的值——正好用它判断“加行前是否在底部”。
        bool nearBottom = sv.VerticalOffset + sv.ViewportHeight >= sv.ScrollableHeight - NearBottomThreshold;
        if (!nearBottom) return;
        state.LastAdded = e.NewItems[e.NewItems.Count - 1];
        if (state.Pending) return; // 同一帧多行到达：合并成一次，只播最后一行
        state.Pending = true;
        state.QueuedOffset = sv.VerticalOffset;
        // Background 优先级：等布局跑完（ScrollableHeight 已更新）再播；
        // 动效开时跟随路径不再瞬时 ScrollToEnd，起播时起点仍是旧底，动画能正常跑。
        listBox.Dispatcher.BeginInvoke(DispatcherPriority.Background, new Action(() => PlayFollowBatch(listBox, state)));
    }

    /// <summary>
    /// 合并行文本变化撑高 extent 时的跟进：没有新增行，不触发 CollectionChanged，
    /// ScrollChanged 的跟随分支在动效开时又让路，平滑滚动收不到通知。
    /// 调用方在改完合并行文案后调一次；内部复用同一批处理（Background 优先级等布局跑完再播，
    /// extent 没变时 target-from &lt; 1 直接返回，不起动画）。
    /// </summary>
    public static void RequestLogFollow(ListBox listBox)
    {
        if (listBox is null || !MotionGate.AnimationsEnabled) return;
        if (!_states.TryGetValue(listBox, out var state)) return;
        if (state.Pending) return; // 同帧已有新增行在排队：那一批本来就会跟到新的 extent
        state.Pending = true;
        var followSv = GetScrollViewer(listBox, state);
        if (followSv is not null) state.QueuedOffset = followSv.VerticalOffset;
        listBox.Dispatcher.BeginInvoke(DispatcherPriority.Background, new Action(() => PlayFollowBatch(listBox, state)));
    }

    private static void PlayFollowBatch(ListBox listBox, LogFollowState state)
    {
        state.Pending = false;
        if (!MotionGate.AnimationsEnabled) return;
        var sv = GetScrollViewer(listBox, state);
        if (sv is null || !listBox.IsVisible) return;
        // 起播前复核跟随：Background 排队期间用户可能已上翻（MainWindow 侧已把
        // _logFollowTail 置 false），此刻若不在近底部就不再淡入/滚动。
        // helper 读不到 MainWindow 的私有跟随标志，这里用同一条近底部判定复核。
        bool nearBottom = sv.VerticalOffset + sv.ViewportHeight >= sv.ScrollableHeight - NearBottomThreshold;
        if (!nearBottom)
        {
            // 复核失败分两种：用户真上翻（偏移比排队时变小）与 extent 长大（突发多行撑高 ScrollableHeight，偏移没动但底部被顶远）。
            // 只有偏移确实变小了才认定用户上翻而返回；
            // extent 长大时直接落到下面，以新的 ScrollableHeight 为目标再起一次动画。
            if (sv.VerticalOffset < state.QueuedOffset)
            {
                state.LastAdded = null;
                return;
            }
        }

        if (state.LastAdded is not null)
        {
            var container = listBox.ItemContainerGenerator.ContainerFromItem(state.LastAdded) as FrameworkElement;
            state.LastAdded = null;
            if (container is not null)
                FadeHelper.FadeFromTo(container, 0.0, 1.0, MotionGate.FastDuration);
        }

        double target = sv.ScrollableHeight;
        double from = sv.VerticalOffset;
        if (target - from < 1) return;
        // 滚动中用户上翻（VerticalChange < 0）立即取消未播完的平滑滚动：
        // 平滑滚动自身的 ScrollChanged 都是向下（> 0），不会误触。
        // 另加 ExtentHeightChange >= 0 守卫：顶部裁行致 extent 缩小时偏移回落不是用户上翻，
        // 不取消；与 MainWindow.Logs.cs:303 的守卫同款（那里是 == 0；这里放宽到 >= 0，
        // 突发加行时 extent 同样在长，也不取消）。
        if (state.ScrollHandler is not null)
            sv.ScrollChanged -= state.ScrollHandler;
        ScrollChangedEventHandler? handler = null;
        handler = (_, e) =>
        {
            if (e.VerticalChange < 0 && e.ExtentHeightChange >= 0)
            {
                // 不能 BeginAnimation(null)：代理属性回落到 0 会回调
                // ScrollToVerticalOffset(0)，等于瞬间滚回顶部。用零时长动画
                // 钉在当前偏移，原地停住。
                sv.BeginAnimation(SmoothOffsetProperty,
                    new DoubleAnimation(sv.VerticalOffset, new Duration(TimeSpan.Zero)));
                sv.ScrollChanged -= handler;
                if (state.ScrollHandler == handler) state.ScrollHandler = null;
            }
        };
        state.ScrollHandler = handler;
        sv.ScrollChanged += handler;
        var scroll = new DoubleAnimation(from, target, MotionGate.NormalDuration)
        {
            EasingFunction = MotionGate.EaseOut(),
        };
        scroll.Completed += (_, _) =>
        {
            sv.ScrollChanged -= handler;
            if (state.ScrollHandler == handler) state.ScrollHandler = null;
        };
        // 注意：播完不清除 SmoothOffset 动画——清掉会让代理属性回到 0 并回调
        // ScrollToVerticalOffset(0)，等于瞬间滚回顶部。HoldEnd 留着即最终值，无害。
        sv.BeginAnimation(SmoothOffsetProperty, scroll);
    }

    private static ScrollViewer? FindScrollViewer(DependencyObject root)
    {
        int count = VisualTreeHelper.GetChildrenCount(root);
        for (int i = 0; i < count; i++)
        {
            var child = VisualTreeHelper.GetChild(root, i);
            if (child is ScrollViewer sv) return sv;
            var sub = FindScrollViewer(child);
            if (sub is not null) return sub;
        }
        return null;
    }
}
