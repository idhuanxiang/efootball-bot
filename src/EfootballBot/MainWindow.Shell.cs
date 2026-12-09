using System.Windows;
using System.Windows.Threading;
using EfootballBot.Shell;

namespace EfootballBot;

/// <summary>
/// 导航壳（表驱动）。
///
/// 旧写法：NavigateTo 里 120 行手写 Visibility —— 加一个页面要同时改 6 处
/// （NavMode 枚举、一级分区 Visibility 墙、三级页签 Visibility 墙、中栏面板墙、
///   左栏 Tag=Active 墙、各页 OnEnter 刷新），漏一处就是「点了没反应」或「两页叠在一起」。
///
/// 新写法：一个页面在壳里的全部接线 = <see cref="NavRoute"/> 一行数据，
/// 加页面只改这里（+ XAML 面板 + 左栏按钮）。分区的成员表也是数据，
/// 不认识的元素不会被别处顺手改掉。
/// </summary>
public partial class MainWindow
{
    /// <summary>一级分区 → 该分区才显示的左栏元素（分组标题、模块胶囊、分区专属按钮）。</summary>
    private Dictionary<TopSection, FrameworkElement[]> _sectionMembers = new();

    private Dictionary<NavMode, NavRoute>? _routes;

    /// <summary>导航期间 OnEnter 正在跑：ShowSection 的内层淡入跳过，外层切页淡入已覆盖。</summary>
    private bool _suppressSectionFade;

    /// <summary>淡入结束后再跑的重活定时器：切页时 OnEnter 的重刷新（建表、磁盘读、曲线重建）若与淡入同一个 UI tick 里跑，会抢 UI 线程造成顿挫。一次性的，快速连续切页时取消上一笔。</summary>
    private DispatcherTimer? _deferredEnterTimer;

