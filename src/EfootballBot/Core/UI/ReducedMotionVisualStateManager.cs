using System.Windows;

namespace EfootballBot.Core.UI;

/// <summary>
/// #6 返工：减弱动态的安全门控（只覆盖 VSM 过渡）。
///
/// 上一轮的动态资源时长 + 轮询同步方案已证实不安全并全部撤掉：
/// 模板密封时要冻结 Storyboard 树，而 Freezable 一旦有属性由 DynamicResource 设置就无法冻结，
/// 首渲染即抛 InvalidOperationException；且 DynamicResource 在冻结时只求值一次、之后也不更新。
///
/// 本类是唯一安全的模板侧门控：只重写 <see cref="VisualStateManager.GoToStateCore"/>，
/// 当 <see cref="MotionGate.AnimationsEnabled"/> 为 false 时强制 <c>useTransitions: false</c>
/// （状态直接落到终值，不播过渡），否则原样委托给 base。其余一切（状态查找、Storyboard
/// 启停、终态应用）都由基类完成，本类不碰。
///
/// 覆盖范围：凡是框架会用 VSM 驱动的状态都已改走本类门控——默认 CheckBox 的
/// CheckStates（滑块滑动）、SegTab / PillSegTab / LeftGameNavRadio / SubTab /
/// TopNavTab 的 CheckStates（选中淡入）、PrimaryBtn / DangerOutlineBtn /
/// TopNavTab 的 CommonStates（松开回弹过渡，只接 Pressed→Normal 与
/// Pressed→MouseOver：正常点按松开时鼠标仍在按钮上，走后一条）。各样式以共享实例
/// <c>ReducedMotionVSM</c>（Templates.xaml 内自带一份同款实例）挂载本类。
/// v1.1.5.9 起 ModuleRadio 与 NavToolBtn 也走 VSM：模板根加 ActiveStates 组
/// （Active/Inactive 两态、120ms 过渡），NavigateTo 在全部 Tag 写完之后统一调
/// GoToState 同步一次，门控开时直接落终值。PageScroll（ScrollViewer 没有 VSM 状态）与
/// NetworkPage 的 DataGridRow（DataGridRow 没有框架驱动的选中 / 悬停状态）已分别在
/// v1.1.5.5（PageScrollFade 附加行为）与 v1.1.5.4（行事件驱动）走代码侧门控
/// （读 MotionGate.AnimationsEnabled 后直接置终值）。
/// </summary>
public sealed class ReducedMotionVisualStateManager : VisualStateManager
{
    protected override bool GoToStateCore(
        FrameworkElement control,
        FrameworkElement? stateGroupsRoot,
        string stateName,
        VisualStateGroup? group,
        VisualState? state,
        bool useTransitions)
    {
        if (!MotionGate.AnimationsEnabled)
            useTransitions = false;
        return base.GoToStateCore(control, stateGroupsRoot, stateName, group, state, useTransitions);
    }
}