    private void EnsureRoutes()
    {
        if (_routes is not null) return;

        static PanelSlot Slot(FrameworkElement e, Func<bool>? on = null) => new() { Panel = e, IsActive = on };

        _routes = new NavRoute[]
        {
            // ---- 首页：右栏整块收起，中栏铺满 ----
            new()
            {
                Mode = NavMode.Home,
                Section = TopSection.Home,
                Panels = [Slot(HomePanel)],
                OnEnter = ApplyHomeLayout,
                // 重活推迟到淡入结束后再跑（见 ScheduleDeferredEnter）：曲线重建 + 事件板重建。
                OnEnterDeferred = () => { EnterHomeStats(); RefreshHomeEvents(); },
            },

            // ---- 挂机模块 ----
            new()
            {
                Mode = NavMode.Game,
                Section = TopSection.Game,
                Panels = [Slot(PanelIntl)],
            },

            // ---- 设置：开发者页复用同一个面板，只是页签与左栏高亮不同 ----
            new()
            {
                Mode = NavMode.Settings,
                Section = TopSection.Tools,
                Panels = [Slot(SettingsPanel)],
                RailButton = BtnSettings,
                SubMenus = [Slot(SubMenuSettings, () => !_devMode)],
                OnEnter = ApplySettingsTabs,
            },

            new()
            {
                Mode = NavMode.Update,
                Section = TopSection.Tools,
                Panels = [Slot(UpdatePanel)],
                RailButton = BtnUpdate,
                SubMenus = [Slot(SubMenuUpdate)],
                OnEnter = () => { ShowSection("UpdatePanel", 0); UpTabAuto.IsChecked = true; QueueV2UpgradeNotice(); },
            },

            new()
            {
                Mode = NavMode.GitHub,
                Section = TopSection.Tools,
                Panels = [Slot(GitHubPanel)],
                RailButton = BtnGitHub,
                SubMenus = [Slot(SubMenuGithub)],
                OnEnter = () =>
                {
                    ShowSection("GitHubPanel", 0);
                    GhTabPort.IsChecked = true;
                },
                // 建表 + hosts 解析是磁盘读，推迟到淡入结束后再跑。
                OnEnterDeferred = () =>
                {
                    InitNetworkPage();
                    RefreshFastGithubState();
                },
            },

            new()
            {
                Mode = NavMode.Network,
                Section = TopSection.Tools,
                Panels = [Slot(NetworkPanel)],
                RailButton = BtnNetwork,
                SubMenus = [Slot(SubMenuNetwork)],
                OnEnter = () =>
                {
                    ShowSection("NetworkPanel", 0);
                    NetTabPing.IsChecked = true;
                },
                // 建表 + hosts 解析是磁盘读，推迟到淡入结束后再跑。
                OnEnterDeferred = () =>
                {
                    InitNetworkPage();
                    RefreshFastGithubState();
                },
            },

            new()
            {
                Mode = NavMode.LogViewer,
                Section = TopSection.Tools,
                Panels = [Slot(PageLogViewer)],
                RailButton = BtnLogViewer,
                // 文件列表重读推迟到淡入结束后再跑（首次进入仍重读，但有快照守卫时直接返回）。
                OnEnterDeferred = PageLogViewer.RefreshLogFileList,
            },

            new()
            {
                Mode = NavMode.Feedback,
                Section = TopSection.Tools,
                Panels = [Slot(FeedbackPanel)],
                RailButton = BtnFeedback,
                SubMenus = [Slot(SubMenuFeedback)],
                OnEnter = () => { ShowSection("FeedbackPanel", 0); FbTabDiag.IsChecked = true; },
            },

            new()
            {
                Mode = NavMode.About,
                Section = TopSection.About,
                Panels = [Slot(PageAbout)],
                RailButton = BtnAbout,
            },

            new()
            {
                Mode = NavMode.Legal,
                Section = TopSection.About,
                Panels = [Slot(PageLegal)],
                RailButton = BtnLegal,
            },
        }.ToDictionary(r => r.Mode);

        _sectionMembers = new Dictionary<TopSection, FrameworkElement[]>
        {
            [TopSection.Game] = [NavLabelGame, SubMenuIntl],
            [TopSection.Tools] =
                [NavLabelTools, BtnSettings, BtnDevTools, BtnUpdate, BtnGitHub, BtnNetwork, BtnLogViewer, BtnFeedback],
            [TopSection.About] = [NavLabelAbout, BtnAbout, BtnLegal],
        };
    }

    /// <summary>
    /// W12：按 Tag 把一个左栏按钮的高亮同步到模板的 VSM ActiveStates 组。
    /// Tag 是唯一状态来源（"Active" → Active，其余 → Inactive）。减弱动态开时
    /// ReducedMotionVSM 会把 useTransitions 强制为 false，高亮直接落终值、不播过渡。
    /// 模板尚未应用时 GoToState 静默返回 false，不抛错；Loaded 的 NavigateTo 会再同步一次。
    /// </summary>
    private static void SyncRailHighlight(FrameworkElement? el)
    {
        if (el is null) return;
        VisualStateManager.GoToState(el, el.Tag as string == "Active" ? "Active" : "Inactive", true);
    }

    /// <summary>
    /// 切页：一次调用把一级分区、中栏面板、左栏三级页签、右栏布局、左栏高亮全部落到目标状态。
    /// 数据来自 <see cref="_routes"/>，本方法不含任何「具体某个页面」的 if。
    /// </summary>
    private void NavigateTo(NavMode mode)
    {
        EnsureRoutes();
        var routes = _routes!;
        if (!routes.TryGetValue(mode, out var route)) return;

        _currentNav = mode;
        // 离开挂机页即忘掉「窄窗自动收起」：否则拉宽后的自动恢复会在工具页/关于页也展开右栏。
        if (mode != NavMode.Game) _autoCollapsedRightPanel = false;
        if (route.Section == TopSection.Tools) _lastToolNav = mode;
        if (mode != NavMode.Settings) _devMode = false;

        // ---------- 一级分区（上栏页签 + 左栏该分区的元素） ----------
        _suppressTopNav = true;
        TopNavHome.IsChecked = route.Section == TopSection.Home;
        TopNavGame.IsChecked = route.Section == TopSection.Game;
        TopNavTools.IsChecked = route.Section == TopSection.Tools;
        TopNavAbout.IsChecked = route.Section == TopSection.About;
        _suppressTopNav = false;

        foreach (var (section, members) in _sectionMembers)
        {
            var visibility = section == route.Section ? Visibility.Visible : Visibility.Collapsed;
            foreach (var el in members) el.Visibility = visibility;
        }

        // ---------- 中栏面板（全部先收起，再点亮当前页激活的插槽） ----------
        foreach (var r in routes.Values)
            foreach (var slot in r.Panels)
                slot.Panel.Visibility = Visibility.Collapsed;

        // 先只点亮面板、不起动画：OnEnter（同步部分）跑完、页签落到最终态之后，
        // 再在方法末尾统一 AnimatePageIn——交错枚举的是切段后的最终子元素，
        // 否则 OnEnter 后重建/切段出的子元素不在交错集合里，会以满透明直接出现。
        var activePanels = new List<FrameworkElement>();
        foreach (var slot in route.Panels)
            if (slot.IsActive?.Invoke() ?? true)
            {
                slot.Panel.Visibility = Visibility.Visible;
                activePanels.Add(slot.Panel);
            }

        // ---------- 左栏三级页签（有任何一项可见才显示页签条） ----------
        foreach (var r in routes.Values)
            foreach (var slot in r.SubMenus)
                slot.Panel.Visibility = Visibility.Collapsed;

        bool anySubMenu = false;
        foreach (var slot in route.SubMenus)
        {
            if (!(slot.IsActive?.Invoke() ?? true)) continue;
            slot.Panel.Visibility = Visibility.Visible;
            anySubMenu = true;
        }
        SubMenuHost.Visibility = anySubMenu ? Visibility.Visible : Visibility.Collapsed;

        // ---------- 左栏布局（首页与挂机页均整块隐藏，工具/关于页保留） ----------
        bool hideLeft = mode == NavMode.Home;
        LeftRailBorder.Visibility = hideLeft ? Visibility.Collapsed : Visibility.Visible;
        LeftCol.Width = hideLeft ? new GridLength(0) : new GridLength(196);

        // ---------- 右栏布局 ----------
        if (mode == NavMode.Home) ApplyHomeLayout();
        else if (mode != NavMode.Game) SetRightPanelCollapsed(true);   // 工具页默认收起实时画面，保留展开条
        else SetRightPanelCollapsed(_rightUserCollapsed);

        // 底部实时日志卡：仅游戏模块显示（且用户开着运行日志 + 右栏处于全部/日志页签）
        ApplyLogCardVisibility();

        // ---------- 左栏高亮（NavToolBtn / ModuleRadio 模板识别 Tag=Active） ----------
        foreach (var r in routes.Values)
            if (r.RailButton is not null)
                r.RailButton.Tag = r.Mode == mode ? "Active" : null;

        // 设置 / 开发者共用一个面板：高亮跟着 _devMode 走
        BtnSettings.Tag = mode == NavMode.Settings && !_devMode ? "Active" : null;
        BtnDevTools.Tag = mode == NavMode.Settings && _devMode ? "Active" : null;

        // 模块胶囊：只有正在看游戏模块时才亮（模板要求 IsChecked && Tag==Active）
        RbIntl.Tag = mode == NavMode.Game ? "Active" : null;

        // W12：左栏高亮同步到 VSM ActiveStates（ModuleRadio / NavToolBtn 的高亮淡入已改走
        // VSM，Trigger 的 Enter/ExitActions 已删）。同步点必须在全部 Tag 写完之后、OnEnter
        // 之前，绝不能放进上面那个循环体内——紧接着的设置 / 开发者两行会覆盖循环里 BtnSettings 的 Tag，
        // 先 GoToState 再改 Tag 会让高亮错一位。构造期 NavigateTo(Home) 时模板尚未应用，
        // GoToState 会静默丢失，但 Loaded 里必再走一次 NavigateTo，状态重新落定。
        // 将来新增 Tag 写入点，必须在这里补一调 SyncRailHighlight，否则高亮 stale。
        // 8 个 RailButton 由路由表派生（新路由自动带上），另补路由表外的 BtnDevTools 与 RbIntl。
        foreach (var r in routes.Values)
            if (r.RailButton is not null)
                SyncRailHighlight(r.RailButton);
        SyncRailHighlight(BtnDevTools);
        SyncRailHighlight(RbIntl);

        // ---------- 进入本页的一次性刷新（轻量同步部分：可见性 / 页签切换） ----------
        // ShowSection 的内层淡入在导航期间跳过（见 _suppressSectionFade）：外层切页淡入已覆盖整个面板，内层再淡入一次是重复动画，还会与交错抢 UI 线程、加重顿挫。
        _suppressSectionFade = true;
        route.OnEnter?.Invoke();
        _suppressSectionFade = false;

        SyncSubTabs();

        // 设置页可见页签的选中态：镜像页签 SubRbSetImportant 是 Collapsed 的，
        // 若当前没有任何可见的设置页签被选中，才点亮第一项（首次进入的兜底）。
        // 不能每次进入都强制 SubRbImp1.IsChecked=true —— 那会覆盖用户上次选的页签，
        // 导致「画面与性能 / 手柄与输入 / 挂机与日志」切走再回来高亮丢失（用户反馈）。
        if (mode == NavMode.Settings && !_devMode)
        {
            bool anyVisibleChecked =
                SubRbImp1.IsChecked == true || SubRbImp2.IsChecked == true || SubRbImp3.IsChecked == true ||
                SubRbSetDisplay.IsChecked == true || SubRbSetInput.IsChecked == true || SubRbSetDaily.IsChecked == true;
            if (!anyVisibleChecked) SubRbImp1.IsChecked = true;
        }

        // ---------- 顶层切页动画（OnEnter 之后起播） ----------
        // 280ms 淡入 + 8px 上浮 + 卡片组 40ms 级差交错（与页内分段同一动效；
        // AnimatePageIn 在 MainWindow.Navigation.cs，内部已有 AnimationsEnabled 门控，
        // 未加载/动效关闭时直接落到不透明稳定态）。
        foreach (var panel in activePanels)
            AnimatePageIn(panel);

        // ---------- 推迟的重活：淡入结束后再跑 ----------
        ScheduleDeferredEnter(route);
    }

    /// <summary>把路由的 <see cref="NavRoute.OnEnterDeferred"/> 推迟到切页淡入（PageFade）结束后再跑；
    /// 到时先核对 _currentNav 仍是该页且窗口已加载，否则直接丢弃。
    /// 快速连续切页时先停掉上一笔待执行，避免过期刷新落到错误页。</summary>
    private void ScheduleDeferredEnter(NavRoute route)
    {
        _deferredEnterTimer?.Stop();
        _deferredEnterTimer = null;
        if (route.OnEnterDeferred is null) return;
        var mode = route.Mode;
        if (!_cfg.Appearance.AnimationsEnabled || !IsLoaded)
        {
            if (_currentNav == mode && IsLoaded) route.OnEnterDeferred();
            return;
        }
        var timer = new DispatcherTimer { Interval = PageFade.TimeSpan };
        timer.Tick += (_, _) =>
        {
            timer.Stop();
            if (!ReferenceEquals(_deferredEnterTimer, timer)) return;
            _deferredEnterTimer = null;
            if (_currentNav != mode || !IsLoaded) return;
            route.OnEnterDeferred();
        };
        _deferredEnterTimer = timer;
        timer.Start();
    }

    /// <summary>设置页二级页签：恢复上一次选中的设置页签内容，开发者模式只显示开发者内容。</summary>
    private void ApplySettingsTabs()
    {
        if (SettingsSearchHost is not null)
            SettingsSearchHost.Visibility = _devMode ? Visibility.Collapsed : Visibility.Visible;
        if (_devMode)
        {
            SetTabImportant.Visibility = Visibility.Collapsed;
            SetTabDisplay.Visibility = Visibility.Collapsed;
            SetTabInput.Visibility = Visibility.Collapsed;
            SetTabDaily.Visibility = Visibility.Collapsed;
            SetTabDev.Visibility = Visibility.Visible;
            return;
        }

        string activeTag =
            SubRbImp1.IsChecked == true ? (SubRbImp1.Tag as string ?? "Imp1") :
            SubRbImp2.IsChecked == true ? (SubRbImp2.Tag as string ?? "Imp2") :
            SubRbImp3.IsChecked == true ? (SubRbImp3.Tag as string ?? "Imp3") :
            SubRbSetDisplay.IsChecked == true ? (SubRbSetDisplay.Tag as string ?? "RbSetDisplay") :
            SubRbSetInput.IsChecked == true ? (SubRbSetInput.Tag as string ?? "RbSetInput") :
            SubRbSetDaily.IsChecked == true ? (SubRbSetDaily.Tag as string ?? "RbSetDaily") :
            "Imp1";
        ApplySettingsSection(activeTag);
    }

    /// <summary>
    /// 深链：<c>EfootballBot.exe --page settings:display</c> 直接停在指定页面。
    /// 用于截图回归、QA 复现与调试。
    /// </summary>
    public void ShowPage(string page)
    {
        EnsureRoutes();
        if (!NavKey.TryParse(page, out var mode, out var sub)) return;

        if (mode == NavMode.Game) sub = null;
        if (mode == NavMode.Settings && sub == "dev") _devMode = true;

        NavigateTo(mode);
        if (sub is null) return;

        switch (mode)
        {
            case NavMode.Settings:
                switch (sub)
                {
                    case "important": SubRbImp1.IsChecked = true; break;
                    case "display": SubRbSetDisplay.IsChecked = true; break;
                    case "input": SubRbSetInput.IsChecked = true; break;
                    case "daily": SubRbSetDaily.IsChecked = true; break;
                    case "dev":
                        _devMode = true;
                        ApplySettingsTabs();
                        break;
                }
                break;

            case NavMode.Update:
                if (int.TryParse(sub, out var upIdx))
                {
                    if (upIdx == 1) UpTabLog.IsChecked = true;
                    else UpTabAuto.IsChecked = true;
                    ShowSection("UpdatePanel", upIdx);
                }
                break;

            case NavMode.GitHub:
                if (int.TryParse(sub, out var ghIdx))
                {
                    if (ghIdx == 1) GhTabSpeed.IsChecked = true;
                    else GhTabPort.IsChecked = true;
                    ShowSection("GitHubPanel", ghIdx);
                }
                break;

            case NavMode.Network:
                if (int.TryParse(sub, out var netIdx))
                {
                    if (netIdx == 1) NetTabMonitor.IsChecked = true;
                    else if (netIdx == 2) NetTabLine.IsChecked = true;
                    else NetTabPing.IsChecked = true;
                    ShowSection("NetworkPanel", netIdx);
                }
                break;

            case NavMode.Feedback:
                if (int.TryParse(sub, out var fbIdx))
                {
                    if (fbIdx == 1) FbTabTalk.IsChecked = true;
                    else FbTabDiag.IsChecked = true;
                    ShowSection("FeedbackPanel", fbIdx);
                }
                break;
        }
    }
}
